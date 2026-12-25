//! Ordinary-user preparation. This screen never invokes the system service,
//! accepts command text or copies a receipt into the installation checks.
use crate::{
    network_form::{Form, Receipt},
    services,
};
use nsh_base::{button, input, theme};
use nsh_core::{file_dialog::OpenDialog, prelude::*};
use std::{
    fs,
    io::Write,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

const OPEN: &str = "准备首次网络策略";
const REVIEW: &str = "核对手机和目标";
const CREATE: &str = "指纹一致，选择目录并生成";
const CANCEL: &str = "已取消选择，未生成文件。";
const FAILED: &str = "未能确认生成结果。检查所选目录的权限和已有文件、网络初始状态及应用版本。请勿交接未核实的文件。";
const INVALID: &str = "请至少填一项。服务名须以英文字母或数字开头，VPN 请填真实测试服务的 UUID。";
const HINTS: [&str; 5] = [
    "DNS · 自动获取的服务名",
    "HTTP · 代理服务名",
    "HTTPS · 代理服务名",
    "SOCKS · 代理服务名",
    "VPN · 测试服务 UUID",
];
const LABELS: [&str; 5] = ["DNS", "HTTP", "HTTPS", "SOCKS", "VPN"];

fn review(project: &str, keys: &str, services: [String; 5]) -> Result<Form, String> {
    let phone = services::ReviewedPhone::review(project, keys, None)?;
    let form = Form {
        version: 1,
        project: project.trim().into(),
        keys: keys.trim().into(),
        phone_id: phone.fingerprint().into(),
        services,
    };
    if !form.valid() {
        return Err(INVALID.into());
    }
    Ok(form)
}

fn summary(form: &Form, bytes: &[u8], uid: u32) -> Option<Vec<String>> {
    let result: Receipt = serde_json::from_slice(bytes).ok()?;
    let mac = uuid::Uuid::parse_str(&result.mac).ok()?;
    if uid == 0
        || result.uid != uid
        || result.version != 1
        || mac.get_version_num() != 4
        || mac.to_string() != result.mac
        || result.project != form.project
        || result.phone_id != form.phone_id
        || !form.matches(&result.targets)
        || !services::valid_digest(&result.config_sha256)
        || !services::valid_digest(&result.network_sha256)
    {
        return None;
    }
    let mut rows = vec![
        "已生成候选文件，尚未安装或授权。".into(),
        format!("所选目录下的 DevKey-{mac}"),
        format!("项目 {} · UID {uid} · 仅网络测试", form.project),
        format!("手机指纹 {}", form.phone_id),
    ];
    for t in result.targets {
        rows.push(format!("{} · {}", t.operation(), t.resource(false)));
    }
    rows.extend([
        "config.json · 候选 SHA-256".into(),
        result.config_sha256,
        "network.json · 候选 SHA-256".into(),
        result.network_sha256,
        "请独立审查 stage 内的原始文件，再核验同级的 DevKey.policy。交接包未经加密，请勿公开。"
            .into(),
    ]);
    Some(rows)
}

fn create(folder: &Path, form: &Form) -> Option<Vec<String>> {
    create_with(&services::helper().ok()?, folder, form)
}

fn create_with(helper: &Path, folder: &Path, form: &Form) -> Option<Vec<String>> {
    let uid = unsafe { libc::geteuid() };
    let meta = fs::symlink_metadata(folder).ok()?;
    if !folder.is_absolute()
        || !meta.is_dir()
        || uid == 0
        || uid != meta.uid()
        || meta.mode() & 0o022 != 0
    {
        return None;
    }
    let bytes = serde_json::to_vec(form).ok()?;
    let mut child = Command::new(helper)
        .arg("prepare-network")
        .current_dir(folder)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(&bytes).is_ok());
    let out = child.wait_with_output().ok()?;
    if !sent || !out.status.success() || out.stdout.len() > 16384 {
        return None;
    }
    summary(form, &out.stdout, uid)
}

pub(crate) fn panel(running: Signal<bool>, reset: impl Fn() + Copy + 'static) -> impl IntoElement {
    let open = signal(false);
    let project = signal(String::new());
    let keys = signal(String::new());
    let names: [Signal<String>; 5] = std::array::from_fn(|_| signal(String::new()));
    let checked = signal(None::<Form>);
    let report = signal(Vec::<String>::new());
    let note = signal(String::new());
    let current = move || review(&project.get(), &keys.get(), names.map(|v| v.get()));
    let clear = move || {
        checked.set(None);
        project.set(String::new());
        keys.set(String::new());
        for v in names {
            v.set(String::new());
        }
        report.set(Vec::new());
        note.set(String::new());
    };
    let (tx, rx) = mpsc::channel::<Option<Vec<String>>>();
    set_interval(Duration::from_millis(120), move || {
        if let Ok(result) = rx.try_recv() {
            running.set(false);
            checked.set(None);
            match result {
                Some(rows) => {
                    clear();
                    report.set(rows);
                }
                None => note.set(FAILED.into()),
            }
        }
    });
    let field = move |state: Signal<String>, hint: &'static str| {
        input()
            .value(move || state.get())
            .placeholder(hint)
            .on_change(move |s: &str| {
                if !running.get() {
                    checked.set(None);
                    report.set(Vec::new());
                    note.set(String::new());
                    state.set(s.to_owned());
                }
            })
            .px_3()
            .py_2()
            .rounded(px(8.))
            .border_1()
            .border_color(move || theme().input)
            .text_color(move || theme().foreground)
    };
    let save = move || {
        if running.get() {
            return;
        }
        let Some(form) = checked.get().filter(|v| current().as_ref() == Ok(v)) else {
            return;
        };
        reset();
        running.set(true);
        let tx = tx.clone();
        spawn(async move {
            let picker = OpenDialog::folders()
                .multiple(false)
                .title("选择自己的本机目录，读取所选网络设置并创建私有子目录")
                .button_label("生成候选文件");
            match pick_paths(picker).await {
                Ok(Some(paths)) if paths.len() == 1 => {
                    note.set("正在核对网络设置并生成候选文件…".into());
                    let reply = tx.clone();
                    if std::thread::Builder::new()
                        .spawn(move || {
                            let _ = reply.send(create(&paths[0], &form));
                        })
                        .is_err()
                    {
                        let _ = tx.send(None);
                    }
                }
                Ok(None) => {
                    checked.set(None);
                    note.set(CANCEL.into());
                    running.set(false);
                }
                _ => {
                    let _ = tx.send(None);
                }
            }
        });
    };
    let toggle = button()
        .p_3()
        .rounded(px(10.))
        .bg(move || theme().secondary)
        .on_press(move || {
            if !running.get() {
                reset();
                clear();
                open.set(!open.get());
            }
        })
        .child(text(move || {
            if open.get() {
                "收起并清空网络策略表单"
            } else {
                OPEN
            }
        }));
    let check = move || {
        if running.get() {
            return;
        }
        reset();
        report.set(Vec::new());
        checked.set(None);
        match current() {
            Ok(v) => {
                checked.set(Some(v));
                note.set(String::new());
            }
            Err(msg) => note.set(msg),
        }
    };
    let confirmation = move || {
        let mut rows = view().gap_2();
        if let Some(form) = checked.get() {
            rows = rows
                .child(text(format!(
                    "项目 {} · 请逐段核对 iPhone 指纹",
                    form.project
                )))
                .child(text(form.phone_id).text_size(px(17.)));
            for (label, value) in LABELS.into_iter().zip(form.services) {
                if !value.is_empty() {
                    rows = rows.child(text(format!("{label} · {value}")));
                }
            }
        }
        let submit = button()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().primary)
            .on_press(save.clone())
            .child(text(CREATE).text_color(move || theme().primary_foreground));
        rows.child(text(
            "下一步读取上述真实设置，在所选目录新建候选文件和交接包。不会安装或更改网络。",
        ))
        .child(view().flex_row().child(submit))
    };
    let inputs = move || {
        let mut fields = view().gap_2()
            .child(text("仅供首次安装 · 不适用于升级或换机").text_size(px(17.)))
            .child(field(project, "首次安装 · 项目名"))
            .child(field(keys, "首次安装 · 粘贴 iPhone 配对公钥"))
            .child(text("只填需要的项。服务名如 Wi-Fi。代理须已关闭、无认证且预置为 127.0.0.1。请勿选择维持远程访问的 VPN。"));
        for ((v, hint), label) in names.into_iter().zip(HINTS).zip(LABELS) {
            fields = fields.child(
                view()
                    .gap_1()
                    .child(text(label).text_color(move || theme().muted_foreground))
                    .child(field(v, hint)),
            );
        }
        let check_button = button()
            .p_3()
            .bg(move || theme().secondary)
            .rounded(px(10.))
            .on_press(check)
            .child(text(REVIEW));
        fields
            .child(view().flex_row().child(check_button))
            .child(when(
                move || checked.with(Option::is_some),
                confirmation.clone(),
            ))
            .child(text(move || note.get()))
            .child(when(
                move || !report.get().is_empty(),
                move || {
                    let mut rows = view().gap_2();
                    for line in report.get() {
                        rows = rows.child(text(line));
                    }
                    rows
                },
            ))
    };
    view()
        .gap_2()
        .child(view().flex_row().child(toggle))
        .child(when(move || open.get(), inputs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use p256::ecdsa::SigningKey;
    use serde_json::{Value, json};

    fn keys() -> String {
        let key = |i| {
            STANDARD.encode(
                SigningKey::from_slice(&[i; 32])
                    .unwrap()
                    .verifying_key()
                    .to_encoded_point(false),
            )
        };
        format!("{}.{}", key(1), key(2))
    }

    #[test]
    fn network_form_binds_the_exact_phone_project_and_selected_services() {
        let form = review(
            "Example",
            &keys(),
            [
                "Wi-Fi".into(),
                "".into(),
                "USB LAN".into(),
                "".into(),
                "".into(),
            ],
        )
        .unwrap();
        let receipt = json!({"version":1,"uid":501,"mac":uuid::Uuid::new_v4().to_string(),
          "phoneId":form.phone_id,"project":form.project,"configSha256":"a".repeat(64),"networkSha256":"b".repeat(64),
          "targets":[{"kind":"dns","service":"Wi-Fi"},{"kind":"https","service":"USB LAN","port":8080}]});
        let parse = |value: &Value| summary(&form, &serde_json::to_vec(value).unwrap(), 501);
        let lines = parse(&receipt).unwrap().join("\n");
        assert!(
            lines.contains("system|USB LAN|127.0.0.1:8080|300s") && lines.contains(&form.phone_id)
        );
        assert!(!lines.contains(&keys()));
        for (key, val) in [
            ("version", json!(2)),
            ("uid", json!(502)),
            ("mac", json!("CANARY")),
            ("phoneId", json!("other")),
            ("project", json!("other")),
            ("configSha256", json!("A".repeat(64))),
            ("networkSha256", json!("none")),
            ("installed", json!(true)),
            ("targets", json!([])),
            (
                "targets",
                json!([{"kind":"dns","service":"Wi-Fi"},{"kind":"http","service":"USB LAN","port":8080}]),
            ),
            (
                "targets",
                json!([{"kind":"dns","service":"LAN"},{"kind":"https","service":"USB LAN","port":8080}]),
            ),
            (
                "targets",
                json!([{"kind":"dns","service":"Wi-Fi"},{"kind":"https","service":"USB LAN","port":80}]),
            ),
        ] {
            let mut wrong = receipt.clone();
            wrong[key] = val;
            assert!(parse(&wrong).is_none());
        }
    }

    #[test]
    fn network_form_requires_current_review_and_cancels_before_generation() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<crate::App>(),
        ))
        .unwrap();
        let gone = Duration::from_secs(1);
        h.wait_for("接入设置").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for("首次配对").unwrap();
        h.wait_for_gone(OPEN, gone).unwrap();
        h.press("切到系统服务").unwrap();
        h.press("接入设置").unwrap();
        h.wait_for(OPEN).unwrap();
        h.press(OPEN).unwrap();
        h.type_text("text:首次安装 · 项目名", "demo").unwrap();
        h.paste(
            "text:首次安装 · 粘贴 iPhone 配对公钥",
            &nsh_core::PasteEvent::new(keys()),
        )
        .unwrap();
        h.press(REVIEW).unwrap();
        h.wait_for(INVALID).unwrap();
        h.type_text("text:HTTPS · 代理服务名", "Wi-Fi").unwrap();
        h.wait_for_gone(CREATE, gone).unwrap();
        h.press(REVIEW).unwrap();
        h.wait_for("HTTPS · Wi-Fi").unwrap();
        h.wait_for("df1f571b-87feb2d0-fd444d1c-52c705de").unwrap();
        h.wait_for(CREATE).unwrap();
        h.type_text("text:demo", "2").unwrap();
        h.wait_for_gone(CREATE, gone).unwrap();
        h.press(REVIEW).unwrap();
        h.wait_for("项目 demo2 · 请逐段核对 iPhone 指纹").unwrap();
        h.on_pick_paths(vec![]).unwrap();
        h.press(CREATE).unwrap();
        h.wait_for(CANCEL).unwrap();
        h.wait_for_gone(CREATE, gone).unwrap();
        h.press(REVIEW).unwrap();
        h.wait_for(CREATE).unwrap();
        h.press("收起并清空网络策略表单").unwrap();
        h.wait_for_gone(CREATE, gone).unwrap();
        h.press(OPEN).unwrap();
        h.wait_for("首次安装 · 粘贴 iPhone 配对公钥").unwrap();
        h.wait_for_gone("HTTPS · Wi-Fi", gone).unwrap();
    }

    #[test]
    #[ignore = "requires the archived app helper and a disposable hosted Mac"]
    fn archived_helper_prepares_and_verifies_network_form() {
        use std::os::unix::fs::DirBuilderExt;
        assert_eq!(std::env::consts::OS, "macos");
        assert_eq!(std::env::var("DEVKEY_CI_HOST").unwrap(), "github-hosted");
        let helper = std::path::PathBuf::from(std::env::var_os("DEVKEY_TEST_HELPER").unwrap());
        assert!(helper.is_absolute() && helper.ends_with("DevKey.app/Contents/Helpers/devkey"));
        let folder = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::DirBuilder::new().mode(0o700).create(&folder).unwrap();
        let dns_form = |name: &str| {
            review(
                "Demo",
                &keys(),
                [
                    name.into(),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ],
            )
            .unwrap()
        };
        let absent = format!("DevKey-{}", uuid::Uuid::new_v4());
        assert!(create_with(&helper, &folder, &dns_form(&absent)).is_none());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let automatic = |name: &str| {
            let out = Command::new("/usr/sbin/networksetup")
                .args(["-getdnsservers", name])
                .env_clear()
                .env("LC_ALL", "C")
                .output()
                .unwrap();
            out.status.success()
                && String::from_utf8_lossy(&out.stdout).trim()
                    == format!("There aren't any DNS Servers set on {name}.")
        };
        let Some(service) = ["Ethernet", "Wi-Fi", "Thunderbolt Bridge"]
            .into_iter()
            .find(|s| automatic(s))
        else {
            fs::remove_dir(&folder).unwrap();
            println!("No automatic DNS service available. Live form success case skipped.");
            return;
        };
        let form = dns_form(service);
        let rows = create_with(&helper, &folder, &form).unwrap();
        let dirs: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(dirs.len(), 1);
        let dest = dirs[0].path();
        assert_eq!(fs::metadata(&dest).unwrap().mode() & 0o7777, 0o700);
        let check = Command::new(&helper)
            .arg("review-policy")
            .env_clear()
            .current_dir(dest.join("stage"))
            .output()
            .unwrap();
        assert!(check.status.success() && check.stderr.is_empty());
        let report: Value = serde_json::from_slice(&check.stdout).unwrap();
        assert!(dest.ends_with(format!("DevKey-{}", report["mac"].as_str().unwrap())));
        assert_eq!(report["phoneId"], form.phone_id);
        assert_eq!(report["capabilities"].as_array().unwrap().len(), 1);
        assert_eq!(
            report["capabilities"][0]["resource"],
            format!("system|{service}|127.0.0.1|300s")
        );
        let digest = |key: &str| report["sha256"][key].as_str().unwrap().to_owned();
        let config = digest("config.json");
        let network = digest("network.json");
        assert!(rows.contains(&config) && rows.contains(&network));
        let verify = Command::new(&helper)
            .args([
                "verify-policy",
                &report["uid"].to_string(),
                &config,
                &network,
            ])
            .current_dir("/")
            .env_clear()
            .stdin(fs::File::open(dest.join("DevKey.policy")).unwrap())
            .output()
            .unwrap();
        assert!(verify.status.success() && verify.stderr.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&verify.stdout).unwrap(),
            report
        );
        let uid = unsafe { libc::geteuid() };
        let offline = crate::handoff::read(&helper, &dest, uid, None).unwrap();
        assert!(offline.observations.is_none());
        assert_eq!(offline.candidate.network_sha256, network);
        assert_eq!(offline.candidate.config_sha256, config);
        let live = crate::handoff::read(&helper, &dest, uid, Some(&offline)).unwrap();
        assert!(matches!(
            live.observations.as_deref(),
            Some([crate::network_form::NetworkState::Baseline])
        ));
        assert!(automatic(service));
        let network_file = dest.join("stage/network.json");
        let mut data = fs::read(&network_file).unwrap();
        data.push(b' ');
        fs::write(network_file, data).unwrap();
        assert!(crate::handoff::read(&helper, &dest, uid, None).is_none());
        assert!(crate::handoff::read(&helper, &dest, uid, Some(&offline)).is_none());
        println!(
            "Verified archived handoff review, explicit automatic DNS recheck and refusal after stage drift."
        );
        fs::remove_dir_all(&folder).unwrap();
        println!(
            "Verified desktop form with archived helper, automatic DNS, staged policy and private handoff."
        );
    }
}
