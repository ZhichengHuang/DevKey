//! Operator-assisted acceptance. This target deliberately has no signing code.
#[path = "support/client.rs"]
mod client;
#[path = "support/locked.rs"]
mod locked;
use client::Checkpoint;
#[cfg(test)]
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
    let mode = std::env::var("DEVKEY_PAIRED_TEST")
        .expect("select deny, locked-deny, revoke, wake, lock-check or locked");
    assert!(matches!(
        mode.as_str(),
        "deny" | "locked-deny" | "revoke" | "wake" | "locked" | "lock-check"
    ));
    if matches!(
        mode.as_str(),
        "deny" | "locked-deny" | "locked" | "lock-check"
    ) {
        assert!(
            std::io::stdin().is_terminal()
                && std::io::stdout().is_terminal()
                && std::io::stderr().is_terminal(),
            "use a private interactive terminal"
        );
    }
    if mode == "lock-check" {
        eprintln!(
            "只检查 Mac 锁屏标志，不提交审批申请。45 秒内按 Control + Command + Q，看到锁屏后等待至少 6 秒，再由本人解锁。"
        );
        let count = locked::Watch::new()
            .expect("cannot establish lock test baseline")
            .preflight()
            .expect("lock indication was missing, inconsistent or interrupted");
        println!("锁屏标志预检通过，累计 {count} 个样本。未运行 Codex 或手机审批。");
        return;
    }
    let helper =
        std::env::var("DEVKEY_PAIRED_HELPER").expect("supply the absolute installed helper path");
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".devkey");
    run_preview(&mode, &helper, &home);
}

pub fn run_preview(mode: &str, helper: &str, home: &std::path::Path) {
    assert!(matches!(
        mode,
        "check" | "deny" | "locked-deny" | "locked" | "wake" | "revoke"
    ));
    assert!(std::path::Path::new(helper).ends_with("DevKey.app/Contents/Helpers/devkey"));
    let mut watch = match mode {
        "locked" => Some(locked::Watch::new()),
        "locked-deny" => Some(locked::Watch::for_denial()),
        _ => None,
    }
    .transpose()
    .expect("cannot establish lock test baseline");
    assert!(
        home.join("control.sock").try_exists().unwrap(),
        "start the paired preview first"
    );
    let mut session = client::Session::new();
    let session_home = session.home.clone();
    client::run(&mut session, helper, home, |tool| {
        if mode == "check" {
            client::preview_ready(tool);
            return;
        }
        let mut sample = |step| watch.as_mut().is_some_and(|v| v.checkpoint(step));
        let monitor = if matches!(mode, "locked" | "locked-deny") {
            Some(&mut sample as &mut dyn FnMut(Checkpoint) -> bool)
        } else {
            None
        };
        if matches!(mode, "deny" | "locked-deny") {
            let scope = client::deny_probe(tool, home, monitor, |scope| {
                eprintln!(
                    "请核对项目 {}、核对码 {}、申请 {}、目标 {} 和理由「{}」。请勿批准。",
                    scope.project,
                    scope.check_code(),
                    scope.id,
                    scope.resource,
                    scope.reason
                );
                if mode == "locked-deny" {
                    eprintln!(
                        "暂勿决定。45 秒内按 Control + Command + Q，看到 Mac 锁屏后等 5 秒。再从 iPhone 刷新，仅拒绝此申请。等 10 秒再自行解锁。"
                    );
                } else {
                    eprintln!("在 iPhone 刷新，仅拒绝此申请。");
                }
            });
            client::check_denial(
                client::command(&session_home, helper).env("DEVKEY_HOME", home),
                &scope,
            );
            if let Some(watch) = watch {
                let count = watch.finish().expect("Mac lock evidence incomplete");
                println!("4 个阶段及本机拒绝复查均有锁定标志，累计 {count} 个样本。");
            }
            println!("已核实手机拒绝、结束回执和审计，模拟 SOCKS 执行尝试为 0 次。");
            return;
        }
        let (scope, pin) = client::probe(tool, home, mode == "wake", monitor, |scope, action| {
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
                client::command(&session_home, helper).env("DEVKEY_HOME", home),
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
                "get_deployment" | "mac_list_operations" | "mac_check_network" => {
                    preview_reply(name)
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
                        details: None,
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

#[cfg(test)]
fn preview_reply(name: &str) -> serde_json::Value {
    use serde_json::json;
    match name {
        "get_deployment" => json!({"bindingChecked":true,"preview":true,"scope":"macConnection",
            "name":"demo","approvalMethod":"pairedIPhone","app":true,"phoneRevoked":false,
            "stopped":false,"recoveryRequired":false}),
        "mac_list_operations" => json!({"project":"demo","preview":true,
            "approvalPolicy":{"operations":{"network.socks":{"effect":"simulation"}}},
            "network":[{"operation":"network.socks","resource":"preview|local"}]}),
        "mac_check_network" => json!({"project":"demo","preview":true,"scope":"macConnection",
            "operation":"network.socks","resource":"preview|local","readiness":"ready"}),
        _ => panic!("unexpected tool"),
    }
}

#[test]
fn preview_check_is_read_only_and_rejects_unbound_or_changed_targets() {
    use serde_json::json;
    let mut calls = Vec::new();
    client::preview_ready(&mut |_, name, args, ok| {
        assert!(ok);
        calls.push(name.to_owned());
        assert_eq!(
            args,
            if name == "mac_check_network" {
                json!({"operation":"network.socks","resource":"preview|local"})
            } else {
                json!({})
            }
        );
        preview_reply(name)
    });
    assert_eq!(
        calls,
        ["get_deployment", "mac_list_operations", "mac_check_network"]
    );
    for (stage, key, value) in [
        (0, "/bindingChecked", json!(false)),
        (0, "/preview", json!(false)),
        (0, "/app", json!(false)),
        (0, "/phoneRevoked", json!(true)),
        (0, "/stopped", json!(true)),
        (0, "/recoveryRequired", json!(true)),
        (0, "/approvalMethod", json!(null)),
        (0, "/scope", json!("other")),
        (
            1,
            "/approvalPolicy/operations/network.socks/effect",
            json!("system"),
        ),
        (1, "/project", json!("other")),
        (1, "/preview", json!(false)),
        (1, "/network/0/resource", json!("system|local")),
        (
            1,
            "/network",
            json!([{"operation":"network.socks","resource":"preview|local"},
            {"operation":"network.socks","resource":"preview|other"}]),
        ),
        (2, "/readiness", json!("busy")),
        (2, "/preview", json!(false)),
        (2, "/resource", json!("preview|other")),
        (2, "/project", json!("other")),
    ] {
        let count = std::cell::Cell::new(0);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            client::preview_ready(&mut |_, name, _, _| {
                count.set(count.get() + 1);
                let mut reply = preview_reply(name);
                if calls[stage] == name {
                    *reply.pointer_mut(key).unwrap() = value.clone();
                }
                reply
            })
        }));
        assert!(result.is_err(), "{key}");
        assert_eq!(count.get(), stage + 1);
    }
}

#[test]
fn denial_never_performs_even_after_approval_or_lost_evidence() {
    use serde_json::{Value, json};
    use std::{
        fs,
        panic::{AssertUnwindSafe, catch_unwind},
    };
    for case in [
        "control",
        "early",
        "approved",
        "changed",
        "interrupted",
        "lost-lock",
        "wrong-finish",
        "wrong-lookup",
        "pending",
        "live",
        "wrong-id",
        "executed",
        "replaced",
        "truncated",
    ] {
        let lab = client::Session::new();
        let log = lab.home.join("audit.jsonl");
        fs::write(&log, []).unwrap();
        let id = devkey::random();
        let mut pending = Value::Null;
        let mut calls = Vec::new();
        let mut finishes = Vec::new();
        let done = json!({"id":id,"preview":true,"finished":true,"stateBeforeFinish":"denied",
            "appliedCallId":null,"restoredOnFinish":false,"auditRecorded":true});
        let mut tool = |_: i32, name: &str, args: Value, ok: bool| {
            calls.push(name.to_owned());
            assert!(ok);
            match name {
                "get_deployment" | "mac_list_operations" | "mac_check_network" => {
                    preview_reply(name)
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
                        details: None,
                        deadline: devkey::now() + 120,
                    };
                    pending = json!({"scope":scope,"state":"waiting","checkCode":scope.check_code(),
                        "remaining":0,"revokedByPhone":false});
                    pending.clone()
                }
                "mac_status" | "mac_wait_for_approval" => {
                    assert_eq!(args, json!({"id":id}));
                    if name == "mac_wait_for_approval" || case == "early" {
                        assert_ne!(case, "interrupted");
                        pending["state"] = json!("denied");
                        if case == "changed" {
                            pending["scope"]["session"] = json!("other");
                        }
                        if case == "approved" {
                            pending["state"] = json!("active");
                            pending["remaining"] = json!(1);
                        }
                    }
                    pending.clone()
                }
                "mac_finish" => {
                    finishes.push(args);
                    let mut rows = String::new();
                    for event in ["requested", "deny", "finished"] {
                        let key = if case == "wrong-id" && event == "deny" {
                            "other"
                        } else {
                            &id
                        };
                        rows.push_str(&format!("{}\n", json!({"id":key,"event":event})));
                    }
                    match case {
                        "executed" => {
                            rows.push_str(&format!("{}\n", json!({"id":id,"event":"reserved"})))
                        }
                        "pending" => fs::write(lab.home.join("pending-network.json"), []).unwrap(),
                        "replaced" => {
                            fs::write(&log, &rows).unwrap();
                            fs::rename(&log, lab.home.join("old.jsonl")).unwrap();
                        }
                        "truncated" => {
                            rows.pop();
                        }
                        "wrong-finish" => return json!({"id":"other"}),
                        _ => {}
                    }
                    fs::write(&log, rows).unwrap();
                    done.clone()
                }
                "get_status" => {
                    assert_eq!(args, json!({"finishId":id}));
                    let mut report = json!({"finishReceipt":done,"task":null,"liveGrants":0});
                    if case == "wrong-lookup" {
                        report["finishReceipt"]["id"] = json!("other");
                    }
                    if case == "live" {
                        report["liveGrants"] = json!(1);
                    }
                    report
                }
                _ => panic!("unexpected tool"),
            }
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            client::deny_probe(
                &mut tool,
                &lab.home,
                Some(&mut |point| case != "lost-lock" || point != Checkpoint::Denied),
                |_| {},
            )
        }));
        assert_eq!(result.is_ok(), case == "control", "{case}");
        assert_eq!(finishes, [json!({"id":id})], "{case}");
        assert!(!calls.iter().any(|name| name == "mac_perform"), "{case}");
        assert_eq!(
            calls.iter().filter(|n| *n == "mac_request_network").count(),
            1
        );
    }
}
