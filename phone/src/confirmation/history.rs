//! Signed decision lookups stay in memory. Only the selected connection exposes details.
//! The complete signed decision is never retained or replayed.
mod activity;
mod batch;
mod declarations;
use super::Last;
use crate::sites::{Book, LIMIT, Site};
use nsh_base::{button, theme};
use nsh_core::{prelude::*, time::Instant};
use std::time::Duration;

const CAPACITY: usize = 8;
const TTL: u64 = 600;

#[derive(Clone, PartialEq)]
struct Record {
    decision: Last,
    // Kept out of Last, which also travels through tracking and batch queries.
    declaration: Option<devkey_protocol::details::Details>,
    // Historical receipt only. Never cache live authority or recovery status.
    received: bool,
    // A later signed decision for this request permanently retires the
    // tracking button, even if that later entry is pruned on a clock change.
    superseded: bool,
    created: u64,
    deadline: Instant,
}

impl Record {
    fn trackable(&self, wall: u64, instant: Instant) -> bool {
        let d = &self.decision;
        !self.superseded
            && self.valid(wall, instant)
            && d.network
            && d.receipt_preview.is_some()
            && matches!(d.action.as_str(), "once" | devkey_protocol::NETWORK_ROUNDS)
    }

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

    fn trackable(&self, decision: &Last, pending_only: bool) -> bool {
        self.records.iter().any(|r| {
            r.decision == *decision
                && (!pending_only || !r.received)
                && r.trackable(crate::now(), nsh_core::time::now())
        })
    }

    fn unconfirmed(&self) -> usize {
        self.records.iter().filter(|r| !r.received).count()
    }

    fn confirm(&mut self, decision: &Last, wall: u64, instant: Instant) {
        if let Some(record) = self
            .records
            .iter_mut()
            .find(|r| r.decision == *decision && r.valid(wall, instant))
        {
            record.received = true;
        }
    }

    fn remember(
        &mut self,
        decision: Last,
        declaration: Option<&devkey_protocol::details::Details>,
        wall: u64,
        instant: Instant,
    ) {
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
        for record in &mut self.records {
            if record.decision.id == decision.id {
                record.superseded = true;
            }
        }
        self.records.insert(
            0,
            Record {
                decision,
                declaration: declaration.cloned(),
                received: false,
                superseded: false,
                created: wall,
                deadline: instant + Duration::from_secs(TTL),
            },
        );
        self.records.truncate(CAPACITY);
        self.shortcut = true;
    }
}

// Entries outside the current view are inaccessible to lookup and tracking.
// Only a full match including host, Mac ID, bridge key and mode can restore a list.
#[derive(Default)]
struct Inactive(Vec<Entries>);

impl Inactive {
    fn prune(&mut self, wall: u64, instant: Instant) {
        self.0.retain_mut(|group| {
            group.prune(wall, instant);
            !group.records.is_empty()
        });
    }

    fn park(&mut self, mut group: Entries) {
        let Some(first) = group.records.first() else {
            return;
        };
        let site = &first.decision.site;
        if !site.verified_mode() || group.records.iter().any(|r| &r.decision.site != site) {
            return;
        }
        group.shortcut = false;
        self.0.retain(|e| &e.records[0].decision.site != site);
        self.0.insert(0, group);
        self.0.truncate(LIMIT);
    }

    fn retain_saved(&mut self, book: &Book) {
        self.0
            .retain(|e| book.all().contains(&e.records[0].decision.site));
    }

    fn take(&mut self, site: &Site, wall: u64, instant: Instant) -> Entries {
        self.prune(wall, instant);
        self.0
            .iter()
            .position(|e| &e.records[0].decision.site == site)
            .map(|i| self.0.remove(i))
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy)]
pub(crate) struct History {
    batch: batch::Batch,
    entries: Signal<Entries>,
    keep: Signal<bool>,
    declarations: declarations::Declarations,
    inactive: Stored<Inactive>,
    activity: Signal<Option<std::rc::Rc<activity::Snapshot>>>,
    open: Signal<bool>,
    pending_only: Signal<bool>,
    // One exact decision selected from the offline multi-Mac view.
    focused: Signal<Option<String>>,
}

impl History {
    pub(crate) fn new(status: Signal<String>, busy: Signal<bool>, book: Signal<Book>) -> Self {
        let history = Self {
            batch: batch::Batch::new(busy, status, book),
            entries: signal(Entries::default()),
            keep: signal(false),
            declarations: declarations::Declarations::new(),
            inactive: stored(Inactive::default()),
            activity: signal(None),
            open: signal(false),
            pending_only: signal(false),
            focused: signal(None),
        };
        set_interval(Duration::from_secs(5), move || history.prune(status));
        history
    }
    fn prune(self, status: Signal<String>) {
        let mut data = self.entries.get();
        let before = data.records.len();
        let (wall, instant) = (crate::now(), nsh_core::time::now());
        self.inactive.with(|groups| groups.prune(wall, instant));
        self.refresh_activity();
        data.prune(wall, instant);
        if data.records.len() != before {
            self.declarations.prune(&data);
            if self.focused.with(|focus| {
                focus.as_ref().is_some_and(|digest| {
                    !data.records.iter().any(|r| &r.decision.digest == digest)
                })
            }) {
                self.close();
                status.set("选中的决定已过期，请在 Mac 核实。".into());
            } else if data.records.is_empty() && self.browsing() {
                self.close();
                status.set("本机查询入口已过期，请在 Mac 核实。".into());
            }
            // No confirmed row should slide into an empty filtered view.
            if data.unconfirmed() == 0 && self.pending_only.get() {
                status.set("未确认送达的查询入口已过期，请在 Mac 核实。".into());
            }
            self.entries.set(data);
        }
    }
    pub(crate) fn begin(self) {
        self.close();
        self.entries.update(|e| e.shortcut = false);
    }
    pub(crate) fn remember_signed(
        self,
        site: Site,
        entry: &crate::Entry,
        packet: &crate::Phone,
    ) -> anyhow::Result<Last> {
        let decision = Last::sent(site, entry, packet)?;
        let declaration = entry
            .scope
            .details
            .as_ref()
            .filter(|_| self.declarations.enabled());
        self.entries.update(|e| {
            e.remember(
                decision.clone(),
                declaration,
                crate::now(),
                nsh_core::time::now(),
            )
        });
        Ok(decision)
    }
    pub(crate) fn confirm(self, decision: &Last) {
        if self.entries.with(|e| {
            !e.records
                .iter()
                .any(|r| !r.received && r.decision == *decision)
        }) {
            return;
        }
        self.entries
            .update(|e| e.confirm(decision, crate::now(), nsh_core::time::now()));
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
        self.latest()
            .filter(|item| self.can_track(item, &item.site))
    }

    pub(crate) fn can_track(self, prior: &Last, site: &Site) -> bool {
        site.verified_mode()
            && prior.site == *site
            && self.entries.with(|e| e.trackable(prior, false))
    }

    pub(crate) fn can_recheck(self, prior: &Last) -> bool {
        prior.supports_baseline()
            && self.entries.with(|e| {
                e.records.iter().any(|r| {
                    r.decision == *prior
                        && !r.superseded
                        && (!self.pending_only.get() || !r.received)
                        && r.valid(crate::now(), nsh_core::time::now())
                })
            })
    }

    pub(crate) fn contains(self, prior: &Last) -> bool {
        self.entries.with(|e| {
            e.records
                .iter()
                .any(|r| r.decision == *prior && r.valid(crate::now(), nsh_core::time::now()))
        })
    }
    pub(crate) fn leave(self) {
        self.close();
        let entries = self.entries.get();
        self.entries.set(Entries::default());
        if self.keep.get() {
            self.inactive.with(|groups| groups.park(entries));
        }
    }

    pub(crate) fn retain_saved(self, book: &Book) {
        if book.all().is_empty() {
            self.clear();
        } else {
            self.inactive.with(|groups| groups.retain_saved(book));
        }
    }

    // False means the saved book could not be confirmed. The caller must
    // warn the user instead of presenting the selection as verified.
    pub(crate) fn resume(self, book: &Book, site: &Site) -> bool {
        if !self.keep.get() {
            return true;
        }
        if !book.all().contains(site) || !Book::load().is_ok_and(|saved| &saved == book) {
            self.clear();
            return false;
        }
        let entries = self.inactive.with(|inactive| {
            inactive.retain_saved(book);
            inactive.take(site, crate::now(), nsh_core::time::now())
        });
        self.entries.set(entries);
        true
    }

    pub(crate) fn clear(self) {
        self.keep.set(false);
        self.declarations.reset();
        self.inactive.replace(Inactive::default());
        self.close();
        self.entries.set(Entries::default());
    }

    pub(crate) fn retention(self, busy: Signal<bool>, status: Signal<String>) -> impl IntoElement {
        view()
            .gap_2()
            .child(
                button()
                    .p_2()
                    .rounded(px(10.))
                    .bg(move || theme().secondary)
                    .disabled(move || busy.get())
                    .on_press(move || {
                        if busy.get() {
                            return;
                        }
                        if self.keep.get() {
                            self.clear();
                            status.set(
                                "已关闭保留并清空所有连接的查询入口，Mac 上的权限未改变。".into(),
                            );
                        } else {
                            self.keep.set(true);
                            status.set(
                                "已开启临时保留。切回原连接后请在最近决定中选择记录核实。".into(),
                            );
                        }
                    })
                    .child(text(move || {
                        if self.keep.get() {
                            "关闭并清空所有连接的查询入口"
                        } else {
                            "切换连接时保留最近决定"
                        }
                    })),
            )
            .child(
                text(move || {
                    if self.keep.get() {
                        "已开启 · 各连接独立保留最近 8 条，最多 10 分钟。退出应用进程后清空。"
                    } else {
                        "默认关闭。开启后仅在内存中保留各连接的记录，不保存签名或申请理由。"
                    }
                })
                .text_color(move || theme().muted_foreground),
            )
            .child(self.declaration_setting(busy))
    }
    pub(crate) fn browsing(self) -> bool {
        self.open.get()
    }
    pub(crate) fn close(self) {
        self.declarations.hide();
        self.hide_activity();
        self.open.set(false);
        self.pending_only.set(false);
        self.focused.set(None);
    }
    pub(crate) fn panel(
        self,
        busy: Signal<bool>,
        status: Signal<String>,
        selected: impl Fn() -> Option<Site> + Copy + 'static,
        browse: impl Fn() + Copy + 'static,
        verify: impl Fn(Last, &'static str) + Copy + 'static,
        track: impl Fn(Last) + Copy + 'static,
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
                        verify(prior, devkey_protocol::receipt::QUERY);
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
            let pending_only = self.pending_only.get();
            let focus = self.focused.get();
            for r in self.entries.get().records {
                if (pending_only && r.received)
                    || focus
                        .as_ref()
                        .is_some_and(|digest| *digest != r.decision.digest)
                {
                    continue;
                }
                let delivery = if r.received {
                    "Mac 已确认收到"
                } else {
                    "未确认送达"
                };
                let follow = r
                    .trackable(crate::now(), nsh_core::time::now())
                    .then(|| r.decision.clone());
                let recheck =
                    (!r.superseded && r.decision.supports_baseline()).then(|| r.decision.clone());
                let declaration = self.declaration_panel(&r, busy);
                let decision = r.decision;
                let focused = focus.is_some();
                let matches_view = move |digest: &str| {
                    self.browsing()
                        && self.pending_only.get() == pending_only
                        && self.focused.with(|f| match f {
                            Some(d) => focused && d == digest,
                            None => !focused,
                        })
                };
                let label = decision.summary();
                list = list.child(
                    button()
                        .p_3()
                        .rounded(px(12.))
                        .bg(move || theme().secondary)
                        .disabled(move || busy.get())
                        .on_press(move || {
                            if !busy.get() && matches_view(&decision.digest) {
                                verify(decision.clone(), devkey_protocol::receipt::QUERY);
                            }
                        })
                        .child(
                            view()
                                .gap_1()
                                .child(text(delivery).font_weight(FontWeight::SEMIBOLD))
                                .child(text(label)),
                        ),
                );
                if let Some(panel) = declaration {
                    list = list.child(panel);
                }
                if let Some(prior) = recheck {
                    let label = format!("只读复查网络设置 · {}", prior.track_subject());
                    list = list.child(
                        button()
                            .p_2()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(move || theme().input)
                            .disabled(move || busy.get())
                            .on_press(move || {
                                if !busy.get()
                                    && matches_view(&prior.digest)
                                    && self.can_recheck(&prior)
                                {
                                    verify(prior.clone(), devkey_protocol::receipt::BASELINE_QUERY);
                                }
                            })
                            .child(text(label)),
                    );
                }
                if let Some(prior) = follow {
                    let label = format!("跟踪此申请的网络恢复 · {}", prior.track_subject());
                    list = list.child(
                        button()
                            .p_2()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(move || theme().input)
                            .disabled(move || busy.get())
                            .on_press(move || {
                                if busy.get() || !matches_view(&prior.digest) {
                                    return;
                                }
                                // A stale tap must not follow a replacement row or
                                // a record that disappeared from the current filter.
                                if !self.entries.with(|e| e.trackable(&prior, pending_only)) {
                                    self.prune(status);
                                    return;
                                }
                                self.close();
                                track(prior.clone());
                            })
                            .child(text(label)),
                    );
                }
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
                    text("仅显示当前连接。收到决定后，授权仍可能过期或被撤销。点选查询当前状态，勿重复审批。执行结果请在 Mac 核实。")
                        .text_color(move || theme().muted_foreground),
                )
                .child(when(
                    move || self.focused.with(Option::is_some),
                    move || button()
                        .p_2()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .disabled(move || busy.get())
                        .on_press(move || {
                            if self.browsing() && !busy.get() {
                                self.prune(status);
                                self.declarations.hide();
                                self.focused.set(None);
                            }
                        })
                        .child(text("显示此连接全部决定")),
                ))
                .child(when(
                    move || self.focused.with(Option::is_none) && (self.pending_only.get() || self.entries.with(|e| {
                        let count = e.unconfirmed();
                        count > 0 && count < e.records.len()
                    })),
                    move || button()
                        .p_2()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .disabled(move || busy.get())
                        .on_press(move || {
                            if self.browsing() && !busy.get() && self.focused.with(Option::is_none) {
                                self.declarations.hide();
                                self.pending_only.update(|p| *p = !*p);
                            }
                        })
                        .child(text(move || if self.pending_only.get() {
                            "显示全部决定"
                        } else {
                            "只看未确认送达"
                        })),
                ))
                .child(self.batch.panel(self,selected))
                .child(dynamic(list))
                .child(self.retention(busy, status))
                .child(when(
                    move || !self.keep.get(),
                    move || {
                        button()
                            .p_2()
                            .disabled(move || busy.get())
                            .on_press(clear)
                            .child(text("清空本机查询入口"))
                    },
                ))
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
                    .child(when(
                        move || {
                            !busy.get()
                                && self.focused.with(Option::is_none)
                                && self.entries.with(|e| e.unconfirmed() > 0)
                        },
                        move || {
                            text(move || {
                                format!(
                                    "未确认送达 · {} 条",
                                    self.entries.with(Entries::unconfirmed)
                                )
                            })
                            .text_color(move || theme().muted_foreground)
                        },
                    ))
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
            network_baseline: true,
            restart_preview: None,
        }
    }
    #[test]
    fn newer_signed_decision_disables_only_its_own_history_tracker() {
        let mut e = Entries::default();
        let start = Instant::now();
        let first = decision(1);
        let mut second = decision(2);
        second.action = devkey_protocol::NETWORK_ROUNDS.into();
        e.remember(first.clone(), None, 100, start);
        e.remember(second.clone(), None, 101, start);
        assert!(e.records.iter().all(|r| r.trackable(101, start)));
        let mut revoke = first.clone();
        revoke.action = "revoke".into();
        revoke.digest = decision(3).digest;
        e.remember(revoke, None, 105, start);
        assert!(!e.records[0].trackable(105, start));
        assert!(e.records[1].trackable(105, start));
        assert!(!e.records[2].trackable(105, start));
        // Even a clock rollback pruning just the new revoke cannot restore a shortcut.
        e.prune(102, start);
        assert!(!e.shortcut);
        assert!(e.records[0].trackable(102, start));
        assert!(!e.records[1].trackable(102, start));
        assert!(!e.records[0].trackable(701, start));
        assert!(!e.records[0].trackable(102, start + Duration::from_secs(TTL)));
        for case in ["legacy", "service", "rejected"] {
            let mut d = decision(7);
            match case {
                "legacy" => d.receipt_preview = None,
                "service" => d.network = false,
                _ => d.action = "deny".into(),
            }
            let mut list = Entries::default();
            list.remember(d, None, 100, start);
            assert!(!list.records[0].trackable(101, start));
        }
    }

    #[test]
    fn bounds_same_code_entries_by_signed_decision_and_site() {
        let mut e = Entries::default();
        let start = Instant::now();
        for i in 0..10 {
            e.remember(decision(i), None, 100 + i as u64, start);
        }
        assert_eq!(e.records.len(), CAPACITY);
        assert!(e.records[0].decision == decision(9));
        assert!(e.records[7].decision == decision(2));
        let mut different = decision(9);
        different.site.host = "different.example.org".into();
        e.remember(different.clone(), None, 111, start);
        assert_eq!(e.records.len(), 1);
        assert!(e.records[0].decision == different);
    }
    #[test]
    fn lookup_and_duplicate_packets_cannot_extend_either_deadline() {
        let mut e = Entries::default();
        let start = Instant::now();
        e.remember(decision(0), None, 100, start);
        e.remember(decision(0), None, 600, start + Duration::from_secs(500));
        assert_eq!(e.records.len(), 1);
        e.prune(700, start + Duration::from_secs(501));
        assert!(e.records.is_empty() && !e.shortcut);
        e.remember(decision(1), None, 700, start);
        e.prune(701, start + Duration::from_secs(TTL));
        assert!(e.records.is_empty());
        e.remember(decision(1), None, 701, start);
        e.remember(decision(2), None, 705, start);
        e.prune(702, start);
        assert_eq!(e.records.len(), 1);
        assert!(!e.shortcut);
    }

    #[test]
    fn delivery_matches_full_site_and_digest_without_extending_expiry() {
        let start = Instant::now();
        let first = decision(1);
        let mut second = first.clone();
        second.digest = decision(2).digest;
        let mut e = Entries::default();
        e.remember(first.clone(), None, 100, start);
        e.remember(second.clone(), None, 105, start + Duration::from_secs(5));
        let mut different = first.clone();
        different.site.host = "different.example.org".into();
        e.confirm(&different, 110, start + Duration::from_secs(10));
        assert_eq!(e.unconfirmed(), 2);
        e.confirm(&first, 111, start + Duration::from_secs(11));
        assert!(e.records[1].received && !e.records[0].received);
        let mut parked = Inactive::default();
        parked.park(e);
        assert!(parked.take(&different.site, 112, start).records.is_empty());
        let mut e = parked.take(&first.site, 699, start + Duration::from_secs(599));
        assert!(e.records[1].received && !e.records[0].received);
        e.confirm(&second, 705, start + Duration::from_secs(605));
        assert_eq!(e.unconfirmed(), 1);
        e.prune(705, start + Duration::from_secs(605));
        assert!(e.records.is_empty());
    }

    #[test]
    fn retained_history_requires_every_binding_field_and_prunes_forgotten_sites() {
        let start = Instant::now();
        let mut inactive = Inactive::default();
        let first = decision(1);
        let mut group = Entries::default();
        group.remember(first.clone(), None, 100, start);
        inactive.park(group.clone());
        for field in ["host", "mac", "key", "mode"] {
            let mut altered = serde_json::to_value(&first.site).unwrap();
            let (mac, key) = first.site.code.split_once('.').unwrap();
            match field {
                "host" => altered["host"] = "another.example.org".into(),
                "mac" => altered["code"] = format!("{}.{key}", uuid::Uuid::new_v4()).into(),
                "key" => {
                    altered["code"] =
                        format!("{mac}.{}", wire::Identity::load(&[9; 32]).unwrap().public()).into()
                }
                "mode" => altered["mode"] = "system".into(),
                _ => unreachable!(),
            }
            let site = serde_json::from_value(altered).unwrap();
            assert!(inactive.take(&site, 101, start).records.is_empty());
        }
        let restored = inactive.take(&first.site, 699, start + Duration::from_secs(599));
        assert!(!restored.shortcut && restored.records[0].decision == first);
        inactive.park(restored);
        assert!(
            inactive
                .take(&first.site, 699, start + Duration::from_secs(600))
                .records
                .is_empty()
        );
        inactive.park(group);
        inactive.retain_saved(&Book::default());
        assert!(inactive.take(&first.site, 101, start).records.is_empty());
    }
}
