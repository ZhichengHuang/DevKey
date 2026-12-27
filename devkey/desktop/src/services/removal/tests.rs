use super::*;
use serde_json::json;
use std::{
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt, symlink},
        net::UnixListener,
    },
    process::{Child, Command, Stdio},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = PathBuf::from(format!("/tmp/dk-off-{}-{nonce}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
    fn socket(&self) -> PathBuf {
        self.0.join("control.sock")
    }
    fn journal(&self) -> PathBuf {
        self.0.join("pending-network.json")
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stopped(system: bool) -> Value {
    json!({"result":{"service":if system {"network-only"} else {"preview"},
        "stopped":true, "phoneRevoked":false,"revocationSaved":false,
        "pausedEnvironments":[],"grants":[],"pendingNetwork":null,"recoveryRequired":false}})
}

fn receive(peer: &mut BufReader<UnixStream>, kind: &str) {
    let mut line = String::new();
    peer.read_line(&mut line).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"kind":kind})
    );
}

fn server(lab: &Lab, system: bool, last: Option<Vec<u8>>) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(lab.socket()).unwrap();
    thread::spawn(move || {
        let mut peer = BufReader::new(listener.accept().unwrap().0);
        peer.get_ref()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        receive(&mut peer, "stop");
        writeln!(peer.get_mut(), "{}", stopped(system)).unwrap();
        if let Some(bytes) = last {
            receive(&mut peer, "status");
            let _ = peer.get_mut().write_all(&bytes);
        }
    })
}

#[test]
fn removal_checks_original_session_and_requires_a_complete_fresh_receipt() {
    for system in [false, true] {
        let valid = stopped(system);
        let mut bad = vec![
            format!("{valid}").into_bytes(),
            format!("{}\n", stopped(!system)).into_bytes(),
            format!("{}\n", json!({"result":valid["result"],"error":"PRIVATE"})).into_bytes(),
            vec![b'x'; LIMIT as usize + 1],
            b"PRIVATE\n".to_vec(),
        ];
        for (field, value) in [
            ("stopped", json!(false)),
            ("grants", json!([{"state":"active"}])),
            ("recoveryRequired", json!(true)),
            ("pendingNetwork", json!({"target":"PRIVATE"})),
            ("phoneRevoked", json!(true)),
            (
                "pausedEnvironments",
                json!([{"environment":"PRIVATE","saved":false}]),
            ),
        ] {
            let mut changed = valid.clone();
            changed["result"][field] = value;
            bad.push(format!("{changed}\n").into_bytes());
        }
        for (ok, bytes) in [(true, format!("{valid}\n").into_bytes())]
            .into_iter()
            .chain(bad.into_iter().map(|v| (false, v)))
        {
            let lab = Lab::new();
            let child = server(&lab, system, Some(bytes));
            let finish = prepare(lab.0.clone(), system, State::Enabled).unwrap();
            let result = finish();
            child.join().unwrap();
            assert_eq!(result.is_ok(), ok);
            if let Err(reason) = result {
                assert!(!reason.contains("PRIVATE"));
            }
        }
    }
}

#[test]
fn removal_cannot_reconnect_or_ignore_late_recovery_records() {
    for mode in ["disconnect", "replace", "journal", "link", "early"] {
        let lab = Lab::new();
        let last = matches!(mode, "journal" | "link")
            .then(|| format!("{}\n", stopped(false)).into_bytes());
        let child = server(&lab, false, last);
        if mode == "early" {
            fs::write(lab.journal(), b"PRIVATE").unwrap();
            assert!(prepare(lab.0.clone(), false, State::Enabled).is_err());
            child.join().unwrap();
            assert_eq!(fs::read(lab.journal()).unwrap(), b"PRIVATE");
            continue;
        }
        let finish = prepare(lab.0.clone(), false, State::Enabled).unwrap();
        let mut replacement = None;
        match mode {
            "replace" => {
                fs::rename(lab.socket(), lab.0.join("old")).unwrap();
                replacement = Some(UnixListener::bind(lab.socket()).unwrap());
            }
            "journal" => fs::write(lab.journal(), b"PRIVATE").unwrap(),
            "link" => symlink("missing", lab.journal()).unwrap(),
            _ => (),
        }
        let reason = finish().unwrap_err();
        assert!(!reason.contains("PRIVATE"));
        child.join().unwrap();
        if let Some(other) = replacement {
            other.set_nonblocking(true).unwrap();
            assert_eq!(
                other.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
        if mode == "journal" {
            assert_eq!(fs::read(lab.journal()).unwrap(), b"PRIVATE");
        }
        if mode == "link" {
            assert!(lab.journal().is_symlink());
        }
    }
}

#[test]
fn pending_registration_requires_absence_before_and_after_bridge_removal() {
    let lab = Lab::new();
    let prepare_pending = || prepare(lab.0.clone(), true, State::Approval);
    assert!(prepare(lab.0.clone(), true, State::Enabled).is_err());
    let pending = prepare_pending().unwrap();
    pending().unwrap();
    let finish = prepare_pending().unwrap();
    let listener = UnixListener::bind(lab.socket()).unwrap();
    assert!(finish().is_err());
    drop(listener);
    assert!(prepare_pending().is_err());
    fs::remove_file(lab.socket()).unwrap();
    let finish = prepare_pending().unwrap();
    symlink("missing", lab.journal()).unwrap();
    assert!(finish().is_err());
    assert!(prepare_pending().is_err());
}

struct Preview(Child);
impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[path = "../../../../tests/support/mod.rs"]
mod support;

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey_protocol::{Scope, receipt};
use p256::{ecdsa::SigningKey, elliptic_curve::rand_core::OsRng};
use std::process::ChildStdout;

impl Lab {
    fn command(&self) -> Command {
        let helper = PathBuf::from(std::env::var_os("DEVKEY_TEST_REMOVAL_HELPER").unwrap());
        assert!(helper.is_absolute() && helper.is_file());
        let mut cmd = Command::new(helper);
        cmd.env_clear()
            .env("HOME", &self.0)
            .env("DEVKEY_HOME", &self.0)
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        cmd
    }

    fn init(&self) -> (SigningKey, SigningKey) {
        let reader = SigningKey::random(&mut OsRng);
        let approver = SigningKey::random(&mut OsRng);
        let public =
            |k: &SigningKey| B64.encode(k.verifying_key().to_encoded_point(false).as_bytes());
        let keys = format!("{}.{}", public(&reader), public(&approver));
        assert!(
            self.command()
                .args(["init", "LocalPreview", &keys])
                .status()
                .unwrap()
                .success()
        );
        (reader, approver)
    }

    fn status(&self) -> Option<Value> {
        crate::request_at(&self.0, json!({"kind":"status"}))
    }

    fn launch(&self) -> Preview {
        let mut preview = Preview(self.command().arg("serve").spawn().unwrap());
        for _ in 0..250 {
            assert!(preview.0.try_wait().unwrap().is_none());
            if let Some(reply) = self.status() {
                assert_eq!(reply["stopped"], false);
                assert_eq!(reply["service"], "preview");
                return preview;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("preview did not respond");
    }

    fn pipe(&self, args: &[&str]) -> (Preview, BufReader<ChildStdout>) {
        let mut child = Preview(
            self.command()
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let output = BufReader::new(child.0.stdout.take().unwrap());
        (child, output)
    }
}

#[test]
#[ignore = "requires the freshly built, unprivileged preview helper"]
fn removal_enrollment_matches_the_running_preview_before_and_after_replacement() {
    use crate::services::{Output, ReviewedPhone};
    let lab = Lab::new();
    let public = || {
        let k = SigningKey::random(&mut OsRng);
        B64.encode(k.verifying_key().to_encoded_point(false).as_bytes())
    };
    let apply = |phone: ReviewedPhone| {
        let mut cmd = lab.command();
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        phone.run(cmd)
    };
    let keys = format!("{}.{}", public(), public());
    let init = ReviewedPhone::review("Demo", &keys, None).unwrap();
    let old = init.fingerprint().to_owned();
    assert!(!lab.0.join("config.json").exists());
    assert!(matches!(apply(init.clone()), Ok(Output::Message(_))));
    assert!(apply(init).is_err());
    let first = lab.launch();
    let before = lab.status().unwrap();
    assert_eq!(before["phoneId"], old);
    let new_keys = format!("{}.{}", public(), public());
    let replace = ReviewedPhone::review("", &new_keys, Some(&old)).unwrap();
    let new = replace.fingerprint().to_owned();
    drop(first);
    assert!(apply(replace.clone()).is_err());
    let first = lab.launch();
    assert!(
        lab.command()
            .args(["revoke-phone", &old])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(lab.status().unwrap()["revocationSaved"], true);
    assert!(apply(replace.clone()).is_err());
    drop(first);
    assert!(matches!(apply(replace),Ok(Output::Phone(id,_)) if id == new));
    let _second = lab.launch();
    let after = lab.status().unwrap();
    assert_eq!(after["phoneId"], new);
    assert_eq!(after["project"], "Demo");
    assert_eq!(after["phoneRevoked"], false);
    assert_ne!(before["mac"], after["mac"]);
}

#[test]
#[ignore = "requires the freshly built, unprivileged preview helper"]
fn removal_survives_real_preview_restart_without_stopping_the_new_process() {
    let lab = Lab::new();
    lab.init();
    let first = lab.launch();
    let check = || prepare(lab.0.clone(), false, State::Enabled).unwrap();
    let old = check();
    assert_eq!(lab.status().unwrap()["stopped"], true);
    drop(first);
    let _next = lab.launch();
    assert!(old().is_err());
    assert_eq!(lab.status().unwrap()["stopped"], false);
    let fresh = check();
    fresh().unwrap();
    assert_eq!(lab.status().unwrap()["stopped"], true);
}

/// Keep an actual MCP connection open until after desktop shutdown. Dropping
/// this process early would itself restore the mock network and mask failure.
struct Mcp {
    child: Preview,
    output: BufReader<ChildStdout>,
}
impl Mcp {
    fn call(&mut self, id: u32, name: &str, arguments: Value, deny: bool) -> Value {
        let message = json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":arguments}});
        writeln!(self.child.0.stdin.as_mut().unwrap(), "{message}").unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        let result = &reply["result"];
        assert_eq!(result["isError"], deny);
        if deny {
            assert!(result.get("structuredContent").is_none());
            Value::Null
        } else {
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
        }
    }
}

#[test]
#[ignore = "requires the freshly built, unprivileged preview helper"]
fn removal_restores_active_preview_and_confirms_revocation_over_the_encrypted_bridge() {
    for operation in [
        "network.dns",
        "network.http",
        "network.https",
        "network.socks",
        "network.vpn",
    ] {
        exercise_stop(operation, End::Stop);
        exercise_stop(operation, End::FailedStop);
        exercise_stop(operation, End::Disconnect);
    }
}

enum End {
    Stop,
    FailedStop,
    Disconnect,
}

fn exercise_stop(operation: &str, end: End) {
    let block_cleanup = matches!(end, End::FailedStop);
    let lab = Lab::new();
    let (reader, approver) = lab.init();
    assert!(
        lab.command()
            .arg("preview-network-examples")
            .status()
            .unwrap()
            .success()
    );
    let _authority = lab.launch();
    let (bridge, mut output) = lab.pipe(&["bridge", "0"]);
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    let addr: std::net::SocketAddr = line.trim().parse().unwrap();
    assert!(addr.ip().is_loopback());
    let pairing = crate::request_at(&lab.0, json!({"kind":"pairing"})).unwrap();
    let (mac, pin) = pairing.as_str().unwrap().split_once('.').unwrap();
    let (client, output) = lab.pipe(&["mcp"]);
    let mut mcp = Mcp {
        child: client,
        output,
    };
    let task = mcp.call(
        1,
        "mac_request_network",
        json!({"operation":operation,"reason":"Preview maintenance test"}),
        false,
    );
    let scope: Scope = serde_json::from_value(task["scope"].clone()).unwrap();
    assert_eq!(scope.mac, mac);
    assert_eq!(scope.operation, operation);
    let post = |packet: &Value| support::encrypted(pin, addr, packet, 200);
    let decision = support::signed(&approver, "once", &scope.id, &scope.message("once"));
    let digest = receipt::digest(&serde_json::from_value(decision.clone()).unwrap());
    let verify = |state: &str, recovery: &str, stopped: bool| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let id = format!("{now}:{}:{digest}", uuid::Uuid::new_v4());
        let reply = post(&support::signed(
            &reader,
            receipt::NETWORK_QUERY,
            &id,
            &receipt::network_message(mac, &id),
        ));
        assert_eq!(reply["preview"], true);
        assert_eq!(reply["decision"]["id"], scope.id);
        assert_eq!(reply["decision"]["mac"], mac);
        assert_eq!(reply["decision"]["digest"], digest);
        assert_eq!(reply["decision"]["state"], state);
        assert_eq!(reply["decision"]["stopped"], stopped);
        assert_eq!(
            reply["decision"]["recoveryRequired"],
            recovery == "needsRecovery"
        );
        assert_eq!(reply["progress"], json!({"attempt":1,"recovery":recovery}));
    };
    assert_eq!(post(&decision)["state"], "active");
    let applied = mcp.call(
        2,
        "mac_perform",
        json!({"id":scope.id,"callId":"apply"}),
        false,
    );
    assert_eq!(applied["preview"], true);
    assert_eq!(applied["state"], "applied");
    assert!(lab.journal().is_file());
    verify("applied", "pending", false);
    use crate::services::{Lookup, readback};
    let active = mcp.call(30, "mac_current_task", json!({}), false);
    assert_eq!(active["networkConfirmed"], true);
    let round = active["roundCheck"].as_str().unwrap();
    let query = Lookup::new(false, &scope.id, &scope.check_code()).unwrap();
    let check = |op: &str, pin: &str| {
        readback::run(&query.clone().for_round(op, pin).unwrap(), lab.command())
    };
    let readback = || {
        let normal =
            readback::run(&query, lab.command()).expect("desktop must parse helper output");
        let bound = check(operation, round).expect("desktop must verify final round");
        let marker = "已匹配最后一轮 · 第 1 次尝试";
        assert!(bound.contains(marker) && !bound.contains(round));
        assert_eq!(bound.replace(marker, "尝试次数 1"), normal);
        normal
    };
    let live = readback();
    assert!(live.contains("测试中") && live.contains("模拟恢复未确认"));
    if matches!(end, End::Disconnect) {
        drop(mcp);
        // The authority sees EOF independently. Wait for the pending
        // journal to clear before taking a single fresh local observation.
        for _ in 0..250 {
            if !lab.journal().try_exists().unwrap() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(maintenance::absent(&lab.0, "pending-network.json"));
        let done = readback();
        assert!(done.contains("已确认模拟恢复") && done.contains("已记录恢复"));
        assert!(!done.contains(&scope.id) && !done.contains(&scope.check_code()));
        let audit = fs::read_to_string(lab.0.join("audit.jsonl")).unwrap();
        assert_eq!(audit.matches("network_restored").count(), 1);
        let other = if operation == "network.dns" {
            "network.vpn"
        } else {
            "network.dns"
        };
        assert!(check(other, round).is_err());
        assert!(check(operation, &format!("nr1-{}", uuid::Uuid::new_v4())).is_err());
        println!("Verified private round recovery for {operation} after MCP disconnect.");
        println!("Verified desktop recovery readback for {operation} after MCP disconnect.");
        return;
    }
    if block_cleanup {
        // Only the synthetic private directory changes mode. Keep the
        // exact journal in place, and let the regular user retry stop.
        let baseline = fs::read(lab.journal()).unwrap();
        fs::set_permissions(&lab.0, fs::Permissions::from_mode(0o500)).unwrap();
        let blocked = prepare(lab.0.clone(), false, State::Enabled);
        let cli = lab
            .command()
            .arg("stop")
            .stdout(Stdio::piped())
            .output()
            .unwrap();
        fs::set_permissions(&lab.0, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(blocked,Err(reason) if reason.contains("网络恢复未完成")));
        assert_eq!(cli.status.code(), Some(1));
        let state: Value = serde_json::from_slice(&cli.stdout).unwrap();
        assert_eq!(state["stopped"], true);
        assert_eq!(state["recoveryRequired"], true);
        assert_eq!(state["recoveryVerifyOnly"], true);
        assert_eq!(state["recoveryVerifyRecorded"], false);
        assert!(!state["pendingNetwork"].is_null());
        verify("revoked", "needsRecovery", true);
        let blocked = readback();
        assert!(blocked.contains("尚待恢复") && blocked.contains("模拟恢复未确认"));
        let snapshot = lab.status().unwrap();
        assert_eq!(snapshot["recoveryRequired"], true);
        let hint = crate::describe(false, Some(snapshot)).1;
        assert!(hint.contains("无需调整 Mac 网络"));
        assert!(
            hint.contains(
                &operation
                    .trim_start_matches("network.")
                    .to_ascii_uppercase()
            )
        );
        assert_eq!(fs::read(lab.journal()).unwrap(), baseline);
        mcp.call(
            3,
            "mac_perform",
            json!({"id":scope.id,"callId":"blocked"}),
            true,
        );
        verify("revoked", "needsRecovery", true);
        assert_eq!(fs::read(lab.journal()).unwrap(), baseline);
    }
    if block_cleanup {
        let cli = lab
            .command()
            .arg("stop")
            .stdout(Stdio::piped())
            .output()
            .unwrap();
        assert!(cli.status.success());
        let state: Value = serde_json::from_slice(&cli.stdout).unwrap();
        assert_eq!(state["recoveryRequired"], false);
        assert_eq!(state["pendingNetwork"], Value::Null);
        assert_eq!(state["recoveryVerifyOnly"], false);
        assert_eq!(state.get("recoveryVerifyRecorded"), Some(&Value::Null));
        println!("Verified CLI stop failure and successful retry for {operation}.");
    }
    let recheck = prepare(lab.0.clone(), false, State::Enabled).unwrap();
    assert!(maintenance::absent(&lab.0, "pending-network.json"));
    verify("revoked", "restored", true);
    let stopped = readback();
    assert!(stopped.contains("已紧急停止") && stopped.contains("模拟恢复未确认"));
    drop(bridge);
    recheck().unwrap();
    mcp.call(
        4,
        "mac_perform",
        json!({"id":scope.id,"callId":"again"}),
        true,
    );
    assert!(maintenance::absent(&lab.0, "pending-network.json"));
    let audit = fs::read_to_string(lab.0.join("audit.jsonl")).unwrap();
    assert_eq!(audit.matches("network_restored").count(), 1);
    assert_eq!(
        audit.matches("recovery_required").count(),
        if block_cleanup { 2 } else { 0 }
    );
    let mode = if block_cleanup {
        "explicit retry"
    } else {
        "normal"
    };
    println!(
        "Verified preview stop for {operation} ({mode}), signed recovery lookup and MCP refusal."
    );
}

#[test]
#[ignore = "requires the freshly built, unprivileged preview helper"]
fn removal_of_bound_profile_invalidates_desktop_script_plans() {
    use crate::scripts::{Check, inspect_with};
    let lab = Lab::new();
    lab.init();
    assert!(
        lab.command()
            .arg("preview-network-examples")
            .status()
            .unwrap()
            .success()
    );
    let _service = lab.launch();
    let config = lab
        .command()
        .arg("codex-config")
        .stdout(Stdio::piped())
        .output()
        .unwrap();
    assert!(config.status.success());
    let dir = lab.0.join(".codex");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let profile = dir.join("config.toml");
    fs::write(&profile, &config.stdout).unwrap();
    fs::set_permissions(&profile, fs::Permissions::from_mode(0o600)).unwrap();
    let path = lab.0.join("CANARY.sh");
    // Exercise both pipe directions with a large gap before the first finding.
    let script = format!(
        "{}{}{}",
        "\n".repeat(160000),
        "sudo networksetup -setsecurewebproxystate Wi-Fi on # CANARY\n".repeat(4),
        "networksetup -setsecurewebproxystate Wi-Fi off\n\
         sudo networksetup -setdnsservers Ethernet 127.0.0.1\n\
         sudo CANARY\n\
         scutil --nc start 00000000-0000-4000-8000-000000000001\n\
         networksetup -setdnsservers Wi-Fi Empty\n\
         codesign --sign CANARY\n"
    );
    fs::write(&path, &script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let audit = || fs::read(lab.0.join("audit.jsonl")).unwrap_or_default();
    let before = audit();
    let check = |kind| inspect_with(&path, kind, false, || Some(lab.command())).join("\n");
    for kind in [Check::Targets, Check::Network] {
        let report = check(kind);
        for expected in [
            "预览 · 对照到 2 组候选操作",
            "network.https · 首见第 160001 行 · 候选 4 行 · 恢复 1 行",
            "候选行数超过单次批准上限",
            "仅服务名匹配",
            "每次批准最多 3 次",
            "第 160006 行 · network.dns · 候选操作 · 目标不匹配",
            "第 160007 行 · 直接使用 sudo",
            "第 160008 行 · network.vpn · 候选操作 · 目标匹配",
            "第 160010 行 · 核对签名身份",
        ] {
            assert!(report.contains(expected), "missing {expected}");
        }
        assert_eq!(
            report.matches("模拟检查符合").count(),
            if kind == Check::Network { 2 } else { 0 }
        );
        assert_eq!(
            report.matches("尚未核对网络基线").count(),
            if kind == Check::Targets { 2 } else { 0 }
        );
        for private in [
            "CANARY",
            "Wi-Fi",
            "Ethernet",
            "00000000-",
            "LocalPreview",
            "/tmp/",
        ] {
            assert!(!report.contains(private));
        }
    }
    assert_eq!(fs::read(&profile).unwrap(), config.stdout);
    fs::remove_file(profile).unwrap();
    assert!(check(Check::Network).starts_with("无法核对已登记目标"));
    assert_eq!(fs::read_to_string(path).unwrap(), script);
    assert_eq!(audit(), before);
    let status = lab.status().unwrap();
    assert_eq!(status["grants"], json!([]));
    assert_eq!(status["pendingNetwork"], Value::Null);
    println!(
        "Verified desktop script plans with an isolated bound preview and after profile removal."
    );
}
