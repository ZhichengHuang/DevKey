//! The UI can register bundled helpers and revoke access, but cannot approve requests.
#[path = "../../approval_policy.rs"]
mod approval;
mod awake;
mod build_hint;
#[path = "../../console.rs"]
mod console;
mod handoff;
mod lock_hint;
#[path = "../../network_form.rs"]
mod network_form;
mod prepare;
mod qr;
mod recovery;
mod reminders;
mod screen_sharing;
mod scripts;
mod services;
mod setup;
#[path = "../../stop.rs"]
mod stop;
mod tasks;
use nsh_base::{button, theme};
use nsh_core::{element::desktop::window as app_window, prelude::*};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};
use tasks::Card;

#[native_module("devkey/control")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

fn home(system: bool) -> Option<PathBuf> {
    Some(if system {
        PathBuf::from("/Library/DevKey")
    } else {
        std::env::var_os("DEVKEY_HOME")
            .map(PathBuf::from)
            .unwrap_or(PathBuf::from(std::env::var_os("HOME")?).join(".devkey"))
    })
}
fn request(system: bool, kind: &str) -> Option<Value> {
    request_body(system, json!({"kind":kind}))
}
fn request_body(system: bool, body: Value) -> Option<Value> {
    request_at(&home(system)?, body)
}
fn request_at(home: &std::path::Path, body: Value) -> Option<Value> {
    let kind = body["kind"].as_str()?;
    let mut stream = UnixStream::connect(home.join("control.sock")).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(match kind {
            "stop" | "revoke-phone" | "revoke-task" => 45,
            "check-network" => 20,
            _ => 7,
        })))
        .ok()?;
    writeln!(stream, "{body}").ok()?;
    let mut buf = String::new();
    BufReader::new(stream.take(262144))
        .read_line(&mut buf)
        .ok()?;
    serde_json::from_str::<Value>(&buf)
        .ok()?
        .get("result")
        .cloned()
}
fn describe(system: bool, state: Option<Value>) -> (String, String, Vec<Card>) {
    let Some(snapshot) = state else {
        return (
            "未连接".into(),
            "请检查本机 DevKey 服务".into(),
            vec![Card::note("无法确认授权状态".into())],
        );
    };
    let name = |k: &str| snapshot[k].as_str().unwrap_or("—").to_string();
    let mut entries = Vec::new();
    if let Some(note) = recovery::note(system, &snapshot) {
        entries.push(note);
    }
    for paused in snapshot["pausedEnvironments"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let env = paused["environment"].as_str().unwrap_or("—");
        let note = if paused["saved"] == true {
            "已保存 · 恢复需停服"
        } else {
            "未保存 · 请重试暂停，暂勿重启"
        };
        entries.push(Card::note(format!("网关环境 {env} 已暂停 · {note}")));
    }
    for g in snapshot["grants"].as_array().into_iter().flatten() {
        let status = match g["state"].as_str() {
            Some("waiting") => "等待 iPhone 确认".to_string(),
            Some("active") if g["scope"]["operation"] == "gateway.asc" => {
                "核对 App Store Connect 应用 · 可撤销".to_string()
            }
            Some("active") if g["scope"]["operation"] == "gateway.models" => {
                "外部模型列表读取 · 可撤销".to_string()
            }
            Some("active") if g["scope"]["operation"] == "gateway.grant" => {
                "测试网关已批准 · 可撤销".to_string()
            }
            Some("active") => format!("已批准 · 剩余 {} 次", g["remaining"]),
            Some("applied") => "测试中 · 最长 5 分钟后尝试恢复".into(),
            Some("denied") => "已拒绝".into(),
            Some("verified") => "本机校验通过 · 测试令牌已注销".into(),
            Some("failed") => "未确认校验成功 · 授权已结束".into(),
            Some("spent") => "次数已用完".into(),
            Some("expired") => "已过期".into(),
            Some("revoked") => "已撤销".into(),
            _ => "状态未知".into(),
        };
        let id = g["scope"]["id"].as_str().unwrap_or("");
        let code = g["checkCode"].as_str().unwrap_or("不可用");
        entries.push(Card::grant(
            system,
            &snapshot,
            g,
            format!(
                "核对码 {code}    {}    {}\n{}\n申请 {id}",
                g["scope"]["operation"].as_str().unwrap_or(""),
                status,
                g["scope"]["resource"].as_str().unwrap_or("")
            ),
        ))
    }
    let health = if snapshot["recoveryRequired"] == true {
        if system {
            "恢复失败 · 请核对网络设置"
        } else {
            "模拟恢复失败 · 请核对预览目录"
        }
    } else if snapshot["phoneRevoked"] == true {
        if snapshot["revocationSaved"] == true {
            "手机已撤销"
        } else {
            "撤销未保存，请立即关闭隧道"
        }
    } else if snapshot["stopped"] == true {
        "已紧急停止"
    } else {
        "服务在线"
    };
    let rows = if entries.is_empty() {
        vec![Card::note("当前没有授权申请".to_string())]
    } else {
        entries
    };
    (
        format!("{health}   /   {}", name("project")),
        if snapshot["recoveryRequired"] == true {
            recovery::pending(system, &snapshot)
                .unwrap_or_else(|| "无法核实待恢复目标，请保留服务与记录并核对版本。".into())
        } else if name("service") == "network-only" {
            "仅网络测试 · 无服务重启权限".into()
        } else {
            format!("测试服务   ·   {}", name("service"))
        },
        rows,
    )
}
#[component]
pub fn App() -> impl IntoElement {
    let system = signal(false);
    let reminders = reminders::Reminders::new();
    let awake = awake::Control::new();
    let lock_hint = lock_hint::Control::new();
    let confirm = signal(false);
    let settings = signal(false);
    let running = signal(false);
    let heading = signal(String::from("正在连接"));
    let target = signal(String::new());
    let rows = signal(Vec::<Card>::new());
    let controls = tasks::Controls::new();
    let lookup = recovery::lookup::Panel::new();
    let (tx, rx) = mpsc::channel::<(bool, String, String, Vec<Card>)>();
    let pending = signal(false);
    // Headless window tests must never stop or inspect the operator's daemon.
    #[cfg(test)]
    let request = |_: bool, _: &str| None;
    let send = std::rc::Rc::new(move |mode: bool, stop: bool| {
        if pending.get() && !stop {
            return;
        }
        pending.set(true);
        let reply = tx.clone();
        std::thread::spawn(move || {
            let (a, b, c) = describe(mode, request(mode, if stop { "stop" } else { "status" }));
            let _ = reply.send((mode, a, b, c));
        });
    });
    let refresh = send.clone();
    refresh(false, false);
    set_interval(Duration::from_millis(200), move || {
        while let Ok((mode, a, b, c)) = rx.try_recv() {
            pending.set(false);
            if system.get() == mode {
                heading.set(a);
                target.set(b);
                if rows.get() != c {
                    controls.sync(&c);
                    rows.set(c);
                }
            }
        }
    });
    set_interval(Duration::from_secs(3), move || refresh(system.get(), false));
    app_window().id("main").content(move || {
        let change = send.clone();
        let stop = send.clone();
        view()
            .flex_1()
            .p_6()
            .gap_4()
            .bg(move || theme().background)
            .text_color(move || theme().foreground)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(text("DevKey").text_size(px(25.0)))
                    .child(
                        button()
                            .px_3()
                            .py_2()
                            .rounded(px(9.))
                            .bg(move || theme().secondary)
                            .on_press(move || {
                                if !running.get() {
                                    controls.reset();
                                    lookup.close();
                                    settings.set(!settings.get());
                                    confirm.set(false)
                                }
                            })
                            .child(text(move || {
                                if settings.get() {
                                    "返回概览"
                                } else {
                                    "接入设置"
                                }
                            })),
                    )
                    .child(
                        button()
                            .px_3()
                            .py_2()
                            .bg(move || theme().secondary)
                            .rounded(px(9.0))
                            .on_press(move || {
                                if running.get() {
                                    return;
                                }
                                settings.set(false);
                                awake.stop();
                                lock_hint.stop();
                                let next = !system.get();
                                system.set(next);
                                confirm.set(false);
                                heading.set("正在连接".into());
                                target.set(String::new());
                                controls.reset();
                                lookup.close();
                                rows.set(Vec::new());
                                change(next, false)
                            })
                            .child(text(move || {
                                if system.get() {
                                    "切到预览"
                                } else {
                                    "切到系统服务"
                                }
                            })),
                    ),
            )
            .child(
                text(move || {
                    if system.get() {
                        "系统模式   /   macOS"
                    } else {
                        "预览模式   /   模拟网络和服务操作"
                    }
                })
                .text_color(move || theme().muted_foreground),
            )
            .child(
                view()
                    .p_4()
                    .gap_2()
                    .rounded(px(14.0))
                    .bg(move || theme().secondary)
                    .child(text(move || heading.get()).text_size(px(19.0)))
                    .child(text(move || target.get())),
            )
            .child(
                when(
                    move || settings.get(),
                    move || setup::panel(system, running, reminders, awake, lock_hint),
                )
                .otherwise(move || {
                    view()
                        .flex_1()
                        .gap_3()
                        .child(awake.summary())
                        .child(lock_hint.summary())
                        .child(when(
                            move || !reminders.summary(system.get()).is_empty(),
                            move || text(move || reminders.summary(system.get())),
                        ))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(move || {
                                        if lookup.open.get() {
                                            "网络恢复"
                                        } else {
                                            "本机授权"
                                        }
                                    })
                                    .text_size(px(18.0)),
                                )
                                .child(
                                    button()
                                        .px_3()
                                        .py_2()
                                        .rounded(px(9.))
                                        .bg(move || theme().secondary)
                                        .disabled(move || running.get())
                                        .on_press(move || {
                                            if running.get() {
                                                return;
                                            }
                                            controls.reset();
                                            confirm.set(false);
                                            if lookup.open.get() {
                                                lookup.close();
                                            } else {
                                                lookup.open.set(true);
                                            }
                                        })
                                        .child(text(move || {
                                            if lookup.open.get() {
                                                "返回授权"
                                            } else {
                                                "核对网络恢复"
                                            }
                                        })),
                                ),
                        )
                        .child(
                            when(
                                move || lookup.open.get(),
                                move || lookup.form(system, services::check_recovery),
                            )
                            .otherwise(move || {
                                controls.panel(system, rows, running, confirm, request_body)
                            }),
                        )
                }),
            )
            .child(
                text("紧急停止将撤销本机授权，需重启服务才能恢复。")
                    .text_color(move || theme().muted_foreground),
            )
            .child(
                button()
                    .p_3()
                    .items_center()
                    .rounded(px(10.0))
                    .bg(move || theme().primary)
                    .on_press(move || {
                        controls.reset();
                        lookup.close();
                        if confirm.get() {
                            awake.stop();
                            lock_hint.stop();
                            reminders.stop(system.get());
                            stop(system.get(), true);
                            confirm.set(false)
                        } else {
                            confirm.set(true)
                        }
                    })
                    .child(
                        text(move || {
                            if confirm.get() {
                                "再次点击确认停止"
                            } else {
                                "紧急停止"
                            }
                        })
                        .text_color(move || theme().primary_foreground),
                    ),
            )
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status() {
        let s = describe(
            false,
            Some(
                json!({"project":"sample","service":"preview","grants":[{"scope":{"id":"abc"},"checkCode":"7AF3-C1F3","state":"active","remaining":4}]}),
            ),
        );
        assert!(s.2[0].text.contains("剩余 4 次"));
        assert!(s.2[0].text.contains("核对码 7AF3-C1F3") && s.2[0].text.contains("申请 abc"));
    }
    #[test]
    fn window() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<App>(),
        ))
        .unwrap();
        h.wait_for("紧急停止").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for("首次配对").unwrap();
        h.wait_for("iPhone 审批提醒").unwrap();
        h.press("启动桌面提醒").unwrap();
        h.wait_for("请填写 10 位大写字母或数字的 Team ID、Key ID 及有效的 Bundle ID。")
            .unwrap();
        h.press("推送环境 · development  /  点击切换").unwrap();
        h.wait_for("推送环境 · production  /  点击切换").unwrap();
        h.press("切到系统服务").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for("核验首次安装交接包").unwrap();
        h.press("核验首次安装交接包").unwrap();
        h.wait_for("选择交接目录并离线比对").unwrap();
        h.on_pick_paths(vec![]).unwrap();
        h.press("选择交接目录并离线比对").unwrap();
        h.wait_for("已取消选择，未读取交接文件。").unwrap();
        h.press("收起并清空交接核验").unwrap();
        h.wait_for("Codex 接入自检").unwrap();
        h.wait_for("config.json · SHA-256").unwrap();
        h.wait_for("network.json · SHA-256").unwrap();
        h.press("核对策略并复制配置").unwrap();
        h.wait_for("请填写审查记录中的两个小写 SHA-256。未安装网络策略时第二项填 none。")
            .unwrap();
        h.wait_for("推送环境 · development  /  点击切换").unwrap();
        h.press("切到预览").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for("推送环境 · production  /  点击切换").unwrap();
        h.wait_for("创建网络测试示例").unwrap();
        h.wait_for("复制 Codex 配置").unwrap();
        h.press("检查本机手机桥").unwrap();
        h.wait_for("请使用已安装的 DevKey.app 及包内辅助程序。")
            .unwrap();
        h.press("Codex 接入自检").unwrap();
        h.wait_for("请使用已安装的 DevKey.app 及包内辅助程序。")
            .unwrap();
        h.wait_for("显示配对二维码").unwrap();
        h.wait_for("检查安装文件").unwrap();
        h.press("检查安装文件").unwrap();
        h.wait_for("请使用已安装的 DevKey.app 及包内辅助程序。")
            .unwrap();
        h.wait_for("检查网络设置").unwrap();
        h.wait_for("升级与卸载检查").unwrap();
        h.wait_for("同时检查预览与系统").unwrap();
        #[cfg(not(target_os = "macos"))]
        {
            h.press("同时检查预览与系统").unwrap();
            h.wait_for("后台服务需要 macOS").unwrap();
        }
        h.wait_for("读取已配置环境").unwrap();
        h.wait_for("核对手机").unwrap();
        h.wait_for("撤销手机").unwrap();
        h.press("撤销手机").unwrap();
        h.wait_for("请先点击「核对手机」").unwrap();
        h.press("停用并注销后台服务").unwrap();
        h.wait_for("确认停用并注销").unwrap();
        h.press("返回概览").unwrap();
        h.press("紧急停止").unwrap();
        h.wait_for("再次点击确认停止").unwrap();
    }
}
