//! Optional foreground owner action. Never reads windows, credentials or UI input.
//! One worker, one local connection. Closing the UI never spawns a replacement.
use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    time::{Duration, Instant, SystemTime},
};

#[path = "../../lock_window.rs"]
mod lock_window;
use lock_window::Window;

const INTERVAL: Duration = Duration::from_secs(2);

fn accepted(peer: &mut BufReader<UnixStream>, request: Value, expected: Value) -> Option<()> {
    writeln!(peer.get_mut(), "{request}").ok()?;
    let mut reply = String::new();
    peer.take(128).read_line(&mut reply).ok()?;
    (reply.ends_with('\n')
        && serde_json::from_str::<Value>(&reply).ok()? == json!({"result":expected}))
    .then_some(())
}

#[derive(Clone, Copy)]
struct Countdown {
    window: Window,
    start: Instant,
    wall: SystemTime,
}

impl Countdown {
    fn new(window: Window) -> Self {
        Self {
            window,
            start: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn left(self) -> Option<u64> {
        crate::awake::remaining(
            self.window.limit(),
            self.start.elapsed(),
            self.wall.elapsed().ok(),
        )
    }
}

struct Target {
    clock: Countdown,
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
    let clock = target.clock;
    let active = || matches!(stop.try_recv(), Err(TryRecvError::Empty)) && clock.left().is_some();
    if !active() {
        return None;
    }
    let (session, false) = sample()? else {
        return None;
    };
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    let mut peer = BufReader::new(stream);
    if !active() {
        return None;
    }
    let service = if target.system { "system" } else { "preview" };
    accepted(
        &mut peer,
        clock.window.begin(service, &target.phone, target.alert),
        clock.window.ack(),
    )?;
    let mut first = true;
    while active() {
        let (id, locked) = sample()?;
        if id != session || !active() {
            break;
        }
        accepted(
            &mut peer,
            json!({"kind":"lock-hint","locked":locked}),
            json!({"accepted":true}),
        )?;
        if first {
            ready.send(()).ok()?;
            first = false;
        }
        if !matches!(
            stop.recv_timeout(
                interval.min(clock.window.limit().saturating_sub(clock.start.elapsed()))
            ),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    Some(())
}

struct Worker {
    clock: Countdown,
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
        let clock = target.clock;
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
            clock,
            _stop: cancel,
            ready: rx,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Off,
    Starting,
    Sharing(u64),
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
            let next = this.worker.with(|w| {
                let w = w.as_ref()?;
                let Some(left) = w.clock.left() else {
                    return Some(State::Lost);
                };
                Some(match w.ready.try_recv() {
                    Err(TryRecvError::Disconnected) => State::Lost,
                    Err(TryRecvError::Empty) if this.state.get() == State::Starting => {
                        State::Starting
                    }
                    _ => State::Sharing(left),
                })
            });
            if let Some(state) = next {
                if state == State::Lost {
                    this.worker.replace(None);
                }
                if state != this.state.get() {
                    this.state.set(state);
                }
            }
        });
        this
    }

    fn active(self) -> bool {
        matches!(self.state.get(), State::Starting | State::Sharing(_))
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
                        if let State::Sharing(left) = self.state.get() {
                            let prompt = if self.alert.get() {
                                " · 提醒需在 iPhone 单独开启"
                            } else {
                                ""
                            };
                            format!(
                                "正在向配对手机共享锁屏提示 · 剩余 {:02}:{:02}{prompt}",
                                left / 60,
                                left % 60
                            )
                        } else {
                            "正在核对锁屏提示接收方…".to_owned()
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
        let start = move |window: Window, alert: bool| {
            let id = phone.get();
            if busy.get() || self.active() || id.is_empty() {
                return;
            }
            if let Some(w) = Worker::start(Target {
                clock: Countdown::new(window),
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
        let choice = move |window, alert, title: &'static str| {
            button()
                .p_2()
                .bg(move || theme().secondary)
                .rounded(px(9.))
                .disabled(move || busy.get())
                .on_press(move || start(window, alert))
                .child(text(title))
        };
        let enable = move || {
            view()
                .gap_2()
                .child(
                    text("共享锁屏信号，手机可核对两次读取间是否曾锁屏。不发送画面或钥匙串状态。到期或退出应用即停止，不会保持唤醒。")
                        .text_color(move || theme().muted_foreground),
                )
                .child(choice(Window::Quarter, false, "向此手机共享锁屏提示 15 分钟"))
                .child(choice(Window::Hour, false, "向此手机共享锁屏提示 1 小时"))
                .child(
                    text("也可允许配对手机为本次共享开启一次通用推送。需另行登记审批提醒。")
                        .text_color(move || theme().muted_foreground),
                )
                .child(choice(Window::Quarter, true, "共享 15 分钟并允许一次提醒"))
                .child(choice(Window::Hour, true, "共享 1 小时并允许一次提醒"))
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
                    clock: Countdown::new(Window::Quarter),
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

    #[test]
    fn hour_requires_exact_ack_before_publishing_and_cannot_restart_on_clock_changes() {
        for (alert, reply, valid) in [
            (false, json!({"accepted":true}), false),
            (true, json!({"accepted":true,"durationSeconds":900}), false),
            (false, json!({"accepted":true,"durationSeconds":3600}), true),
            (true, json!({"accepted":true,"durationSeconds":3600}), true),
        ] {
            let (a, b) = UnixStream::pair().unwrap();
            let (_stop, receiver) = mpsc::channel();
            let (ready, rx) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let mut samples = [(51, false), (51, true), (52, false)].into_iter();
                publish(
                    a,
                    Target {
                        clock: Countdown::new(Window::Hour),
                        system: false,
                        phone: "A".into(),
                        alert,
                    },
                    || samples.next(),
                    ready,
                    receiver,
                    Duration::ZERO,
                )
            });
            let mut peer = BufReader::new(b);
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            let kind = if alert {
                "begin-lock-hint-alert"
            } else {
                "begin-lock-hint"
            };
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"kind":kind,"service":"preview","phoneId":"A","durationSeconds":3600})
            );
            writeln!(peer.get_mut(), "{}", json!({"result":reply})).unwrap();
            if valid {
                line.clear();
                peer.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap(),
                    json!({"kind":"lock-hint","locked":true})
                );
                writeln!(peer.get_mut(), "{}", json!({"result":{"accepted":true}})).unwrap();
            }
            assert_eq!(peer.read_line(&mut String::new()).unwrap(), 0);
            assert_eq!(worker.join().unwrap().is_some(), valid);
            assert_eq!(rx.into_iter().count(), usize::from(valid));
        }
        let mut clock = Countdown::new(Window::Hour);
        assert!(clock.left().is_some_and(|s| s > 900 && s <= 3600));
        clock.wall -= Duration::from_secs(30);
        assert!(clock.left().is_none());
        clock.wall += Duration::from_secs(60);
        assert!(clock.left().is_none());
    }

    #[test]
    fn stop_during_sampling_discards_handshake_or_pending_lock_bit() {
        for cancel_at in [1, 2] {
            let (a, b) = UnixStream::pair().unwrap();
            let (stop, receiver) = mpsc::channel();
            let (ready, rx) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let mut samples = 0;
                let mut cancel = Some(stop);
                publish(
                    a,
                    Target {
                        clock: Countdown::new(Window::Hour),
                        system: true,
                        phone: "A".into(),
                        alert: true,
                    },
                    || {
                        samples += 1;
                        if samples == cancel_at {
                            drop(cancel.take());
                        }
                        Some((51, samples > 1))
                    },
                    ready,
                    receiver,
                    Duration::ZERO,
                );
                samples
            });
            let mut peer = BufReader::new(b);
            peer.get_mut()
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            if cancel_at == 2 {
                let mut line = String::new();
                peer.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap(),
                    Window::Hour.begin("system", "A", true)
                );
                writeln!(peer.get_mut(), "{}", json!({"result":Window::Hour.ack()})).unwrap();
            }
            assert_eq!(peer.read_line(&mut String::new()).unwrap(), 0);
            assert_eq!(worker.join().unwrap(), cancel_at);
            assert!(rx.recv().is_err());
        }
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
                    .on_press(move || control.state.set(State::Sharing(3599)))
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
        let long = "向此手机共享锁屏提示 1 小时";
        let long_notice = "共享 1 小时并允许一次提醒";
        let stop = "停止共享锁屏提示";
        app.wait_for("pair").unwrap();
        assert!(!app.shows(start) && !app.shows(stop) && !app.shows(notice));
        assert!(!app.shows(long) && !app.shows(long_notice));
        app.press("pair").unwrap();
        app.wait_for(long).unwrap();
        app.wait_for(long_notice).unwrap();
        app.wait_for(start).unwrap();
        app.wait_for(notice).unwrap();
        assert!(!app.shows(stop));
        app.press(start).unwrap();
        app.wait_for("锁屏提示共享已到期或中断。请检查当前用户、服务和手机指纹。")
            .unwrap();
        app.press("active").unwrap();
        app.wait_for(stop).unwrap();
        app.wait_for("正在向配对手机共享锁屏提示 · 剩余 59:59")
            .unwrap();
        assert!(!app.shows(long) && !app.shows(long_notice));
        assert!(!app.shows(start) && !app.shows(notice));
        app.press(stop).unwrap();
        app.wait_for(long).unwrap();
        app.wait_for(long_notice).unwrap();
        app.wait_for(start).unwrap();
        app.wait_for(notice).unwrap();
        assert!(!app.shows(stop));
    }
}
