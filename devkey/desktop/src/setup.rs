use crate::services::{self, Action, Output};
use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use std::{sync::mpsc, time::Duration};

pub fn panel(system: Signal<bool>, running: Signal<bool>) -> impl IntoElement {
    let message = signal("首次使用请先配对，已初始化的设备可直接启用。".to_owned());
    let project = signal(String::new());
    let keys = signal(String::new());
    let confirm = signal(false);
    let (tx, rx) = mpsc::channel::<Result<Output, String>>();
    set_interval(Duration::from_millis(120), move || {
        while let Ok(result) = rx.try_recv() {
            running.set(false);
            match result {
                Ok(Output::Message(note)) | Err(note) => message.set(note),
                Ok(Output::Copy(value)) => {
                    spawn(async move {
                        message.set(
                            if matches!(set_clipboard_text(value).await, ClipboardWrite::Failed) {
                                "无法访问剪贴板"
                            } else {
                                "已复制到剪贴板"
                            }
                            .into(),
                        );
                    });
                }
            }
        }
    });
    let submit = std::rc::Rc::new(move |action: Option<Action>| {
        if running.get() {
            return;
        }
        if action == Some(Action::Disable) && !confirm.get() {
            confirm.set(true);
            message.set("将撤销此模式下所有授权并尝试恢复网络。再次点击确认。".into());
            return;
        }
        confirm.set(false);
        let system = system.get();
        let reply = tx.clone();
        let init = action.is_none().then(|| (project.get(), keys.get()));
        running.set(true);
        message.set("正在处理…".into());
        std::thread::spawn(move || {
            let result = match (action, init) {
                (Some(action), _) => services::run(system, action),
                (None, Some((project, pair))) if !system => {
                    services::initialize(project.trim(), pair.trim()).map(Output::Message)
                }
                _ => Err("此模式需要管理员配置".into()),
            };
            let _ = reply.send(result);
        });
    });
    let action = move |label: &'static str, kind: Option<Action>| {
        let submit = submit.clone();
        button()
            .flex_1()
            .items_center()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .on_press(move || submit(kind))
            .child(text(move || {
                if kind == Some(Action::Disable) && confirm.get() {
                    "确认停用并注销"
                } else {
                    label
                }
            }))
    };
    let field = |state: Signal<String>, hint: &'static str| {
        input()
            .value(move || state.get())
            .placeholder(hint)
            .on_change(move |v: &str| state.set(v.to_owned()))
            .px_3()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(move || theme().input)
            .text_color(move || theme().foreground)
    };
    let init = action.clone();
    scroll().flex_1().child(
        view()
            .gap_3()
            .child(text(move || message.get()).text_color(move || theme().muted_foreground))
            .child(
                when(
                    move || !system.get(),
                    move || {
                        view()
                            .gap_2()
                            .child(text("首次配对").text_size(px(17.)))
                            .child(field(project, "项目名 · 英文字母、数字或 . _ -"))
                            .child(field(keys, "在此粘贴 iPhone 复制的两把公钥"))
                            .child(view().flex_row().child(init("初始化预览", None)))
                    },
                )
                .otherwise(|| text("系统模式使用管理员安装的策略。启用后请在系统设置中批准。")),
            )
            .child(text("后台服务").text_size(px(17.)))
            .child(text(move || {
                if system.get() {
                    "开机运行授权服务 · 登录后启动手机桥 8792"
                } else {
                    "登录后启动预览服务和手机桥 8791"
                }
            }))
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(action("启用后台服务", Some(Action::Enable)))
                    .child(action("检查注册状态", Some(Action::Inspect))),
            )
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(action("复制配对码", Some(Action::Pairing)))
                    .child(action("复制 Codex 配置", Some(Action::Mcp))),
            )
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(action("检查网络设置", Some(Action::CheckNetwork)))
                    .child(action("停用并注销后台服务", Some(Action::Disable))),
            )
            .child(
                text("升级或卸载前请停用服务。配对和审计记录将保留。")
                    .text_color(move || theme().muted_foreground),
            ),
    )
}
