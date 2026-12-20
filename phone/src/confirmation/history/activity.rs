//! Counts for parked connections only. No decision payloads or network actions.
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

#[derive(PartialEq)]
pub(super) struct Snapshot {
    book: Book,
    rows: Vec<Counts>,
}

impl Inactive {
    // Call after pruning. park() requires a single verified binding per group.
    fn snapshot(&self, book: Book) -> Snapshot {
        let mut rows = Vec::new();
        for site in book.all() {
            if let Some(group) = self.0.iter().find(|g| &g.records[0].decision.site == site) {
                rows.push(Counts {
                    site: site.clone(),
                    total: group.records.len(),
                    pending: group.unconfirmed(),
                });
            }
        }
        rows.sort_by_key(|r| r.pending == 0);
        Snapshot { book, rows }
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
            if next != *old {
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
            list = list
                .child(text(format!(
                    "本机暂存 {total} 条 · 未确认送达 {pending} 条"
                )))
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
                let expected = snapshot.clone();
                let row = row.clone();
                list = list.child(
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .on_press(move || {
                            // Ignore taps queued before a close, reopen or expiry.
                            if !visible() || book.get() != expected.book {
                                return;
                            }
                            self.prune(status);
                            if !self
                                .activity
                                .with(|s| s.as_ref().is_some_and(|v| Rc::ptr_eq(v, &expected)))
                            {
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
