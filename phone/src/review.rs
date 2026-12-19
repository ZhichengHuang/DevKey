//! Multiple actionable requests must be selected explicitly. Never index or
//! identify one by a short code, a display string, or its position on screen.
use super::{Entry, sites::Site};
use nsh_base::{button, theme};
use nsh_core::{platform::Lifecycle, prelude::*, time::Instant};
use std::time::Duration;

// A control can outlive the selection that rendered it. Check all displayed
// request fields and the full pairing, not just the operation or short code.
pub(super) struct Target {
    site: Site,
    entry: Entry,
    pause: Option<String>,
}

impl Target {
    pub fn capture(site: Option<Site>, rows: &[Entry], pause: Option<String>) -> Option<Self> {
        let site = site?;
        let entry = rows.first()?;
        site.accepts(entry).then(|| Self {
            site,
            entry: entry.clone(),
            pause,
        })
    }

    pub fn matches(&self, site: Option<&Site>, rows: &[Entry], pause: Option<&str>) -> bool {
        Some(&self.site) == site
            && Some(&self.entry) == rows.first()
            && self.pause.as_deref() == pause
    }
}

pub(super) const SIMILAR: &str = "本列表有同名项目的相同操作。请逐项核对完整编号、会话和理由。";

// Only compare entries visible in this list. A link lookup must never
// reveal the existence or details of another task.
fn similar(rows: &[Entry]) -> bool {
    let Some(first) = rows.first() else {
        return false;
    };
    rows[1..].iter().any(|other| {
        first.scope.project == other.scope.project && first.scope.operation == other.scope.operation
    })
}

pub(super) fn destination(
    rows: Signal<Vec<Entry>>,
    saved: impl Fn() -> Option<Site> + 'static,
) -> impl IntoElement {
    view()
        .gap_2()
        .child(when(
            move || rows.with(|list| similar(list)),
            move || text(SIMILAR).font_weight(FontWeight::SEMIBOLD),
        ))
        .child(
            view()
                .gap_2()
                .p_3()
                .rounded(px(12.))
                .bg(move || theme().secondary)
                .child(text("本次决定发往").font_weight(FontWeight::SEMIBOLD))
                .child(text(move || {
                    saved().map(|site| site.destination()).unwrap_or_default()
                }))
                .child(text(move || {
                    rows.with(|list| {
                        list.first()
                            .map(|entry| {
                                format!(
                                    "核对码 {}\n申请 {}",
                                    entry.scope.check_code(),
                                    entry.scope.id
                                )
                            })
                            .unwrap_or_default()
                    })
                })),
        )
}

fn summary(entry: &Entry) -> String {
    let scope = &entry.scope;
    let state = match entry.state.as_str() {
        "waiting" => "等待审批",
        "active" => "已批准",
        "applied" => "网络测试中",
        _ => "请刷新",
    };
    format!(
        "{} · {state}\n{} · {}\n申请 {}",
        scope.check_code(),
        scope.project,
        scope.operation,
        scope.id
    )
}

pub(super) fn picker(
    rows: Signal<Vec<Entry>>,
    choosing: Signal<bool>,
    busy: Signal<bool>,
) -> impl IntoElement {
    view()
        .gap_2()
        .child(text("选择要核对的申请").font_weight(FontWeight::SEMIBOLD))
        .child(
            text("按核对码找到任务，点开查看详情。选中不会批准申请。")
                .text_color(move || theme().muted_foreground),
        )
        .child(dynamic(move || {
            let mut list = view().gap_2();
            for entry in rows.get() {
                let label = summary(&entry);
                list = list.child(
                    button()
                        .p_3()
                        .rounded(px(12.))
                        .bg(move || theme().secondary)
                        .on_press(move || {
                            if busy.get() || !choosing.get() {
                                return;
                            }
                            let mut current = rows.get();
                            if let Some(index) = current.iter().position(|row| row == &entry) {
                                current.rotate_left(index);
                                rows.set(current);
                                choosing.set(false);
                            }
                        })
                        .child(text(label)),
                );
            }
            list
        }))
}

// Keep the Mac deadline authoritative even when an iPhone clock correction
// or delayed biometric prompt would otherwise extend the visible countdown.
#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    wall: u64,
    instant: Instant,
}

impl Stamp {
    fn now() -> Self {
        Self {
            wall: crate::now(),
            instant: nsh_core::time::now(),
        }
    }

    fn remaining(self, deadline: u64, at: Self) -> u64 {
        if at.wall < self.wall
            || at.instant < self.instant
            || deadline.saturating_sub(self.wall) > 120
        {
            return 0;
        }
        let elapsed = at.instant.duration_since(self.instant).as_secs();
        deadline.saturating_sub(at.wall.max(self.wall.saturating_add(elapsed)))
    }
}

#[derive(Clone, Copy)]
pub(super) struct Window {
    opened: Signal<Stamp>,
    tick: Signal<Stamp>,
    refresh: Stored<Option<Spawned<()>>>,
}

impl Window {
    pub fn watch(
        rows: Signal<Vec<Entry>>,
        choosing: Signal<bool>,
        pause: Signal<Option<String>>,
        busy: Signal<bool>,
        status: Signal<String>,
    ) -> Self {
        let window = Self {
            opened: signal(Stamp::now()),
            tick: signal(Stamp::now()),
            refresh: stored(None),
        };
        let prune = move || {
            if !rows.with(|r| r.iter().any(|e| e.state == "waiting")) {
                return;
            }
            let at = Stamp::now();

            let valid = |e: &Entry| window.valid(e, at);
            if rows.with(|r| r.iter().all(valid)) {
                window.tick.set(at);
                return;
            }
            let selected_lost = rows.with(|r| r.first().is_some_and(|e| !valid(e)));
            rows.update(|r| r.retain(valid));
            window.tick.set(at);
            let left = rows.with(Vec::len);
            if selected_lost {
                pause.set(None);
                // Never move a different request under the old buttons.
                choosing.set(left != 0);
            }
            status.set(format!(
                "已移除过期或时间异常的申请 · 剩余 {left}。请核对设备时间或刷新"
            ));
        };
        // No one-second wakeups while the inbox is empty or only offers revocation.
        let owner = Owner::current();
        let timer = stored(None::<Spawned<()>>);
        effect(move || {
            if let Some(previous) = timer.replace(None) {
                previous.cancel();
            }
            if rows.with(|r| r.iter().any(|e| e.state == "waiting")) {
                timer.replace(Some(
                    owner.run(|| set_interval(Duration::from_secs(1), prune)),
                ));
            }
        });
        effect(move || match lifecycle() {
            Lifecycle::Background => untracked(|| {
                // Cancel only a manual inbox read. A decision already on
                // the wire must retain its acknowledgement and lookup.
                let refresh = window.refresh.replace(None);
                if refresh.is_none() && rows.with(Vec::is_empty) {
                    return;
                }
                if let Some(task) = refresh {
                    task.cancel();
                    busy.set(false);
                }
                rows.set(vec![]);
                choosing.set(false);
                pause.set(None);
                status.set("已离开前台，请重新刷新申请并核对".into());
            }),
            Lifecycle::Active => untracked(prune),
            _ => (),
        });
        window
    }

    pub fn reading(self, task: Spawned<()>) {
        self.refresh.replace(Some(task));
    }

    pub fn finish_read(self) {
        self.refresh.replace(None);
    }

    pub fn open(self, list: &mut Vec<Entry>) -> usize {
        let at = Stamp::now();
        self.opened.set(at);
        self.tick.set(at);
        let before = list.len();
        list.retain(|e| self.valid(e, at));
        before - list.len()
    }

    fn valid(self, entry: &Entry, at: Stamp) -> bool {
        entry.state != "waiting"
            || (entry.valid_deadline(at.wall)
                && at.wall >= self.tick.get().wall
                && self.opened.get().remaining(entry.scope.deadline, at) > 0)
    }

    pub fn check(self, entry: &Entry) -> anyhow::Result<()> {
        anyhow::ensure!(
            lifecycle() == Lifecycle::Active && self.valid(entry, Stamp::now()),
            "request no longer in foreground or expired"
        );
        Ok(())
    }

    pub fn countdown(self, rows: Signal<Vec<Entry>>) -> impl IntoElement {
        when(
            move || rows.with(|r| r.first().is_some_and(|e| e.state == "waiting")),
            move || {
                text(move || {
                    let left = rows.with(|r| {
                        r.first()
                            .map(|e| {
                                self.opened
                                    .get()
                                    .remaining(e.scope.deadline, self.tick.get())
                            })
                            .unwrap_or_default()
                    });
                    format!("审批剩余约 {left} 秒 · 以 Mac 为准")
                })
                .font_weight(FontWeight::SEMIBOLD)
            },
        )
    }
}

#[test]
fn foreground_deadline_uses_earlier_clock_and_rejects_invalid_windows() {
    let start = Stamp {
        wall: 100,
        instant: Instant::now(),
    };
    let after = |wall, sec| Stamp {
        wall,
        instant: start.instant + Duration::from_secs(sec),
    };
    assert_eq!(start.remaining(220, start), 120);
    assert_eq!(start.remaining(220, after(101, 119)), 1);
    assert_eq!(start.remaining(220, after(219, 1)), 1);
    assert_eq!(start.remaining(220, after(101, 120)), 0);
    assert_eq!(start.remaining(220, after(220, 1)), 0);
    assert_eq!(start.remaining(220, after(99, 1)), 0);
    assert_eq!(start.remaining(221, after(101, 1)), 0);
    assert_eq!(start.remaining(100, start), 0);
    assert_eq!(start.remaining(u64::MAX, start), 0);
}
