//! Optional, foreground-only text from a signed paid decision. Keep it out
//! of Tracked, so status calls and saved-row callbacks never capture it.
use super::*;

#[derive(Clone, Copy)]
pub(in crate::account) struct Declarations {
    keep: Signal<bool>,
    shown: Signal<bool>,
    entries: Signal<Vec<(Tracked, Zeroizing<String>)>>,
}

impl Declarations {
    pub(in crate::account) fn new() -> Self {
        let state = Self {
            keep: signal(false),
            shown: signal(false),
            entries: signal(Vec::new()),
        };
        effect(move || {
            if lifecycle() != Lifecycle::Active {
                state.hide();
            }
        });
        state
    }

    pub(super) fn selected(self) -> bool {
        self.keep.get()
    }

    pub(super) fn hide(self) {
        self.shown.set(false);
    }

    pub(super) fn close(self, saved: Signal<Saved>) {
        self.keep.set(false);
        self.hide();
        self.entries.update(|rows| {
            rows.retain(|(entry, _)| saved.with(|s| s.contains(entry)));
        });
    }

    pub(super) fn expire(self, at: u64) {
        if self
            .entries
            .with(|rows| rows.iter().any(|(e, _)| !e.fresh(at)))
        {
            self.entries
                .update(|rows| rows.retain(|(e, _)| e.fresh(at)));
        }
    }

    // At most one live receipt in addition to the eight explicitly saved.
    // Only take a declaration from the local signed approval, even if the
    // server reply was lost. Never infer it from a ticket or a status reply.
    pub(super) fn remember(self, entry: &Tracked, d: &Decision) {
        if d.approve
            && entry.paid
            && let Some(details) = d.claim.generation.as_ref().and_then(|g| g.details.as_ref())
        {
            self.entries.update(|rows| {
                rows.push((entry.clone(), Zeroizing::new(details.display())));
            });
        }
    }
}

impl Panel {
    fn declaration_active(self, epoch: u64) -> bool {
        self.epoch.get() == epoch && !self.busy.get() && lifecycle() == Lifecycle::Active
    }

    fn declaration_button(
        self,
        epoch: u64,
        label: impl Fn() -> &'static str + 'static,
        available: impl Fn() -> bool + Copy + 'static,
        change: impl Fn() + 'static,
    ) -> impl IntoElement {
        button()
            .p_2()
            .rounded(px(10.))
            .bg(move || theme().background)
            .disabled(move || !self.declaration_active(epoch))
            .on_press(move || {
                if self.declaration_active(epoch) && available() {
                    // Local viewing or retention changes never carry a pending
                    // sign or withdrawal confirmation through to the next tap.
                    self.confirm.set(None);
                    change();
                }
            })
            .child(text(label))
    }

    pub(super) fn declaration_choice(self, epoch: u64) -> impl IntoElement {
        let available = move || {
            self.grant.with(|review| {
                review.as_ref().is_some_and(|r| {
                    r.claim
                        .generation
                        .as_ref()
                        .is_some_and(|g| g.details.is_some())
                })
            })
        };
        let state = self.declarations;
        when(available, move || {
            let label = move || {
                if state.selected() {
                    "取消随回执保留声明"
                } else {
                    "随本次回执保留任务与费用声明"
                }
            };
            let hint =
                "仅本次批准后保留声明，不保存生成正文。收起账号页、进入后台或申请过期即清除。";
            view()
                .gap_1()
                .child(text(hint))
                .child(self.declaration_button(epoch, label, available, move || {
                    state.keep.update(|v| *v = !*v)
                }))
        })
    }

    fn with_declaration<T>(self, epoch: u64, read: impl FnOnce(&str) -> T) -> Option<T> {
        if self.epoch.get() != epoch || lifecycle() != Lifecycle::Active {
            return None;
        }
        let entry = self.last_review.get()?;
        if !self
            .current
            .with(|s| s.as_ref().is_some_and(|s| entry.valid_for(s)))
        {
            return None;
        }
        self.declarations.entries.with(|rows| {
            rows.iter()
                .find(|(e, _)| e == &entry)
                .map(|(_, text)| read(text))
        })
    }

    pub(in crate::account) fn receipt_declaration(self, epoch: u64) -> impl IntoElement {
        let state = self.declarations;
        let available = move || self.with_declaration(epoch, |_| ()).is_some();
        when(available, move || {
            let label = move || {
                if state.shown.get() {
                    "收起签署时的声明"
                } else {
                    "查看签署时的任务与费用"
                }
            };
            let toggle = self.declaration_button(epoch, label, available, move || {
                state.shown.update(|v| *v = !*v)
            });
            view().gap_1().child(toggle).child(when(
                move || state.shown.get(),
                move || {
                    let clear = self.declaration_button(
                        epoch,
                        || "仅清除此声明",
                        move || state.shown.get() && available(),
                        move || {
                            state.hide();
                            let current = self.last_review.get();
                            state
                                .entries
                                .update(|rows| rows.retain(|(e, _)| Some(e) != current.as_ref()));
                            self.info.set("已清除此声明，回执仍可查询。".into());
                        },
                    );
                    view()
                        .gap_1()
                        .child(text("仅为本机签署时的声明，不能证明批准已送达或实际扣费。"))
                        .child(text(move || {
                            self.with_declaration(epoch, str::to_owned)
                                .unwrap_or_default()
                        }))
                        .child(clear)
                },
            ))
        })
    }
}
