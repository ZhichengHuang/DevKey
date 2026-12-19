//! Manual entry is useful away from the Mac screen. The OS paste menu is
//! entirely user driven. Never inspect the pasteboard or navigate to the URL.
use super::{ReviewLink, Scan};
use nsh_base::{button, input, theme};
use nsh_core::{platform::Lifecycle, prelude::*};

#[derive(Clone, Copy)]
pub(super) struct Paste {
    text: Signal<Option<String>>,
    generation: Signal<u64>,
}

impl Paste {
    pub fn new() -> Self {
        Self {
            text: signal(None),
            generation: signal(0),
        }
    }

    pub fn open(self) -> bool {
        self.text.with(Option::is_some)
    }

    pub fn clear(self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.text.set(None);
    }
}

impl Scan {
    pub fn editing(self) -> bool {
        self.paste.open()
    }

    pub fn close_lookup(self) {
        self.paste.clear();
        self.find.set(None);
    }

    pub fn paste_card(
        self,
        status: Signal<String>,
        available: impl Fn() -> bool + Copy + 'static,
    ) -> impl IntoElement {
        let active = move || available() && lifecycle() == Lifecycle::Active;
        let paste = self.paste;
        when(
            move || self.editing(),
            move || {
                let epoch = paste.generation.get();
                let current = move || active() && self.editing() && paste.generation.get() == epoch;
                view()
                    .gap_2()
                    .p_3()
                    .rounded(px(12.))
                    .bg(move || theme().secondary)
                    .child(text("在当前 Mac 查找申请").font_weight(FontWeight::SEMIBOLD))
                    .child(text(
                        "仅粘贴本人从 Codex 获取的申请查找链接。请勿粘贴配对码、密码或对话记录。",
                    ))
                    .child(
                        input()
                            .value(move || paste.text.get().unwrap_or_default())
                            .placeholder("DevKey 申请查找链接")
                            .on_change(move |s: &str| {
                                if !current() {
                                    return;
                                }
                                // Never trim or keep the valid prefix of an oversized paste.
                                if s.len() > 96
                                    || !s.is_ascii()
                                    || s.bytes().any(|b| b.is_ascii_control())
                                {
                                    paste.text.set(Some(String::new()));
                                    status.set("查找链接格式不符，请只粘贴完整原文。".into());
                                } else {
                                    paste.text.set(Some(s.to_owned()));
                                    status.set("仅在手机上检查格式，尚未刷新申请。".into());
                                }
                            })
                            .p_3()
                            .border_1()
                            .border_color(move || theme().input)
                            .rounded(px(10.)),
                    )
                    .child(
                        button()
                            .p_3()
                            .rounded(px(10.))
                            .bg(move || theme().primary)
                            .on_press(move || {
                                if !current() {
                                    return;
                                }
                                let Some(link) = paste
                                    .text
                                    .with(|s| s.as_deref().and_then(ReviewLink::parse))
                                else {
                                    status.set("查找链接格式不符，请只粘贴完整原文。".into());
                                    return;
                                };
                                self.find.set(Some(link));
                                paste.clear();
                                status.set("格式符合要求。请核对当前 Mac，尚未刷新或批准。".into());
                            })
                            .child(
                                text("检查链接格式").text_color(move || theme().primary_foreground),
                            ),
                    )
                    .child(
                        button()
                            .p_2()
                            .on_press(move || {
                                if current() {
                                    self.close_lookup();
                                    status.set("已取消查找，未发送决定。".into());
                                }
                            })
                            .child(text("取消粘贴")),
                    )
            },
        )
        .otherwise(move || {
            button()
                .p_3()
                .rounded(px(12.))
                .bg(move || theme().secondary)
                .on_press(move || {
                    if active() && !self.finding() && !self.visible() {
                        paste.text.set(Some(String::new()));
                        status.set("请用系统粘贴菜单输入查找链接。".into());
                    }
                })
                .child(text("粘贴申请链接"))
        })
    }
}
