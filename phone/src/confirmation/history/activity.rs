//! Offline activity across retained connections. No signed packets or network actions.
use super::{Book, History, Inactive, Site};
use nsh_base::{button, theme};
use nsh_core::prelude::*;
use std::rc::Rc;

#[derive(Clone, PartialEq)]
struct Counts {
    site: Site,
    total: usize,
    pending: usize,
}

const PAGE: usize = 4;

#[derive(Clone, Copy, PartialEq)]
struct Timeline {
    pending: bool,
    page: usize,
}

// A short code or a page index alone can never select a decision. Keep
// the full site binding and packet digest private, including on collisions.
#[derive(Clone, PartialEq)]
struct Item {
    site: Site,
    digest: String,
    deadline: nsh_core::time::Instant,
    code: String,
    action: &'static str,
    received: bool,
}

#[derive(Clone, PartialEq)]
pub(super) struct Snapshot {
    book: Book,
    rows: Vec<Counts>,
    items: Vec<Item>,
    timeline: Option<Timeline>,
}

impl Inactive {
    // Call after pruning. park() requires a single verified binding per group.
    fn snapshot(&self, book: Book) -> Snapshot {
        let mut rows = Vec::new();
        let mut items = Vec::new();
        for site in book.all() {
            if let Some(group) = self.0.iter().find(|g| &g.records[0].decision.site == site) {
                items.extend(group.records.iter().map(|r| Item {
                    site: site.clone(),
                    digest: r.decision.digest.clone(),
                    deadline: r.deadline,
                    code: r.decision.code.clone(),
                    action: r.decision.action_label().unwrap_or("未知决定"),
                    received: r.received,
                }));
                rows.push(Counts {
                    site: site.clone(),
                    total: group.records.len(),
                    pending: group.unconfirmed(),
                });
            }
        }
        rows.sort_by_key(|r| r.pending == 0);
        // Every entry uses the same fixed TTL. Sort by monotonic time
        // so changing the phone's calendar cannot reorder these records.
        items.sort_by_key(|r| std::cmp::Reverse(r.deadline));
        Snapshot {
            book,
            rows,
            items,
            timeline: None,
        }
    }
}

impl History {
    pub(crate) fn showing_activity(self) -> bool {
        self.activity.with(Option::is_some)
    }

    pub(crate) fn hide_activity(self) {
        if self.showing_activity() {
            self.activity.set(None);
        }
    }

    pub(super) fn refresh_activity(self) {
        if let Some(old) = self.activity.get() {
            let next = self.inactive.with(|g| g.snapshot(old.book.clone()));
            // Expiry invalidates the timeline, never slide another record
            // into a slot the operator was about to tap.
            if next.items != old.items || next.rows != old.rows {
                self.activity.set(Some(Rc::new(next)));
            }
        }
    }

    pub(crate) fn activity_panel(
        self,
        book: Signal<Book>,
        status: Signal<String>,
        allowed: impl Fn() -> bool + Copy + 'static,
        select: impl Fn(Site) -> bool + Copy + 'static,
    ) -> impl IntoElement {
        let visible = move || {
            allowed()
                && self.keep.get()
                && book.with(|b| b.all().iter().filter(|s| s.verified_mode()).count() > 1)
        };
        dynamic(move || {
            let mut list = view().gap_2();
            if !visible() {
                return list;
            }
            let Some(snapshot) = self.activity.get() else {
                return list.child(
                    button()
                        .p_2()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .on_press(move || {
                            if !visible() || self.showing_activity() {
                                return;
                            }
                            let saved = book.get();
                            if !Book::load().is_ok_and(|b| b == saved) {
                                self.clear();
                                status.set(crate::HISTORY_UNAVAILABLE.into());
                                return;
                            }
                            let next = self.inactive.with(|g| {
                                g.prune(crate::now(), nsh_core::time::now());
                                g.snapshot(saved)
                            });
                            self.activity.set(Some(Rc::new(next)));
                        })
                        .child(text("各台 Mac 的最近决定")),
                );
            };
            let current = {
                let expected = snapshot.clone();
                move || {
                    if !visible() || book.get() != expected.book {
                        return false;
                    }
                    self.prune(status);
                    self.activity
                        .with(|s| s.as_ref().is_some_and(|v| Rc::ptr_eq(v, &expected)))
                }
            };
            list = list.child(
                button()
                    .p_2()
                    .on_press(move || self.hide_activity())
                    .child(text("收起决定汇总")),
            );
            if snapshot.rows.is_empty() {
                return list.child(text("本机暂无保留的决定"));
            }
            let total: usize = snapshot.rows.iter().map(|r| r.total).sum();
            let pending: usize = snapshot.rows.iter().map(|r| r.pending).sum();
            list = list.child(text(format!(
                "本机暂存 {total} 条 · 未确认送达 {pending} 条"
            )));
            let navigate = |label: &'static str, timeline: Option<Timeline>| {
                let current = current.clone();
                let expected = snapshot.clone();
                button()
                    .p_2()
                    .rounded(px(10.))
                    .bg(move || theme().secondary)
                    .on_press(move || {
                        if !current() {
                            return;
                        }
                        if !Book::load().is_ok_and(|b| b == expected.book) {
                            self.clear();
                            status.set(crate::HISTORY_UNAVAILABLE.into());
                            return;
                        }
                        let mut next = (*expected).clone();
                        next.timeline = timeline;
                        self.activity.set(Some(Rc::new(next)));
                    })
                    .child(text(label))
            };
            if let Some(timeline) = snapshot.timeline {
                let items: Vec<_> = snapshot
                    .items
                    .iter()
                    .filter(|r| !timeline.pending || !r.received)
                    .collect();
                let pages = items.len().div_ceil(PAGE);
                let start = timeline.page * PAGE;
                list = list.child(navigate("按 Mac 查看", None)).child(navigate(
                    if timeline.pending {
                        "显示各台全部决定"
                    } else {
                        "只看各台未确认送达"
                    },
                    Some(Timeline {
                        pending: !timeline.pending,
                        page: 0,
                    }),
                ));
                if items.is_empty() {
                    return list.child(text("本机暂无未确认送达的决定"));
                }
                list = list
                    .child(text(format!(
                        "最近签署在前 · 第 {} / {} 页",
                        timeline.page + 1,
                        pages
                    )))
                    .child(
                        text("点选只打开原连接的本机记录。未确认送达时请勿重复批准。")
                            .text_color(move || theme().muted_foreground),
                    );
                for (i, item) in items.into_iter().enumerate().skip(start).take(PAGE) {
                    let label = format!(
                        "{} · {}\n{}\n{} · {}",
                        i + 1,
                        if item.received {
                            "Mac 已确认收到"
                        } else {
                            "未确认送达"
                        },
                        item.site.label(),
                        item.action,
                        item.code
                    );
                    let current = current.clone();
                    let item = item.clone();
                    list = list.child(
                        button()
                            .p_3()
                            .rounded(px(10.))
                            .bg(move || theme().secondary)
                            .on_press(move || {
                                if !current() || !select(item.site.clone()) {
                                    return;
                                }
                                // select rechecks the Keychain and restores only the chosen group.
                                if !self.entries.with(|e| {
                                    e.records.iter().any(|r| {
                                        r.decision.site == item.site
                                            && r.decision.digest == item.digest
                                            && r.deadline == item.deadline
                                            && r.received == item.received
                                            && r.valid(crate::now(), nsh_core::time::now())
                                    })
                                }) {
                                    status.set("所选决定已失效，请在 Mac 核实。".into());
                                    return;
                                }
                                self.focused.set(Some(item.digest.clone()));
                                self.open.set(true);
                                status.set(
                                    "已打开所选决定。核对原连接和完整编号后，再点核实。".into(),
                                );
                            })
                            .child(text(label)),
                    );
                }
                if timeline.page > 0 {
                    list = list.child(navigate(
                        "上一页决定",
                        Some(Timeline {
                            page: timeline.page - 1,
                            ..timeline
                        }),
                    ));
                }
                if timeline.page + 1 < pages {
                    list = list.child(navigate(
                        "下一页决定",
                        Some(Timeline {
                            page: timeline.page + 1,
                            ..timeline
                        }),
                    ));
                }
                return list;
            }
            list = list
                .child(navigate(
                    "按签署时间查看",
                    Some(Timeline {
                        pending: false,
                        page: 0,
                    }),
                ))
                .child(
                    text("仅显示有暂存记录的连接。点选后在本机查看，核实送达时才联系 Mac。")
                        .text_color(move || theme().muted_foreground),
                );
            for row in &snapshot.rows {
                let label = if row.pending > 0 {
                    format!(
                        "{}\n查看未确认送达 · {} / {}",
                        row.site.label(),
                        row.pending,
                        row.total
                    )
                } else {
                    format!("{}\n查看全部决定 · {}", row.site.label(), row.total)
                };
                let current = current.clone();
                let row = row.clone();
                list = list.child(
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .on_press(move || {
                            // Ignore taps queued before a close, reopen or expiry.
                            if !current() {
                                return;
                            }
                            // select calls resume, rechecking Keychain and both clocks.
                            if select(row.site.clone())
                                && self.entries.with(|e| {
                                    e.records.len() == row.total
                                        && e.unconfirmed() == row.pending
                                        && e.records.iter().all(|r| r.decision.site == row.site)
                                })
                            {
                                self.pending_only.set(row.pending > 0);
                                self.open.set(true);
                                status.set("已打开本机记录。请核对连接后选择要核实的决定。".into());
                            }
                        })
                        .child(text(label)),
                );
            }
            list
        })
    }
}
