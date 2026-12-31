//! User-started, foreground-only reads. A wait never selects a grant, signs
//! a decision, changes sites, or retries an ambiguous approval.
use super::{Inbox, confirmation::Last, connection, enclave, request, send, sites::Site};
use anyhow::Result;
use nsh_core::{
    platform::Lifecycle,
    prelude::*,
    time::{Instant, now},
};
use std::{future::poll_fn, pin::pin, task::Poll, time::Duration};

const BUDGET: Duration = Duration::from_secs(120);
const INTERVAL: Duration = Duration::from_secs(5);
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(10);
const LIMIT: usize = 24;
const ENDED: &str = "等待结束，未收到可处理的申请";
const TIMEOUT: &str = "读取超时，已停止等待。申请状态未知，请确认 Mac 保持唤醒并检查连接。";
const FAILED: &str = "未能验证回复，已停止等待。请检查连接和设备时间";
const INACTIVE: &str = "离开前台，已停止等待";
const OFFLINE: &str = "网络不可用或已启用低数据模式，已停止等待";

pub(super) async fn read(site: Site) -> Result<Inbox> {
    let (url, mac, pin) = connection(&site.host, &site.code)?;
    let signed = request(&mac, None, "inbox", super::now(), enclave::sign)?;
    let body = send(url, &pin, &signed).await?;
    Ok(serde_json::from_str(&body)?)
}

pub(super) fn interruption() -> Option<&'static str> {
    if lifecycle() != Lifecycle::Active {
        return Some(INACTIVE);
    }
    let route = network();
    (!route.online() || route.constrained).then_some(OFFLINE)
}

// Dropping the future also discards a late response. Check the deadline
// before polling in case a result and a timer became ready together.
pub(super) async fn bounded<T>(future: impl Future<Output = T>, until: Instant) -> Option<T> {
    let mut result = pin!(future);
    let mut timeout = pin!(timer_until(until));
    poll_fn(|cx| {
        if now() >= until || timeout.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        result.as_mut().poll(cx).map(Some)
    })
    .await
}

#[derive(Clone, PartialEq)]
enum Mode {
    Inbox,
    Recovery(String),
}

impl Mode {
    fn interrupted(&self, reason: &'static str) -> &'static str {
        match self {
            Self::Inbox => reason,
            Self::Recovery(_) if reason == INACTIVE => {
                "离开前台，已停止跟踪。请在最近决定中核实原申请。"
            }
            Self::Recovery(_) => {
                "网络不可用或已启用低数据模式，已停止跟踪。请在最近决定中核实原申请。"
            }
        }
    }
}

enum Update {
    Empty,
    Following(String),
    Done(String),
}

#[derive(Clone, Copy)]
pub(super) struct Wait {
    owner: Owner,
    task: Stored<Option<Spawned<()>>>,
    mode: Signal<Option<Mode>>,
    status: Signal<String>,
}

impl Wait {
    pub fn new(status: Signal<String>) -> Self {
        let wait = Self {
            owner: Owner::current(),
            task: stored(None),
            mode: signal(None),
            status,
        };
        effect(move || {
            if let Some(message) = interruption() {
                untracked(|| {
                    if let Some(mode) = wait.mode.get() {
                        wait.stop(mode.interrupted(message));
                    }
                });
            }
        });
        wait
    }

    pub fn running(self) -> bool {
        self.mode.with(Option::is_some)
    }

    pub fn tracking(self) -> bool {
        self.mode.with(|m| matches!(m, Some(Mode::Recovery(_))))
    }

    pub fn stop(self, message: &str) {
        if self.running() {
            self.mode.set(None);
            if let Some(task) = self.task.replace(None) {
                task.cancel();
            }
            self.status.set(message.into());
        }
    }

    pub fn start<F: Future<Output = Result<Inbox>> + 'static>(
        self,
        read: impl FnMut() -> F + 'static,
        mut display: impl FnMut(Inbox) -> Result<Option<String>> + 'static,
    ) {
        self.poll(Mode::Inbox, read, move |inbox| {
            Ok(display(inbox)?.map_or(Update::Empty, Update::Done))
        });
    }

    pub fn track(
        self,
        prior: Last,
        verify: impl Fn(&Last) -> Result<Site> + Copy + 'static,
        confirm: impl Fn(&Last) + 'static,
    ) {
        let decision = prior.clone();
        self.poll(
            Mode::Recovery(prior.track_subject()),
            move || {
                let prior = prior.clone();
                async move {
                    let site = verify(&prior)?;
                    let (url, _, pin) = connection(&site.host, &site.code)?;
                    let query = prior.query(&site, super::now())?;
                    anyhow::ensure!(query.action == devkey_protocol::receipt::NETWORK_QUERY);
                    send(url, &pin, &query).await
                }
            },
            move |body| {
                verify(&decision)?;
                let (note, live) = decision.report(&body)?;
                confirm(&decision);
                Ok(if live {
                    Update::Following(note)
                } else {
                    Update::Done(note)
                })
            },
        );
    }

    fn poll<T: 'static, F: Future<Output = Result<T>> + 'static>(
        self,
        mode: Mode,
        mut read: impl FnMut() -> F + 'static,
        mut display: impl FnMut(T) -> Result<Update> + 'static,
    ) {
        if self.running() {
            return;
        }
        if let Some(reason) = interruption() {
            self.status.set(mode.interrupted(reason).into());
            return;
        }
        let deadline = now() + BUDGET;
        self.mode.set(Some(mode.clone()));
        // The temporary button that initiated this task can disappear.
        // Own the task on the screen so cancelling it is always possible.
        let task = self.owner.run(|| {
            spawn(async move {
                let outcome = async {
                    for attempt in 1..=LIMIT {
                        if let Some(reason) = interruption() {
                            return mode.interrupted(reason).to_owned();
                        }
                        if now() >= deadline {
                            break;
                        }
                        if mode == Mode::Inbox {
                            self.status
                                .set(format!("正在等待当前 Mac · 第 {attempt}/{LIMIT} 次查询"));
                        } else if attempt == 1 && let Mode::Recovery(subject) = &mode {
                            self.status.set(format!("正在查询网络恢复 · 前台最多 2 分钟\n{subject}"));
                        }
                        let until = deadline.min(now() + READ_TIMEOUT);
                        let response = bounded(read(), until).await;
                        if let Some(reason) = interruption() {
                            return mode.interrupted(reason).to_owned();
                        }
                        let Some(result) = response.filter(|_| now() < until) else {
                            return match mode {
                                Mode::Inbox => TIMEOUT.to_owned(),
                                Mode::Recovery(_) => {
                                    "网络恢复查询超时，已停止跟踪。请在最近决定中核实原申请，记录失效时在 Mac 检查。勿重复审批。"
                                        .into()
                                }
                            };
                        };
                        match result.and_then(&mut display) {
                            Ok(Update::Done(message)) => return message,
                            Ok(Update::Following(message)) => self.status.set(format!(
                                "跟踪中 · 第 {attempt}/{LIMIT} 次查询 · 前台最多 2 分钟\n{message}"
                            )),
                            Err(_) if matches!(mode, Mode::Recovery(_)) => {
                                return "无法核实网络恢复，已停止跟踪。请在 Mac 核对，勿重复审批。"
                                    .into();
                            }
                            Err(error) if error.is::<super::inbox::ReadError>() => {
                                return format!("已停止等待。{}", super::inbox::failure(&error));
                            }
                            Err(_) => return FAILED.to_owned(),
                            Ok(Update::Empty) => (),
                        }
                        if attempt < LIMIT {
                            timer_until(deadline.min(now() + INTERVAL)).await;
                        }
                    }
                    match mode {
                        Mode::Inbox => ENDED.to_owned(),
                        Mode::Recovery(_) => {
                            "跟踪结束，尚未确认任务结束。请在最近决定中核实原申请或在 Mac 检查。".into()
                        }
                    }
                }
                .await;
                self.mode.set(None);
                self.status.set(outcome);
            })
        });
        self.task.replace(Some(task));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::{
        platform::{Network, NetworkKind},
        time::Clock,
    };
    use nsh_testing::Headless;

    // Drive the real timeouts and lifecycle effect under Native Shell's
    // manual clock. No key storage, external network or signing is involved.
    #[component]
    fn Reader() -> impl IntoElement {
        let status = signal("idle".to_owned());
        let reader = Wait::new(status);
        let requests = signal(0usize);
        let replies = signal(0usize);
        let start = move |label: &'static str, arrival: usize, delay: u64| {
            view()
                .on_press(move || {
                    reader.start(
                        move || async move {
                            let n = requests.get() + 1;
                            requests.set(n);
                            if delay != 0 {
                                timer(Duration::from_secs(delay)).await;
                            }
                            anyhow::ensure!(label != "error", "test error");
                            Ok(Inbox {
                                alerts: None,
                                refresh_code: serde_json::Value::Null,
                                lock_hint: None,
                                file_lock: serde_json::Value::Null,
                                selected_file_lock: serde_json::Value::Null,
                                file_episode: serde_json::Value::Null,
                                lock_continuity: serde_json::Value::Null,
                                lock_alert_armed: false,
                                lock_alert_challenge: None,
                                file_alert_challenge: None,
                                file_alert_armed: false,
                                paused: vec![],
                                mac: "fixture".into(),
                                service: "preview".into(),
                                stopped: n == arrival,
                                recovery_required: false,
                                grants: vec![],
                            })
                        },
                        move |reply| {
                            replies.set(replies.get() + 1);
                            Ok(reply.stopped.then(|| "attention".into()))
                        },
                    )
                })
                .child(text(label))
        };
        view()
            .child(text(move || status.get()))
            .child(text(move || {
                format!("reads {} replies {}", requests.get(), replies.get())
            }))
            .child(text(move || {
                if reader.running() {
                    "running"
                } else {
                    "stopped"
                }
            }))
            .child(start("empty", 0, 0))
            .child(start("slow", 1, 8))
            .child(start("late", 1, 12))
            .child(start("error", 0, 0))
            .child(start("second", 2, 0))
            .child(start("three-seconds", 0, 3))
            .child(
                view()
                    .on_press(move || reader.stop("cancelled"))
                    .child(text("cancel")),
            )
    }

    fn screen() -> Headless {
        let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<Reader>());
        config.clock = Clock::manual(std::time::SystemTime::UNIX_EPOCH);
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.pause_clock().unwrap();
        app
    }
    fn check(app: &Headless, text: &str) {
        assert!(
            app.shows(text),
            "expected {text}, got {:?}",
            app.screen().texts()
        );
    }

    #[test]
    fn waits_once_at_a_time_and_stops_at_the_first_actionable_response() {
        let mut app = screen();
        check(&app, "reads 0 replies 0");
        app.press("second").unwrap();
        check(&app, "reads 1 replies 1");
        app.press("empty").unwrap();
        app.fast_forward(Duration::from_secs(4)).unwrap();
        check(&app, "reads 1 replies 1");
        app.fast_forward(Duration::from_secs(1)).unwrap();
        check(&app, "attention");
        check(&app, "stopped");
        app.fast_forward(BUDGET).unwrap();
        check(&app, "reads 2 replies 2");
    }

    #[test]
    fn cancellation_discards_old_reply_even_after_another_wait_starts() {
        let mut app = screen();
        app.press("slow").unwrap();
        app.fast_forward(INTERVAL).unwrap();
        check(&app, "reads 1 replies 0");
        app.press("cancel").unwrap();
        check(&app, "cancelled");
        app.press("empty").unwrap();
        app.fast_forward(Duration::from_secs(4)).unwrap();
        check(&app, "reads 2 replies 1");
        check(&app, "running");
        app.press("cancel").unwrap();
        app.fast_forward(BUDGET).unwrap();
        check(&app, "cancelled");
        check(&app, "reads 2 replies 1");
    }

    #[test]
    fn timeout_and_errors_never_retry() {
        for (label, expected) in [("late", TIMEOUT), ("error", FAILED)] {
            let mut app = screen();
            app.press(label).unwrap();
            app.fast_forward(READ_TIMEOUT).unwrap();
            check(&app, expected);
            app.fast_forward(BUDGET).unwrap();
            check(&app, "reads 1 replies 0");
            check(&app, "stopped");
        }
    }

    #[test]
    fn enforces_query_count_and_absolute_deadline_without_catch_up() {
        let mut app = screen();
        app.press("empty").unwrap();
        for _ in 1..LIMIT {
            app.fast_forward(INTERVAL).unwrap();
        }
        check(&app, ENDED);
        check(&app, "reads 24 replies 24");
        let mut app = screen();
        app.press("three-seconds").unwrap();
        app.fast_forward(Duration::from_secs(3)).unwrap();
        app.fast_forward(Duration::from_secs(115)).unwrap();
        check(&app, "reads 2 replies 1");
        app.fast_forward(Duration::from_secs(2)).unwrap();
        check(&app, TIMEOUT);
        app.fast_forward(INTERVAL).unwrap();
        check(&app, "reads 2 replies 1");
        let mut app = screen();
        app.press("empty").unwrap();
        app.fast_forward(BUDGET).unwrap();
        check(&app, ENDED);
        check(&app, "reads 1 replies 1");
    }

    #[test]
    fn background_loss_of_focus_and_offline_stop_without_resuming() {
        for interruption in ["inactive", "background", "offline", "constrained"] {
            let mut app = screen();
            app.press("slow").unwrap();
            check(&app, "reads 1 replies 0");
            app.set_environment(interruption, |env| match interruption {
                "inactive" => env.lifecycle = Lifecycle::Inactive,
                "background" => env.lifecycle = Lifecycle::Background,
                "offline" => env.network = Network::new(NetworkKind::None),
                _ => env.network = Network::new(NetworkKind::Cellular).constrained(true),
            })
            .unwrap();
            check(&app, "stopped");
            check(
                &app,
                if matches!(interruption, "inactive" | "background") {
                    INACTIVE
                } else {
                    OFFLINE
                },
            );
            app.press("empty").unwrap();
            app.set_environment("active", |env| {
                env.lifecycle = Lifecycle::Active;
                env.network = Network::new(NetworkKind::Wifi);
            })
            .unwrap();
            app.fast_forward(BUDGET).unwrap();
            check(&app, "reads 1 replies 0");
            check(&app, "stopped");
        }
    }
}
