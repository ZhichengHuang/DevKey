//! Offline guidance with an optional, owner-confirmed handoff.
//! No pairing, review, credential or network state is passed to this page.
mod screens;
use nsh_base::{button, theme};
use nsh_core::prelude::*;

#[derive(Clone, Copy, PartialEq)]
enum Topic {
    Connect,
    Build,
    Ui,
}

impl Topic {
    fn title(self) -> &'static str {
        match self {
            Self::Connect => "连接原桌面",
            Self::Build => "打包与签名",
            Self::Ui => "跨 Mac 测试",
        }
    }

    fn steps(self) -> [(&'static str, &'static str); 3] {
        match self {
            Self::Connect => [
                (
                    "确认目标机",
                    "提前在 Mac 的「系统设置 → 通用 → 共享」中仅允许指定用户控制屏幕，保持唤醒和联网。重启后若停在 FileVault 启动解锁界面，可能需要现场处理。",
                ),
                (
                    "从 iPhone 连接",
                    "在外网先接入私有 VPN。打开支持 Mac 用户认证的屏幕共享客户端，选择目标 Mac 的私网地址。不要把 DevKey 审批域名当作桌面地址。",
                ),
                (
                    "回到原会话",
                    "选择运行任务的用户和已有桌面。若仍显示锁屏，核对机器与用户名后，由本人在系统登录界面认证。断开共享后可能重新锁屏，请复查原窗口和进度。",
                ),
            ],
            Self::Build => [
                (
                    "确认构建在哪台 Mac 运行",
                    "连接实际构建机，检查运行构建的账户和首条报错。SSH 或后台服务的会话可能和桌面不同。先在打包机开启对应的钥匙串状态共享。",
                ),
                (
                    "核对钥匙串提示",
                    "断开远控后，在「连接设置」点「观察一台 Mac 锁屏」。按打包机共享的文件类型，选默认或所选钥匙串，和桌面一起复查 15 秒。即使文件已解锁，签名私钥也可能仍需本人确认。",
                ),
                (
                    "复现锁屏前后的变化",
                    "用相同构建用户在终端运行 ./devkey-lock-check observe-signing 10，按提示手动锁屏再解锁。它只观察文件钥匙串状态，不能证明私钥可用。",
                ),
            ],
            Self::Ui => [
                (
                    "测试在 B 上运行",
                    "直接查看 B 的原测试桌面。若 A 仅负责调度，检查 A 的调度进程是否仍在运行。",
                ),
                (
                    "A 通过共享窗口操作 B",
                    "两端已开启共享提示时，可在「连接设置」点「对照两台 Mac 锁屏」。先核对 A 再核对 B。若共享窗口显示 B 锁屏，由本人在控制模式下完成认证。",
                ),
                (
                    "先核对，再恢复",
                    "检查目标窗口、焦点和上一步结果。先做只读检查，避免重复点击、提交或授权。确认安全后再手动继续。",
                ),
            ],
        }
    }
}

pub(super) fn page(open: Signal<bool>, from_comparison: bool) -> impl IntoElement {
    let topic = signal(Topic::Connect);
    let mut choices = view().gap_2();
    for item in [Topic::Connect, Topic::Build, Topic::Ui] {
        choices = choices.child(
            button()
                .p_3()
                .rounded(px(12.))
                .items_center()
                .bg(move || {
                    if topic.get() == item {
                        theme().primary
                    } else {
                        theme().secondary
                    }
                })
                .on_press(move || topic.set(item))
                .child(text(item.title()).text_color(move || {
                    if topic.get() == item {
                        theme().primary_foreground
                    } else {
                        theme().foreground
                    }
                })),
        );
    }
    view()
        .flex_1()
        .p_safe_area()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(
            scroll().flex_1().child(
                view()
                    .gap_3()
                    .p_5()
                    .child(
                        button()
                            .p_2()
                            .on_press(move || open.set(false))
                            .child(text("返回并重新核对")),
                    )
                    .child(
                        text("如何解锁 Mac")
                            .text_size(px(25.))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(text(
                        "先暂停自动输入、截图和录屏。DevKey 不解锁桌面，请勿在这里输入密码。",
                    ))
                    .child(when(
                        move || from_comparison,
                        || text("已停止观察并清空读数。5 分钟内返回可核对原先选中的 Mac，请手动复查。结束远控后，可选「断开后复查 15 秒」检查是否重锁。请独立核对 Screens 中的连接。"),
                    ))
                    .child(choices)
                    .child(when(
                        move || topic.get() == Topic::Build,
                        || view()
                            .gap_1()
                            .p_3()
                            .rounded(px(12.))
                            .bg(move || theme().secondary)
                            .child(text("打包前如何等候解锁").font_weight(FontWeight::SEMIBOLD))
                            .child(text("启动 DevKey 打包或 devkey-xcode-archive 时选择一项。仅适用于本人已同意构建和签名的任务。"))
                            .child(text("默认文件钥匙串用 --wait-default-desktop"))
                            .child(text("独立签名钥匙串用 --wait-desktop"))
                            .child(text("开始等候后有 120 秒。请回到原桌面，解锁原来的文件，保持远控连接以核对私钥提示。两项稳定 2 秒后会自动继续。"))
                            .child(text("签名失败或重锁时，请先核对构建结果，勿重复提交。")),
                    ))
                    .child(dynamic(move || {
                        let mut steps = view().gap_3();
                        for (title, body) in topic.get().steps() {
                            steps = steps.child(
                                view()
                                    .gap_1()
                                    .child(text(title).font_weight(FontWeight::SEMIBOLD))
                                    .child(text(body)),
                            );
                        }
                        steps
                    }))
                    .child(when(
                        move || topic.get() == Topic::Connect,
                        move || screens::panel(open),
                    ))
                    .child(
                        text(if from_comparison { "返回后若选择已失效，请重新选定要核对的 Mac。" } else { "已配对时，返回后请手动刷新申请。" })
                            .text_color(move || theme().muted_foreground),
                    ),
            ),
        )
}
