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
