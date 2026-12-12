use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey::{Config, Handler, Manager, Phone, Scope, now, random};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone, Default)]
struct Fake {
    full: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    fail: bool,
}
impl Handler for Fake {
    fn record(&mut self, _: u64, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::ensure!(!self.full.load(Ordering::SeqCst), "disk full");
        Ok(())
    }
    fn restart(&mut self) -> anyhow::Result<()> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        anyhow::ensure!(!self.fail, "unavailable");
        Ok(())
    }
}
fn key(n: u8) -> SigningKey {
    SigningKey::from_slice(&[n; 32]).unwrap()
}
fn public(n: u8) -> String {
    B64.encode(key(n).verifying_key().to_encoded_point(false).as_bytes())
}
fn config() -> Config {
    Config {
        mac: random(),
        project: "Test".into(),
        uid: 501,
        service: "preview".into(),
        reader: public(1),
        approver: public(2),
    }
}
fn setup(fake: Fake) -> (Manager<Fake>, Scope, u64) {
    let mut m = Manager::new(config(), fake, false).unwrap();
    let at = now();
    let s = m
        .local("session", "mac_request", json!({"reason":"test"}), at)
        .unwrap();
    (m, serde_json::from_value(s["scope"].clone()).unwrap(), at)
}
fn sign(s: &Scope, action: &str) -> Phone {
    let sig: Signature = key(2).sign(s.message(action).as_bytes());
    Phone {
        id: s.id.clone(),
        action: action.into(),
        signature: B64.encode(sig.to_der().as_bytes()),
    }
}
#[test]
fn only_registered_test_labels_and_separate_keys() {
    let mut c = config();
    for bad in [
        "preview",
        "com.apple.any",
        "devkey.test.",
        "devkey.test.foo/bar",
        "devkey.test.foo\nargs",
    ] {
        c.service = bad.into();
        assert!(c.validate(true).is_err());
    }
    c.service = "devkey.test.worker".into();
    assert!(c.validate(true).is_ok());
    assert!(c.validate(false).is_err());
    c.reader = c.approver.clone();
    assert!(c.validate(true).is_err());
}
#[test]
fn stale_decision_and_expiry() {
    let (mut m, s, t) = setup(Fake::default());
    assert!(m.phone(sign(&s, "once"), t + 120).is_err());
    for (action, seconds) in [("once", 60), ("session", 1800)] {
        let (mut m, s, t) = setup(Fake::default());
        m.phone(sign(&s, action), t).unwrap();
        assert!(
            m.local(
                "session",
                "mac_perform",
                json!({"id":s.id,"callId":"late"}),
                t + seconds
            )
            .is_err()
        );
        assert_eq!(m.snapshot()["grants"][0]["state"], "expired");
    }
}
#[test]
fn rollback_latches_stop() {
    let (mut m, s, t) = setup(Fake::default());
    m.phone(sign(&s, "session"), t).unwrap();
    m.tick(t - 60);
    m.tick(t);
    assert_eq!(m.snapshot()["stopped"], true);
    assert_eq!(m.snapshot()["grants"][0]["state"], "revoked");
}
#[test]
fn failed_calls_consume_budget_and_are_idempotent() {
    let fake = Fake {
        fail: true,
        ..Fake::default()
    };
    let (mut m, s, t) = setup(fake.clone());
    m.phone(sign(&s, "once"), t).unwrap();
    for _ in 0..2 {
        let a = m
            .local(
                "session",
                "mac_perform",
                json!({"id":s.id,"callId":"retry"}),
                t,
            )
            .unwrap();
        assert_eq!(a["ok"], false);
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}
#[test]
fn no_mutation_without_audit_but_revocation_still_works() {
    let fake = Fake::default();
    let (mut m, s, t) = setup(fake.clone());
    fake.full.store(true, Ordering::SeqCst);
    assert!(m.phone(sign(&s, "session"), t).is_err());
    fake.full.store(false, Ordering::SeqCst);
    m.phone(sign(&s, "session"), t).unwrap();
    fake.full.store(true, Ordering::SeqCst);
    assert!(
        m.local(
            "session",
            "mac_perform",
            json!({"id":s.id,"callId":"c1"}),
            t
        )
        .is_err()
    );
    m.phone(sign(&s, "revoke"), t).unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    assert_eq!(m.snapshot()["grants"][0]["state"], "revoked");
}
#[test]
fn no_reuse_across_finished_tasks_or_new_servers() {
    let (mut m, s, t) = setup(Fake::default());
    m.finish("session");
    assert!(m.phone(sign(&s, "session"), t).is_err());
    let mut fresh = Manager::new(m.config, Fake::default(), false).unwrap();
    assert!(fresh.phone(sign(&s, "once"), t).is_err());
}
#[test]
fn every_effect_field_is_signed() {
    let (mut m, s, t) = setup(Fake::default());
    for name in [
        "id",
        "mac",
        "operation",
        "resource",
        "reason",
        "project",
        "session",
        "deadline",
        "uid",
    ] {
        let mut fields = serde_json::to_value(&s).unwrap();
        fields[name] = if matches!(name, "uid" | "deadline") {
            json!(14)
        } else {
            json!("unexpected")
        };
        let mut decision = sign(&serde_json::from_value(fields).unwrap(), "session");
        decision.id = s.id.clone();
        assert!(m.phone(decision, t).is_err(), "{name}");
    }
    assert_eq!(m.snapshot()["grants"][0]["state"], "waiting");
}

use devkey::network::{Controller, Platform};
use devkey_protocol::Network;
use std::{fs, path::PathBuf};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(random());
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default, Clone)]
struct Driver(Arc<AtomicBool>, Arc<AtomicBool>);
impl Platform for Driver {
    fn active(&mut self, _: &Network) -> anyhow::Result<bool> {
        anyhow::ensure!(!self.1.load(Ordering::SeqCst), "external change");
        Ok(self.0.load(Ordering::SeqCst))
    }
    fn set(&mut self, _: &Network, on: bool) -> anyhow::Result<()> {
        self.0.store(on, Ordering::SeqCst);
        Ok(())
    }
}
fn controller(dir: &Temp, d: &Driver) -> Controller {
    Controller::open(
        &dir.0,
        vec![Network::Dns {
            service: "Wi-Fi".into(),
        }],
        Box::new(d.clone()),
    )
    .unwrap()
}
fn applied(dir: &Temp, d: &Driver) -> (Manager<Fake>, Scope, u64) {
    let mut m = Manager::new(config(), Fake::default(), false)
        .unwrap()
        .with_network(controller(dir, d));
    let t = now();
    let ask = |op| json!({"operation":op,"reason":"network test"});
    assert!(
        m.local("a", "mac_request_network", ask("network.vpn"), t)
            .is_err()
    );
    let j = m
        .local("a", "mac_request_network", ask("network.dns"), t)
        .unwrap();
    let s: Scope = serde_json::from_value(j["scope"].clone()).unwrap();
    assert_eq!(s.resource, "preview|Wi-Fi|127.0.0.1|300s");
    assert!(m.phone(sign(&s, "session"), t).is_err());
    m.phone(sign(&s, "once"), t).unwrap();
    let args = json!({"id":s.id,"callId":"a1"});
    assert!(m.local("b", "mac_perform", args.clone(), t).is_err());
    for _ in 0..2 {
        let result = m.local("a", "mac_perform", args.clone(), t).unwrap();
        assert_eq!(result["state"], "applied");
        assert_eq!(result["until"], t + 300);
    }
    assert!(
        m.local("a", "mac_perform", json!({"id":s.id,"callId":"a2"}), t)
            .is_err()
    );
    assert!(d.0.load(Ordering::SeqCst));
    assert!(dir.0.join("pending-network.json").exists());
    (m, s, t)
}
#[test]
fn all_exit_paths_restore() {
    for reason in [
        "stop",
        "finish",
        "revoke",
        "expiry",
        "disconnect",
        "crash",
        "clock",
    ] {
        let dir = Temp::new();
        let driver = Driver::default();
        let (mut m, s, t) = applied(&dir, &driver);
        m.finish("other");
        assert!(driver.0.load(Ordering::SeqCst));
        match reason {
            "stop" => m.stop(),
            "finish" => {
                m.local("a", "mac_finish", json!({}), t).unwrap();
            }
            "revoke" => {
                m.phone(sign(&s, "revoke"), t).unwrap();
            }
            "expiry" => {
                m.tick(t + 299);
                assert!(driver.0.load(Ordering::SeqCst));
                m.tick(t + 300);
            }
            "clock" => m.tick(t - 60),
            "disconnect" => m.finish("a"),
            _ => {
                drop(m);
                let _fresh = Manager::new(config(), Fake::default(), false)
                    .unwrap()
                    .with_network(controller(&dir, &driver));
            }
        }
        assert!(!driver.0.load(Ordering::SeqCst), "{reason}");
        assert!(!dir.0.join("pending-network.json").exists(), "{reason}");
    }
}
#[test]
fn conflict_latches_a_stop_and_preserves_recovery_record() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut m, _, t) = applied(&dir, &driver);
    driver.1.store(true, Ordering::SeqCst);
    assert!(m.local("a", "mac_finish", json!({}), t).is_err());
    assert_eq!(m.snapshot()["recoveryRequired"], true);
    assert_eq!(m.snapshot()["stopped"], true);
    assert!(driver.0.load(Ordering::SeqCst));
    assert!(dir.0.join("pending-network.json").exists());
    driver.1.store(false, Ordering::SeqCst);
    m.stop();
    assert!(!driver.0.load(Ordering::SeqCst));
    assert_eq!(m.snapshot()["recoveryRequired"], false);
    assert_eq!(m.snapshot()["stopped"], true);
}
#[test]
fn one_network_change_at_a_time() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut m, _, t) = applied(&dir, &driver);
    let j = m
        .local(
            "b",
            "mac_request_network",
            json!({"operation":"network.dns","reason":"second"}),
            t,
        )
        .unwrap();
    let s: Scope = serde_json::from_value(j["scope"].clone()).unwrap();
    m.phone(sign(&s, "once"), t).unwrap();
    assert!(
        m.local("b", "mac_perform", json!({"id":s.id,"callId":"other"}), t)
            .is_err()
    );
    m.finish("b");
    assert!(driver.0.load(Ordering::SeqCst));
    m.finish("a");
    assert!(!driver.0.load(Ordering::SeqCst));
}

#[test]
fn network_only_policy_offers_no_restart_even_with_valid_phone_keys() {
    let mut c = config();
    c.service = "network-only".into();
    assert!(c.validate(false).is_err());
    let fake = Fake::default();
    let mut manager = Manager::new(c, fake.clone(), true).unwrap();
    let now = now();
    let capabilities = manager
        .local("a", "mac_list_operations", json!({}), now)
        .unwrap();
    assert!(capabilities["operation"].is_null());
    assert!(capabilities["resource"].is_null());
    assert_eq!(capabilities["preview"], false);
    assert!(
        manager
            .local("a", "mac_request", json!({"reason":"test"}), now)
            .is_err()
    );
    assert_eq!(manager.snapshot()["grants"], json!([]));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}
