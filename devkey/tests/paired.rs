//! Operator-assisted acceptance. This target deliberately has no signing code.
#[path = "support/client.rs"]
mod client;
#[path = "support/locked.rs"]
mod locked;
use std::io::IsTerminal;

#[test]
#[ignore = "requires an already paired preview Mac, iPhone and Codex CLI"]
fn paired_preview() {
    assert_eq!(
        (std::env::consts::OS, std::env::consts::ARCH),
        ("macos", "aarch64"),
        "requires Apple Silicon macOS"
    );
    assert_ne!(unsafe { libc::geteuid() }, 0);
    let mode =
        std::env::var("DEVKEY_PAIRED_TEST").expect("select revoke, wake, lock-check or locked");
    assert!(matches!(
        mode.as_str(),
        "revoke" | "wake" | "locked" | "lock-check"
    ));
    let mut watch = if matches!(mode.as_str(), "locked" | "lock-check") {
        assert!(
            std::io::stdin().is_terminal()
                && std::io::stdout().is_terminal()
                && std::io::stderr().is_terminal(),
            "use a private interactive terminal"
        );
        Some(locked::Watch::new().expect("cannot establish lock test baseline"))
    } else {
        None
    };
    if mode == "lock-check" {
        eprintln!(
            "只检查 Mac 锁屏标志，不提交审批申请。45 秒内按 Control + Command + Q，看到锁屏后等待至少 6 秒，再由本人解锁。"
        );
        let count = watch
            .take()
            .unwrap()
            .preflight()
            .expect("lock indication was missing, inconsistent or interrupted");
        println!("锁屏标志预检通过，累计 {count} 个样本。未运行 Codex 或手机审批。");
        return;
    }
    let helper =
        std::env::var("DEVKEY_PAIRED_HELPER").expect("supply the absolute installed helper path");
    assert!(std::path::Path::new(&helper).ends_with("DevKey.app/Contents/Helpers/devkey"));
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".devkey");
    assert!(
        home.join("control.sock").try_exists().unwrap(),
        "start the paired preview first"
    );
    let mut session = client::Session::new();
    let session_home = session.home.clone();
    client::run(&mut session, &helper, &home, |tool| {
        let deployment = tool(19, "get_deployment", serde_json::json!({}), true);
        assert_eq!(deployment["bindingChecked"], true);
        assert_eq!(deployment["preview"], true);
        let mut sample = |step| watch.as_mut().is_some_and(|v| v.checkpoint(step));
        let monitor = if mode == "locked" {
            Some(&mut sample as &mut dyn FnMut(client::Checkpoint) -> bool)
        } else {
            None
        };
        let (scope, pin) = client::probe(tool, &home, mode == "wake", monitor, |scope, action| {
            match action {
                "lock" => eprintln!(
                    "请先核对项目 {}、核对码 {}、申请 {}、目标 {} 和理由「{}」。暂勿批准。45 秒内按 Control + Command + Q 锁定 Mac，看到锁屏后等 5 秒再从 iPhone 仅批准本次。看到网络测试中后撤销。待恢复并等 5 秒再自行解锁。",
                    scope.project,
                    scope.check_code(),
                    scope.id,
                    scope.resource,
                    scope.reason
                ),
                "once" => eprintln!(
                    "在 iPhone 刷新，核对项目 {}、核对码 {}、申请 {}、目标 {} 和理由「{}」，仅批准本次。",
                    scope.project,
                    scope.check_code(),
                    scope.id,
                    scope.resource,
                    scope.reason
                ),
                "wake" => eprintln!("请通过苹果菜单让 Mac 睡眠，约 15 秒后唤醒。请勿手动撤销。"),
                "revoke" => eprintln!("请在 iPhone 刷新并撤销同一申请 {}。", scope.id),
                _ => unreachable!(),
            }
        });
        if let Some(watch) = watch {
            client::check_locked_round(
                client::command(&session_home, &helper).env("DEVKEY_HOME", &home),
                &scope,
                &pin,
            );
            let count = watch.finish().expect("Mac lock evidence incomplete");
            println!(
                "Mac 锁屏验收通过，7 个阶段及本机恢复复查均有锁定标志，累计 {count} 个样本。仅验证模拟 SOCKS。"
            );
        }
    });
}

#[test]
fn wake_evidence_requires_the_exact_cause_and_request() {
    use client::check_events;
    use serde_json::json;
    let mut events: Vec<_>=["requested","once","reserved","completed","network_restored","wake_revoked","finished"]
        .into_iter().map(|event|json!({"id":if matches!(event,"network_restored"|"wake_revoked"){"-"}else{"a"},"event":event})).collect();
    assert!(check_events(&events, "a", true));
    assert!(!check_events(&events, "b", true));
    assert!(!check_events(&events, "a", false));
    events.remove(5);
    assert!(!check_events(&events, "a", true));
    events.insert(4, json!({"id":"a","event":"revoke"}));
    assert!(check_events(&events, "a", false));
    assert!(!check_events(&events, "a", true));
    events.swap(4, 5);
    assert!(!check_events(&events, "a", false));
}

#[test]
fn locked_readback_requires_one_restored_attempt_on_this_preview() {
    use serde_json::json;
    let report = json!({"id":"item","preview":true,"operation":"network.socks","state":"revoked",
        "progress":{"attempt":1,"recovery":"restored"},"readiness":"ready","stopped":false,"recoveryRequired":false,"roundMatched":true,"confirmed":true});
    assert!(client::locked_recovery(&report, "item"));
    assert!(!client::locked_recovery(&report, "other"));
    for (path, bad) in [
        ("/preview", json!(false)),
        ("/state", json!("finished")),
        ("/operation", json!("network.vpn")),
        ("/progress/attempt", json!(2)),
        ("/progress/recovery", json!("unknown")),
        ("/readiness", json!("busy")),
        ("/stopped", json!(true)),
        ("/recoveryRequired", json!(true)),
        ("/roundMatched", json!(false)),
        ("/confirmed", json!(false)),
    ] {
        let mut changed = report.clone();
        *changed.pointer_mut(path).unwrap() = bad;
        assert!(!client::locked_recovery(&changed, "item"));
    }
}

#[test]
fn locked_probe_stops_before_effect_on_early_approval_or_missing_evidence() {
    use client::Checkpoint;
    use serde_json::{Value, json};
    use std::{
        fs,
        panic::{AssertUnwindSafe, catch_unwind},
    };
    for failure in [
        "start",
        "early",
        "scope",
        "waiting",
        "approved",
        "performing",
        "applied",
        "wrong-revoke",
        "missing-pin",
        "unconfirmed",
    ] {
        let lab = client::Session::new();
        let path = lab.home.join("pending-network.json");
        fs::write(lab.home.join("audit.jsonl"), []).unwrap();
        let id = devkey::random();
        let mut grant = Value::Null;
        let receipt = json!({"preview":true,"ok":true,"state":"applied","expectedRemaining":1,"auditRecorded":true,"until":devkey::now()+60});
        let mut performed = 0;
        let mut cleanup = Vec::new();
        let mut checkpoints = Vec::new();
        let mut tool = |seq: i32, name: &str, args: Value, _ok: bool| -> Value {
            match name {
                "mac_list_operations" => {
                    json!({"preview":true,"project":"demo","network":[{"operation":"network.socks","resource":"preview|local"}]})
                }
                "mac_request_network" => {
                    let scope = devkey::Scope {
                        mac: "mac".into(),
                        id: id.clone(),
                        session: "fixture".into(),
                        uid: unsafe { libc::geteuid() },
                        project: "demo".into(),
                        operation: "network.socks".into(),
                        resource: "preview|local".into(),
                        reason: args["reason"].as_str().unwrap().into(),
                        deadline: devkey::now() + 120,
                    };
                    grant = json!({"scope":scope,"state":"waiting","checkCode":scope.check_code(),"remaining":0,"revokedByPhone":false});
                    grant.clone()
                }
                "mac_status" if seq == 22 => {
                    if failure == "early" {
                        grant["state"] = json!("active");
                        grant["remaining"] = json!(1);
                    }
                    if failure == "scope" {
                        grant["scope"]["session"] = json!("swapped");
                    }
                    grant.clone()
                }
                "mac_wait_for_approval" => {
                    grant["state"] = json!("active");
                    grant["remaining"] = json!(1);
                    grant.clone()
                }
                "get_status" if seq == 399 => {
                    json!({"step":{"id":id,"callId":"probe","expectedRemaining":1,"receipt":null,"guardRequired":false}})
                }
                "mac_perform" => {
                    performed += 1;
                    fs::write(&path, []).unwrap();
                    receipt.clone()
                }
                "mac_current_task" => {
                    grant["state"] = json!("applied");
                    json!({"grant":grant,"preview":true,"appliedCallId":"probe",
                        "networkConfirmed":failure!="unconfirmed",
                        "roundCheck":(failure!="missing-pin").then(||format!("nr1-{}",devkey::random()))})
                }
                "get_status" => json!({"step":{"receipt":receipt,"guardRequired":true}}),
                "mac_status" => {
                    grant["state"] = json!("revoked");
                    grant["remaining"] = json!(0);
                    grant.clone()
                }
                "mac_finish" => {
                    cleanup.push((seq, args));
                    if path.exists() {
                        fs::remove_file(&path).unwrap();
                    }
                    json!({"finished":true})
                }
                _ => panic!("unexpected tool"),
            }
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            client::probe(
                &mut tool,
                &lab.home,
                false,
                Some(&mut |point| {
                    checkpoints.push(point);
                    !matches!(
                        (failure, point),
                        ("start", Checkpoint::Start)
                            | ("waiting", Checkpoint::Waiting)
                            | ("approved", Checkpoint::Approved)
                            | ("performing", Checkpoint::Performing)
                            | ("applied", Checkpoint::Applied)
                    )
                }),
                |_, _| {},
            )
        }));
        assert!(result.is_err(), "{failure}");
        assert_eq!(
            performed,
            usize::from(matches!(
                failure,
                "applied" | "wrong-revoke" | "missing-pin" | "unconfirmed"
            )),
            "{failure}"
        );
        assert_eq!(cleanup, [(802, json!({"id":id}))], "{failure}");
        assert!(!path.exists());
        let last = match failure {
            "start" | "early" | "scope" => Checkpoint::Start,
            "waiting" => Checkpoint::Waiting,
            "approved" => Checkpoint::Approved,
            "performing" | "missing-pin" | "unconfirmed" => Checkpoint::Performing,
            _ => Checkpoint::Applied,
        };
        assert_eq!(checkpoints.last(), Some(&last), "{failure}");
    }
}
