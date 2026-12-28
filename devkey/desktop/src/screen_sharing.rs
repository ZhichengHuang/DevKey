//! Owner-initiated handoff only. No pairing, bridge, URL or host input.
use nsh_base::{button, theme};
use nsh_core::prelude::*;

const SETTINGS: &str = "x-apple.systempreferences:com.apple.Sharing-Settings.extension";
const CLIENT: &str = "/System/Library/CoreServices/Applications/Screen Sharing.app";
const SETTINGS_FALLBACK: &str = "若未打开，请手动进入「系统设置 → 通用 → 共享」。";
const CLIENT_FALLBACK: &str = "若未打开，请使用聚焦搜索「屏幕共享」。";
const SENT: &str = "已交给系统处理。请核对实际窗口，DevKey 无法确认共享设置或解锁结果。";

fn action(label: &'static str, press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .p_2()
        .rounded(px(8.))
        .bg(move || theme().secondary)
        .on_press(press)
        .child(text(label))
}

pub fn panel(running: Signal<bool>, reset: impl Fn() + Copy + 'static) -> impl IntoElement {
    let expanded = signal(false);
    dynamic(move || {
        let content = view().gap_2();
        if !expanded.get() {
            return content.child(action("查看远程解锁方法", move || {
                if !running.get() {
                    reset();
                    expanded.set(true);
                }
            }));
        }
        let feedback = signal("");
        let launch = move |client: bool| {
            if running.get() || !expanded.get() {
                return;
            }
            reset();
            if client {
                let request = open_path(CLIENT);
                spawn(async move {
                    feedback.set(if request.await.is_ok() {
                        SENT
                    } else {
                        CLIENT_FALLBACK
                    });
                });
            } else {
                let request = open_url(SETTINGS);
                spawn(async move {
                    feedback.set(if request.await {
                        SENT
                    } else {
                        SETTINGS_FALLBACK
                    });
                });
            }
        };
        content
            .child(text("在要解锁的 Mac 上提前准备").font_weight(FontWeight::SEMIBOLD))
            .child(text("进入「通用 → 共享」，检查屏幕共享是否仅允许指定用户。若已启用远程管理，请沿用原方式。保持唤醒，使用私网连接。"))
            .child(action("打开本机共享设置", move || launch(false)))
            .child(text("从另一台设备连接原桌面").font_weight(FontWeight::SEMIBOLD))
            .child(text("先暂停自动输入、截图和录屏。在 iPhone 的 DevKey 点「查看 Mac 解锁方法」，可用 Screens 连接。若在这台 Mac 上操作另一台 Mac，可打开系统的「屏幕共享」。"))
            .child(action("打开屏幕共享客户端", move || launch(true)))
            .child(text("选择任务用户的已有桌面，由本人在 macOS 登录界面认证。断开后可能重新锁屏。恢复任务前请复查签名提示或测试窗口。"))
            .child(text(move || feedback.get()))
            .child(action("收起解锁说明", move || expanded.set(false)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn system_screen_sharing_bundle_is_present() {
        assert!(
            std::path::Path::new(CLIENT)
                .join("Contents/Info.plist")
                .is_file()
        );
    }

    #[test]
    fn owner_opens_only_local_sharing_controls_without_a_destination() {
        let mut app = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<crate::App>(),
        ))
        .unwrap();
        app.wait_for("接入设置").unwrap();
        app.press("接入设置").unwrap();
        let help = "查看远程解锁方法";
        app.wait_for(help).unwrap();
        app.press(help).unwrap();
        app.wait_for("打开本机共享设置").unwrap();
        app.press("收起解锁说明").unwrap();
        app.wait_for(help).unwrap();
        assert!(app.screen().opened_urls().is_empty());
        assert!(app.screen().file_requests().is_empty());
        app.press(help).unwrap();
        app.fail_open_urls(SETTINGS).unwrap();
        app.press("打开本机共享设置").unwrap();
        app.wait_for(SETTINGS_FALLBACK).unwrap();
        app.press("打开屏幕共享客户端").unwrap();
        app.wait_for(CLIENT_FALLBACK).unwrap();
        app.on_pick_paths(Vec::new()).unwrap();
        app.press("打开屏幕共享客户端").unwrap();
        app.wait_for(SENT).unwrap();
        assert_eq!(
            app.screen().opened_urls(),
            ["x-apple.systempreferences:com.apple.Sharing-Settings.extension"]
        );
        assert!(matches!(app.screen().file_requests(),
            [nsh_core::file_dialog::FileRequest::OpenPath(path)]
            if path == std::path::Path::new("/System/Library/CoreServices/Applications/Screen Sharing.app")));
        app.press("返回概览").unwrap();
        app.press("接入设置").unwrap();
        app.wait_for(help).unwrap();
        assert_eq!(app.screen().opened_urls().len(), 1);
        assert_eq!(app.screen().file_requests().len(), 1);
    }
}
