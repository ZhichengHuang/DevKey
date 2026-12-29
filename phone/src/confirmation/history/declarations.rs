//! Opt-in, offline viewing of the exact declaration reviewed at signing.
//! No declarations in cross-site snapshots, status messages or read requests.
use super::{Entries, History, Record};
use nsh_base::{button, theme};
use nsh_core::{platform::Lifecycle, prelude::*};

#[derive(Clone, Copy)]
pub(super) struct Declarations {
    enabled: Signal<bool>,
    shown: Signal<Option<String>>,
}

impl Declarations {
    pub(super) fn new() -> Self {
        let state = Self {
            enabled: signal(false),
            shown: signal(None),
        };
        effect(move || {
            if lifecycle() != Lifecycle::Active {
                state.hide();
            }
        });
        state
    }

    pub(super) fn enabled(self) -> bool {
        self.enabled.get()
    }

    pub(super) fn hide(self) {
        self.shown.set(None);
    }

    pub(super) fn reset(self) {
        self.hide();
        self.enabled.set(false);
    }

    pub(super) fn prune(self, data: &Entries) {
        if self.shown.with(|digest| {
            digest
                .as_ref()
                .is_some_and(|d| !data.records.iter().any(|r| r.decision.digest == *d))
        }) {
            self.hide();
        }
    }
}

impl Entries {
    fn forget_declarations(&mut self) {
        for record in &mut self.records {
            record.declaration = None;
        }
    }
}

impl History {
    pub(super) fn declaration_setting(self, busy: Signal<bool>) -> impl IntoElement {
        let state = self.declarations;
        dynamic(move || {
            let enabled = state.enabled();
            let (label, hint) = if enabled {
                (
                    "关闭并清除各连接的任务与费用声明",
                    "已开启。声明随决定在内存中保留最多 10 分钟。关闭后仍可核实送达。",
                )
            } else {
                (
                    "为新决定暂存任务与费用声明",
                    "默认关闭。开启后，各连接的新决定可在原连接查看声明，最多 10 分钟。",
                )
            };
            view()
                .gap_1()
                .child(
                    button()
                        .p_2()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .disabled(move || busy.get())
                        .on_press(move || {
                            if busy.get()
                                || lifecycle() != Lifecycle::Active
                                || enabled != state.enabled()
                            {
                                return;
                            }
                            if enabled {
                                state.reset();
                                self.entries.update(Entries::forget_declarations);
                                self.inactive.with(|groups| {
                                    for group in &mut groups.0 {
                                        group.forget_declarations();
                                    }
                                });
                            } else {
                                state.enabled.set(true);
                            }
                        })
                        .child(text(label)),
                )
                .child(text(hint).text_color(move || theme().muted_foreground))
        })
    }

    // Resolve by full signed packet digest under the current filter on every
    // tap. A removed row must never reveal the next one or a later revoke.
    fn visible_declaration(self, digest: &str) -> Option<String> {
        if !self.browsing()
            || !self.declarations.enabled()
            || lifecycle() != Lifecycle::Active
            || self
                .focused
                .with(|f| f.as_ref().is_some_and(|d| d != digest))
        {
            return None;
        }
        let pending = self.pending_only.get();
        self.entries.with(|entries| {
            let r = entries.records.iter().find(|r| {
                r.decision.digest == digest
                    && !(pending && r.received)
                    && r.valid(crate::now(), nsh_core::time::now())
            })?;
            Some(format!(
                "签署时的{}\n仅供核对，不代表实际扣费。",
                r.declaration.as_ref()?.display()
            ))
        })
    }

    pub(super) fn declaration_panel(
        self,
        row: &Record,
        busy: Signal<bool>,
    ) -> Option<impl IntoElement + use<>> {
        row.declaration.as_ref()?;
        let d = &row.decision;
        let subject = format!("{} · {}\n申请 {}", d.code, d.action_label().ok()?, d.id);
        let digest = d.digest.clone();
        let clicked = digest.clone();
        let shown = self.declarations.shown;
        let expanded = shown.with(|selected| selected.as_ref() == Some(&digest));
        let mut panel = view().gap_1().child(
            button()
                .p_2()
                .rounded(px(10.))
                .border_1()
                .border_color(move || theme().input)
                .disabled(move || busy.get())
                .on_press(move || {
                    if !busy.get() && self.visible_declaration(&clicked).is_some() {
                        shown.update(|current| {
                            if expanded == (current.as_ref() == Some(&clicked)) {
                                *current = (!expanded).then(|| clicked.clone());
                            }
                        });
                    }
                })
                .child(text(format!(
                    "{}声明 · {subject}",
                    if expanded { "收起" } else { "查看" }
                ))),
        );
        if expanded && let Some(note) = self.visible_declaration(&digest) {
            panel = panel.child(
                text(note)
                    .p_2()
                    .text_color(move || theme().muted_foreground),
            );
        }
        Some(panel)
    }
}
