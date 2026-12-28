//! Explicit operator-assisted acceptance only. No signing, sudo, daemon
//! startup, raw setting writes, user-supplied executables or policy changes.
#[allow(dead_code)]
#[path = "support/client.rs"]
mod client;
#[path = "support/network_probe.rs"]
mod network_probe;

use anyhow::{Context, Result, ensure};
use devkey::{
    Scope,
    network::{ProxyBaseline, observe_macos},
    now,
};
use devkey_protocol::{MAX_NETWORK_ROUNDS, NETWORK_ROUNDS, Network};
use network_probe::{End, Plan, Step};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, IsTerminal},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
    process::Command,
    time::Duration,
};

const APP: &str = "/Applications/DevKey.app";
const HOME: &str = "/Library/DevKey";
#[path = "../codex_config.rs"]
mod codex_config;

fn bound_system_profile(reply: &Value, uid: u32) -> Result<String> {
    let pin = codex_config::read(reply, true, uid)
        .context("check installed DevKey version, owner and system mode")?;
    let helper = Path::new(APP).join("Contents/Helpers/devkey");
    codex_config::render(&helper, true, pin, None).context("invalid system profile")
}

fn selection(target: &str, end: &str) -> Result<(Network, End)> {
    let (op, resource) = target
        .split_once(':')
        .context("expected operation:system|target|300s")?;
    let (target, preview) = Network::parse(op, resource).context("invalid exact system target")?;
    ensure!(!preview, "system target required");
    let end = match end {
        "deny" => End::Deny,
        "finish" => End::Finish,
        "revoke" => End::Revoke,
        "rounds" => End::Rounds,
        "between-revoke" => End::BetweenRevoke,
        _ => anyhow::bail!("select deny, finish, revoke, rounds or between-revoke"),
    };
    Ok((target, end))
}

fn check_bundle_owner(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.uid() == 0 && (m.is_dir() || m.is_file()),
        "expected a root-owned release"
    );
    if m.is_dir() {
        for entry in fs::read_dir(path)? {
            check_bundle_owner(&entry?.path())?;
        }
    }
    Ok(())
}

fn reviewed_release(digest: &str, output: &[u8]) -> Result<()> {
    ensure!(
        codex_config::valid(digest),
        "missing reviewed bundle digest"
    );
    let expected = format!(
        "mac-installed-check passed for {APP}\nbundle-sha256 {digest}\nreviewed-digest matched\n"
    );
    ensure!(
        output == expected.as_bytes(),
        "installed application digest was not confirmed"
    );
    Ok(())
}

fn trusted_installation(uid: u32) -> Result<()> {
    let digest = env::var("DEVKEY_BUNDLE_SHA256")
        .context("set the independently reviewed release digest")?;
    ensure!(
        codex_config::valid(&digest),
        "expected DEVKEY_BUNDLE_SHA256 in lowercase hex"
    );
    ensure!(
        cfg!(all(target_os = "macos", target_arch = "aarch64")) && uid != 0,
        "requires ordinary user on Apple Silicon macOS"
    );
    ensure!(
        io::stdin().is_terminal(),
        "local interactive terminal required"
    );
    for path in [APP, HOME] {
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
            "expected root-owned installation"
        );
    }
    let meta = fs::symlink_metadata(Path::new(HOME).join("control.sock"))?;
    ensure!(
        meta.file_type().is_socket() && meta.uid() == uid && meta.mode() & 0o7777 == 0o600,
        "unexpected system socket"
    );
    // Reuse the release checker for Team ID, helper, expected plists,
    // Hardened Runtime, notarization ticket and Gatekeeper checks.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../xtask/Cargo.toml");
    let check = Command::new(env!("CARGO"))
        .args(["run", "--locked", "--manifest-path"])
        .arg(manifest)
        .args(["--", "mac-installed-check"])
        .env("DEVKEY_BUNDLE_SHA256", &digest)
        .output()?;
    ensure!(
        check.status.success(),
        "installed release verification failed. Run mac-installed-check separately"
    );
    reviewed_release(&digest, &check.stdout)?;
    check_bundle_owner(Path::new(APP))
}

// Read-only local service status, from a root peer. An independent platform
// read is also required. The root-only policy, journal and log stay private.
fn query(kind: &str) -> Result<Value> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    ensure!(
        matches!(kind, "status" | "check-network" | "codex-binding"),
        "unexpected diagnostic"
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(20), async {
            let mut socket =
                tokio::net::UnixStream::connect(Path::new(HOME).join("control.sock")).await?;
            ensure!(socket.peer_cred()?.uid() == 0, "expected a system service");
            socket
                .write_all(format!("{}\n", json!({"kind":kind})).as_bytes())
                .await?;
            let mut data = Vec::new();
            BufReader::new(socket)
                .take(262144)
                .read_until(b'\n', &mut data)
                .await?;
            ensure!(data.last() == Some(&b'\n'), "truncated system status");
            let reply: Value = serde_json::from_slice(&data)?;
            ensure!(
                reply["result"].is_object() && reply.get("error").is_none(),
                "system query rejected"
            );
            Ok(reply["result"].clone())
        })
        .await
        .context("system query timed out")?
    })
}

fn journal() -> Result<bool> {
    match fs::symlink_metadata(Path::new(HOME).join("pending-network.json")) {
        Ok(m) => {
            ensure!(
                m.is_file() && m.uid() == 0 && m.nlink() == 1 && m.mode() & 0o7777 == 0o600,
                "unsafe recovery record"
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn verify_snapshot(
    plan: &Plan<'_>,
    step: Step,
    expected_grant: Option<&Value>,
    status: &Value,
    active: bool,
    pending: bool,
) -> Result<()> {
    let applied = matches!(step, Step::Applied | Step::RoundApplied(_));
    let multiple = plan.end.multiple();
    let remaining = match step {
        Step::Baseline | Step::Restored => 0,
        Step::Approved => {
            if multiple {
                MAX_NETWORK_ROUNDS
            } else {
                1
            }
        }
        Step::Applied if !multiple => 0,
        Step::RoundApplied(n) | Step::RoundRestored(n)
            if multiple
                && n > 0
                && n <= MAX_NETWORK_ROUNDS
                && (applied || n < MAX_NETWORK_ROUNDS)
                && (plan.end == End::Rounds || n == 1) =>
        {
            MAX_NETWORK_ROUNDS - n
        }
        _ => anyhow::bail!("invalid network phase"),
    };
    ensure!(
        !plan.preview
            && status["mac"] == plan.mac
            && status["uid"] == plan.uid
            && status["project"] == plan.project
            && status["service"]
                .as_str()
                .is_some_and(|s| s == "network-only" || s.starts_with("devkey.test."))
            && status["phoneRevoked"] == false
            && status["stopped"] == false
            && status["recoveryRequired"] == false,
        "identity changed or service stopped"
    );
    ensure!(
        active == applied && pending == applied,
        "OS or journal does not match expected phase"
    );
    let expected = if applied {
        json!(plan.target)
    } else {
        Value::Null
    };
    ensure!(
        status.get("pendingNetwork") == Some(&expected),
        "unexpected pending target"
    );
    let grants = status["grants"].as_array().context("missing grants")?;
    if matches!(step, Step::Baseline | Step::Restored) {
        ensure!(
            expected_grant.is_none() && grants.is_empty(),
            "finish other tasks first"
        );
    } else {
        let [grant] = grants.as_slice() else {
            anyhow::bail!("unexpected concurrent operation")
        };
        ensure!(
            grant == expected_grant.context("missing original grant")?
                && grant["revokedByPhone"] == false
                && grant["remaining"] == remaining
                && grant["networkRounds"] == multiple
                && grant["until"].as_u64().is_some_and(|t| t > now())
                && grant["scope"]["resource"] == plan.target.resource(false)
                && grant["scope"]["operation"] == plan.target.operation()
                && grant["state"] == if applied { "applied" } else { "active" },
            "unexpected live target"
        );
    }
    Ok(())
}

fn require_ready(report: &Value, target: &Network) -> Result<()> {
    let checks = report["checks"]
        .as_array()
        .context("missing system targets")?;
    ensure!(
        report["preview"] == false
            && report["stopped"] == false
            && report["recoveryRequired"] == false
            && checks.len() <= 5,
        "system targets unavailable"
    );
    let exact = json!(target);
    let mut matched = checks
        .iter()
        .filter(|c| c["target"]["kind"] == exact["kind"]);
    let entry = matched.next().context("target not registered")?;
    ensure!(
        matched.next().is_none() && entry["target"] == exact && entry["readiness"] == "ready",
        "ambiguous or unavailable network target"
    );
    Ok(())
}

fn observe(
    companions: &ProxyBaseline,
    plan: &Plan<'_>,
    step: Step,
    expected_grant: Option<&Value>,
) -> Result<()> {
    // Only read settings. Never attempt an alternative write if the service
    // reports an error, the VPN is transitioning or the baseline has changed.
    companions.verify(plan.target)?;
    let active = observe_macos(plan.target)
        .context("cannot read macOS network settings as the current user")?;
    let pending = journal()?;
    verify_snapshot(
        plan,
        step,
        expected_grant,
        &query("status")?,
        active,
        pending,
    )?;
    if matches!(step, Step::Baseline | Step::Restored) {
        require_ready(&query("check-network")?, plan.target)?;
    }
    eprintln!("系统核验 {step:?} · 目标已启用 {active} · 恢复记录存在 {pending}");
    Ok(())
}

struct ReviewedSystem {
    uid: u32,
    profile: String,
    status: Value,
    companions: ProxyBaseline,
}

fn prepare(target: &Network) -> Result<ReviewedSystem> {
    let uid = unsafe { libc::geteuid() };
    trusted_installation(uid)?;
    let profile = bound_system_profile(&query("codex-binding")?, uid)?;
    let config = env::var("DEVKEY_CONFIG_SHA256")?;
    let network = env::var("DEVKEY_NETWORK_SHA256")?;
    ensure!(
        codex_config::valid(&config) && codex_config::valid(&network),
        "expected reviewed SHA-256 digests"
    );
    let checked = Command::new(Path::new(APP).join("Contents/Helpers/devkey"))
        .env_clear()
        .args(["--system", "codex-config", "--reviewed", &config, &network])
        .output()?;
    ensure!(
        checked.status.success() && checked.stdout == profile.as_bytes(),
        "cannot confirm reviewed system profile"
    );
    let status = query("status")?;
    // Never let an arbitrary service from the environment select a Mac
    // inspection until the reviewed system authority confirms it.
    require_ready(&query("check-network")?, target)?;
    let companions = ProxyBaseline::capture(target)?;
    let reviewed = ReviewedSystem {
        uid,
        profile,
        status,
        companions,
    };
    observe(
        &reviewed.companions,
        &reviewed.plan(target, End::Deny)?,
        Step::Baseline,
        None,
    )?;
    Ok(reviewed)
}

impl ReviewedSystem {
    fn plan<'a>(&'a self, target: &'a Network, end: End) -> Result<Plan<'a>> {
        Ok(Plan {
            preview: false,
            mac: self.status["mac"].as_str().context("missing Mac ID")?,
            uid: self.uid,
            project: self.status["project"].as_str().context("missing project")?,
            target,
            end,
        })
    }
}

fn preflight_report(target: &Network, companions: bool) -> Value {
    json!({"test":"installed-network-preflight-v1","preview":false,
        "operation":target.operation(),"reviewedBundle":true,"reviewedPolicy":true,
        "baselineConfirmed":true,"otherProxySettingsChecked":companions,
        "approvalRequested":false,"networkChangeRequested":false})
}

#[test]
#[ignore = "read-only checks require a verified installed Mac release and registered system target"]
fn installed_network_preflight() -> Result<()> {
    let (target, _) = selection(&env::var("DEVKEY_SYSTEM_TARGET")?, "deny")?;
    let checked = prepare(&target)?;
    // Repeat the complete observation without creating a Codex session or
    // requesting any authority. Never print the raw settings or the profile.
    observe(
        &checked.companions,
        &checked.plan(&target, End::Deny)?,
        Step::Baseline,
        None,
    )?;
    println!(
        "{}",
        preflight_report(&target, checked.companions.applies())
    );
    Ok(())
}

#[test]
#[ignore = "requires a verified installed release, isolated network, interactive Apple Silicon Mac and paired iPhone"]
fn paired_system_network() -> Result<()> {
    let (target, end) = selection(
        &env::var("DEVKEY_SYSTEM_TARGET")?,
        &env::var("DEVKEY_SYSTEM_END")?,
    )?;
    let checked = prepare(&target)?;
    let plan = checked.plan(&target, end)?;
    let (mac, uid, project) = (plan.mac, plan.uid, plan.project);
    eprintln!(
        "实机验收 · Mac {mac} · 项目 {project} · 用户 {uid}\n目标 {} {} · {end:?}",
        target.operation(),
        target.resource(false)
    );
    let confirm = match end {
        End::Deny => "DENY",
        End::Rounds => "APPLY-3",
        End::BetweenRevoke => "APPLY-1-REVOKE",
        _ => "APPLY",
    };
    eprintln!(
        "仅限隔离测试机。批准后可能改变真实网络并导致断线。确认目标与本地恢复条件后输入 {confirm}，其他输入取消。"
    );
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    ensure!(line.trim() == confirm, "cancelled");
    let mut session = client::Session::new();
    let start = now();
    let mut observations = Vec::new();
    let mut result = None;
    client::run_profile(&mut session, &checked.profile, |tool| {
        let deployment = tool(19, "get_deployment", json!({}), true);
        assert_eq!(deployment["bindingChecked"], true);
        assert_eq!(deployment["preview"], false);
        assert_eq!(deployment["name"], project);
        for key in ["stopped", "phoneRevoked", "recoveryRequired"] {
            assert_eq!(deployment[key], false);
        }
        let outcome = plan.exercise(
            tool,
            20,
            |step, grant| {
                observe(&checked.companions, &plan, step, grant)?;
                observations.push(format!("{step:?}"));
                Ok(())
            },
            |scope, decision| {
                let action = match decision {
                    "once" => "只批准一次",
                    NETWORK_ROUNDS => "选择「同一目标 · 5 分钟内最多 3 轮」",
                    "revoke" if end == End::BetweenRevoke => {
                        "第一轮已恢复。请在 60 秒内撤销剩余次数"
                    }
                    "deny" => "点拒绝，不要批准",
                    "revoke" => "已确认系统变更。请在 60 秒内从手机撤销",
                    _ => unreachable!(),
                };
                eprintln!(
                    "请在 iPhone 刷新并核对申请 {}、核对码 {}、目标 {}、理由「{}」，{action}。",
                    scope.id,
                    scope.check_code(),
                    scope.resource,
                    scope.reason
                );
            },
        );
        result = Some(outcome.and_then(|evidence| {
            evidence.verify_connection(tool, 900)?;
            Ok(evidence)
        }));
    });
    let recovery = result
        .context("Codex session unavailable")??
        .verify(|| {
            let mut helper = Command::new(Path::new(APP).join("Contents/Helpers/devkey"));
            helper.env_clear();
            helper
        })
        .context("本机恢复回执未通过核验。请核对原任务和系统设置，勿自动重发")?;
    println!(
        "{}",
        json!({"test":"installed-network-v1","preview":false,"operation":target.operation(),
        "end":format!("{end:?}"),"observations":observations,"recovery":recovery,
        "reviewedBundle":true,"otherProxySettingsChecked":checked.companions.applies(),"startedAt":start,"finishedAt":now()})
    );
    Ok(())
}

#[cfg(test)]
mod checks {
    use super::*;

    #[test]
    fn only_a_unique_ready_registered_system_target_can_be_inspected() {
        let target = Network::Http {
            service: "USB LAN".into(),
            port: 8080,
        };
        let entry = json!({"target":target,"readiness":"ready"});
        let ready = json!({"preview":false,"recoveryRequired":false,"stopped":false,
            "checks":[entry,{"target":{"kind":"https","service":"USB LAN","port":8080},"readiness":"unknown"}]});
        require_ready(&ready, &target).unwrap();
        for (path, value) in [
            ("/preview", json!(true)),
            ("/stopped", json!(true)),
            ("/recoveryRequired", json!(true)),
            ("/checks", json!([])),
            ("/checks/0/readiness", json!("unknown")),
            ("/checks/0/target/port", json!(8081)),
            ("/checks/0/target/service", json!("Wi-Fi")),
            ("/checks/0/target/kind", json!("socks")),
            ("/checks/1", entry),
            ("/checks/1/target/kind", json!("http")),
        ] {
            let mut changed = ready.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(require_ready(&changed, &target).is_err());
        }
    }

    #[test]
    fn installed_check_requires_exact_reviewed_bundle_receipt() {
        let digest = "a".repeat(64);
        let reply = format!(
            "mac-installed-check passed for {APP}\nbundle-sha256 {digest}\nreviewed-digest matched\n"
        );
        reviewed_release(&digest, reply.as_bytes()).unwrap();
        for value in [
            String::new(),
            "b".repeat(64),
            "A".repeat(64),
            "a".repeat(63),
        ] {
            assert!(reviewed_release(&value, reply.as_bytes()).is_err());
        }
        for bad in [
            reply.replace("matched", "not supplied"),
            reply.replace(APP, "/tmp/DevKey.app"),
            reply.replace(&digest, &"b".repeat(64)),
            reply.repeat(2),
            format!("{reply}SECRET"),
        ] {
            let err = reviewed_release(&digest, bad.as_bytes()).unwrap_err();
            assert!(!format!("{err:#}").contains("SECRET"));
        }
    }

    #[test]
    fn preflight_receipt_is_private_and_distinct_from_acceptance() {
        let t = Network::Http {
            service: "Private Service".into(),
            port: 5947,
        };
        assert_eq!(
            preflight_report(&t, true),
            json!({
                "test":"installed-network-preflight-v1","preview":false,"operation":"network.http",
                "reviewedBundle":true,"reviewedPolicy":true,"baselineConfirmed":true,
                "otherProxySettingsChecked":true,"approvalRequested":false,"networkChangeRequested":false
            })
        );
        let (dns, _) = selection(DNS, "deny").unwrap();
        let report = preflight_report(&dns, false);
        assert_eq!(report["otherProxySettingsChecked"], false);
        assert!(report.get("end").is_none() && !report.to_string().contains("Wi-Fi"));
    }

    #[test]
    fn bound_system_acceptance_requires_the_selected_owner_and_mode() {
        let digest = "d".repeat(64);
        let mut service = json!({"version":1,"uid":501,"preview":false,"binding":digest,"contract":"c".repeat(64)});
        let profile = bound_system_profile(&service, 501).unwrap();
        assert_eq!(
            profile,
            format!(
                r#"[mcp_servers.devkey]
command = "/Applications/DevKey.app/Contents/Helpers/devkey"
args = ["--system", "mcp-bound", "{digest}"]
startup_timeout_sec = 10
tool_timeout_sec = 60
"#
            )
        );
        assert!(bound_system_profile(&service, 502).is_err());
        assert!(bound_system_profile(&service, 0).is_err());
        service["preview"] = json!(true);
        assert!(bound_system_profile(&service, 501).is_err());
        assert!(bound_system_profile(&Value::Null, 501).is_err());
    }

    const DNS: &str = "network.dns:system|Wi-Fi|127.0.0.1|300s";

    #[test]
    fn selection_requires_an_exact_system_target_and_scenario() {
        for target in
            serde_json::from_str::<Vec<Network>>(include_str!("../macos/network.example.json"))
                .unwrap()
        {
            let key = format!("{}:{}", target.operation(), target.resource(false));
            for (mode, end) in [
                ("deny", End::Deny),
                ("finish", End::Finish),
                ("revoke", End::Revoke),
                ("rounds", End::Rounds),
                ("between-revoke", End::BetweenRevoke),
            ] {
                assert_eq!(selection(&key, mode).unwrap(), (target.clone(), end));
            }
        }
        for invalid in [
            "network.dns",
            "network.dns:preview|Wi-Fi|127.0.0.1|300s",
            "network.dns:system|Wi-Fi|127.0.0.1|301s",
            "network.dns:system|Wi-Fi|127.0.0.1|300s|extra",
            "network.dns:system|-Wi-Fi|127.0.0.1|300s",
            "network.socks:system|Wi-Fi|127.0.0.1:80|300s",
            "network.socks:system|Wi-Fi|localhost:1080|300s",
            "network.http:system|Wi-Fi|127.0.0.1:8080|600s",
            "network.https:preview|Wi-Fi|127.0.0.1:8080|300s",
            "network.https:system|Wi-Fi|proxy.example.org:8080|300s",
            "network.vpn:system|profile|300s",
            "service.restart:system|Wi-Fi|127.0.0.1|300s",
        ] {
            assert!(selection(invalid, "finish").is_err());
        }
        assert!(selection(DNS, "").is_err());
    }

    fn plan(target: &Network, end: End) -> Plan<'_> {
        Plan {
            preview: false,
            mac: "mac",
            uid: 501,
            project: "proj",
            target,
            end,
        }
    }

    fn preflight(target: &Network, args: &Value) -> Value {
        assert_eq!(
            args,
            &json!({"operation":target.operation(),"resource":target.resource(false)})
        );
        json!({"scope":"macConnection","project":"proj","preview":false,
            "operation":target.operation(),"resource":target.resource(false),"readiness":"ready"})
    }

    #[test]
    fn preflight_mismatch_stops_before_phone_or_cleanup() {
        let target = selection(DNS, "finish").unwrap().0;
        for (field, value) in [
            ("scope", json!("other")),
            ("project", json!("other")),
            ("preview", json!(true)),
            ("resource", json!(target.resource(true))),
            ("operation", json!("network.vpn")),
            ("readiness", json!("busy")),
            ("readiness", json!(null)),
        ] {
            let result = plan(&target,End::Finish).exercise(
                &mut |_,name,args,_| match name {
                    "mac_list_operations" => json!({"project":"proj","preview":false,"network":[{
                        "operation":target.operation(),"resource":target.resource(false),"seconds":300}]}),
                    "mac_check_network" => {
                        let mut check = preflight(&target,&args);
                        check[field]=value.clone();
                        check
                    },
                    _ => panic!("unexpected tool {name}"),
                },
                100,
                |_,_| panic!("unexpected observation"),
                |_,_| panic!("unexpected phone prompt"),
            );
            assert!(
                result
                    .err()
                    .is_some_and(|e| e.to_string().contains("preflight")),
                "{field}"
            );
        }
    }

    fn baseline() -> Value {
        json!({"service":"network-only","mac":"mac","uid":501,"project":"proj",
            "phoneRevoked":false,"stopped":false,"recoveryRequired":false,
            "pendingNetwork":null,"grants":[]})
    }

    #[test]
    fn invalid_baseline_or_incomplete_restoration_fails_closed() {
        let target = selection(DNS, "finish").unwrap().0;
        let p = plan(&target, End::Finish);
        for step in [Step::Baseline, Step::Restored] {
            let check = |status: &Value, active, pending| {
                verify_snapshot(&p, step, None, status, active, pending)
            };
            check(&baseline(), false, false).unwrap();
            assert!(check(&baseline(), true, false).is_err());
            assert!(check(&baseline(), false, true).is_err());
            for (key, bad) in [
                ("mac", json!("other")),
                ("project", json!("test")),
                ("uid", json!(0)),
                ("stopped", json!(true)),
                ("phoneRevoked", json!(true)),
                ("service", json!("preview")),
                ("recoveryRequired", json!(true)),
                ("pendingNetwork", json!(target)),
                ("grants", json!([{}])),
            ] {
                let mut status = baseline();
                status[key] = bad;
                assert!(check(&status, false, false).is_err());
                status.as_object_mut().unwrap().remove(key);
                assert!(check(&status, false, false).is_err());
            }
        }
    }

    fn request(target: &Network, reason: &str) -> Scope {
        Scope {
            mac: "mac".into(),
            uid: 501,
            project: "proj".into(),
            id: "request".into(),
            session: "connection".into(),
            operation: target.operation().into(),
            resource: target.resource(false),
            reason: reason.into(),
            details: None,
            deadline: now() + 120,
        }
    }

    #[test]
    fn real_setting_record_and_request_must_match() {
        let target = selection(DNS, "finish").unwrap().0;
        let p = plan(&target, End::Finish);
        let scope = request(&target, "test");
        let grant = json!({"scope":scope,"state":"applied","remaining":0,"revokedByPhone":false,"networkRounds":false,"until":now()+300});
        let check = |status: &Value, active, pending| {
            verify_snapshot(&p, Step::Applied, Some(&grant), status, active, pending)
        };
        let mut status = baseline();
        status["pendingNetwork"] = json!(target);
        status["grants"] = json!([grant]);
        check(&status, true, true).unwrap();
        assert!(check(&status, true, false).is_err());
        assert!(check(&status, false, true).is_err());
        for (pointer, value) in [
            ("/pendingNetwork/service", json!("Other")),
            ("/grants/0/scope/session", json!("different")),
            ("/grants/0/state", json!("active")),
            ("/grants/0/remaining", json!(1)),
            ("/grants/0/revokedByPhone", json!(true)),
        ] {
            let mut bad = status.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(check(&bad, true, true).is_err());
        }
        status["grants"].as_array_mut().unwrap().push(json!({}));
        assert!(check(&status, true, true).is_err());
    }

    #[test]
    fn between_rounds_requires_original_grant_no_journal_and_restored_os_setting() {
        let (target, end) = selection(DNS, "rounds").unwrap();
        let p = plan(&target, end);
        let mut status = baseline();
        let grant = json!({"scope":request(&target,"three"),"state":"active","remaining":2,
            "revokedByPhone":false,"networkRounds":true,"until":now()+300});
        status["grants"] = json!([grant]);
        let check = |status: &Value, n, active, pending| {
            verify_snapshot(
                &p,
                Step::RoundRestored(n),
                Some(&grant),
                status,
                active,
                pending,
            )
        };
        check(&status, 1, false, false).unwrap();
        for (n, on, file) in [
            (1, true, false),
            (1, false, true),
            (2, false, false),
            (0, false, false),
            (3, false, false),
        ] {
            assert!(check(&status, n, on, file).is_err());
        }
        for (key, value) in [
            ("until", json!(now() + 600)),
            ("networkRounds", json!(false)),
            ("remaining", json!(3)),
            ("state", json!("applied")),
        ] {
            let mut altered = status.clone();
            altered["grants"][0][key] = value;
            assert!(check(&altered, 1, false, false).is_err());
        }
    }

    #[test]
    fn ambiguous_round_stops_before_next_enable_and_attempts_cleanup() {
        // Simulated control replies only. Exercise every transition from the
        // first activation to the re-check immediately before the next one.
        for fault in [
            "single",
            "stale-count",
            "wrong-step",
            "already-recorded",
            "missing-guard",
            "extended",
            "bad-restore",
            "lost-audit",
            "lost-confirmation",
            "wrong-call",
            "restored-deadline",
            "wrong-target-id",
            "wrong-mode",
            "missing-readback",
            "missing-pin",
            "residual-pin",
            "wrong-round",
            "baseline-lost",
            "residual",
            "changed-history",
            "os-read",
            "not-phone",
            "phone",
        ] {
            let end = if matches!(fault, "phone" | "not-phone") {
                End::BetweenRevoke
            } else {
                End::Rounds
            };
            let target = selection(DNS, "rounds").unwrap().0;
            let mut scope = request(&target, "");
            let until = now() + 290;
            let mut grant = Value::Null;
            let mut current = Value::Null;
            let mut latest = Value::Null;
            let mut history = json!({});
            let mut calls = Vec::new();
            let mut observed = Vec::new();
            let mut rpc = |_: i32, name: &str, args: Value, _: bool| {
                calls.push(name.to_owned());
                match name {
                    "mac_list_operations" => json!({"project":"proj","preview":false,"network":[{
                        "operation":target.operation(),"resource":target.resource(false),"seconds":300}],
                        "approvalPolicy":{"operations":{"network.dns":{"restoreTool":"mac_restore_network","roundsShareDeadline":true,
                        "options":[{"action":"network-rounds","maxUses":3,"validSeconds":300}]}}}}),
                    "mac_check_network" => preflight(&target, &args),
                    "mac_request_network" => {
                        scope.reason = args["reason"].as_str().unwrap().into();
                        grant = json!({"scope":scope,"networkRounds":fault!="single","state":"active","remaining":if fault=="single"{1}else{3},"until":until,"revokedByPhone":false});
                        json!({"state":"waiting","remaining":0,"scope":scope,"checkCode":scope.check_code(),"networkRounds":true,"revokedByPhone":false})
                    }
                    "mac_status" => {
                        if grant["remaining"] == 2 && current.is_null() {
                            grant["state"] = json!("revoked");
                            grant["remaining"] = json!(0);
                            grant["revokedByPhone"] = json!(fault == "phone");
                        }
                        grant.clone()
                    }
                    "get_status" => {
                        assert_eq!(args["step"]["id"], scope.id);
                        json!({"preview":false,"task":{"id":scope.id,"state":grant["state"]},
                            "step":{"id":scope.id,"callId":if fault=="wrong-step" {json!("wrong")} else {args["step"]["callId"].clone()},
                            "guardRequired":false,"receipt":if fault=="already-recorded" {json!({"ok":true})}else{Value::Null},
                            "expectedRemaining":if fault=="stale-count" {2}else{3}}})
                    }
                    "mac_perform" => {
                        assert_eq!(args["expectedRemaining"], 3);
                        grant["remaining"] = json!(2);
                        grant["state"] = json!("applied");
                        current = args["callId"].clone();
                        let receipt = json!({"ok":true,"state":"applied","remaining":2,"expectedRemaining":if fault=="missing-guard"{Value::Null}else{json!(3)},"callId":current,"auditRecorded":true,
                        "until":until+u64::from(fault=="extended"),"preview":false});
                        history[current.as_str().unwrap()] = receipt.clone();
                        receipt
                    }
                    "mac_restore_network" => {
                        grant["state"] = json!("active");
                        current = Value::Null;
                        let receipt = json!({"id":if fault=="wrong-target-id" {"other"} else {scope.id.as_str()},
                        "preview":fault=="wrong-mode","restored":fault!="bad-restore",
                        "confirmedBeforeRestore":fault!="lost-confirmation","auditRecorded":fault!="lost-audit",
                        "state":"active","callId":if fault=="wrong-call"{json!("stale")}else{args["callId"].clone()},"remaining":2,"until":until+u64::from(fault=="restored-deadline")});
                        latest = receipt.clone();
                        if fault == "missing-readback" {
                            latest = Value::Null;
                        }
                        if fault == "wrong-round" {
                            latest["callId"] = json!("other");
                        }
                        receipt
                    }
                    "mac_current_task" => {
                        let applied = !current.is_null();
                        if !applied && fault == "changed-history" {
                            history = json!({});
                        }
                        let mut live = json!({"preview":false,"grant":grant,"receipts":history,"networkConfirmed":applied || fault=="residual","appliedCallId":current,"secondsLeft":280,
                        "lastRoundRestore":latest,"baselineConfirmed":!applied && fault!="baseline-lost"});
                        if (applied && fault != "missing-pin") || fault == "residual-pin" {
                            live["roundCheck"] = json!(format!("nr1-{}", devkey::random()));
                        }
                        live
                    }
                    "mac_finish" => {
                        assert_eq!(args, json!({"id":scope.id}));
                        json!({"finished":true,"id":scope.id,"preview":false,"auditRecorded":true,
                            "stateBeforeFinish":"revoked","restoredOnFinish":false,"appliedCallId":null})
                    }
                    _ => unreachable!(),
                }
            };
            let result = plan(&target, end).exercise(
                &mut rpc,
                10,
                |step, _| {
                    observed.push(step);
                    ensure!(
                        fault != "os-read" || step != Step::RoundRestored(1),
                        "setting unknown"
                    );
                    Ok(())
                },
                |_, _| {},
            );
            assert_eq!(result.is_ok(), fault == "phone", "{fault}");
            assert_eq!(
                calls.iter().filter(|s| *s == "mac_perform").count(),
                usize::from(!matches!(
                    fault,
                    "single" | "stale-count" | "wrong-step" | "already-recorded"
                )),
                "{fault}"
            );
            assert_eq!(calls.last().unwrap(), "mac_finish", "{fault}");
            assert_eq!(observed.last(), Some(&Step::Restored), "{fault}");
            if fault == "missing-pin" {
                assert!(!observed.contains(&Step::RoundApplied(1)));
            }
            if fault == "residual-pin" {
                assert!(!observed.contains(&Step::RoundRestored(1)));
            }
            if matches!(fault, "not-phone" | "phone") {
                assert!(observed.contains(&Step::RoundRestored(1)));
            }
        }
    }

    #[test]
    fn failed_or_interrupted_probe_attempts_finish_and_checks_restoration() {
        // In-memory fault injection only. No OS access, Codex or signing.
        for fault in [
            "deny",
            "wrong-session",
            "wrong-code",
            "wrong-decision",
            "interrupted",
            "bad-receipt",
            "bad-status",
            "unconfirmed",
            "read-failed",
            "wake",
            "restore-failed",
            "finish-failed",
            "finish-id",
            "finish-mode",
            "finish-state",
            "finish-call",
            "finish-audit",
            "finish-restore",
            "complete",
        ] {
            let target = selection(DNS, "finish").unwrap().0;
            let end = match fault {
                "deny" | "wrong-decision" => End::Deny,
                "wake" => End::Revoke,
                _ => End::Finish,
            };
            let mut scope = request(&target, "");
            let until = now() + 300;
            let mut statuses = 0;
            let mut receipts = json!({});
            let mut calls = Vec::new();
            let mut observations = Vec::new();
            let mut rpc = |_: i32, name: &str, args: Value, _: bool| {
                calls.push(name.to_owned());
                match name {
                    "mac_list_operations" => json!({"preview":false,"project":"proj","network":[
                        {"operation":target.operation(),"resource":target.resource(false),"seconds":300}]}),
                    "mac_check_network" => preflight(&target, &args),
                    "mac_request_network" => {
                        scope.reason = args["reason"].as_str().unwrap().into();
                        let code = if fault == "wrong-code" {
                            "bad".to_owned()
                        } else {
                            scope.check_code()
                        };
                        json!({"scope":scope,"checkCode":code,"state":"waiting","revokedByPhone":false,"remaining":0})
                    }
                    "mac_status" => {
                        statuses += 1;
                        if fault == "wrong-session" {
                            scope.session = "other".into();
                        }
                        let state = match statuses {
                            1 if fault == "deny" => "denied",
                            1 => "active",
                            2 => "applied",
                            _ => "revoked",
                        };
                        let expires = if statuses == 1 {
                            now() + 60
                        } else if fault == "bad-status" {
                            until + 1
                        } else {
                            until
                        };
                        json!({"state":state,"scope":scope,"networkRounds":false,"remaining":u8::from(state=="active"),
                            "until":expires,"revokedByPhone":false})
                    }
                    "get_status" => json!({"preview":false,"task":{"id":scope.id,"state":"active"},
                        "step":{"id":scope.id,"callId":args["step"]["callId"],"receipt":null,"expectedRemaining":1,"guardRequired":false}}),
                    "mac_perform" => {
                        assert_eq!(args["expectedRemaining"], 1);
                        assert_ne!(fault, "interrupted", "simulated RPC interruption");
                        let receipt = json!({"state":"applied","preview":false,"remaining":0,"until":until,
                            "callId":args["callId"],"expectedRemaining":1,"ok":true,"auditRecorded":fault!="bad-receipt"});
                        receipts[args["callId"].as_str().unwrap()] = receipt.clone();
                        receipt
                    }
                    "mac_current_task" => {
                        json!({"preview":false,"networkConfirmed":fault!="unconfirmed","roundCheck":format!("nr1-{}",devkey::random()),"appliedCallId":receipts.as_object().unwrap().keys().next(),
                        "secondsLeft":295,"receipts":receipts,"grant":{
                        "state":"applied","scope":scope,"remaining":0,"networkRounds":false,"until":until,"revokedByPhone":false}})
                    }
                    "mac_finish" => {
                        assert_eq!(args, json!({"id":scope.id}));
                        let applied = fault != "deny";
                        json!({"finished":fault!="finish-failed",
                            "id":if fault=="finish-id" {"wrong"}else{&scope.id},
                            "preview":fault=="finish-mode","auditRecorded":fault!="finish-audit",
                            "stateBeforeFinish":if !applied || fault=="finish-state" {"denied"}else{"applied"},
                            "appliedCallId":if fault=="finish-call" {json!("stale")}else{json!(receipts.as_object().unwrap().keys().next())},
                            "restoredOnFinish":applied && fault!="finish-restore"})
                    }
                    _ => unreachable!(),
                }
            };
            let result = plan(&target, end).exercise(
                &mut rpc,
                20,
                |step, _| {
                    observations.push(step);
                    ensure!(
                        !matches!(
                            (step, fault),
                            (Step::Applied, "read-failed") | (Step::Restored, "restore-failed")
                        ),
                        "observation failed"
                    );
                    Ok(())
                },
                |_, _| {},
            );
            if fault == "wrong-code" {
                assert!(!calls.iter().any(|v| v == "mac_finish"));
            } else {
                assert_eq!(calls.last().unwrap(), "mac_finish", "{fault}");
            }
            assert_eq!(observations.last(), Some(&Step::Restored), "{fault}");
            assert_eq!(
                calls.iter().filter(|s| *s == "mac_perform").count(),
                usize::from(!matches!(
                    fault,
                    "deny" | "wrong-session" | "wrong-code" | "wrong-decision"
                )),
                "{fault}"
            );
            assert_eq!(
                result.is_ok(),
                matches!(fault, "deny" | "complete"),
                "{fault}"
            );
            if matches!(
                fault,
                "wake" | "read-failed" | "restore-failed" | "finish-failed"
            ) {
                assert!(observations.contains(&Step::Applied), "{fault}");
            }
            if fault == "unconfirmed" {
                assert!(!observations.contains(&Step::Applied));
            }
        }
    }
}
