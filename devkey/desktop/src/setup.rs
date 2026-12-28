use crate::scripts::Check;
use crate::services::{self, Action, Output};
use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use std::{sync::mpsc, time::Duration};

pub fn panel(
    system: Signal<bool>,
    running: Signal<bool>,
    reminders: crate::reminders::Reminders,
    awake: crate::awake::Control,
    lock_hint: crate::lock_hint::Control,
) -> impl IntoElement {
    settings(
        system,
        running,
        reminders,
        awake,
        lock_hint,
        signal(String::new()),
    )
}

pub(crate) fn settings(
    system: Signal<bool>,
    running: Signal<bool>,
    reminders: crate::reminders::Reminders,
    awake: crate::awake::Control,
    lock_hint: crate::lock_hint::Control,
    fingerprint: Signal<String>,
) -> impl IntoElement {
    let message = signal("首次使用请先配对，已初始化的设备可直接启用。".to_owned());
    let environments = signal(Vec::<String>::new());
    let bridge_host = signal(String::new());
    let qr = signal(None::<devkey_protocol::pairing::Pairing>);
    let project = signal(String::new());
    let keys = signal(String::new());
    let reviewed = signal(None::<services::ReviewedPhone>);
    let confirm = signal(None::<(Action, String, String)>);
    let config_hash = signal(String::new());
    let network_hash = signal(String::new());
    let maintenance_feedback = signal(false);
    let bridge_feedback = signal(false);
    let codex_feedback = signal(false);
    let (tx, rx) = mpsc::channel::<Result<Output, String>>();
    set_interval(Duration::from_millis(120), move || {
        while let Ok(result) = rx.try_recv() {
            if !matches!(result, Ok(Output::Copy(..))) {
                running.set(false);
            }
            match result {
                Ok(Output::Message(note)) | Err(note) => message.set(note),
                Ok(Output::Environments(names)) => {
                    message.set(
                        if names.is_empty() {
                            "尚未启用网关或模型列表"
                        } else {
                            "请核对要暂停的环境。暂停会撤销该环境所有会话的测试令牌与模型列表授权。"
                        }
                        .to_owned(),
                    );
                    environments.set(names);
                }
                Ok(Output::Phone(id, note)) => {
                    fingerprint.set(id);
                    message.set(note);
                }
                Ok(Output::Pair(pair)) => {
                    if bridge_host.get().trim().to_ascii_lowercase() == pair.host()
                        && system.get() == pair.system()
                    {
                        qr.set(Some(pair));
                        message.set("请在两端核对连接指纹".into());
                    }
                }
                Ok(Output::Copy(value, note)) => {
                    spawn(async move {
                        message.set(
                            if matches!(set_clipboard_text(value).await, ClipboardWrite::Failed) {
                                "无法访问剪贴板"
                            } else {
                                note
                            }
                            .into(),
                        );
                        running.set(false);
                    });
                }
            }
        }
    });
    let progress = signal("");
    let findings = signal(Vec::<String>::new());
    let (report, results) = mpsc::channel::<Vec<String>>();
    set_interval(Duration::from_millis(120), move || {
        if let Ok(rows) = results.try_recv() {
            progress.set("");
            findings.set(rows);
            running.set(false);
        }
    });
    let choose_script = move |check: Check| {
        if running.get() {
            return;
        }
        confirm.set(None);
        qr.set(None);
        maintenance_feedback.set(false);
        bridge_feedback.set(false);
        codex_feedback.set(false);
        findings.set(Vec::new());
        running.set(true);
        let mode = system.get();
        message.set("仅在本机按行检查，不执行脚本。".into());
        let report = report.clone();
        spawn(async move {
            match pick_paths(crate::scripts::dialog(check, mode)).await {
                Ok(Some(paths)) if paths.len() == 1 => {
                    progress.set(match check {
                        Check::Offline => "正在离线检查脚本…",
                        Check::Targets => "正在对照已登记目标…",
                        Check::Network if mode => "正在核对已登记目标和网络基线…",
                        Check::Network => "正在对照预览目标并模拟网络检查…",
                    });
                    let reply = report.clone();
                    if std::thread::Builder::new()
                        .spawn(move || {
                            let _ = reply.send(crate::scripts::inspect(&paths[0], check, mode));
                        })
                        .is_ok()
                    {
                        return;
                    }
                }
                Ok(None) => {
                    let _ = report.send(vec![crate::scripts::CANCEL.into()]);
                    return;
                }
                _ => {}
            }
            let _ = report.send(vec![crate::scripts::FAILED.into()]);
        });
    };
    let script_button = move |check: Check, label: &'static str| {
        let choose = choose_script.clone();
        button()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .on_press(move || choose(check))
            .child(text(label))
    };
    let submit = std::rc::Rc::new(move |action: Option<Action>| {
        if running.get() {
            return;
        }
        findings.set(Vec::new());
        let pair = qr.get();
        qr.set(None);
        maintenance_feedback.set(matches!(
            action,
            Some(Action::Maintenance | Action::MaintenanceBoth)
        ));
        bridge_feedback.set(matches!(
            action,
            Some(Action::CheckBridge | Action::CheckHttps | Action::Qr)
        ));
        codex_feedback.set(matches!(
            action,
            Some(Action::ReviewedCopy | Action::Doctor | Action::Mcp)
        ));
        let hashes = action
            .filter(|a| *a == Action::ReviewedCopy)
            .map(|_| (config_hash.get(), network_hash.get()));
        let bridge = bridge_host.get();
        let system = system.get();
        let reminder_active = [reminders.active(false), reminders.active(true)];
        let id = if let Some(Action::Pause(index)) = action {
            let Some(env) = environments.get().get(index).cloned() else {
                return;
            };
            env
        } else {
            fingerprint.get()
        };
        let applying = action.is_none() || action == Some(Action::ReplacePhone);
        let candidate = if applying {
            reviewed.get()
        } else {
            reviewed.set(None);
            None
        };
        let old = (action == Some(Action::ReplacePhone)).then_some(id.as_str());
        if applying
            && (system
                || !candidate
                    .as_ref()
                    .is_some_and(|c| c.matches(&project.get(), &keys.get(), old)))
        {
            reviewed.set(None);
            confirm.set(None);
            message.set("请重新核对待登记手机的指纹。".into());
            return;
        }
        let previous = confirm.get();
        confirm.set(None);
        if let Some(
            kind
            @ (Action::Disable | Action::RevokePhone | Action::ReplacePhone | Action::Pause(_)),
        ) = action
        {
            if kind != Action::Disable && id.is_empty() {
                message.set("请先点击「核对手机」".into());
                return;
            }
            let new_id = candidate
                .as_ref()
                .map(|c| c.fingerprint().to_owned())
                .unwrap_or_default();
            let token = (kind, id.clone(), new_id.clone());
            if previous.as_ref() != Some(&token) {
                confirm.set(Some(token));
                message.set(match kind {
                    Action::Pause(_) => format!(
                        "将暂停 {id} 环境的测试令牌与模型列表授权。仅可停服后在本机恢复。再次点击确认。"
                    ),
                    Action::RevokePhone => format!(
                        "将撤销此模式的手机 {id}，停止所有授权并尝试恢复网络。再次点击确认。"
                    ),
                    Action::ReplacePhone => {
                        format!("将替换已撤销的预览手机 {id}。请核对新手机 {new_id}，再次点击确认。")
                    }
                    _ => "将撤销此模式下所有授权并尝试恢复网络。再次点击确认。".into(),
                });
                return;
            }
        }
        if matches!(action, Some(Action::Disable | Action::RevokePhone)) {
            awake.stop();
            lock_hint.stop();
            reminders.stop(system);
        }
        if action == Some(Action::Environments) {
            environments.set(Vec::new());
        }
        if action == Some(Action::InspectPhone) {
            fingerprint.set(String::new());
        }
        let reply = tx.clone();
        if applying {
            reviewed.set(None);
            keys.set(String::new());
        }
        running.set(true);
        message.set("正在处理…".into());
        std::thread::spawn(move || {
            let result = match (action, candidate) {
                (Some(Action::ReviewedCopy), _) => {
                    let (config, network) = hashes.unwrap_or_default();
                    services::reviewed_copy(system, config.trim(), network.trim())
                }
                (Some(Action::Pause(_)), _) if !system => services::pause(&id),
                (Some(Action::Environments | Action::Pause(_)), _) if system => {
                    Err("仅适用于预览网关".into())
                }
                (Some(Action::RevokePhone), _) => services::revoke_phone(system, &id),
                (None | Some(Action::ReplacePhone), Some(phone)) if !system => phone.apply(),
                (Some(Action::ReplacePhone), _) => Err("系统模式需要管理员重新审核".into()),
                (Some(Action::CheckBridge), _) => services::check_bridge(system, None),
                (Some(Action::CheckHttps), _) => match pair {
                    Some(p)
                        if p.system() == system
                            && p.host() == bridge.trim().to_ascii_lowercase() =>
                    {
                        services::check_bridge(system, Some(&p))
                    }
                    _ => Err("域名或模式已变更，请重新核对二维码。".into()),
                },
                (Some(Action::Qr), _) => (|| {
                    let raw = super::request(system, "pairing").ok_or("请先启用授权服务")?;
                    let state = super::request(system, "status").ok_or("无法确认授权服务状态")?;
                    crate::qr::build(system, &bridge, raw.as_str().ok_or("无效配对码")?, &state)
                        .map(Output::Pair)
                })(),
                (Some(action), _) => services::run(system, action, reminder_active),
                _ => Err("此模式需要管理员配置".into()),
            };
            let _ = reply.send(result);
        });
    });
    let pause_submit = submit.clone();
    let action = move |label: &'static str, kind: Option<Action>| {
        let submit = submit.clone();
        button()
            .flex_1()
            .items_center()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .on_press(move || submit(kind))
            .child(text(move || match (kind, confirm.get()) {
                (Some(action), Some((pending, _, _))) if action == pending => match action {
                    Action::Disable => "确认停用并注销",
                    Action::RevokePhone => "确认撤销手机",
                    Action::ReplacePhone => "确认更换手机",
                    _ => label,
                },
                _ => label,
            }))
    };
    let review = move |replacement: bool| {
        if running.get() || system.get() {
            return;
        }
        confirm.set(None);
        qr.set(None);
        maintenance_feedback.set(false);
        bridge_feedback.set(false);
        codex_feedback.set(false);
        let old = replacement.then(|| fingerprint.get());
        match services::ReviewedPhone::review(&project.get(), &keys.get(), old.as_deref()) {
            Ok(phone) => {
                reviewed.set(Some(phone));
                message.set("仅在本机计算了指纹，尚未写入。".into());
            }
            Err(note) => {
                reviewed.set(None);
                message.set(note);
            }
        }
    };
    let field = move |state: Signal<String>, hint: &'static str| {
        input()
            .value(move || state.get())
            .placeholder(hint)
            .on_change(move |v: &str| {
                if !running.get() {
                    state.set(v.to_owned());
                    if reviewed.with(Option::is_some) || confirm.with(Option::is_some) {
                        message.set("输入已变更，请重新核对。".into());
                    }
                    reviewed.set(None);
                    confirm.set(None);
                }
            })
            .px_3()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(move || theme().input)
            .text_color(move || theme().foreground)
    };
    let pause_button = move |i: usize| {
        let submit = pause_submit.clone();
        when(
            move || environments.with(|names| i < names.len()),
            move || {
                let submit = submit.clone();
                button()
                    .p_3()
                    .rounded(px(10.))
                    .bg(move || theme().secondary)
                    .on_press(move || submit(Some(Action::Pause(i))))
                    .child(text(move || {
                        let env = environments.get().get(i).cloned().unwrap_or_default();
                        if confirm
                            .get()
                            .is_some_and(|(a, id, _)| a == Action::Pause(i) && id == env)
                        {
                            format!("确认暂停 {env}")
                        } else {
                            format!("暂停环境 {env}")
                        }
                    }))
            },
        )
    };
    let https_check = action.clone();
    let show_qr = action.clone();
    let env_action = action.clone();
    let init = action.clone();
    let apply = action.clone();
    let review_button = move |label: &'static str, replace| {
        button()
            .p_3()
            .items_center()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .on_press(move || review(replace))
            .child(text(label))
    };
    let preview_copy = action.clone();
    let reviewed_copy = action.clone();
    let digest_input = move |state: Signal<String>, hint: &'static str| {
        input()
            .value(move || state.get())
            .placeholder(hint)
            .on_change(move |v: &str| {
                if !running.get() {
                    state.set(v.to_owned());
                    codex_feedback.set(false);
                }
            })
            .px_3()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(move || theme().input)
            .text_color(move || theme().foreground)
    };
    let reset_selection = move || {
        confirm.set(None);
        qr.set(None);
        findings.set(Vec::new());
    };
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
                            .child(review_button("核对首次配对指纹", false))
                            .child(when(move || !fingerprint.get().is_empty(),
                                move || review_button("核对换机指纹", true)))
                            .child(when(move || reviewed.with(Option::is_some), {
                                let apply = apply.clone();
                                move || {
                                    let apply = apply.clone();
                                    view().gap_2().p_3().rounded(px(10.)).border_1()
                                        .border_color(move || theme().input)
                                        .child(text(move || reviewed.get().map(|v| v.description()).unwrap_or_default()))
                                        .child(text("待登记手机指纹 · 请与 iPhone 显示的四段逐一核对"))
                                        .child(text(move || reviewed.get().map(|v| v.fingerprint().to_owned()).unwrap_or_default()).text_size(px(17.)))
                                        .child(when(move || reviewed.with(|v| v.as_ref().is_some_and(|c|c.replacing())), {
                                            let apply = apply.clone();
                                            move || view().flex_row().child(apply("更换已撤销的预览手机", Some(Action::ReplacePhone)))
                                        }).otherwise(move || view().flex_row().child(apply("指纹一致，初始化预览", None))))
                                        .child(button().p_2().items_center().on_press(move || {
                                            if !running.get() {
                                                confirm.set(None);
                                                reviewed.set(None);
                                                keys.set(String::new());
                                                message.set("已取消核对，未写入配置。".into());
                                            }
                                        }).child(text("取消核对并清空公钥")))
                                }
                            }))
                            .child(text("可选 · 初始化后、启用前创建 DNS、HTTP、HTTPS、SOCKS 和 VPN 模拟目标。不会改变 Mac 设置或覆盖已有文件。")
                                .text_color(move ||theme().muted_foreground))
                            .child(view().flex_row().child(init("创建网络测试示例", Some(Action::PreviewExamples))))
                    },
                )
                .otherwise(move || view().gap_2()
                    .child(text("系统模式需在系统设置中批准。换机请先撤销、恢复网络并注销服务，再由管理员离线核对新旧指纹。"))
                    .child(crate::prepare::panel(running, reset_selection))
                    .child(crate::handoff::panel(running, reset_selection))),
            )
            .child(text("配对手机").text_size(px(17.)))
            .child(when(
                move || !fingerprint.get().is_empty(),
                move || text(move || format!("已登记手机指纹 · {}",fingerprint.get())),
            ))
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(action("核对手机", Some(Action::InspectPhone)))
                    .child(action("撤销手机", Some(Action::RevokePhone))),
            )
            .child(lock_hint.panel(system, running, fingerprint))
            .child(crate::screen_sharing::panel(running, reset_selection))
            .child(when(move || !system.get() && !fingerprint.get().is_empty(),
                move || text("换机请先撤销旧手机、恢复网络并注销服务，再到上方粘贴新公钥并点「核对换机指纹」。")
                .text_color(move ||theme().muted_foreground)))
            .child(when(move ||!system.get(),move ||{
                view().gap_2().child(text("网关环境").text_size(px(17.)))
                    .child(view().flex_row().child(env_action("读取已配置环境",Some(Action::Environments))))
                    .child(pause_button(0)).child(pause_button(1))
            }))
            .child(text("后台服务").text_size(px(17.)))
            .child(view().flex_row().child(action("检查安装文件", Some(Action::CheckInstall))))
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
            .child(awake.panel(running))
            .child(reminders.panel(system.get(),running))
            .child(text("扫码连接 iPhone").text_size(px(17.)))
            .child(view().flex_row().child(action("检查本机手机桥",Some(Action::CheckBridge))))
            .child(text("本机检查仅访问回环地址。显示二维码后，可单独检查 HTTPS 域名。").text_color(move ||theme().muted_foreground))
            .child(
                input()
                    .value(move || bridge_host.get())
                    .placeholder("桥接域名，如 mac.example.com")
                    .on_change(move |s: &str| {
                        qr.set(None);
                        bridge_feedback.set(false);
                        bridge_host.set(s.to_owned());
                    })
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(move || theme().input)
                    .text_color(move || theme().foreground),
            )
            .child(view().flex_row().child(show_qr("显示配对二维码", Some(Action::Qr))))
            .child(when(
                move || qr.with(Option::is_some),
                move || {
                    view()
                        .gap_2()
                        .child(crate::qr::display(qr.get().unwrap()))
                        .child(text("仅在确认域名归你管理后点击。Mac 将向该域名发送一次加密检查请求。"))
                        .child(view().flex_row().child(https_check("检查二维码中的 HTTPS 域名",Some(Action::CheckHttps))))
                        .child(button().p_2().on_press(move || qr.set(None)).child(text("隐藏二维码")))
                },
            ))
            .child(view().flex_row().child(action("复制配对码", Some(Action::Pairing))))
            .child(when(move ||bridge_feedback.get(),move ||text(move ||message.get()).text_color(move ||theme().muted_foreground)))
            .child(text("接入 Codex").text_size(px(17.)))
            .child(when(move ||system.get(),move ||{
                view().gap_2()
                    .child(text("首次接入或策略变更时，使用独立核对的 review-policy 摘要。日常自检无需填写。").text_color(move ||theme().muted_foreground))
                    .child(text("config.json · SHA-256"))
                    .child(digest_input(config_hash,"64 位小写十六进制摘要"))
                    .child(text("network.json · SHA-256"))
                    .child(digest_input(network_hash,"64 位摘要，未安装网络策略填 none"))
                    .child(view().flex_row().child(reviewed_copy("核对策略并复制配置",Some(Action::ReviewedCopy))))
            }).otherwise(move ||view().flex_row().child(preview_copy("复制 Codex 配置",Some(Action::Mcp)))))
            .child(text("自检只读用户的 config.toml 和当前授权服务，不改配置，不申请权限。").text_color(move ||theme().muted_foreground))
            .child(view().flex_row().child(action("Codex 接入自检",Some(Action::Doctor))))
            .child(when(move ||codex_feedback.get(),move ||text(move ||message.get()).text_color(move ||theme().muted_foreground)))
            .child(text("脚本仍在要求管理员密码？只读检查本人选定的 Shell 脚本，不上传、不执行。").text_color(move ||theme().muted_foreground))
            .child(view().flex_row().child(script_button(Check::Offline,"选择脚本检查权限提示")))
            .child(text(move ||if system.get(){
                "已接入 Codex？对照系统服务，或额外读取匹配目标的网络设置。"
            }else{
                "已接入 Codex？对照预览服务。网络检查仅模拟，不读取实际设置。"
            }).text_color(move ||theme().muted_foreground))
            .child(view().flex_row().gap_2()
                .child(script_button(Check::Targets,"对照已登记目标"))
                .child(script_button(Check::Network,if system.get(){"对照并检查网络"}else{"对照并模拟网络检查"})))
            .child(when(move ||!progress.get().is_empty(),move ||text(move ||progress.get())))
            .child(when(move ||!findings.get().is_empty(),move ||{
                let mut rows = view().gap_2();
                for line in findings.get() {
                    rows=rows.child(text(line));
                }
                rows.child(button().p_2().on_press(move ||findings.set(Vec::new())).child(text("清除脚本检查结果")))
            }))
            .child(
                view()
                    .flex_row()
                    .gap_2()
                    .child(action("检查网络设置", Some(Action::CheckNetwork)))
                    .child(action("停用并注销后台服务", Some(Action::Disable))),
            )
            .child(view().flex_row().gap_2()
                .child(action("升级与卸载检查", Some(Action::Maintenance)))
                .child(action("同时检查预览与系统", Some(Action::MaintenanceBoth))))
            .child(when(move ||maintenance_feedback.get(),move ||text(move ||message.get()).text_color(move ||theme().muted_foreground)))
            .child(
                text("左侧只检查当前模式，右侧分别检查两种模式。检查不会停用服务或删除记录。")
                    .text_color(move || theme().muted_foreground),
            ),
    )
}
