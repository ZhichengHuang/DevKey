use super::*;
use serde_json::{Value, json};

const OPEN: &str = "管理本站云端客户端";
const START: &str = "撤销本站客户端";
const CONFIRM: &str = "确认签名撤销此客户端";
const FAILED: &str = "无法核对设备，请检查站点是否开放管理、登录状态和网络。";
const SUCCESS: &str = "已确认撤销。请另行核对已发令牌，快照网关可能仍可用至过期。";

fn row(id: &str) -> String {
    format!("核对客户端 1 · 未撤销\n{id}")
}

fn setup_clients(fault: &'static str) -> (Headless, Arc<StubNetwork>, String) {
    let id = URL_SAFE_NO_PAD.encode([3; 32]);
    let selected = id.clone();
    let (app, net) = open_on(OPEN, "clients", move |body| {
        let q: Value = serde_json::from_str(body).unwrap();
        let kind = q["client_action"].as_str().unwrap();
        let mut r = json!({"owner":session().id,"session_id":label(&session()).unwrap(),
            "resource":URL_SAFE_NO_PAD.encode([4;32]),"nonce":q["nonce"],
            "kind":if kind=="revoke" {"revoked"} else {kind},"after":"","more":false,
            "clients":[{"device":selected,"revoked":kind=="revoke"}]});
        if kind == "inspect" {
            match fault {
                "device" => r["clients"][0]["device"] = json!(URL_SAFE_NO_PAD.encode([8; 32])),
                "account" => r["owner"] = json!(URL_SAFE_NO_PAD.encode([8; 32])),
                "session" => r["session_id"] = json!(URL_SAFE_NO_PAD.encode([8; 16])),
                "resource" => r["resource"] = json!(URL_SAFE_NO_PAD.encode([8; 32])),
                "nonce" => r["nonce"] = json!(URL_SAFE_NO_PAD.encode([8; 32])),
                "revoked" => r["clients"][0]["revoked"] = json!(true),
                _ => {}
            }
        }
        if kind == "revoke" {
            assert_eq!(q["device"], selected);
            assert!(q["signature"].is_string());
            if fault == "lost" {
                return "DENIED\n".into();
            }
            if fault == "receipt" {
                r["clients"][0]["revoked"] = json!(false);
            }
        }
        r.to_string()
    });
    (app, net, id)
}

#[test]
fn client_detail_refuses_changed_scope_or_device_before_signing() {
    for fault in [
        "device", "account", "session", "resource", "nonce", "revoked",
    ] {
        let (mut app, net, id) = setup_clients(fault);
        app.wait_for(&row(&id)).unwrap();
        assert!(!app.shows(START));
        app.press(&row(&id)).unwrap();
        app.wait_for(FAILED).unwrap();
        assert!(!app.shows(START) && !app.shows(CONFIRM));
        assert_eq!(net.requests().len(), 2);
    }
}

#[test]
fn client_revoke_needs_foreground_confirmation_and_a_matching_receipt() {
    for fault in ["ok", "leave", "expire", "lost", "receipt"] {
        let (mut app, net, id) = setup_clients(fault);
        app.wait_for(&row(&id)).unwrap();
        app.press(&row(&id)).unwrap();
        app.wait_for(START).unwrap();
        app.press(START).unwrap();
        app.wait_for(CONFIRM).unwrap();
        assert_eq!(net.requests().len(), 2);
        match fault {
            "leave" => {
                app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                    .unwrap();
            }
            "expire" => app.fast_forward(Duration::from_secs(65)).unwrap(),
            _ => {
                app.press(CONFIRM).unwrap();
                app.wait_for(if fault == "ok" {
                    SUCCESS
                } else {
                    "撤销结果未确认，请重新查询设备状态，勿直接重试。"
                })
                .unwrap();
            }
        }
        assert!(!app.shows(CONFIRM) && !app.shows(START));
        assert_eq!(
            net.requests().len(),
            if matches!(fault, "leave" | "expire") {
                2
            } else {
                3
            }
        );
        assert_eq!(app.shows(SUCCESS), fault == "ok");
        assert!(app.screen().clipboard().is_none());
    }
}

#[test]
#[ignore = "requires an isolated account Worker and test-only transport"]
fn account_client_with_worker() {
    let id = std::env::var("DEVKEY_TEST_CLIENT_ID").unwrap();
    let (mut app, net) = open_on(OPEN, "clients", |body| {
        println!("\nPOST_CLIENT={body}");
        let mut reply = String::new();
        assert!(std::io::stdin().read_line(&mut reply).unwrap() > 0);
        reply
    });
    app.wait_for("下一页客户端").unwrap();
    app.press("下一页客户端").unwrap();
    app.wait_for(&row(&id)).unwrap();
    app.press(&row(&id)).unwrap();
    app.wait_for(START).unwrap();
    let pin = std::env::var("DEVKEY_TEST_DEVICE_PIN").unwrap();
    assert!(app.screen().texts().join("").contains(&pin));
    confirm(&mut app, &net, START, CONFIRM);
    app.wait_for(SUCCESS).unwrap();
    assert!(!app.shows(START));
    app.press("重新查看第一页").unwrap();
    app.wait_for("下一页客户端").unwrap();
    app.press("下一页客户端").unwrap();
    app.wait_for(&format!("核对客户端 1 · 已撤销\n{id}"))
        .unwrap();
    assert_eq!(net.requests().len(), 6);
}

const PAID_OPEN: &str = "管理设备计费许可";
const PAID_STOP: &str = "仅停用计费文本生成";
const PAID_CONFIRM: &str = "确认签名停用计费";
const PAID_OK: &str = "已复查，计费许可已停用。客户端登记和登录会话保留，已提交的请求仍可能计费。";
const PAID_UNKNOWN: &str = "计费许可停用结果未确认，请重新查询，勿直接重试。";

fn paid_row(id: &str) -> String {
    format!("核对客户端 1 · 未撤销 · 计费许可开启\n{id}")
}

#[test]
fn paid_access_needs_separate_confirmation_and_fresh_readback() {
    for fault in [
        "ok",
        "leave",
        "expire",
        "wrong_scope",
        "stale",
        "lost",
        "receipt",
        "readback",
    ] {
        let id = URL_SAFE_NO_PAD.encode([3; 32]);
        let selected = id.clone();
        let changed = std::sync::atomic::AtomicBool::new(false);
        let (mut app, net) = open_on(PAID_OPEN, "streams/clients", move |body| {
            use std::sync::atomic::Ordering::SeqCst;
            let q: Value = serde_json::from_str(body).unwrap();
            let op = q["client_action"].as_str().unwrap();
            assert!(matches!(op, "list" | "inspect" | "disable_text"));
            let write = op == "disable_text";
            if write {
                assert!(!changed.swap(true, SeqCst));
                assert_eq!(q["device"], selected);
                assert!(!q["signature"].as_str().unwrap().is_empty());
                if fault == "lost" {
                    return "DENIED\n".into();
                }
            }
            let disabled = changed.load(SeqCst) && (write || fault != "readback")
                || (op == "inspect" && fault == "stale");
            let mut r = json!({"owner":session().id,"session_id":label(&session()).unwrap(),
                "scope":"paid_text","resource":URL_SAFE_NO_PAD.encode([4;32]),"nonce":q["nonce"],
                "kind":if write {"text_disabled"} else {op},"after":"","more":false,
                "clients":[{"device":selected,"revoked":false,
                    "text_access":if disabled {"disabled"} else {"enabled"}}]});
            if fault == "wrong_scope" && op == "inspect" {
                r["scope"] = json!("registration");
            }
            if fault == "receipt" && write {
                r["kind"] = json!("revoked");
            }
            r.to_string()
        });
        app.wait_for(&paid_row(&id)).unwrap();
        assert!(!app.shows(START) && !app.shows(PAID_STOP));
        app.press(&paid_row(&id)).unwrap();
        if matches!(fault, "wrong_scope" | "stale") {
            app.wait_for(FAILED).unwrap();
            assert!(!app.shows(PAID_STOP));
            assert_eq!(net.requests().len(), 2);
            continue;
        }
        app.wait_for(PAID_STOP).unwrap();
        assert!(!app.shows(START));
        app.press(PAID_STOP).unwrap();
        app.wait_for(PAID_CONFIRM).unwrap();
        assert_eq!(net.requests().len(), 2);
        match fault {
            "leave" => {
                app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                    .unwrap();
            }
            "expire" => app.fast_forward(Duration::from_secs(65)).unwrap(),
            _ => {
                app.press(PAID_CONFIRM).unwrap();
                app.wait_for(if fault == "ok" { PAID_OK } else { PAID_UNKNOWN })
                    .unwrap();
            }
        }
        assert!(!app.shows(PAID_STOP) && !app.shows(START) && !app.shows(PAID_CONFIRM));
        assert_eq!(app.shows(PAID_OK), fault == "ok");
        assert_eq!(
            net.requests().len(),
            match fault {
                "leave" | "expire" => 2,
                "lost" | "receipt" => 3,
                _ => 4,
            }
        );
        assert!(app.screen().clipboard().is_none());
    }
}

#[test]
#[ignore = "requires an isolated account Worker and test-only transport"]
fn paid_client_with_worker() {
    let id = std::env::var("DEVKEY_TEST_CLIENT_ID").unwrap();
    let (mut app, net) = open_on(PAID_OPEN, "streams/clients", |body| {
        println!("\nPOST_PAID={body}");
        let mut reply = String::new();
        assert!(std::io::stdin().read_line(&mut reply).unwrap() > 0);
        reply
    });
    app.wait_for("下一页客户端").unwrap();
    app.press("下一页客户端").unwrap();
    app.wait_for(&paid_row(&id)).unwrap();
    app.press(&paid_row(&id)).unwrap();
    app.wait_for(PAID_STOP).unwrap();
    assert!(!app.shows(START));
    confirm(&mut app, &net, PAID_STOP, PAID_CONFIRM);
    app.wait_for(PAID_OK).unwrap();
    assert!(!app.shows(PAID_STOP) && !app.shows(START));
    app.press("重新查看第一页").unwrap();
    app.wait_for("下一页客户端").unwrap();
    app.press("下一页客户端").unwrap();
    app.wait_for(&format!("核对客户端 1 · 未撤销 · 计费许可已停用\n{id}"))
        .unwrap();
    assert_eq!(net.requests().len(), 7);
}
