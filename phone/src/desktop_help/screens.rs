//! Only the owner's explicit second tap can open one of two saved Screens
//! names. Never derive a destination from a Mac, link, notification or text.
use nsh_base::{button, theme};
use nsh_core::{
    platform::Lifecycle,
    prelude::*,
    time::{Instant, now},
};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    A,
    B,
}

impl Slot {
    fn url(self) -> &'static str {
        match self {
            Self::A => "screens://devkey-a",
            Self::B => "screens://devkey-b",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Choose,
    Confirm(Slot, Instant),
    Opening(Slot, Instant),
    Sent,
    Failed,
}

fn action(label: &'static str, press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .p_3()
        .rounded(px(12.))
        .items_center()
        .bg(move || theme().secondary)
        .on_press(press)
        .child(text(label))
}

pub(super) fn panel(open: Signal<bool>) -> impl IntoElement {
    let stage = signal(Stage::Choose);
    let owner = Owner::current();
    let active = move || open.get() && lifecycle() == Lifecycle::Active;
    effect(move || {
        if !active() {
            stage.set(Stage::Choose);
        }
    });

    let choose = move |slot| {
        if active() && stage.get() == Stage::Choose {
            let confirm = Stage::Confirm(slot, now() + Duration::from_secs(30));
            stage.set(confirm);
            owner.run(move || {
                set_timeout(Duration::from_secs(30), move || {
                    if stage.get() == confirm {
                        stage.set(Stage::Choose);
                    }
                });
            });
        }
    };
    let reset = move || stage.set(Stage::Choose);
    view()
        .gap_2()
        .child(text("用 Screens 连接").font_weight(FontWeight::SEMIBOLD))
        .child(text("可选。先在 Screens 保存原桌面连接，名称用 devkey-a 或 devkey-b。请独立核对目标，名称与 DevKey 配对无关。"))
        .child(dynamic(move || {
            let current = stage.get();
            let content = view().gap_2();
            match current {
                Stage::Choose => content
                    .child(action("选择 devkey-a", move || choose(Slot::A)))
                    .child(action("选择 devkey-b", move || choose(Slot::B))),
                Stage::Confirm(slot, until) => content
                    .child(text(slot.url()).font_weight(FontWeight::SEMIBOLD))
                    .child(text("即将离开 DevKey。请先暂停输入和录屏。若打开的不是 Screens，请退出。核实原桌面和系统登录框后再认证。"))
                    .child(action("取消连接", reset))
                    .child(action("确认打开 Screens", move || {
                        if !active() || stage.get() != current || now() >= until {
                            return;
                        }
                        let opening = Stage::Opening(slot, until);
                        stage.set(opening);
                        let opened = open_url(slot.url());
                        owner.run(move || {
                            spawn(async move {
                                let sent = opened.await;
                                if active() && stage.get() == opening {
                                    stage.set(if sent { Stage::Sent } else { Stage::Failed });
                                }
                            });
                        });
                    })),
                Stage::Opening(..) => content.child(text("正在请求打开 Screens…")),
                Stage::Sent => content
                    .child(text("已交给系统处理。请在 Screens 核实原桌面，DevKey 无法确认连接或解锁。"))
                    .child(action("重新选择连接", reset)),
                Stage::Failed => content
                    .child(text("无法打开 Screens。请检查是否已安装，或手动打开受信任的屏幕共享客户端。"))
                    .child(action("重新选择连接", reset)),
            }
        }))
}
