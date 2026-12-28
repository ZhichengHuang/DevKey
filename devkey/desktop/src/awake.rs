//! Owner-initiated idle sleep control. This lives in the desktop app only,
//! independent of grants, the phone, MCP and the privileged service.
use nsh_base::{button, theme};
use nsh_core::prelude::*;
use std::time::{Duration, Instant, SystemTime};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(target_os = "macos", not(test)))]
use macos::Assertion;

// Headless UI tests never change power state. The macOS backend gets its
// own short integration test, separate from the simulated control.
#[cfg(any(test, not(target_os = "macos")))]
struct Assertion;
#[cfg(any(test, not(target_os = "macos")))]
impl Assertion {
    fn acquire(_: Duration) -> Option<Self> {
        cfg!(test).then_some(Self)
    }
    fn active(&self) -> bool {
        cfg!(test)
    }
    fn release(self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Off,
    Running(u64),
    Ended,
    Failed,
    Uncertain,
}

impl Status {
    fn message(self) -> String {
        match self {
            Self::Off => "默认关闭，可锁屏和熄屏。".into(),
            Self::Running(secs) => format!("保持唤醒 · 剩余 {:02}:{:02}", secs / 60, secs % 60),
            Self::Ended => "本次保持唤醒已结束。".into(),
            Self::Failed => "无法确认保持唤醒，请检查 Mac 的睡眠设置。".into(),
            Self::Uncertain => "无法确认已停止，请退出 DevKey 并核查电源状态。".into(),
        }
    }

    fn active(self) -> bool {
        matches!(self, Self::Running(_))
    }

    fn can_start(self) -> bool {
        matches!(self, Self::Off | Self::Ended | Self::Failed)
    }

    fn warning(self) -> bool {
        matches!(self, Self::Failed | Self::Uncertain)
    }
}

struct Session {
    assertion: Assertion,
    start: Instant,
    wall: SystemTime,
    limit: Duration,
}

// A calendar change cannot extend the monotonic deadline. Stop on a large
// jump (including sleep on macOS), never re-arm an assertion on wake.
pub(super) fn remaining(limit: Duration, elapsed: Duration, wall: Option<Duration>) -> Option<u64> {
    let wall = wall?;
    if elapsed.abs_diff(wall) > Duration::from_secs(2) {
        return None;
    }
    let left = limit.checked_sub(elapsed.max(wall))?;
    (!left.is_zero()).then(|| left.as_secs() + u64::from(left.subsec_nanos() != 0))
}

#[derive(Clone, Copy)]
pub(super) struct Control {
    session: Stored<Option<Session>>,
    status: Signal<Status>,
}

impl Control {
    pub(super) fn new() -> Self {
        let this = Self {
            session: stored(None),
            status: signal(Status::Off),
        };
        set_interval(Duration::from_secs(1), move || {
            if this.status.get().active() {
                this.refresh();
            }
        });
        this
    }

    fn start(self, minutes: u64) {
        if !self.status.get().can_start() || !matches!(minutes, 15 | 60) {
            return;
        }
        let limit = Duration::from_secs(minutes * 60);
        let start = Instant::now();
        let wall = SystemTime::now();
        let Some(assertion) = Assertion::acquire(limit) else {
            self.status.set(Status::Failed);
            return;
        };
        self.session.with(|s| {
            *s = Some(Session {
                assertion,
                start,
                wall,
                limit,
            })
        });
        self.refresh();
    }

    fn refresh(self) {
        let left = self.session.with(|s| {
            let s = s.as_ref()?;
            remaining(s.limit, s.start.elapsed(), s.wall.elapsed().ok())
                .map(|left| (left, s.assertion.active()))
        });
        match left {
            None => self.stop(),
            Some((_, false)) => self.finish(Status::Failed),
            Some((secs, true)) => self.status.set(Status::Running(secs)),
        }
    }

    fn finish(self, state: Status) {
        if let Some(s) = self.session.with(Option::take) {
            self.status.set(if s.assertion.release() {
                state
            } else {
                Status::Uncertain
            });
        }
    }

    pub(super) fn stop(self) {
        self.finish(Status::Ended);
    }

    pub(super) fn summary(self) -> impl IntoElement {
        when(
            move || self.status.get().active(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(text(move || self.status.get().message()))
                    .child(
                        button()
                            .px_3()
                            .py_2()
                            .rounded(px(9.))
                            .bg(move || theme().secondary)
                            .on_press(move || self.stop())
                            .child(text("停止保持唤醒")),
                    )
            },
        )
        .otherwise(move || {
            when(
                move || self.status.get().warning(),
                move || text(move || self.status.get().message()),
            )
        })
    }

    pub(super) fn panel(self, running: Signal<bool>) -> impl IntoElement {
        let action = move |minutes, label: &'static str| {
            button()
                .px_3()
                .py_2()
                .rounded(px(9.))
                .bg(move || theme().secondary)
                .disabled(move || running.get() || !self.status.get().can_start())
                .on_press(move || {
                    if !running.get() {
                        self.start(minutes);
                    }
                })
                .child(text(label))
        };
        view()
            .gap_2()
            .child(text("锁屏期间继续开发").text_size(px(17.)))
            .child(
                text("预览和系统模式均会阻止 Mac 空闲睡眠，可能增加耗电。")
                    .text_color(move || theme().muted_foreground),
            )
            .child(
                text("请保持应用运行。合盖或手动睡眠仍可能中断任务。")
                    .text_color(move || theme().muted_foreground),
            )
            .child(self.summary())
            .child(when(
                move || !self.status.get().active(),
                move || {
                    view()
                        .gap_2()
                        .child(when(
                            move || !self.status.get().warning(),
                            move || text(move || self.status.get().message()),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .gap_2()
                                .child(action(15, "保持唤醒 15 分钟"))
                                .child(action(60, "保持唤醒 1 小时")),
                        )
                },
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn idle_deadline_never_extends_or_restarts_after_clock_drift() {
        let limit = Duration::from_secs(900);
        let left = |uptime, wall| {
            remaining(
                limit,
                Duration::from_secs(uptime),
                Some(Duration::from_secs(wall)),
            )
        };
        assert_eq!(left(0, 0), Some(900));
        assert_eq!(left(28, 30), Some(870));
        assert_eq!(left(899, 898), Some(1));
        assert_eq!(left(900, 899), None);
        assert_eq!(left(899, 900), None);
        assert_eq!(left(901, 901), None);
        assert_eq!(left(3, 60), None);
        assert_eq!(left(60, 3), None);
        assert_eq!(remaining(limit, Duration::ZERO, None), None);
        assert!(!Status::Uncertain.can_start());
        assert!(!Status::Running(1).can_start());
        assert_eq!(Status::Running(3600).message(), "保持唤醒 · 剩余 60:00");
    }

    #[test]
    fn owner_can_stop_from_overview_and_mode_switch_ends_idle_hold() {
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<crate::App>(),
        ))
        .unwrap();
        app.wait_for("接入设置").unwrap();
        app.press("接入设置").unwrap();
        app.wait_for("默认关闭，可锁屏和熄屏。").unwrap();
        app.press("保持唤醒 15 分钟").unwrap();
        app.wait_for("停止保持唤醒").unwrap();
        app.wait_for_gone("保持唤醒 1 小时", Duration::from_secs(1))
            .unwrap();
        app.press("返回概览").unwrap();
        app.wait_for("本机授权").unwrap();
        app.press("停止保持唤醒").unwrap();
        app.wait_for_gone("停止保持唤醒", Duration::from_secs(1))
            .unwrap();
        app.press("接入设置").unwrap();
        app.wait_for("本次保持唤醒已结束。").unwrap();
        app.press("保持唤醒 1 小时").unwrap();
        app.wait_for("停止保持唤醒").unwrap();
        app.press("切到系统服务").unwrap();
        app.wait_for("切到预览").unwrap();
        app.wait_for_gone("停止保持唤醒", Duration::from_secs(1))
            .unwrap();
        app.press("接入设置").unwrap();
        app.wait_for("本次保持唤醒已结束。").unwrap();
        app.press("保持唤醒 15 分钟").unwrap();
        app.wait_for("停止保持唤醒").unwrap();
        app.press("紧急停止").unwrap();
        app.wait_for("再次点击确认停止").unwrap();
        app.wait_for("停止保持唤醒").unwrap();
        app.press("再次点击确认停止").unwrap();
        app.wait_for("本次保持唤醒已结束。").unwrap();
        app.wait_for_gone("停止保持唤醒", Duration::from_secs(1))
            .unwrap();
    }
}
