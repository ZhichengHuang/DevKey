//! Compare an operator-selected local handoff. Only an explicit recheck
//! may read the local settings of the same, previously shown targets.
use crate::{
    approval,
    network_form::{Handoff, NetworkState},
    services,
};
use devkey_protocol::{Network, pairing::system_service};
use nsh_base::{button, input, theme};
use nsh_core::{file_dialog::OpenDialog, prelude::*};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

const OPEN: &str = "核验首次安装交接包";
const PICK: &str = "选择交接目录并离线比对";
const PROBE: &str = "按上次核验的目标复查本机网络";
const CANCEL: &str = "已取消选择，未读取交接文件。";
const INVALID: &str = "请填入目标用户的十进制 UID，留空使用当前账户。";
const FAILED: &str =
    "核验失败。检查目标 UID、目录权限、两个原始文件和交接包是否匹配。文件如有变动，请重新审查。";

fn owner(input: &str, current: u32) -> Option<u32> {
    let text = input.trim();
    let id = if text.is_empty() {
        current
    } else {
        text.parse().ok()?
    };
    (id > 0 && id < u32::MAX && (text.is_empty() || text == id.to_string())).then_some(id)
}

fn decode(bytes: &[u8], exit: i32, user: u32, previous: Option<&Handoff>) -> Option<Handoff> {
    let mut result: Handoff = serde_json::from_slice(bytes).ok()?;
    let c = &result.candidate;
    let mac = uuid::Uuid::parse_str(&c.mac).ok()?;
    if c.version != 1
        || c.uid != user
        || user == 0
        || c.mac != mac.to_string()
        || !(1..=90).contains(&c.project.len())
        || !c
            .project
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || !services::valid_phone_id(&c.phone_id)
        || system_service(&result.service) != Some(true)
        || !services::valid_digest(&c.config_sha256)
        || !(services::valid_digest(&c.network_sha256)
            || (c.network_sha256 == "none" && c.targets.is_empty()))
        || c.targets.len() > 5
    {
        return None;
    }
    for (i, t) in c.targets.iter().enumerate() {
        if !t.valid()
            || c.targets[..i]
                .iter()
                .any(|earlier| earlier.operation() == t.operation())
            || matches!(t,Network::Vpn{uuid} if uuid=="00000000-0000-4000-8000-000000000001")
        {
            return None;
        }
    }
    match (previous, result.observations.take()) {
        (None, None) if exit == 0 => Some(result),
        (Some(before), Some(states))
            if before.candidate == result.candidate
                && before.service == result.service
                && !states.is_empty()
                && states.len() == result.candidate.targets.len()
                && exit == i32::from(states.iter().any(|s| *s != NetworkState::Baseline)) =>
        {
            result.observations = Some(states);
            Some(result)
        }
        _ => None,
    }
}

pub(super) fn read(
    binary: &Path,
    folder: &Path,
    user: u32,
    previous: Option<&Handoff>,
) -> Option<Handoff> {
    let uid = unsafe { libc::geteuid() };
    let before = fs::symlink_metadata(folder).ok()?;
    if uid == 0
        || !folder.is_absolute()
        || !before.is_dir()
        || before.mode() & 0o7777 != 0o700
        || before.uid() != uid
    {
        return None;
    }
    let mut cmd = Command::new(binary);
    if let Some(report) = previous {
        let c = &report.candidate;
        if uid != user || c.uid != user || c.targets.is_empty() {
            return None;
        }
        cmd.args([
            "check-handoff-network",
            &user.to_string(),
            &c.config_sha256,
            &c.network_sha256,
        ]);
    } else {
        cmd.args(["review-handoff", &user.to_string()]);
    }
    let output = cmd
        .current_dir(folder)
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let after = fs::symlink_metadata(folder).ok()?;
    if before.dev() != after.dev()
        || before.ino() != after.ino()
        || before.mode() != after.mode()
        || before.uid() != after.uid()
        || output.stdout.len() > 16384
    {
        return None;
    }
    decode(&output.stdout, output.status.code()?, user, previous)
}

fn limits(op: &str) -> String {
    let [once, multiple] = approval::approval_options(op) else {
        return "请核对授权上限".into();
    };
    let unit = if op == "service.restart" {
        "次"
    } else {
        "轮"
    };
    format!(
        "单次批准在 {} 秒内使用，临时批准在 {} 秒内最多 {} {unit}",
        once.valid_seconds, multiple.valid_seconds, multiple.max_uses
    )
}

fn lines(report: &Handoff, current: u32) -> Vec<String> {
    let c = &report.candidate;
    let mut rows = vec![
        "原始文件与交接包一致 · 未安装，未授权".into(),
        format!("项目 {} · 目标 UID {}", c.project, c.uid),
        format!("Mac {}", c.mac),
        format!("手机指纹 {} · 请与 iPhone 逐段核对", c.phone_id),
    ];
    if report.service == "network-only" {
        rows.push("无服务重启权限".into());
    } else {
        rows.push(format!("允许申请重启服务 · {}", report.service));
        rows.push(limits("service.restart"));
    }
    if let Some(first) = c.targets.first() {
        rows.push(limits(first.operation()));
        rows.push(format!(
            "每个网络任务最多生效 {} 秒，多轮共用期限。",
            devkey_protocol::LEASE_SECONDS
        ));
        for (i, target) in c.targets.iter().enumerate() {
            rows.push(format!(
                "{} · {}",
                target.operation(),
                target.resource(false)
            ));
            if let Some(states) = &report.observations {
                rows.push(
                    match states[i] {
                        NetworkState::Baseline => "读取时符合初始条件",
                        NetworkState::Active => "已处于测试状态 · 请先确认谁在使用",
                        NetworkState::Unknown => "状态未知 · 请检查服务和设置，暂勿启用",
                    }
                    .into(),
                );
            }
        }
        if report.observations.is_none() {
            rows.push(
                if c.uid == current {
                    "离线比对完成，尚未读取真实网络设置。"
                } else {
                    "仅目标用户可在其账户下复查本机网络。"
                }
                .into(),
            );
        } else {
            rows.push("只读快照 · 不验证网络可用性，不会切换或恢复设置。".into());
        }
    } else {
        rows.push("未登记网络目标".into());
    }
    rows.extend([
        "config.json · SHA-256".into(),
        c.config_sha256.clone(),
        "network.json · SHA-256".into(),
        c.network_sha256.clone(),
        "一致的文件仍可能来自错误来源。请独立核实目标账户、手机、权限和两个摘要。".into(),
    ]);
    rows
}

#[derive(Clone, PartialEq)]
struct Selection(PathBuf, Handoff);

pub(crate) fn panel(running: Signal<bool>, reset: impl Fn() + Copy + 'static) -> impl IntoElement {
    controls(running, reset, |folder, user, previous| {
        read(&services::helper().ok()?, folder, user, previous)
    })
}

fn controls(
    running: Signal<bool>,
    reset: impl Fn() + Copy + 'static,
    inspect: fn(&Path, u32, Option<&Handoff>) -> Option<Handoff>,
) -> impl IntoElement {
    let current = unsafe { libc::geteuid() };
    let open = signal(false);
    let target = signal(String::new());
    let note = signal(String::new());
    let selection = signal(None::<Selection>);
    let (tx, rx) = mpsc::channel::<Option<Selection>>();
    set_interval(Duration::from_millis(120), move || {
        if let Ok(result) = rx.try_recv() {
            note.set(if result.is_none() {
                FAILED.into()
            } else {
                String::new()
            });
            selection.set(result);
            running.set(false);
        }
    });
    let start = move |probe: bool| {
        if running.get() {
            return;
        }
        reset();
        let prior = selection.get();
        selection.set(None);
        let Some(user) = owner(&target.get(), current) else {
            note.set(INVALID.into());
            return;
        };
        let reply = tx.clone();
        running.set(true);
        let launch = move |folder: PathBuf, previous: Option<Handoff>| {
            let done = reply.clone();
            if std::thread::Builder::new()
                .spawn(move || {
                    let result = inspect(&folder, user, previous.as_ref());
                    let _ = done.send(result.map(|value| Selection(folder, value)));
                })
                .is_err()
            {
                let _ = reply.send(None);
            }
        };
        // The probe button disappears with the old report. Start the read
        // here, outside any async task owned by that transient button.
        if probe {
            if let Some(Selection(folder, value)) = prior {
                note.set("正在重新比对并只读检查本机网络…".into());
                launch(folder, Some(value));
            } else {
                note.set(FAILED.into());
                running.set(false);
            }
            return;
        }
        note.set(String::new());
        spawn(async move {
            let dialog = OpenDialog::folders()
                .multiple(false)
                .title("选择包含 stage 和 DevKey.policy 的私有目录")
                .button_label("离线比对");
            match pick_paths(dialog).await {
                Ok(Some(mut paths)) if paths.len() == 1 => {
                    note.set("正在本机比对原始文件与交接包…".into());
                    launch(paths.remove(0), None);
                }
                other => {
                    note.set(
                        if matches!(other, Ok(None)) {
                            CANCEL
                        } else {
                            FAILED
                        }
                        .into(),
                    );
                    running.set(false);
                }
            }
        });
    };
    let toggle = button()
        .p_3()
        .rounded(px(10.))
        .bg(move || theme().secondary)
        .on_press(move || {
            if running.get() {
                return;
            }
            reset();
            selection.set(None);
            target.set(String::new());
            note.set(String::new());
            open.set(!open.get());
        })
        .child(text(move || {
            if open.get() {
                "收起并清空交接核验"
            } else {
                OPEN
            }
        }));
    let form = move || {
        let choose = start.clone();
        let probe = start.clone();
        let field = input()
            .value(move || target.get())
            .placeholder("目标 UID · 默认当前用户")
            .on_change(move |s: &str| {
                if !running.get() {
                    target.set(s.into());
                    selection.set(None);
                    note.set(String::new());
                }
            })
            .px_3()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(move || theme().input)
            .text_color(move || theme().foreground);
        let pick = button()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .on_press(move || choose(false))
            .child(text(PICK));
        view()
            .gap_2()
            .child(text(format!(
                "当前 UID {current} · 如为其他人核验，填写运行 Codex 的用户编号。"
            )))
            .child(field)
            .child(text(
                "选择含 stage 和 DevKey.policy 的私有目录。只比对本地文件，不读取网络设置。",
            ))
            .child(view().flex_row().child(pick))
            .child(text(move || note.get()))
            .child(when(
                move || selection.with(Option::is_some),
                move || {
                    let mut rows = view().gap_2();
                    if let Some(Selection(_, report)) = selection.get() {
                        for line in lines(&report, current) {
                            rows = rows.child(text(line));
                        }
                        if current == report.candidate.uid && !report.candidate.targets.is_empty() {
                            let proceed = probe.clone();
                            let button = button()
                                .p_3()
                                .bg(move || theme().secondary)
                                .rounded(px(10.))
                                .on_press(move || proceed(true))
                                .child(text(PROBE));
                            rows = rows
                                .child(text("确认上述目标可信后，可另行只读检查本机真实设置。"))
                                .child(view().flex_row().child(button));
                        }
                    }
                    rows
                },
            ))
    };
    view()
        .gap_2()
        .child(view().flex_row().child(toggle))
        .child(when(move || open.get(), form))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture(uid: u32) -> Value {
        json!({"candidate":{"version":1,"uid":uid,"mac":"4a411cf2-d1ab-409d-a173-72cf9fc09afb","project":"Example",
            "phoneId":"df1f571b-87feb2d0-fd444d1c-52c705de","configSha256":"a".repeat(64),"networkSha256":"b".repeat(64),
            "targets":[{"kind":"https","service":"USB LAN","port":8080},{"kind":"dns","service":"Wi-Fi"}]},
            "service":"devkey.test.build","observations":null})
    }

    #[test]
    fn review_requires_bound_reports_and_exact_network_outcomes() {
        for wrong in ["-1", "0", "00", "0501", "+501", "4294967295", "co", "5 01"] {
            assert_eq!(owner(wrong, 501), None);
        }
        assert_eq!(owner("", 501), Some(501));
        assert_eq!(owner(" 502 ", 501), Some(502));
        let mut sample = fixture(501);
        let parse =
            |v: &Value, exit, prior| decode(&serde_json::to_vec(v).unwrap(), exit, 501, prior);
        let initial = parse(&sample, 0, None).unwrap();
        let summary = lines(&initial, 502).join("\n");
        assert!(
            summary.contains("system|USB LAN|127.0.0.1:8080|300s")
                && summary.contains("devkey.test.build")
        );
        assert!(
            summary.contains("最多 10 次")
                && summary.contains("最多 3 轮")
                && summary.contains("仅目标用户")
        );
        for (key, replacement) in [
            ("uid", json!(502)),
            ("version", json!(2)),
            ("phoneId", json!("CANARY")),
            ("project", json!("spoof\nCANARY")),
            ("networkSha256", json!("none")),
            ("configSha256", json!("F".repeat(64))),
            ("mac", json!("mac")),
            (
                "targets",
                json!([{"kind":"http","service":"LAN","port":80}]),
            ),
            (
                "targets",
                json!([{"kind":"dns","service":"LAN"},{"kind":"dns","service":"Wi-Fi"}]),
            ),
        ] {
            let mut value = sample.clone();
            value["candidate"][key] = replacement;
            assert!(parse(&value, 0, None).is_none());
        }
        sample["observations"] = json!(["baseline", "baseline"]);
        assert!(parse(&sample, 0, None).is_none());
        assert!(parse(&sample, 1, Some(&initial)).is_none());
        assert!(parse(&sample, 0, Some(&initial)).is_some());
        sample["observations"] = json!(["active", "unknown"]);
        assert!(parse(&sample, 0, Some(&initial)).is_none());
        let report = parse(&sample, 1, Some(&initial)).unwrap();
        let messages = lines(&report, 501).join("\n");
        assert!(messages.contains("状态未知") && messages.contains("已处于测试状态"));
        sample["service"] = json!("network-only");
        assert!(parse(&sample, 1, Some(&initial)).is_none());
        sample["service"] = json!("devkey.test.build");
        sample["observations"] = json!(["unknown"]);
        assert!(parse(&sample, 1, Some(&initial)).is_none());
        sample["observations"] = json!(["baseline", "unknown"]);
        sample["candidate"]["targets"][0]["port"] = json!(9999);
        assert!(parse(&sample, 1, Some(&initial)).is_none());
        sample["observations"] = Value::Null;
        sample["candidate"]["targets"] = json!([]);
        sample["candidate"]["networkSha256"] = json!("none");
        assert!(lines(&parse(&sample, 0, None).unwrap(), 501).contains(&"未登记网络目标".into()));
    }

    #[component]
    fn Example() -> impl IntoElement {
        controls(
            signal(false),
            || {},
            |_, id, previous| {
                let mut value = fixture(id);
                if previous.is_some() {
                    value["observations"] = json!(["baseline", "baseline"]);
                }
                decode(&serde_json::to_vec(&value).unwrap(), 0, id, previous)
            },
        )
    }

    #[test]
    fn review_picker_separates_live_check_and_clears_on_edit_or_cancel() {
        let mut h =
            nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<
                Example,
            >()))
            .unwrap();
        let second = Duration::from_secs(1);
        h.wait_for(OPEN).unwrap();
        h.press(OPEN).unwrap();
        h.wait_for(PICK).unwrap();
        h.wait_for_gone(PROBE, second).unwrap();
        h.on_pick_paths(vec![PathBuf::from("/example")]).unwrap();
        h.press(PICK).unwrap();
        h.wait_for("离线比对完成，尚未读取真实网络设置。").unwrap();
        h.press(PROBE).unwrap();
        h.wait_for("只读快照 · 不验证网络可用性，不会切换或恢复设置。")
            .unwrap();
        h.type_text("text:目标 UID · 默认当前用户", "0").unwrap();
        h.wait_for_gone(PROBE, second).unwrap();
        h.press(PICK).unwrap();
        h.wait_for(INVALID).unwrap();
        h.clear("text:0").unwrap();
        h.on_pick_paths(vec![PathBuf::from("/example")]).unwrap();
        h.press(PICK).unwrap();
        h.wait_for(PROBE).unwrap();
        h.on_pick_paths(vec![]).unwrap();
        h.press(PICK).unwrap();
        h.wait_for(CANCEL).unwrap();
        h.wait_for_gone(PROBE, second).unwrap();
        h.press("收起并清空交接核验").unwrap();
        h.wait_for_gone(CANCEL, second).unwrap();
    }
}
