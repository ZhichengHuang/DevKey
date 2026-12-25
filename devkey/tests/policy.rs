//! Staged system policies, always under the test user. No system installation.
use base64::{Engine, engine::general_purpose::STANDARD};
use devkey::{
    Config, Handler, Manager,
    network::{Controller, Preview},
    now, random,
};
use p256::ecdsa::SigningKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::PathBuf,
    process::{Command, Output},
};

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Stage {
    fn new() -> Self {
        let path = std::env::temp_dir().join(random());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, data: &[u8]) {
        let path = self.0.join(name);
        fs::write(&path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn run(&self) -> Output {
        Command::new(
            std::env::var_os("DEVKEY_TEST_HELPER")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into()),
        )
        .env_clear()
        .current_dir(&self.0)
        .arg("review-policy")
        .output()
        .unwrap()
    }
    fn reject(&self) {
        let out = self.run();
        assert!(!out.status.success() && out.stdout.is_empty());
        let message = String::from_utf8(out.stderr).unwrap();
        assert!(
            !message.is_empty() && !message.contains("CANARY") && !message.contains("panicked")
        );
    }
    fn report(&self, c: &Config) -> Value {
        let data = serde_json::to_vec(c).unwrap();
        self.write("config.json", &data);
        let out = self.run();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains(&c.reader) && !text.contains(&c.approver));
        let report: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(report["scope"], "systemCandidate");
        assert_eq!(report["offline"], true);
        assert_eq!(report["uid"], c.uid);
        assert_eq!(report["project"], c.project);
        assert_eq!(report["mac"], c.mac);
        assert_eq!(
            report["phoneId"],
            devkey_protocol::phone_keys(&c.reader, &c.approver)
                .unwrap()
                .1
        );
        assert_eq!(
            report["sha256"]["config.json"],
            format!("{:x}", Sha256::digest(&data))
        );
        assert_eq!(fs::read(self.0.join("config.json")).unwrap(), data);
        report
    }
}
fn system() -> Config {
    let key = || {
        STANDARD.encode(
            SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng)
                .verifying_key()
                .to_encoded_point(false)
                .as_bytes(),
        )
    };
    Config {
        mac: random(),
        project: "Example".into(),
        uid: unsafe { libc::geteuid() },
        service: "network-only".into(),
        reader: key(),
        approver: key(),
    }
}
struct Never;
impl Handler for Never {
    fn record(&mut self, _: u64, _: &str, _: &str) -> anyhow::Result<()> {
        panic!()
    }
    fn restart(&mut self) -> anyhow::Result<()> {
        panic!()
    }
}

#[test]
fn policy_review_matches_system_discovery_without_recovery_or_installation() {
    let stage = Stage::new();
    let mut c = system();
    let empty = stage.report(&c);
    assert_eq!(empty["capabilities"], json!([]));
    assert_eq!(empty["sha256"].as_object().unwrap().len(), 1);
    let data = include_str!("../macos/network.example.json")
        .replace("00000000-0000-4000-8000-000000000001", &random());
    stage.write("network.json", data.as_bytes());
    let network = stage.report(&c);
    assert_eq!(network["capabilities"].as_array().unwrap().len(), 5);
    assert_eq!(
        network["sha256"]["network.json"],
        format!("{:x}", Sha256::digest(data.as_bytes()))
    );
    assert_eq!(
        network["capabilities"][2]["resource"],
        "system|Wi-Fi|127.0.0.1:8080|300s"
    );
    c.service = "devkey.test.api".into();
    let report = stage.report(&c);
    assert_eq!(report["capabilities"][0]["operation"], "service.restart");
    assert_eq!(report["capabilities"][0]["resource"], "devkey.test.api");
    assert_eq!(
        report["capabilities"][0]["policy"]["options"][1]["maxUses"],
        10
    );
    let dir = Stage::new();
    let controller = Controller::recover(&dir.0, Box::<Preview>::default())
        .unwrap()
        .configure(serde_json::from_str(&data).unwrap())
        .unwrap();
    let mut m = Manager::new(c, Never, true)
        .unwrap()
        .with_network(controller);
    let live = m
        .local("session", "list_capabilities", json!({}), now())
        .unwrap();
    assert_eq!(live["capabilities"], report["capabilities"]);
    assert_eq!(
        fs::read_to_string(stage.0.join("network.json")).unwrap(),
        data
    );
    assert_eq!(fs::read_dir(&stage.0).unwrap().count(), 2);
}

#[test]
fn policy_review_rejects_wrong_user_service_phone_and_malformed_targets() {
    let stage = Stage::new();
    let c = system();
    for (field, value) in [
        ("uid", json!(c.uid + 1)),
        ("service", json!("preview")),
        ("service", json!("com.apple.CANARY")),
        ("reader", json!(c.approver)),
        ("reader", json!("CANARY")),
        ("CANARY", json!(true)),
    ] {
        let mut v = json!(c);
        v[field] = value;
        stage.write("config.json", &serde_json::to_vec(&v).unwrap());
        stage.reject();
    }
    stage.write("config.json", &serde_json::to_vec(&c).unwrap());
    for data in [
        include_str!("../macos/network.example.json"),
        r#"[{"kind":"dns","service":"Wi-Fi"},{"kind":"dns","service":"Other"}]"#,
        r#"[{"kind":"http","service":"Wi-Fi","port":80}]"#,
        r#"[{"kind":"vpn","uuid":"CANARY"}]"#,
        r#"[{"kind":"dns","service":"Wi-Fi","ip":"CANARY"}]"#,
        r#"[{"kind":"socks","service":"-CANARY","port":1080}]"#,
        r#"[{"kind":"CANARY"}]"#,
        "",
    ] {
        stage.write("network.json", data.as_bytes());
        stage.reject();
    }
}

#[test]
fn policy_review_rejects_unsafe_files_and_never_processes_pending_recovery() {
    let stage = Stage::new();
    stage.reject();
    stage.write("config.json", &serde_json::to_vec(&system()).unwrap());
    let network = stage.0.join("network.json");
    stage.write("network.json", b"[]");
    fs::set_permissions(&stage.0, fs::Permissions::from_mode(0o755)).unwrap();
    stage.reject();
    fs::set_permissions(&stage.0, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&network, fs::Permissions::from_mode(0o644)).unwrap();
    stage.reject();
    let other = Stage::new();
    other.write("CANARY", b"[]");
    fs::remove_file(&network).unwrap();
    fs::hard_link(other.0.join("CANARY"), &network).unwrap();
    stage.reject();
    fs::remove_file(&network).unwrap();
    symlink(other.0.join("CANARY"), &network).unwrap();
    stage.reject();
    fs::remove_file(&network).unwrap();
    let mut oversized = vec![b' '; 16385];
    oversized[..2].copy_from_slice(b"[]");
    stage.write("network.json", &oversized);
    stage.reject();
    stage.write("network.json", b"[]");
    stage.write("pending-network.json", b"CANARY");
    stage.reject();
    assert_eq!(
        fs::read(stage.0.join("pending-network.json")).unwrap(),
        b"CANARY"
    );
    assert_eq!(fs::read_dir(&stage.0).unwrap().count(), 3);
}

#[test]
fn private_transfer_matches_review_and_never_installs_in_user_mode() {
    use std::os::unix::fs::OpenOptionsExt;
    let stage = Stage::new();
    let output = Stage::new();
    let c = system();
    let cmd = |name: &str| {
        let mut cmd = Command::new(
            std::env::var_os("DEVKEY_TEST_HELPER")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into()),
        );
        cmd.env_clear().current_dir(&stage.0).arg(name);
        cmd
    };
    for network in [false, true] {
        if network {
            stage.write("network.json", br#"[{"kind":"dns","service":"Wi-Fi"}]"#);
        }
        let review = stage.report(&c);
        let path = output
            .0
            .join(if network { "with.policy" } else { "no.policy" });
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        assert!(
            cmd("pack-policy")
                .stdout(file)
                .output()
                .unwrap()
                .status
                .success()
        );
        let refused = cmd("pack-policy").output().unwrap();
        assert!(!refused.status.success() && refused.stdout.is_empty());
        let owner = c.uid.to_string();
        let args = [
            owner.as_str(),
            review["sha256"]["config.json"].as_str().unwrap(),
            review["sha256"]["network.json"].as_str().unwrap_or("none"),
        ];
        let run = || {
            cmd("verify-policy")
                .args(args)
                .stdin(fs::File::open(&path).unwrap())
                .output()
                .unwrap()
        };
        let out = run();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            review
        );
        assert!(
            !cmd("--system")
                .arg("install-policy")
                .args(args)
                .stdin(fs::File::open(&path).unwrap())
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(
            !cmd("install-policy")
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!run().status.success());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let mut bytes = fs::read(&path).unwrap();
        bytes.push(b' ');
        fs::write(&path, bytes).unwrap();
        let rejected = run();
        assert!(!rejected.status.success() && rejected.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&rejected.stderr).contains(&c.reader));
    }
}

#[test]
fn network_update_cli_shows_exact_delta_and_rejects_user_installation() {
    use std::os::unix::fs::OpenOptionsExt;
    let base = Stage::new();
    let next = Stage::new();
    let out = Stage::new();
    let config = system();
    let before =
        br#"[{"kind":"dns","service":"Wi-Fi"},{"kind":"socks","port":1080,"service":"USB LAN"}]"#;
    let after =
        br#"[{"kind":"dns","service":"Wi-Fi"},{"kind":"https","port":8443,"service":"USB LAN"}]"#;
    base.write("network.json", before);
    next.write("network.json", after);
    let old = base.report(&config);
    let new = next.report(&config);
    let helper = std::env::var_os("DEVKEY_TEST_HELPER")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into());
    let blob = out.0.join("update.policy");
    let file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&blob)
        .unwrap();
    assert!(
        Command::new(&helper)
            .env_clear()
            .current_dir(&next.0)
            .arg("pack-policy")
            .stdout(file)
            .output()
            .unwrap()
            .status
            .success()
    );
    let owner = config.uid.to_string();
    let args = [
        owner.as_str(),
        old["sha256"]["config.json"].as_str().unwrap(),
        old["sha256"]["network.json"].as_str().unwrap(),
        new["sha256"]["network.json"].as_str().unwrap(),
    ];
    let run = |command: &[&str], params: &[&str]| {
        Command::new(&helper)
            .env_clear()
            .current_dir(&base.0)
            .args(command)
            .args(params)
            .stdin(fs::File::open(&blob).unwrap())
            .output()
            .unwrap()
    };
    let review = ["review-network-update"];
    let output = run(&review, &args);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    let r: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        r,
        json!({"scope":"networkPolicyUpdate","offline":true,"uid":config.uid,"project":config.project,
        "mac":config.mac,"phoneId":old["phoneId"],"configSha256":args[1],"previousNetworkSha256":args[2],"nextNetworkSha256":args[3],
        "added":[new["capabilities"][1]],"removed":[old["capabilities"][1]],"unchanged":[old["capabilities"][0]]})
    );
    for cmd in [
        vec!["update-network-policy"],
        vec!["--system", "update-network-policy"],
        vec!["--system", "review-network-update"],
    ] {
        let rejected = run(&cmd, &args);
        assert!(!rejected.status.success() && rejected.stdout.is_empty());
    }
    for i in 0..4 {
        let mut changed = args;
        changed[i] = if i == 0 { "0" } else { "none" };
        let rejected = run(&review, &changed);
        assert!(!rejected.status.success() && rejected.stdout.is_empty());
    }
    assert_eq!(fs::read(base.0.join("network.json")).unwrap(), before);
    assert_eq!(fs::read(next.0.join("network.json")).unwrap(), after);
    assert_eq!(fs::read_dir(&base.0).unwrap().count(), 2);
    assert_eq!(fs::read_dir(&next.0).unwrap().count(), 2);
}

#[test]
fn candidate_network_cli_is_read_only_and_rejects_unreviewed_inputs() {
    use std::process::Stdio;
    let helper = std::env::var_os("DEVKEY_TEST_HELPER")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into());
    let config = system();
    let owner = config.uid.to_string();
    let invalid = "0".repeat(64);
    let absent = format!("DevKey-CANARY-{}", random());
    let https = json!([{"kind":"https","service":absent,"port":56789}]).to_string();
    for data in [None, Some("[]"), Some(https.as_str())] {
        let stage = Stage::new();
        let out = Stage::new();
        if let Some(data) = data {
            stage.write("network.json", data.as_bytes());
        }
        let review = stage.report(&config);
        let digests = &review["sha256"];
        let c = digests["config.json"].as_str().unwrap();
        let n = digests["network.json"].as_str().unwrap_or("none");
        let path = out.0.join("test.policy");
        out.write("test.policy", b"");
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let command = || {
            let mut cmd = Command::new(&helper);
            cmd.env_clear().current_dir(&stage.0);
            cmd
        };
        assert!(
            command()
                .arg("pack-policy")
                .stdout(file)
                .output()
                .unwrap()
                .status
                .success()
        );
        let original = fs::read(&path).unwrap();
        let input = || Stdio::from(fs::File::open(&path).unwrap());
        let run = |args: &[&str], stdin: Stdio| {
            let result = command().args(args).stdin(stdin).output().unwrap();
            assert!(!result.status.success());
            let err = String::from_utf8(result.stderr).unwrap();
            assert!(
                !err.is_empty()
                    && !err.contains("CANARY")
                    && !err.contains(&config.reader)
                    && !err.contains(&config.approver)
                    && !err.contains("panicked")
            );
            result.stdout
        };
        let op = "check-policy-network";
        let args = [op, owner.as_str(), c, n];
        for rejected in [
            vec!["--system", op, &owner, c, n],
            vec![op, &owner, c, n, "--apply"],
            vec![op, "0", c, n],
            vec![op, &owner, &invalid, n],
            vec![op, &owner, c, &invalid],
        ] {
            assert!(run(&rejected, input()).is_empty());
        }
        assert!(run(&args, Stdio::piped()).is_empty());
        let report = run(&args, input());
        if cfg!(target_os = "macos") {
            let expected = if data == Some(https.as_str()) {
                json!([{"operation":"network.https","state":"unknown"}])
            } else {
                json!([])
            };
            assert_eq!(
                serde_json::from_slice::<Value>(&report).unwrap(),
                json!({"version":1,"scope":"candidateNetwork","readOnly":true,
                     "allAtBaseline":false,"targets":expected})
            );
        } else {
            assert!(report.is_empty());
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(run(&args, input()).is_empty());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(&out.0).unwrap().count(), 1);
        assert_eq!(
            fs::read_dir(&stage.0).unwrap().count(),
            1 + usize::from(data.is_some())
        );
        assert_eq!(
            fs::read(stage.0.join("config.json")).unwrap(),
            serde_json::to_vec(&config).unwrap()
        );
        if let Some(data) = data {
            assert_eq!(
                fs::read(stage.0.join("network.json")).unwrap(),
                data.as_bytes()
            );
        }
    }
}

impl Stage {
    fn script(&self, args: &[&str], input: &[u8], ok: bool) -> Value {
        use std::{io::Write, process::Stdio};
        let mut child = Command::new(
            std::env::var_os("DEVKEY_TEST_HELPER")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into()),
        )
        .env_clear()
        .current_dir(&self.0)
        .arg("review-script")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let out = child.wait_with_output().unwrap();
        for output in [&out.stdout, &out.stderr] {
            let text = std::str::from_utf8(output).unwrap();
            assert!(!text.contains("CANARY") && !text.contains("panicked"));
        }
        assert_eq!(out.status.success(), ok);
        if !ok {
            assert!(out.stdout.is_empty() && !out.stderr.is_empty());
            return Value::Null;
        }
        assert!(out.stderr.is_empty());
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["scope"], "scriptReview");
        assert_eq!(report["offline"], true);
        assert_eq!(report["approvalGranted"], false);
        assert_eq!(report["executionAllowed"], false);
        report
    }
}

#[test]
fn script_review_compares_only_pinned_targets_and_separates_restoration() {
    let stage = Stage::new();
    let mut c = system();
    c.service = "devkey.test.CANARY".into();
    let vpn = random();
    let networks = include_str!("../macos/network.example.json")
        .replace("00000000-0000-4000-8000-000000000001", &vpn)
        .replace("Wi-Fi", "CANARY Lab");
    stage.write("network.json", networks.as_bytes());
    let report = stage.report(&c);
    let config = report["sha256"]["config.json"].as_str().unwrap();
    let network = report["sha256"]["network.json"].as_str().unwrap();
    let args = ["--reviewed", config, network];
    let script = format!(
        r#"#!/bin/zsh
# sudo must never run
sudo launchctl kickstart -k system/devkey.test.CANARY
/usr/bin/sudo -n -- /usr/sbin/networksetup -setwebproxystate "CANARY Lab" on
networksetup -setsecurewebproxystate 'CANARY Lab' on
sudo networksetup -setsocksfirewallproxystate 'CANARY Lab' off
networksetup -setdnsservers 'CANARY Lab' 127.0.0.1
networksetup -setdnsservers 'CANARY Lab' Empty
/usr/sbin/scutil --nc start {vpn}
sudo scutil --nc stop {vpn}
sudo networksetup -setwebproxystate Ethernet on
/bin/launchctl kickstart -k system/devkey.test.other
sudo scutil --nc start {}
sudo networksetup -setdnsservers Wi-Fi 127.0.0.1
"#,
        random()
    );
    let input = script.replace('\n', "\r\n");
    let input = input.as_bytes();
    let candidate = stage.script(&args, input, true);
    assert_eq!(candidate["policyCompared"], true);
    assert_eq!(candidate["literalAnalysisLimited"], false);
    let found = candidate["findings"].as_array().unwrap();
    assert_eq!(found.len(), 12);
    assert!(!candidate.to_string().contains(&vpn));
    for (i, (op, is_sudo, restore, comparison)) in [
        ("service.restart", true, false, "sameTarget"),
        ("network.http", true, false, "serviceOnly"),
        ("network.https", false, false, "serviceOnly"),
        ("network.socks", true, true, "serviceOnly"),
        ("network.dns", false, false, "sameTarget"),
        ("network.dns", false, true, "sameTarget"),
        ("network.vpn", false, false, "sameTarget"),
        ("network.vpn", true, true, "sameTarget"),
        ("network.http", true, false, "noMatch"),
        ("service.restart", false, false, "noMatch"),
        ("network.vpn", true, false, "noMatch"),
        ("network.dns", true, false, "noMatch"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            found[i],
            json!({"line":i+3,"kind":if restore {"restoreOnly"}else{"candidate"},
            "operation":op,"sudo":is_sudo,"comparison":comparison})
        );
    }
    let unpinned = stage.script(&[], input, true);
    assert_eq!(unpinned["policyCompared"], false);
    assert!(
        unpinned["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["comparison"] == "notChecked")
    );
    stage.script(&["--reviewed", config, "none"], input, false);
    stage.script(&["--reviewed", network, config], input, false);
    stage.write("network.json", b"[]");
    stage.script(&args, input, false);
    fs::remove_file(stage.0.join("network.json")).unwrap();
    let service_only = stage.script(&["--reviewed", config, "none"], input, true);
    assert_eq!(service_only["findings"][0]["comparison"], "sameTarget");
    assert_eq!(service_only["findings"][1]["comparison"], "noMatch");
    stage.write("config.json", b"CANARY");
    stage.script(&["--reviewed", config, "none"], input, false);
    assert_eq!(fs::read_dir(&stage.0).unwrap().count(), 1);
}

#[test]
fn script_review_redacts_prompts_and_never_runs_input_or_guesses_dynamic_targets() {
    let stage = Stage::new();
    let script = r#"# sudo ignored
echo "sudo networksetup"
sudo /usr/bin/touch CANARY
sudo networksetup -setwebproxystate "$SERVICE" on
sudo launchctl kickstart -k system/com.apple.CANARY
scutil --nc start CANARY
networksetup -setdnsservers Wi-Fi 1.1.1.1
osascript -e 'do shell script "CANARY" with administrator privileges'
codesign --sign "$CANARY" app
sudo networksetup -setwebproxystate Wi-Fi on && touch CANARY
@sudo make CANARY
sudo /tmp/networksetup -setwebproxystate Wi-Fi on
sudo networksetup -setwebproxystate Wi-Fi on # CANARY
cat <<EOF
sudo networksetup -setwebproxystate Wi-Fi on
EOF
"#;
    let report = stage.script(&[], script.as_bytes(), true);
    assert_eq!(report["literalAnalysisLimited"], true);
    let found = report["findings"].as_array().unwrap();
    assert_eq!(found.len(), 12);
    for (idx, kind) in [
        "sudoReview",
        "sudoReview",
        "systemToolReview",
        "systemToolReview",
        "systemToolReview",
        "administratorDialog",
        "signingReview",
        "sudoReview",
        "sudoReview",
        "sudoReview",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(found[idx], json!({"line":idx+3,"kind":kind}));
    }
    assert_eq!(found[10]["operation"], "network.http");
    assert_eq!(found[11], json!({"line":15,"kind":"sudoReview"}));
    assert_eq!(fs::read_dir(&stage.0).unwrap().count(), 0);
}

#[test]
fn script_review_fails_closed_on_invalid_policy_and_bounded_input() {
    let stage = Stage::new();
    let blank = stage.script(&[], b"#!/bin/sh\n# sudo CANARY\n", true);
    assert_eq!(blank["findings"], json!([]));
    for data in [
        b"".as_slice(),
        b"sudo CANARY\0",
        b"sudo CANARY\xff",
        b"\x1bCANARY",
        &vec![b' '; 8193],
        &b"sudo CANARY\n".repeat(257),
        &b"x\n".repeat(131073),
    ] {
        stage.script(&[], data, false);
    }
    let digest = "a".repeat(64);
    for args in [
        vec!["CANARY"],
        vec!["--system"],
        vec!["--reviewed", "CANARY", "none"],
        vec!["--reviewed", &digest, "none"],
    ] {
        stage.script(&args, b"sudo CANARY\n", false);
    }
    assert_eq!(fs::read_dir(&stage.0).unwrap().count(), 0);
}

#[test]
fn draft_network_cli_refuses_unavailable_targets_and_existing_policies() {
    let helper = std::env::var_os("DEVKEY_TEST_HELPER")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into());
    let stage = Stage::new();
    let config = system();
    stage.report(&config);
    let missing = format!("CANARY-{}", random());
    let refuse = |args: &[&str]| {
        let output = Command::new(&helper)
            .args(args)
            .env_clear()
            .current_dir(&stage.0)
            .output()
            .unwrap();
        let err = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty() && !err.is_empty());
        for raw in ["CANARY", "panicked", &config.reader, &config.approver] {
            assert!(!err.contains(raw));
        }
        assert_eq!(
            fs::read(stage.0.join("config.json")).unwrap(),
            serde_json::to_vec(&config).unwrap()
        );
    };
    let op = "draft-network";
    refuse(&["--system", op, "dns", &missing]);
    refuse(&[op, "dns", &missing, "dns", "Wi-Fi"]);
    refuse(&[op, "dns", &missing]);
    assert_eq!(fs::read_dir(&stage.0).unwrap().count(), 1);
    stage.write("network.json", b"[]");
    refuse(&[op, "http", &missing]);
    assert_eq!(fs::read(stage.0.join("network.json")).unwrap(), b"[]");
    assert_eq!(fs::read_dir(&stage.0).unwrap().count(), 2);
}
