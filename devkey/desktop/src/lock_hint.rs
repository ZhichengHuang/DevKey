//! Optional foreground owner action. Never reads windows, credentials or UI input.
//! One worker, one local connection. Closing the UI never spawns a replacement.
use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(900);
const INTERVAL: Duration = Duration::from_secs(2);

fn accepted(peer: &mut BufReader<UnixStream>, request: Value) -> Option<()> {
    writeln!(peer.get_mut(), "{request}").ok()?;
    let mut reply = String::new();
    peer.take(128).read_line(&mut reply).ok()?;
    (reply.ends_with('\n')
        && serde_json::from_str::<Value>(&reply).ok()? == json!({"result":{"accepted":true}}))
    .then_some(())
}

struct Target {
    system: bool,
    phone: String,
    alert: bool,
}

fn publish(
    stream: UnixStream,
    target: Target,
    mut sample: impl FnMut() -> Option<(u32, bool)>,
    ready: Sender<()>,
    stop: Receiver<()>,
    interval: Duration,
) -> Option<()> {
    let start = Instant::now();
    let (session, false) = sample()? else {
        return None;
    };
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    let mut peer = BufReader::new(stream);
    let service = if target.system { "system" } else { "preview" };
    let kind = if target.alert {
        "begin-lock-hint-alert"
    } else {
        "begin-lock-hint"
    };
    accepted(
        &mut peer,
        json!({"kind":kind,"phoneId":target.phone,"service":service}),
    )?;
    let mut first = true;
    while matches!(stop.try_recv(), Err(TryRecvError::Empty)) && start.elapsed() < LIMIT {
        let (id, locked) = sample()?;
        if id != session {
            break;
        }
        accepted(&mut peer, json!({"kind":"lock-hint","locked":locked}))?;
        if first {
            ready.send(()).ok()?;
            first = false;
        }
        if !matches!(
            stop.recv_timeout(interval),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    Some(())
}

struct Worker {
    _stop: Sender<()>,
    ready: Receiver<()>,
}

impl Worker {
    fn start(target: Target) -> Option<Self> {
        if cfg!(test) || !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            return None;
        }
        // SAFETY: identity queries have no arguments or memory effects.
        let (uid, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
        if uid == 0 || uid != effective {
            return None;
        }
        let path = crate::home(target.system)?.join("control.sock");
        let (cancel, stop) = mpsc::channel();
        let (ready, rx) = mpsc::channel();
        std::thread::Builder::new()
            .spawn(move || {
                if let Ok(stream) = UnixStream::connect(path) {
                    publish(
                        stream,
                        target,
                        || crate::console::current(uid),
                        ready,
                        stop,
                        INTERVAL,
                    );
                }
            })
            .ok()?;
        Some(Self {
            _stop: cancel,
            ready: rx,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Off,
    Starting,
    Sharing,
    Ended,
    Lost,
}

#[derive(Clone, Copy)]
pub(crate) struct Control {
    worker: Stored<Option<Worker>>,
    state: Signal<State>,
    alert: Signal<bool>,
}

impl Control {
    pub fn new() -> Self {
        let this = Self {
            worker: stored(None),
            state: signal(State::Off),
            alert: signal(false),
        };
        set_interval(Duration::from_millis(500), move || {
            let result = this.worker.with(|w| w.as_ref().map(|x| x.ready.try_recv()));
            match result {
                Some(Ok(())) => this.state.set(State::Sharing),
                Some(Err(TryRecvError::Disconnected)) => {
                    this.worker.replace(None);
                    this.state.set(State::Lost);
                }
                _ => (),
            }
        });
        this
    }

    fn active(self) -> bool {
        matches!(self.state.get(), State::Starting | State::Sharing)
    }

    pub fn stop(self) {
        if self.active() {
            self.worker.replace(None);
            self.state.set(State::Ended);
        }
    }

    pub fn summary(self) -> impl IntoElement {
        when(
            move || self.active(),
            move || {
                view()
                    .gap_2()
                    .child(text(move || {
                        if self.state.get() == State::Sharing {
                            if self.alert.get() {
                                "共享中 · 最长 15 分钟。请在 iPhone 单独开启本次锁屏提醒。"
                            } else {
                                "正在向配对手机共享锁屏提示 · 最长 15 分钟"
                            }
                        } else {
                            "正在核对锁屏提示接收方…"
                        }
                    }))
                    .child(
                        button()
                            .p_2()
                            .bg(move || theme().secondary)
                            .rounded(px(9.))
                            .on_press(move || self.stop())
                            .child(text("停止共享锁屏提示")),
                    )
            },
        )
    }

    pub fn panel(
        self,
        system: Signal<bool>,
        busy: Signal<bool>,
        phone: Signal<String>,
    ) -> impl IntoElement {
        let start = move |alert: bool| {
            let id = phone.get();
            if busy.get() || self.active() || id.is_empty() {
                return;
            }
            if let Some(w) = Worker::start(Target {
                system: system.get(),
                phone: id,
                alert,
            }) {
                self.alert.set(alert);
                self.worker.replace(Some(w));
                self.state.set(State::Starting);
            } else {
                self.state.set(State::Lost);
            }
        };
        let enable = move || {
            view()
                .gap_2()
                .child(
                    text("共享锁屏信号，手机可核对两次读取间是否曾锁屏。不发送画面或钥匙串状态。退出应用即停止。")
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    button()
                        .p_2()
                        .bg(move || theme().secondary)
                        .rounded(px(9.))
                        .disabled(move || busy.get())
                        .on_press(move || start(false))
                        .child(text("向此手机共享锁屏提示 15 分钟")),
                )
                .child(
                    text("也可允许配对手机为本次共享开启一次通用推送。需另行登记审批提醒。")
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    button()
                        .p_2()
                        .bg(move || theme().secondary)
                        .rounded(px(9.))
                        .disabled(move || busy.get())
                        .on_press(move || start(true))
                        .child(text("共享 15 分钟并允许一次提醒")),
                )
        };
        let message = move || match self.state.get() {
            State::Lost => "锁屏提示共享已到期或中断。请检查当前用户、服务和手机指纹。",
            State::Ended => "已请求停止共享。之前的读取结果可能仍在手机上显示。",
            _ => "锁屏提示默认关闭。先点「核对手机」，确认指纹后可让该手机刷新查看本机锁屏信号。",
        };
        view().gap_2().child(self.summary()).child(when(
            move || !self.active(),
            move || {
                view()
                    .gap_2()
                    .child(text(message))
                    .child(when(move || !phone.get().is_empty(), enable))
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_only_lock_bit_after_handshake_and_stops_on_session_change() {
        let (a, b) = UnixStream::pair().unwrap();
        let (_stop, receiver) = mpsc::channel();
        let (ready, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut samples = [(51, false), (51, true), (51, false), (52, true)].into_iter();
            publish(
                a,
                Target {
                    system: true,
                    phone: "A".into(),
                    alert: false,
                },
                || samples.next(),
                ready,
                receiver,
                Duration::ZERO,
            )
        });
        let mut peer = BufReader::new(b);
        for expected in [
            json!({"kind":"begin-lock-hint","phoneId":"A","service":"system"}),
            json!({"kind":"lock-hint","locked":true}),
            json!({"kind":"lock-hint","locked":false}),
        ] {
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), expected);
            writeln!(peer.get_mut(), "{}", json!({"result":{"accepted":true}})).unwrap();
        }
        assert_eq!(peer.read_line(&mut String::new()).unwrap(), 0);
        assert_eq!(worker.join().unwrap(), Some(()));
        assert_eq!(rx.into_iter().count(), 1);
    }

    #[component]
    fn Fixture() -> impl IntoElement {
        let control = Control::new();
        let mode = signal(false);
        let phone = signal(String::new());
        view()
            .gap_2()
            .child(control.panel(mode, signal(false), phone))
            .child(
                button()
                    .on_press(move || phone.set("test".into()))
                    .child(text("pair")),
            )
            .child(
                button()
                    .on_press(move || control.state.set(State::Sharing))
                    .child(text("active")),
            )
    }

    #[test]
    fn sharing_control_is_opt_in_requires_phone_and_preserves_stop() {
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                Fixture,
            >()))
            .unwrap();
        let start = "向此手机共享锁屏提示 15 分钟";
        let notice = "共享 15 分钟并允许一次提醒";
        let stop = "停止共享锁屏提示";
        app.wait_for("pair").unwrap();
        assert!(!app.shows(start) && !app.shows(stop) && !app.shows(notice));
        app.press("pair").unwrap();
        app.wait_for(start).unwrap();
        app.wait_for(notice).unwrap();
        assert!(!app.shows(stop));
        app.press(start).unwrap();
        app.wait_for("锁屏提示共享已到期或中断。请检查当前用户、服务和手机指纹。")
            .unwrap();
        app.press("active").unwrap();
        app.wait_for(stop).unwrap();
        assert!(!app.shows(start) && !app.shows(notice));
        app.press(stop).unwrap();
        app.wait_for(start).unwrap();
        app.wait_for(notice).unwrap();
        assert!(!app.shows(stop));
    }
}
