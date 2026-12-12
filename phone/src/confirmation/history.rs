//! Recent signed decisions, held only in the current connection's screen.
//! The complete signed decision is never retained or replayed.
use super::Last;
use nsh_base::{button, theme};
use nsh_core::{prelude::*, time::Instant};
use std::time::Duration;

const CAPACITY: usize = 8;
const TTL: u64 = 600;

#[derive(Clone, PartialEq)]
struct Record {
    decision: Last,
    created: u64,
    deadline: Instant,
}

impl Record {
    fn valid(&self, wall: u64, instant: Instant) -> bool {
        wall >= self.created && wall - self.created < TTL && instant < self.deadline
    }
}

#[derive(Clone, Default, PartialEq)]
struct Entries {
    records: Vec<Record>,
    shortcut: bool,
}

impl Entries {
    fn prune(&mut self, wall: u64, instant: Instant) {
        // A clock change must never move an earlier decision into the
        // shortcut for a more recent, now unavailable, request.
        if self.records.first().is_none_or(|r| !r.valid(wall, instant)) {
            self.shortcut = false;
        }
        self.records.retain(|r| r.valid(wall, instant));
    }

    fn remember(&mut self, decision: Last, wall: u64, instant: Instant) {
        self.prune(wall, instant);
        if self
            .records
            .iter()
            .any(|r| r.decision.site != decision.site)
        {
            self.records.clear();
        }
        // An identical signed packet cannot extend its original window.
        if self.records.iter().any(|r| r.decision == decision) {
            self.shortcut = self.records[0].decision == decision;
            return;
        }
        self.records.insert(
            0,
            Record {
                decision,
                created: wall,
                deadline: instant + Duration::from_secs(TTL),
            },
        );
        self.records.truncate(CAPACITY);
        self.shortcut = true;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct History {
    entries: Signal<Entries>,
    open: Signal<bool>,
}

impl History {
    pub(crate) fn new(status: Signal<String>) -> Self {
        let history = Self {
            entries: signal(Entries::default()),
            open: signal(false),
        };
        set_interval(Duration::from_secs(5), move || history.prune(status));
        history
    }
    fn prune(self, status: Signal<String>) {
        let mut data = self.entries.get();
        let before = data.records.len();
        data.prune(crate::now(), nsh_core::time::now());
        if data.records.len() != before {
            if data.records.is_empty() && self.browsing() {
                self.close();
                status.set("本机查询入口已过期，请在 Mac 核实。".into());
            }
            self.entries.set(data);
        }
    }
    pub(crate) fn begin(self) {
        self.open.set(false);
        self.entries.update(|e| e.shortcut = false);
    }
    pub(crate) fn remember(self, decision: Last) {
        self.entries
            .update(|e| e.remember(decision, crate::now(), nsh_core::time::now()));
    }
    fn latest(self) -> Option<Last> {
        self.entries.with(|e| {
            e.records
                .first()
                .filter(|_| e.shortcut)
                .map(|r| r.decision.clone())
        })
    }
    pub(crate) fn network_approval(self) -> Option<Last> {
        self.latest().filter(|item| {
            item.receipt_preview.is_some()
                && matches!(
                    item.action.as_str(),
                    "once" | devkey_protocol::NETWORK_ROUNDS
                )
                && self.contains(item)
        })
    }

    pub(crate) fn contains(self, prior: &Last) -> bool {
        self.entries.with(|e| {
            e.records
                .iter()
                .any(|r| r.decision == *prior && r.valid(crate::now(), nsh_core::time::now()))
        })
    }
    pub(crate) fn clear(self) {
        self.open.set(false);
        self.entries.set(Entries::default());
    }
    pub(crate) fn browsing(self) -> bool {
        self.open.get()
    }
    pub(crate) fn close(self) {
        self.open.set(false);
    }
    pub(crate) fn panel(
        self,
        busy: Signal<bool>,
        status: Signal<String>,
        browse: impl Fn() + Copy + 'static,
        verify: impl Fn(Last) + Copy + 'static,
    ) -> impl IntoElement {
        let shortcut = move || {
            button()
                .p_3()
                .rounded(px(12.))
                .disabled(move || busy.get())
                .bg(move || theme().secondary)
                .on_press(move || {
                    if !busy.get()
                        && !self.browsing()
                        && let Some(prior) = self.latest()
                    {
                        verify(prior);
                    }
                })
                .child(text(move || {
                    self.latest().map(|l| l.label()).unwrap_or_default()
                }))
        };
        let toggle = move || {
            if busy.get() {
                return;
            }
            self.prune(status);
            if self.browsing() {
                self.close();
                status.set("请刷新申请，或选择要核实的决定。".into());
                return;
            }
            if self.entries.with(|e| e.records.is_empty()) {
                return;
            }
            browse();
            self.open.set(true);
        };
        let label = move || {
            if self.browsing() {
                "收起最近决定".into()
            } else {
                format!("最近决定 · {}", self.entries.with(|e| e.records.len()))
            }
        };
        let list = move || {
            let mut list = view().gap_2();
            for r in self.entries.get().records {
                let decision = r.decision;
                let label = decision.summary();
                list = list.child(
                    button()
                        .p_3()
                        .rounded(px(12.))
                        .bg(move || theme().secondary)
                        .disabled(move || busy.get())
                        .on_press(move || {
                            if !busy.get() && self.browsing() {
                                verify(decision.clone());
                            }
                        })
                        .child(text(label)),
                );
            }
            list
        };
        let clear = move || {
            if !busy.get() && self.browsing() {
                self.clear();
                status.set("已清空本机查询入口。Mac 上的权限和记录未改变。".into());
            }
        };
        let details = move || {
            view()
                .gap_2()
                .child(
                    text("仅显示本次连接最近签署的决定。签署不代表送达，点选后向 Mac 核实。")
                        .text_color(move || theme().muted_foreground),
                )
                .child(dynamic(list))
                .child(
                    button()
                        .p_2()
                        .disabled(move || busy.get())
                        .on_press(clear)
                        .child(text("清空本机查询入口")),
                )
        };
        when(
            move || self.entries.with(|e| !e.records.is_empty()),
            move || {
                view()
                    .gap_2()
                    .child(when(
                        move || !self.browsing() && self.latest().is_some(),
                        shortcut,
                    ))
                    .child(
                        button()
                            .p_2()
                            .disabled(move || busy.get())
                            .on_press(toggle)
                            .child(text(label)),
                    )
                    .child(when(move || self.browsing(), details))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devkey_protocol::wire;

    fn decision(i: u8) -> Last {
        let id = "00000000-0000-4000-8000-000000000001";
        let pin = wire::Identity::load(&[7; 32]).unwrap().public();
        let site = serde_json::from_value(serde_json::json!({
            "host":"preview.example.org","code":format!("{id}.{pin}"),"mode":"preview"
        }))
        .unwrap();
        Last {
            site,
            id: format!("request-{i}"),
            code: "4ABC-1234".into(),
            action: "once".into(),
            digest: format!("{i:064x}"),
            operation: "network.vpn".into(),
            network: true,
            receipt_preview: Some(true),
        }
    }
    #[test]
    fn bounds_same_code_entries_by_signed_decision_and_site() {
        let mut e = Entries::default();
        let start = Instant::now();
        for i in 0..10 {
            e.remember(decision(i), 100 + i as u64, start);
        }
        assert_eq!(e.records.len(), CAPACITY);
        assert!(e.records[0].decision == decision(9));
        assert!(e.records[7].decision == decision(2));
        let mut different = decision(9);
        different.site.host = "different.example.org".into();
        e.remember(different.clone(), 111, start);
        assert_eq!(e.records.len(), 1);
        assert!(e.records[0].decision == different);
    }
    #[test]
    fn lookup_and_duplicate_packets_cannot_extend_either_deadline() {
        let mut e = Entries::default();
        let start = Instant::now();
        e.remember(decision(0), 100, start);
        e.remember(decision(0), 600, start + Duration::from_secs(500));
        assert_eq!(e.records.len(), 1);
        e.prune(700, start + Duration::from_secs(501));
        assert!(e.records.is_empty() && !e.shortcut);
        e.remember(decision(1), 700, start);
        e.prune(701, start + Duration::from_secs(TTL));
        assert!(e.records.is_empty());
        e.remember(decision(1), 701, start);
        e.remember(decision(2), 705, start);
        e.prune(702, start);
        assert_eq!(e.records.len(), 1);
        assert!(!e.shortcut);
    }
}
