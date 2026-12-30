//! Optional foreground owner action. Never reads windows, credentials or UI input.
//! One worker, one local connection. Closing the UI never spawns a replacement.
use crate::build_hint::Selected;
use nsh_base::{button, theme};
use nsh_core::{
    file_dialog::{FileFilter, OpenDialog},
    prelude::*,
};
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
    mut file_locked: impl FnMut() -> Option<bool>,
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
        clock.window.ack(target.alert),
    )?;
    let mut first = true;
    while active() {
        let (id, locked) = sample()?;
        if id != session || !active() {
            break;
        }
        let mut message = json!({"kind":"lock-hint","locked":locked});
        if let Some(field) = clock.window.file_field() {
            let file = file_locked()?;
            // Discard both readings on session change, lock transition,
            // interrupted sampling or owner cancellation.
            if sample()? != (session, locked) || !active() {
                break;
            }
            message[field] = json!(file);
        }
        accepted(&mut peer, message, json!({"accepted":true}))?;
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
    fn start(target: Target, selected: Option<Selected>) -> Option<Self> {
        if (target.clock.window == Window::Selected) != selected.is_some() {
            return None;
        }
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
                    let mut probe = crate::build_hint::Probe::default();
                    publish(
                        stream,
                        target,
                        || crate::console::current(uid),
                        ready,
                        stop,
                        INTERVAL,
                        || match clock.window {
                            Window::Selected => selected.as_ref()?.locked(),
                            Window::Build => probe.locked(),
                            _ => None,
                        },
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
    Choosing,
    Cancelled,
    InvalidFile,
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
    mode: Signal<Window>,
}

impl Control {
    pub fn new() -> Self {
        let this = Self {
            worker: stored(None),
            state: signal(State::Off),
            alert: signal(false),
            mode: signal(Window::Quarter),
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
        if self.active() || self.state.get() == State::Choosing {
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
                            let prompt = if self.mode.get() == Window::Selected {
                                " · 含所选钥匙串锁定状态"
                            } else if self.mode.get() == Window::Build {
                                " · 含默认文件钥匙串锁定状态"
                            } else {
                                ""
                            };
                            let reminder = if self.alert.get() {
                                " · 提醒需在 iPhone 单独开启"
                            } else {
                                ""
                            };
                            format!(
                                "正在向配对手机共享锁屏提示 · 剩余 {:02}:{:02}{prompt}{reminder}",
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
        let start = move |window: Window, alert: bool, selected: Option<Selected>| {
            let id = phone.get();
            if busy.get() || self.active() || id.is_empty() {
                return;
            }
            self.mode.set(window);
            if let Some(w) = Worker::start(
                Target {
                    clock: Countdown::new(window),
                    system: system.get(),
                    phone: id,
                    alert,
                },
                selected,
            ) {
                self.alert.set(alert);
                self.worker.replace(Some(w));
                self.state.set(State::Starting);
            } else {
                self.state.set(State::Lost);
            }
        };
        let select_file = move |alert: bool| {
            let id = phone.get();
            let mode = system.get();
            if busy.get() || self.active() || id.is_empty() {
                return;
            }
            busy.set(true);
            self.state.set(State::Choosing);
            spawn(async move {
                let dialog = OpenDialog::files()
                    .multiple(false)
                    .filter(FileFilter::new("文件钥匙串", ["keychain-db"]))
                    .title(if alert {
                        "共享锁屏和所选钥匙串状态 15 分钟，允许手机登记一次锁屏提醒。仅锁屏可触发。"
                    } else {
                        "选择打包使用的 .keychain-db 文件。仅向配对手机共享锁屏和该文件的锁定状态 15 分钟。"
                    })
                    .button_label(if alert {"共享并允许锁屏提醒"} else {"确认共享状态"});
                let picked = pick_paths(dialog).await;
                busy.set(false);
                if self.state.get() != State::Choosing {
                    return;
                }
                if mode != system.get() || id != phone.get() {
                    self.state.set(State::Cancelled);
                    return;
                }
                match picked {
                    Ok(None) => self.state.set(State::Cancelled),
                    Ok(Some(paths)) if paths.len() == 1 => {
                        if let Some(file) = Selected::pin(&paths[0]) {
                            start(Window::Selected, alert, Some(file));
                        } else {
                            self.state.set(State::InvalidFile);
                        }
                    }
                    _ => self.state.set(State::InvalidFile),
                }
            });
        };
        let choice = move |window, alert, title: &'static str| {
            button()
                .p_2()
                .bg(move || theme().secondary)
                .rounded(px(9.))
                .disabled(move || busy.get())
                .on_press(move || start(window, alert, None))
                .child(text(title))
        };
        let selected = move |alert, title: &'static str| {
            button()
                .p_2()
                .bg(move || theme().secondary)
                .rounded(px(9.))
                .disabled(move || busy.get())
                .on_press(move || select_file(alert))
                .child(text(title))
        };
        let enable = move || {
            let extra = signal(false);
            view()
                .gap_2()
                .child(
                    text("普通共享只发送锁屏信号，手机可核对两次读取间是否曾锁屏。不发送画面或钥匙串状态。到期或退出应用即停止，不会保持唤醒。")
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
                .child(text("打包排查可共享默认或手动选择的文件钥匙串是否锁定。只读状态，不读取条目。以下两项不发推送。请自行核对打包命令实际使用的文件。").text_color(move || theme().muted_foreground))
                .child(choice(Window::Build, false, "共享锁屏与默认钥匙串状态 15 分钟"))
                .child(selected(false, "选择签名钥匙串并共享状态 15 分钟"))
                .child(button().p_2().bg(move || theme().secondary).rounded(px(9.))
                    .disabled(move || busy.get()).on_press(move || extra.set(!extra.get()))
                    .child(text(move || if extra.get() {"收起打包提醒选项"} else {"打包时也需要锁屏提醒"})))
                .child(when(move || extra.get(), move || view().gap_2()
                    .child(text("仅共享 15 分钟。请在 iPhone 单独开启一次锁屏提醒。仅钥匙串锁定不会触发推送，通知不含文件信息。"))
                    .child(choice(Window::Build, true, "共享默认钥匙串状态并允许一次锁屏提醒"))
                    .child(selected(true, "选择签名钥匙串并允许一次锁屏提醒"))
                ))
        };
        let message = move || match self.state.get() {
            State::Choosing => "请在系统对话框中核对本次打包使用的文件。",
            State::Cancelled => "已取消或连接已变更，未共享所选文件状态。",
            State::InvalidFile => {
                "请选择本人拥有且仅本人可访问的 .keychain-db 文件，不要选择链接。"
            }
            State::Lost if self.mode.get() == Window::Selected => {
                "所选钥匙串状态共享已到期或中断。请核对原文件、登录会话、服务版本和手机指纹。"
            }
            State::Lost if self.mode.get() == Window::Build => {
                "打包排查已到期或中断。请检查默认文件钥匙串、登录会话、服务版本和手机指纹。"
            }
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
                || unreachable!(),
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
                    || unreachable!(),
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
                    || unreachable!(),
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
                writeln!(
                    peer.get_mut(),
                    "{}",
                    json!({"result":Window::Hour.ack(true)})
                )
                .unwrap();
            }
            assert_eq!(peer.read_line(&mut String::new()).unwrap(), 0);
            assert_eq!(worker.join().unwrap(), cancel_at);
            assert!(rx.recv().is_err());
        }
    }

    #[test]
    fn build_hint_needs_exact_consent_and_discards_partial_samples() {
        for (mode, tag, field) in [
            (Window::Build, "defaultFile", "defaultFileLocked"),
            (Window::Selected, "selectedFile", "selectedFileLocked"),
        ] {
            for (case, alert) in [false, true].into_iter().flat_map(|alert| {
                [
                    "old", "other", "mismatch", "relock", "switch", "missing", "cancel", "paired",
                ]
                .map(|case| (case, alert))
            }) {
                let (a, b) = UnixStream::pair().unwrap();
                let (stop, receiver) = mpsc::channel();
                let (ready, rx) = mpsc::channel();
                let worker = std::thread::spawn(move || {
                    let mut reads = 0;
                    let mut cancel = Some(stop);
                    let last = match case {
                        "switch" => (52, true),
                        "relock" => (51, false),
                        _ => (51, true),
                    };
                    let mut samples = [(51, false), (51, true), last].into_iter();
                    publish(
                        a,
                        Target {
                            clock: Countdown::new(mode),
                            system: true,
                            phone: "A".into(),
                            alert,
                        },
                        || samples.next(),
                        ready,
                        receiver,
                        Duration::ZERO,
                        || {
                            reads += 1;
                            if case == "cancel" {
                                drop(cancel.take());
                            }
                            (case != "missing").then_some(false)
                        },
                    );
                    reads
                });
                let mut peer = BufReader::new(b);
                peer.get_mut()
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut line = String::new();
                peer.read_line(&mut line).unwrap();
                let mut expected =
                    json!({"kind":"begin-lock-hint","phoneId":"A","service":"system",(tag):true});
                if alert {
                    expected["kind"] = json!("begin-lock-hint-alert");
                    expected["screenOnlyAlert"] = json!(true);
                }
                assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), expected);
                let ack = if case == "old" {
                    Window::Quarter.ack(alert)
                } else if case == "other" {
                    if mode == Window::Build {
                        Window::Selected.ack(alert)
                    } else {
                        Window::Build.ack(alert)
                    }
                } else if case == "mismatch" {
                    mode.ack(!alert)
                } else {
                    mode.ack(alert)
                };
                writeln!(peer.get_mut(), "{}", json!({"result":ack})).unwrap();
                if case == "paired" {
                    line.clear();
                    peer.read_line(&mut line).unwrap();
                    assert_eq!(
                        serde_json::from_str::<Value>(&line).unwrap(),
                        json!({"kind":"lock-hint","locked":true,(field):false})
                    );
                    writeln!(peer.get_mut(), "{}", json!({"result":{"accepted":true}})).unwrap();
                }
                assert_eq!(peer.read_line(&mut String::new()).unwrap(), 0);
                assert_eq!(
                    worker.join().unwrap(),
                    usize::from(!matches!(case, "old" | "other" | "mismatch"))
                );
                assert_eq!(rx.into_iter().count(), usize::from(case == "paired"));
            }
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
                    .on_press(move || control.state.set(State::Sharing(899)))
                    .child(text("active")),
            )
            .child(
                button()
                    .on_press(move || {
                        control.alert.set(true);
                        control.state.set(State::Sharing(899));
                    })
                    .child(text("reminder")),
            )
    }

    #[test]
    fn build_reminder_choices_require_a_phone_and_explicit_selection() {
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                Fixture,
            >()))
            .unwrap();
        let more = "打包时也需要锁屏提醒";
        let selected = "选择签名钥匙串并允许一次锁屏提醒";
        let default = "共享默认钥匙串状态并允许一次锁屏提醒";
        app.wait_for("pair").unwrap();
        assert!(!app.shows(more) && !app.shows(default) && !app.shows(selected));
        app.press("pair").unwrap();
        app.wait_for(more).unwrap();
        assert!(!app.shows(default) && !app.shows(selected));
        app.press(more).unwrap();
        app.wait_for(selected).unwrap();
        app.on_pick_paths(vec![]).unwrap();
        app.press(selected).unwrap();
        app.wait_for("已取消或连接已变更，未共享所选文件状态。")
            .unwrap();
        assert!(!app.shows("停止共享锁屏提示"));
        app.press(default).unwrap();
        app.wait_for("打包排查已到期或中断。请检查默认文件钥匙串、登录会话、服务版本和手机指纹。")
            .unwrap();
        app.press("reminder").unwrap();
        app.wait_for("正在向配对手机共享锁屏提示 · 剩余 14:59 · 含默认文件钥匙串锁定状态 · 提醒需在 iPhone 单独开启").unwrap();
        assert!(!app.shows(more) && !app.shows(default) && !app.shows(selected));
        app.press("停止共享锁屏提示").unwrap();
        app.wait_for(more).unwrap();
        assert!(!app.shows(default) && !app.shows("停止共享锁屏提示"));
    }

    #[test]
    fn selected_file_picker_requires_pairing_and_forgets_cancelled_or_rejected_paths() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let mut app =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                Fixture,
            >()))
            .unwrap();
        let choose = "选择签名钥匙串并共享状态 15 分钟";
        app.wait_for("pair").unwrap();
        assert!(!app.shows(choose));
        app.press("pair").unwrap();
        app.wait_for(choose).unwrap();
        app.on_pick_paths(vec![]).unwrap();
        app.press(choose).unwrap();
        app.wait_for("已取消或连接已变更，未共享所选文件状态。")
            .unwrap();
        let path = std::env::temp_dir().join(format!(
            "PRIVATE_CANARY-{}.keychain-db",
            uuid::Uuid::new_v4()
        ));
        app.on_pick_paths(vec![path.clone()]).unwrap();
        app.press(choose).unwrap();
        app.wait_for("请选择本人拥有且仅本人可访问的 .keychain-db 文件，不要选择链接。")
            .unwrap();
        fs::write(&path, b"fixture").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        app.on_pick_paths(vec![path.clone()]).unwrap();
        app.press(choose).unwrap();
        // The headless desktop never connects to a real approval service.
        app.wait_for(
            "所选钥匙串状态共享已到期或中断。请核对原文件、登录会话、服务版本和手机指纹。",
        )
        .unwrap();
        assert!(!app.screen().texts().join("").contains("PRIVATE_CANARY"));
        assert_eq!(fs::read(&path).unwrap(), b"fixture");
        fs::remove_file(path).unwrap();
        app.press("active").unwrap();
        app.wait_for("正在向配对手机共享锁屏提示 · 剩余 14:59 · 含所选钥匙串锁定状态")
            .unwrap();
        assert!(!app.shows(choose));
        app.press("停止共享锁屏提示").unwrap();
        app.wait_for(choose).unwrap();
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
        let build = "共享锁屏与默认钥匙串状态 15 分钟";
        let long = "向此手机共享锁屏提示 1 小时";
        let long_notice = "共享 1 小时并允许一次提醒";
        let stop = "停止共享锁屏提示";
        app.wait_for("pair").unwrap();
        assert!(!app.shows(start) && !app.shows(stop) && !app.shows(notice));
        assert!(!app.shows(long) && !app.shows(long_notice) && !app.shows(build));
        app.press("pair").unwrap();
        app.wait_for(long).unwrap();
        app.wait_for(long_notice).unwrap();
        app.wait_for(start).unwrap();
        app.wait_for(notice).unwrap();
        assert!(!app.shows(stop));
        app.press(build).unwrap();
        app.wait_for("打包排查已到期或中断。请检查默认文件钥匙串、登录会话、服务版本和手机指纹。")
            .unwrap();
        app.press(start).unwrap();
        app.wait_for("锁屏提示共享已到期或中断。请检查当前用户、服务和手机指纹。")
            .unwrap();
        app.press("active").unwrap();
        app.wait_for(stop).unwrap();
        app.wait_for("正在向配对手机共享锁屏提示 · 剩余 14:59")
            .unwrap();
        assert!(!app.shows(long) && !app.shows(long_notice) && !app.shows(build));
        assert!(!app.shows(start) && !app.shows(notice));
        app.press(stop).unwrap();
        app.wait_for(long).unwrap();
        app.wait_for(long_notice).unwrap();
        app.wait_for(start).unwrap();
        app.wait_for(notice).unwrap();
        assert!(!app.shows(stop));
    }
}
