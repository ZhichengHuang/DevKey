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
    lost_event: Option<&'static str>,
    full: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    fail: bool,
    slept: Arc<AtomicUsize>,
    delay: Arc<AtomicUsize>,
}
impl Handler for Fake {
    fn suspended(&self) -> anyhow::Result<std::time::Duration> {
        let slept = self.slept.load(Ordering::SeqCst);
        anyhow::ensure!(slept != usize::MAX, "missing clock");
        Ok(std::time::Duration::from_secs(slept as u64))
    }
    fn wall_time(&self) -> u64 {
        now() + self.delay.load(Ordering::SeqCst) as u64
    }

    fn record(&mut self, _: u64, _: &str, event: &str) -> anyhow::Result<()> {
        anyhow::ensure!(self.lost_event != Some(event), "simulated event failure");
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
    Controller::recover(&dir.0, Box::new(d.clone()))
        .unwrap()
        .configure(vec![Network::Dns {
            service: "Wi-Fi".into(),
        }])
        .unwrap()
}
fn applied(dir: &Temp, d: &Driver) -> (Manager<Fake>, Scope, u64) {
    applied_with(dir, d, Fake::default())
}
fn applied_with(dir: &Temp, d: &Driver, handler: Fake) -> (Manager<Fake>, Scope, u64) {
    let mut m = Manager::new(config(), handler, false)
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
    let ask = json!({"operation":"network.dns","reason":"second"});
    assert!(m.local("b", "mac_request_network", ask.clone(), t).is_err());
    assert_eq!(m.network_report()["checks"][0]["readiness"], "busy");
    assert_eq!(m.snapshot()["grants"].as_array().unwrap().len(), 1);
    m.finish("b");
    assert!(driver.0.load(Ordering::SeqCst));
    m.finish("a");
    assert!(!driver.0.load(Ordering::SeqCst));
    let next = m.local("b", "mac_request_network", ask.clone(), t).unwrap();
    assert_eq!(next["state"], "waiting");
    assert_eq!(
        m.local("b", "mac_request_network", ask.clone(), t).unwrap(),
        next
    );
    assert!(m.local("c", "mac_request_network", ask.clone(), t).is_err());
    m.tick(t + 120);
    assert!(m.local("c", "mac_request_network", ask, t + 120).is_ok());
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
    assert_eq!(capabilities["approvalPolicy"]["operations"], json!({}));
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

#[test]
fn startup_readback_is_target_bound_and_distinct_from_history() {
    use devkey::network::Readiness::*;
    let dir = Temp::new();
    let d = Driver::default();
    let (old, _, _) = applied(&dir, &d);
    assert!(d.0.load(Ordering::SeqCst));
    drop(old);
    let recovered = controller(&dir, &d);
    assert_eq!(recovered.startup_event(), Some("network_restored"));
    let mut m = Manager::new(config(), Fake::default(), false)
        .unwrap()
        .with_network(recovered);
    assert_eq!(m.startup_readiness(), Some(Ready));
    d.0.store(true, Ordering::SeqCst);
    assert_eq!(m.startup_readiness(), Some(AlreadyActive));
    assert!(d.0.load(Ordering::SeqCst));
    d.1.store(true, Ordering::SeqCst);
    assert_eq!(m.startup_readiness(), Some(Unknown));
    d.1.store(false, Ordering::SeqCst);
    d.0.store(false, Ordering::SeqCst);
    m.local(
        "other",
        "mac_request_network",
        json!({"operation":"network.dns","reason":"another test"}),
        now(),
    )
    .unwrap();
    assert_eq!(m.startup_readiness(), Some(Busy));
    m.stop();
    assert_eq!(m.startup_readiness(), Some(Stopped));
}

#[test]
fn failed_startup_undo_keeps_the_service_stopped_until_inspection() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (active, _, t) = applied(&dir, &driver);
    drop(active);
    driver.1.store(true, Ordering::SeqCst);
    let network = controller(&dir, &driver);
    assert_eq!(network.startup_event(), Some("recovery_required"));
    let mut restarted = Manager::new(config(), Fake::default(), false)
        .unwrap()
        .with_network(network);
    assert_eq!(restarted.snapshot()["stopped"], true);
    assert_eq!(restarted.snapshot()["recoveryRequired"], true);
    assert_eq!(
        restarted.startup_readiness(),
        Some(devkey::network::Readiness::RecoveryRequired)
    );
    driver.1.store(false, Ordering::SeqCst);
    restarted.tick(t + 301);
    assert!(
        restarted
            .local(
                "other",
                "mac_request",
                json!({"reason":"new task"}),
                t + 301
            )
            .is_err()
    );
    assert!(driver.0.load(Ordering::SeqCst));
    restarted.stop();
    assert!(!driver.0.load(Ordering::SeqCst));
    assert_eq!(restarted.snapshot()["stopped"], true);
    assert_eq!(restarted.snapshot()["recoveryRequired"], false);
}

#[test]
fn unsafe_recovery_records_do_not_trigger_network_commands() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = Temp::new();
    let driver = Driver::default();
    driver.0.store(true, Ordering::SeqCst);
    let journal = dir.0.join("pending-network.json");
    let data = serde_json::to_vec(&Network::Dns {
        service: "Wi-Fi".into(),
    })
    .unwrap();
    let reject = || {
        assert!(Controller::recover(&dir.0, Box::new(driver.clone())).is_err());
        assert!(driver.0.load(Ordering::SeqCst));
        assert!(fs::symlink_metadata(&journal).is_ok());
    };
    fs::write(&journal, &data).unwrap();
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o644)).unwrap();
    reject();
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o600)).unwrap();
    let dns = std::str::from_utf8(&data).unwrap();
    for invalid in [
        "{".to_owned(),
        format!(r#"{{"verifyOnly":{dns},"kind":"dns","service":"Wi-Fi"}}"#),
        format!(r#"{{"verifyOnly":{dns},"verifyOnly":{dns}}}"#),
        format!(r#"{{"verifyOnly":{dns},"extra":true}}"#),
        r#"{"verifyOnly":{"kind":"dns","service":""}}"#.into(),
    ] {
        fs::write(&journal, invalid).unwrap();
        reject();
    }
    fs::write(&journal, [data.clone(), vec![b' '; 1024]].concat()).unwrap();
    reject();
    fs::remove_file(&journal).unwrap();
    let other = dir.0.join("other");
    symlink(&other, &journal).unwrap();
    reject();
    fs::write(&other, &data).unwrap();
    fs::set_permissions(&other, fs::Permissions::from_mode(0o600)).unwrap();
    reject();
}

#[test]
fn publishing_and_clearing_do_not_overwrite_a_different_journal() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Temp::new();
    let driver = Driver::default();
    let mut ctrl = controller(&dir, &driver);
    let path = dir.0.join("pending-network.json");
    let unrelated = serde_json::to_vec(&Network::Dns {
        service: "LAN".into(),
    })
    .unwrap();
    fs::write(&path, &unrelated).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let target = ctrl.targets()[0].clone();
    assert!(ctrl.apply(&target).is_err());
    assert!(!driver.0.load(Ordering::SeqCst));
    assert_eq!(fs::read(&path).unwrap(), unrelated);
    fs::remove_file(&path).unwrap();
    ctrl.apply(&target).unwrap();
    fs::write(&path, &unrelated).unwrap();
    assert!(ctrl.restore().is_err());
    assert_eq!(ctrl.pending(), Some(&target));
    assert_eq!(fs::read(&path).unwrap(), unrelated);
}

#[test]
fn preflight_refuses_unsafe_requests_and_still_rechecks_after_approval() {
    let dir = Temp::new();
    let driver = Driver::default();
    let mut manager = Manager::new(config(), Fake::default(), false)
        .unwrap()
        .with_network(controller(&dir, &driver));
    let at = now();
    let ask = json!({"operation":"network.dns","reason":"check"});
    for (active, unknown, expected) in [(true, false, "already_active"), (false, true, "unknown")] {
        driver.0.store(active, Ordering::SeqCst);
        driver.1.store(unknown, Ordering::SeqCst);
        assert_eq!(manager.network_report()["checks"][0]["readiness"], expected);
        assert!(
            manager
                .local("a", "mac_request_network", ask.clone(), at)
                .is_err()
        );
        assert_eq!(manager.snapshot()["grants"], json!([]));
        assert!(!dir.0.join("pending-network.json").exists());
    }
    driver.1.store(false, Ordering::SeqCst);
    assert_eq!(manager.network_report()["checks"][0]["readiness"], "ready");
    let g = manager.local("a", "mac_request_network", ask, at).unwrap();
    let s: Scope = serde_json::from_value(g["scope"].clone()).unwrap();
    manager.phone(sign(&s, "once"), at).unwrap();
    driver.0.store(true, Ordering::SeqCst);
    let receipt = manager
        .local("a", "mac_perform", json!({"id":s.id,"callId":"run"}), at)
        .unwrap();
    assert_eq!(receipt["ok"], false);
    manager.finish("a");
    assert!(driver.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
    manager.stop();
    assert_eq!(
        manager.network_report()["checks"][0]["readiness"],
        "stopped"
    );
}

#[test]
fn failed_revocation_writes_still_block_the_phone_and_can_be_retried() {
    let (mut manager, scope, t) = setup(Fake::default());
    manager.phone(sign(&scope, "session"), t).unwrap();
    let id = manager.phone_id().to_owned();
    let state = manager
        .revoke_phone(&id, |_| anyhow::bail!("disk full"))
        .unwrap();
    assert_eq!(state["phoneRevoked"], true);
    assert_eq!(state["revocationSaved"], false);
    assert_eq!(state["grants"][0]["state"], "revoked");
    assert!(manager.phone(sign(&scope, "revoke"), t).is_err());
    assert!(
        manager
            .local(
                "session",
                "mac_perform",
                json!({"id":scope.id,"callId":"v"}),
                t
            )
            .is_err()
    );
    let retried = manager.revoke_phone(&id, |_| Ok(())).unwrap();
    assert_eq!(retried["revocationSaved"], true);
    assert_eq!(retried["stopped"], true);
}

#[test]
fn device_revocation_and_network_recovery_are_independent() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut manager, _, _) = applied(&dir, &driver);
    driver.1.store(true, Ordering::SeqCst);
    let id = manager.phone_id().to_owned();
    let state = manager.revoke_phone(&id, |_| Ok(())).unwrap();
    assert_eq!(state["revocationSaved"], true);
    assert_eq!(state["phoneRevoked"], true);
    assert_eq!(state["recoveryRequired"], true);
    assert!(dir.0.join("pending-network.json").exists());
    driver.1.store(false, Ordering::SeqCst);
    manager.stop();
    assert_eq!(manager.snapshot()["recoveryRequired"], false);
    assert_eq!(manager.snapshot()["phoneRevoked"], true);
    assert!(!driver.0.load(Ordering::SeqCst));
}

fn gateway_setup(fake: Fake) -> (Manager<Fake>, Scope, u64) {
    let mut m = Manager::new(config(), fake, false)
        .unwrap()
        .with_gateway(serde_json::from_str(include_str!("../macos/gateway.example.json")).unwrap())
        .unwrap();
    let t = now();
    let request = json!({"action":"request","provider":"openai","reason":"Verify API access"});
    let response = m.gateway("agent", request.clone(), t).unwrap();
    assert_eq!(m.gateway("agent", request, t).unwrap(), response);
    let s = serde_json::from_value(response["scope"].clone()).unwrap();
    (m, s, t)
}
#[test]
fn issuer_is_opt_in_and_cannot_use_mac_execution_or_cross_scope_signatures() {
    let (mut m, mac, t) = setup(Fake::default());
    assert!(m.gateway("agent", json!({"action":"list"}), t).is_err());
    assert!(m.phone(sign(&mac, "issue"), t).is_err());
    let mut system = config();
    system.service = "network-only".into();
    assert!(
        Manager::new(system, Fake::default(), true)
            .unwrap()
            .with_gateway(
                serde_json::from_str(include_str!("../macos/gateway.example.json")).unwrap()
            )
            .is_err()
    );
    let (mut m, s, t) = gateway_setup(Fake::default());
    for bad in [
        json!({"action":"request","provider":"other","reason":"test"}),
        json!({"action":"request","provider":"openai","reason":"test","environment":"admin"}),
        json!({"action":"request","provider":"openai","reason":"line\nline"}),
        json!({"action":"collect","id":s.id}),
    ] {
        assert!(m.gateway("agent", bad, t).is_err());
    }
    for action in ["once", "session"] {
        assert!(m.phone(sign(&s, action), t).is_err());
    }
    let mut fake = s.clone();
    fake.resource = fake.resource.replace("openai", "other");
    assert!(m.phone(sign(&fake, "issue"), t).is_err());
    m.phone(sign(&s, "issue"), t).unwrap();
    assert!(m.phone(sign(&s, "renewable"), t).is_err());
    assert!(
        m.local("agent", "mac_perform", json!({"id":s.id,"callId":"go"}), t)
            .is_err()
    );
    assert!(
        m.gateway("other", json!({"action":"collect","id":s.id}), t)
            .is_err()
    );
    assert!(
        m.gateway("agent", json!({"action":"collect","id":s.id}), t + 60)
            .is_err()
    );
}
fn online_status(m: &mut Manager<Fake>, value: &serde_json::Value, at: u64) -> bool {
    let hash = devkey_gateway::status::token_hash(value["token"].as_str().unwrap());
    let query = serde_json::from_value(json!({"nonce":vec![1u8;32],"tokenHash":hash})).unwrap();
    let proof = serde_json::to_value(m.grant_status(&query, at).unwrap()).unwrap();
    assert_eq!(proof.as_object().unwrap().len(), 2);
    proof["active"].as_bool().unwrap()
}

#[test]
fn renewable_grant_rotates_and_never_exceeds_signed_window() {
    let (mut m, s, t) = gateway_setup(Fake::default());
    m.phone(sign(&s, "renewable"), t).unwrap();
    let collect = json!({"action":"collect","id":s.id});
    let renew = json!({"action":"renew","id":s.id});
    let mut live = m.gateway("agent", collect.clone(), t).unwrap();
    let check = |g: &serde_json::Value| json!({"action":"check","id":s.id,"provider":"openai","token":g["token"]});
    assert!(m.gateway("agent", collect, t).is_err());
    assert!(m.gateway("other", check(&live), t).is_err());
    assert!(!m.snapshot().to_string().contains("sk1."));
    assert_eq!(live["expires"], t + 300);
    let mut at = t;
    while let Some(next) = live["renewAfter"].as_u64() {
        assert!(next > at && next < t + 1800);
        assert!(m.gateway("agent", renew.clone(), next - 1).is_err());
        assert!(m.gateway("agent", check(&live), next).is_ok());
        assert!(online_status(&mut m, &live, next));
        let new = m.gateway("agent", renew.clone(), next).unwrap();
        assert!(m.gateway("agent", check(&live), next).is_err());
        assert!(m.gateway("agent", check(&new), next).is_ok());
        assert!(!online_status(&mut m, &live, next));
        assert!(online_status(&mut m, &new, next));
        assert_eq!(new["renewUntil"], t + 1800);
        live = new;
        at = next;
    }
    assert_eq!(live["expires"], t + 1800);
    assert!(m.gateway("agent", renew, t + 1799).is_err());
    assert!(m.gateway("agent", check(&live), t + 1799).is_ok());
    assert!(m.gateway("agent", check(&live), t + 1800).is_err());
    assert!(!online_status(&mut m, &live, t + 1800));
}
#[test]
fn issuer_single_grant_cannot_renew_and_fails_closed_on_audit_errors() {
    let fake = Fake::default();
    let (mut m, s, t) = gateway_setup(fake.clone());
    m.phone(sign(&s, "issue"), t).unwrap();
    let collect = json!({"action":"collect","id":s.id});
    fake.full.store(true, Ordering::SeqCst);
    assert!(m.gateway("agent", collect.clone(), t).is_err());
    fake.full.store(false, Ordering::SeqCst);
    let issued = m.gateway("agent", collect, t + 30).unwrap();
    assert_eq!(issued["expires"], t + 300);
    assert!(issued["renewAfter"].is_null());
    let check = json!({"action":"check","id":s.id,"provider":"openai","token":issued["token"]});
    assert!(m.gateway("agent", check.clone(), t + 250).is_ok());
    assert!(
        m.gateway("agent", json!({"action":"renew","id":s.id}), t + 250)
            .is_err()
    );
    fake.full.store(true, Ordering::SeqCst);
    m.phone(sign(&s, "revoke"), t + 250).unwrap();
    assert!(m.gateway("agent", check, t + 250).is_err());
}

#[test]
fn closing_a_grant_connection_stopping_or_retiring_the_phone_denies_live_tokens() {
    for action in ["disconnect", "stop", "retire"] {
        let (mut m, s, t) = gateway_setup(Fake::default());
        m.phone(sign(&s, "renewable"), t).unwrap();
        let issued = m
            .gateway("agent", json!({"action":"collect","id":s.id}), t)
            .unwrap();
        let check = json!({"action":"check","id":s.id,"provider":"openai","token":issued["token"]});
        assert!(m.gateway("agent", check.clone(), t).is_ok());
        assert!(online_status(&mut m, &issued, t));
        match action {
            "disconnect" => m.finish("agent"),
            "stop" => m.stop(),
            _ => {
                let id = m.phone_id().to_owned();
                m.revoke_phone(&id, |_| Ok(())).unwrap();
            }
        }
        assert!(m.gateway("agent", check, t).is_err());
        assert!(!online_status(&mut m, &issued, t));
        assert!(
            m.gateway("agent", json!({"action":"renew","id":s.id}), t + 250)
                .is_err()
        );
    }
}

#[test]
fn wake_restores_the_network_and_invalidates_all_live_decisions() {
    let dir = Temp::new();
    let d = Driver::default();
    let handler = Fake::default();
    let (mut m, _, t) = applied_with(&dir, &d, handler.clone());
    let mut pending = None;
    for client in ["approved", "waiting"] {
        let req = m
            .local(client, "mac_request", json!({"reason":"service"}), t)
            .unwrap();
        let scope: Scope = serde_json::from_value(req["scope"].clone()).unwrap();
        if client == "approved" {
            m.phone(sign(&scope, "session"), t).unwrap();
        } else {
            pending = Some(scope);
        }
    }
    // Calendar time did not move. The awake-only clock still detects the sleep.
    handler.slept.store(15, Ordering::SeqCst);
    m.tick(t);
    assert!(!d.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
    let snap = m.snapshot();
    assert_eq!(snap["stopped"], false);
    let grants = snap["grants"].as_array().unwrap();
    assert_eq!(grants.len(), 3);
    assert!(
        grants.iter().all(|g| g["state"] == "revoked"
            && g["remaining"] == 0
            && g["revokedByPhone"] == false)
    );
    assert!(m.phone(sign(&pending.unwrap(), "once"), t).is_err());
    let fresh = m
        .local("new", "mac_request", json!({"reason":"after wake"}), t)
        .unwrap();
    assert_eq!(fresh["state"], "waiting");
    m.tick(t);
    assert_eq!(
        m.local("new", "mac_status", json!({"id":fresh["scope"]["id"]}), t)
            .unwrap()["state"],
        "waiting"
    );
}

#[test]
fn clock_failure_stops_and_a_rollback_cannot_retry_an_ambiguous_recovery() {
    for fault in ["clock error", "rollback", "wake"] {
        let dir = Temp::new();
        let d = Driver::default();
        let handler = Fake::default();
        let (mut m, _, t) = applied_with(&dir, &d, handler.clone());
        d.1.store(true, Ordering::SeqCst);
        match fault {
            "clock error" => handler.slept.store(usize::MAX, Ordering::SeqCst),
            "wake" => handler.slept.store(7, Ordering::SeqCst),
            _ => (),
        }
        m.tick(if fault == "rollback" { t - 60 } else { t });
        assert_eq!(m.snapshot()["stopped"], true);
        assert_eq!(m.snapshot()["recoveryRequired"], true);
        d.1.store(false, Ordering::SeqCst);
        m.tick(t - 50);
        m.tick(t - 49);
        assert!(d.0.load(Ordering::SeqCst));
        assert!(dir.0.join("pending-network.json").exists());
        m.stop();
        assert!(!d.0.load(Ordering::SeqCst));
        assert!(!dir.0.join("pending-network.json").exists());
    }
}

#[test]
fn expiry_or_sleep_inside_network_work_never_leaves_an_active_test() {
    struct Delayed {
        handler: Fake,
        point: &'static str,
        active: bool,
        journal: PathBuf,
        writes: Arc<AtomicUsize>,
    }
    impl Platform for Delayed {
        fn active(&mut self, _: &Network) -> anyhow::Result<bool> {
            // Sleep or expiry while the staged record is still private.
            let preparing = fs::read_dir(self.journal.parent().unwrap())?.any(|e| {
                e.unwrap()
                    .path()
                    .extension()
                    .is_some_and(|ext| ext == "tmp")
            });
            if preparing && !self.active {
                assert!(!self.journal.exists());
                match self.point {
                    "before" => self.handler.slept.store(3, Ordering::SeqCst),
                    "expired" => self.handler.delay.store(61, Ordering::SeqCst),
                    _ => (),
                }
            }
            Ok(self.active)
        }
        fn set(&mut self, _: &Network, on: bool) -> anyhow::Result<()> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            self.active = on;
            if on {
                match self.point {
                    "during" => self.handler.slept.store(4, Ordering::SeqCst),
                    "lease" => self.handler.delay.store(301, Ordering::SeqCst),
                    _ => (),
                }
            }
            Ok(())
        }
    }
    for (point, expected) in [("before", 0), ("expired", 0), ("during", 2), ("lease", 2)] {
        let dir = Temp::new();
        let handler = Fake::default();
        let writes = Arc::new(AtomicUsize::new(0));
        let journal = dir.0.join("pending-network.json");
        let d = Delayed {
            handler: handler.clone(),
            point,
            active: false,
            journal: journal.clone(),
            writes: writes.clone(),
        };
        let ctrl = Controller::recover(&dir.0, Box::new(d))
            .unwrap()
            .configure(vec![Network::Dns {
                service: "Wi-Fi".into(),
            }])
            .unwrap();
        let mut m = Manager::new(config(), handler, false)
            .unwrap()
            .with_network(ctrl);
        let t = now();
        let req = m
            .local(
                "a",
                "mac_request_network",
                json!({"operation":"network.dns","reason":"time"}),
                t,
            )
            .unwrap();
        let scope: Scope = serde_json::from_value(req["scope"].clone()).unwrap();
        m.phone(sign(&scope, "once"), t).unwrap();
        let result = m
            .local("a", "mac_perform", json!({"id":scope.id,"callId":"run"}), t)
            .unwrap();
        assert_eq!(result["ok"], false, "{point}");
        assert_eq!(result["state"], "spent");
        assert_eq!(writes.load(Ordering::SeqCst), expected, "{point}");
        assert!(!journal.exists());
        assert_eq!(m.snapshot()["recoveryRequired"], false);
    }
}

#[test]
fn a_restart_cannot_cross_the_deadline_while_reserving() {
    let handler = Fake::default();
    let (mut m, scope, t) = setup(handler.clone());
    m.phone(sign(&scope, "once"), t).unwrap();
    handler.delay.store(60, Ordering::SeqCst);
    let receipt = m
        .local(
            "session",
            "mac_perform",
            json!({"id":scope.id,"callId":"late"}),
            t,
        )
        .unwrap();
    assert_eq!(receipt["ok"], false);
    assert_eq!(handler.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn phone_environment_pause_closes_only_matching_grants_and_blocks_renewal() {
    let (m, s, t) = gateway_setup(Fake::default());
    let mut m = m
        .with_catalog(
            serde_json::from_str(include_str!("../macos/model-catalog.example.json")).unwrap(),
        )
        .unwrap();
    let waiting = m
        .gateway(
            "second",
            json!({"action":"request","provider":"anthropic","reason":"another client"}),
            t,
        )
        .unwrap();
    let waiting: Scope = serde_json::from_value(waiting["scope"].clone()).unwrap();
    let models = m
        .local(
            "third",
            "provider_request_models",
            json!({"provider":"openai","reason":"models"}),
            t,
        )
        .unwrap();
    let models: Scope = serde_json::from_value(models["scope"].clone()).unwrap();
    let service = m
        .local("fourth", "mac_request", json!({"reason":"unrelated"}), t)
        .unwrap();
    let service: Scope = serde_json::from_value(service["scope"].clone()).unwrap();
    let pause = devkey_protocol::PAUSE_ENVIRONMENT;
    assert!(m.phone(sign(&service, pause), t).is_err());
    assert!(m.pause_environment("other", t).is_err());
    assert!(
        m.local("agent", pause, json!({"environment":"demo"}), t)
            .is_err()
    );
    m.phone(sign(&s, "renewable"), t).unwrap();
    let token = m
        .gateway("agent", json!({"action":"collect","id":s.id}), t)
        .unwrap();
    assert!(online_status(&mut m, &token, t));
    let mut wrong = s.clone();
    wrong.resource = wrong.resource.replace("demo", "other");
    assert!(m.phone(sign(&wrong, pause), t).is_err());
    assert!(m.phone(sign(&s, "resume-environment"), t).is_err());
    let decision = sign(&s, pause);
    let digest = devkey_protocol::receipt::digest(&decision);
    let response = m.phone(decision, t).unwrap();
    let proof = m.phone(lookup(&s.mac, &digest, t, 1), t).unwrap();
    assert_eq!(proof["pauseSaved"], false);
    assert_eq!(proof["state"], "revoked");
    // The default Handler has no durable storage. Never claim a saved pause.
    assert_eq!(
        response,
        json!({"id":s.id,"state":"paused","environment":"demo","saved":false,"revoked":3})
    );
    assert_eq!(
        m.snapshot()["pausedEnvironments"],
        json!([{"environment":"demo","saved":false}])
    );
    assert!(!online_status(&mut m, &token, t));
    assert!(m.phone(sign(&s, pause), t).is_err());
    assert!(m.phone(sign(&waiting, "issue"), t).is_err());
    assert!(m.phone(sign(&models, "models"), t).is_err());
    assert!(
        m.local(
            "new",
            "provider_request_models",
            json!({"provider":"openai","reason":"new"}),
            t
        )
        .is_err()
    );
    let after = m.local("new", "mac_list_operations", json!({}), t).unwrap();
    assert_eq!(after["externalModelCatalogs"], json!([]));
    assert!(
        after["approvalPolicy"]["operations"]
            .get("gateway.models")
            .is_none()
    );
    m.phone(sign(&service, "once"), t).unwrap();
    assert_eq!(
        m.gateway("agent", json!({"action":"list"}), t).unwrap()["paused"],
        true
    );
    assert_eq!(
        m.gateway("agent", json!({"action":"status","id":s.id}), t)
            .unwrap()["state"],
        "revoked"
    );
    assert!(
        m.gateway("agent", json!({"action":"renew","id":s.id}), t + 240)
            .is_err()
    );
}

#[test]
fn pausing_catalog_does_not_disable_a_different_issuer_environment() {
    let (m, s, t) = gateway_setup(Fake::default());
    let mut m = m
        .with_catalog(
            serde_json::from_value(
                json!({"allowExternalRead":true,"environment":"other","providers":["openai"]}),
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        m.snapshot()["configuredEnvironments"],
        json!(["demo", "other"])
    );
    let proposal = m
        .local(
            "catalog",
            "provider_request_models",
            json!({"provider":"openai","reason":"test"}),
            t,
        )
        .unwrap();
    let catalog: Scope = serde_json::from_value(proposal["scope"].clone()).unwrap();
    let pause = m
        .phone(sign(&catalog, devkey_protocol::PAUSE_ENVIRONMENT), t)
        .unwrap();
    assert_eq!(pause["environment"], "other");
    assert_eq!(pause["revoked"], 1);
    m.phone(sign(&s, "issue"), t).unwrap();
    let token = m
        .gateway("agent", json!({"action":"collect","id":s.id}), t)
        .unwrap();
    assert!(online_status(&mut m, &token, t));
    assert!(m.pause_environment("demo", t).is_ok());
    assert!(!online_status(&mut m, &token, t));
}

#[test]
fn current_task_finds_only_the_latest_local_request_and_never_runs_it() {
    let handler = Fake::default();
    let (mut m, scope, t) = setup(handler.clone());
    let current = |m: &mut Manager<Fake>, session: &str| {
        m.local(session, "mac_current_task", json!({}), t).unwrap()
    };
    let empty = json!({"preview":true, "grant":null, "receipts":{}, "secondsLeft":0, "networkConfirmed":false});
    assert_eq!(current(&mut m, "other"), empty);
    assert!(
        m.local("other", "mac_current_task", json!({"id":scope.id}), t)
            .is_err()
    );
    assert!(
        m.local("session", "mac_current_task", json!({"session":"other"}), t)
            .is_err()
    );
    let waiting = current(&mut m, "session");
    assert_eq!(waiting["grant"]["scope"], json!(scope));
    assert_eq!(waiting["secondsLeft"], 120);
    assert_eq!(waiting["receipts"], json!({}));
    m.phone(sign(&scope, "session"), t).unwrap();
    let args = json!({"id":scope.id,"callId":"build-1"});
    let first = m.local("session", "mac_perform", args.clone(), t).unwrap();
    let second = m
        .local(
            "session",
            "mac_perform",
            json!({"id":scope.id,"callId":"build-2"}),
            t,
        )
        .unwrap();
    for _ in 0..2 {
        let reply = current(&mut m, "session");
        assert_eq!(reply["grant"]["remaining"], 8);
        assert_eq!(reply["grant"]["until"], t + 1800);
        assert_eq!(reply["receipts"], json!({"build-1":first,"build-2":second}));
        assert_eq!(reply["networkConfirmed"], false);
        assert_eq!(current(&mut m, "other"), empty);
        assert_eq!(
            m.local("session", "mac_perform", args.clone(), t).unwrap(),
            first
        );
    }
    assert_eq!(handler.calls.load(Ordering::SeqCst), 2);
    m.phone(sign(&scope, "revoke"), t).unwrap();
    let revoked = current(&mut m, "session");
    assert_eq!(revoked["grant"]["state"], "revoked");
    assert_eq!(revoked["secondsLeft"], 0);
    assert_eq!(revoked["receipts"]["build-1"], first);
    let next = m
        .local("session", "mac_request", json!({"reason":"new task"}), t)
        .unwrap();
    let fresh = current(&mut m, "session");
    assert_eq!(fresh["grant"], next);
    assert_eq!(fresh["receipts"], json!({}));
    let next_scope: Scope = serde_json::from_value(next["scope"].clone()).unwrap();
    m.phone(sign(&next_scope, "deny"), t).unwrap();
    assert_eq!(current(&mut m, "session")["grant"]["state"], "denied");
    m.finish("session");
    assert_eq!(current(&mut m, "session"), empty);
}

#[test]
fn current_network_requires_the_setting_and_matching_live_record() {
    for fault in [
        "off", "unknown", "removed", "replaced", "corrupt", "expired", "wake", "revoke",
    ] {
        let dir = Temp::new();
        let d = Driver::default();
        let handler = Fake::default();
        let (mut m, s, t) = applied_with(&dir, &d, handler.clone());
        let journal = dir.0.join("pending-network.json");
        let current =
            |m: &mut Manager<Fake>| m.local("a", "mac_current_task", json!({}), t).unwrap();
        for _ in 0..2 {
            let reply = current(&mut m);
            assert_eq!(reply["grant"]["scope"], json!(s));
            assert_eq!(reply["grant"]["remaining"], 0);
            assert_eq!(reply["grant"]["until"], t + 300);
            assert_eq!(reply["networkConfirmed"], true);
            assert!((1..=300).contains(&reply["secondsLeft"].as_u64().unwrap()));
            assert_eq!(reply["receipts"]["a1"]["state"], "applied");
        }
        let pin = current(&mut m)["roundCheck"].as_str().unwrap().to_owned();
        assert_eq!(
            m.check_network_round("network.dns", &pin, true, t).unwrap(),
            t + 300
        );
        match fault {
            "off" => d.0.store(false, Ordering::SeqCst),
            "unknown" => d.1.store(true, Ordering::SeqCst),
            "removed" => fs::remove_file(&journal).unwrap(),
            "replaced" => fs::write(&journal, r#"{"kind":"dns","service":"Other"}"#).unwrap(),
            "corrupt" => fs::write(&journal, "{").unwrap(),
            "expired" => handler.delay.store(301, Ordering::SeqCst),
            "wake" => handler.slept.store(10, Ordering::SeqCst),
            "revoke" => {
                m.phone(sign(&s, "revoke"), t).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            m.check_network_round("network.dns", &pin, true, t).is_err(),
            "{fault}"
        );
        // Use the post-getter time, including the simulated 301-second delay.
        let response = m
            .local("a", "mac_current_task", json!({}), handler.wall_time())
            .unwrap();
        assert!(response.get("roundCheck").is_none());
        assert_eq!(response["networkConfirmed"], false, "{fault}");
        assert_eq!(response["receipts"]["a1"]["ok"], true);
        if matches!(fault, "expired" | "wake" | "revoke") {
            assert_eq!(response["secondsLeft"], 0);
            assert!(!d.0.load(Ordering::SeqCst));
            assert!(!journal.exists());
        } else {
            assert_eq!(response["grant"]["state"], "applied");
            assert_eq!(d.0.load(Ordering::SeqCst), fault != "off");
            assert_eq!(journal.exists(), fault != "removed");
        }
    }
}

#[test]
fn current_task_does_not_expose_gateway_authorizations() {
    let (mut m, scope, t) = gateway_setup(Fake::default());
    m.phone(sign(&scope, "renewable"), t).unwrap();
    let token = m
        .gateway("agent", json!({"action":"collect","id":scope.id}), t)
        .unwrap();
    assert!(token["token"].as_str().unwrap().starts_with("sk1."));
    let result = m.local("agent", "mac_current_task", json!({}), t).unwrap();
    assert_eq!(
        result,
        json!({"preview":true,"grant":null,"receipts":{},"networkConfirmed":false,"secondsLeft":0})
    );
}

#[test]
fn identical_request_after_terminal_state_does_not_prompt_again() {
    for terminal in ["spent", "failed", "denied", "revoked", "expired", "wake"] {
        let fake = Fake {
            fail: terminal == "failed",
            ..Fake::default()
        };
        let (mut m, s, t) = setup(fake.clone());
        let mut at = t;
        match terminal {
            "spent" | "failed" => {
                m.phone(sign(&s, "once"), t).unwrap();
                let receipt = m
                    .local(
                        "session",
                        "mac_perform",
                        json!({"id":s.id,"callId":"attempt"}),
                        t,
                    )
                    .unwrap();
                assert_eq!(receipt["ok"], terminal == "spent");
            }
            "denied" => {
                m.phone(sign(&s, "deny"), t).unwrap();
            }
            "revoked" => {
                m.phone(sign(&s, "session"), t).unwrap();
                m.phone(sign(&s, "revoke"), t).unwrap();
            }
            "expired" => {
                at += 120;
            }
            "wake" => fake.slept.store(10, Ordering::SeqCst),
            _ => unreachable!(),
        }
        let before = m
            .local("session", "mac_current_task", json!({}), at)
            .unwrap();
        let state = match terminal {
            "failed" => "spent",
            "wake" => "revoked",
            other => other,
        };
        assert_eq!(before["grant"]["state"], state);
        for _ in 0..3 {
            let reply = m
                .local("session", "mac_request", json!({"reason":"test"}), at)
                .unwrap();
            assert_eq!(reply, before["grant"]);
        }
        assert_eq!(
            m.local("session", "mac_current_task", json!({}), at)
                .unwrap(),
            before
        );
        assert_eq!(m.snapshot()["grants"].as_array().unwrap().len(), 1);
        assert!(m.phone(sign(&s, "once"), at).is_err());
        assert_eq!(
            fake.calls.load(Ordering::SeqCst),
            usize::from(matches!(terminal, "spent" | "failed"))
        );
        let other = m
            .local("other", "mac_request", json!({"reason":"test"}), at)
            .unwrap();
        assert_ne!(other["scope"]["id"], s.id);
        m.finish("session");
        let fresh = m
            .local("session", "mac_request", json!({"reason":"test"}), at)
            .unwrap();
        assert_ne!(fresh["scope"]["id"], s.id);
        assert_eq!(fresh["state"], "waiting");
    }
}

#[test]
fn network_retry_after_recovery_preserves_receipt_and_does_not_reserve_target() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut m, s, t) = applied(&dir, &driver);
    m.phone(sign(&s, "revoke"), t).unwrap();
    let args = json!({"operation":"network.dns","reason":"network test"});
    let old = m
        .local("a", "mac_request_network", args.clone(), t)
        .unwrap();
    assert_eq!(old["scope"]["id"], s.id);
    assert_eq!(old["state"], "revoked");
    let task = m.local("a", "mac_current_task", json!({}), t).unwrap();
    assert_eq!(task["receipts"]["a1"]["state"], "applied");
    assert_eq!(task["networkConfirmed"], false);
    assert!(!driver.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
    let second = m.local("b", "mac_request_network", args, t).unwrap();
    assert_eq!(second["state"], "waiting");
    assert_ne!(second["scope"]["id"], s.id);
}

fn lookup(mac: &str, digest: &str, at: u64, key_id: u8) -> Phone {
    use devkey_protocol::receipt;
    let id = format!("{at}:{}:{digest}", random());
    let sig: Signature = key(key_id).sign(receipt::message(mac, &id).as_bytes());
    Phone {
        action: receipt::QUERY.into(),
        id,
        signature: B64.encode(sig.to_der()),
    }
}

#[test]
fn confirmation_requires_fresh_reader_signature_and_exact_decision() {
    use devkey_protocol::receipt::digest;
    let (mut m, s, t) = setup(Fake::default());
    let p = sign(&s, "once");
    let d = digest(&p);
    let query = || lookup(&s.mac, &d, t, 1);
    let early = query();
    let early_copy = serde_json::from_value(json!(early)).unwrap();
    assert!(m.phone(early, t).is_err());
    m.phone(p, t).unwrap();
    assert!(m.phone(early_copy, t).is_err());
    let before = m.snapshot();
    for wrong in [
        lookup(&s.mac, &d, t, 2),
        lookup(&random(), &d, t, 1),
        lookup(&s.mac, &d, t - 61, 1),
        lookup(&s.mac, &d, t + 61, 1),
        lookup(&s.mac, &digest(&sign(&s, "session")), t, 1),
        lookup(&s.mac, &s.check_code(), t, 1),
    ] {
        assert!(m.phone(wrong, t).is_err());
    }
    let q = query();
    let copy = serde_json::from_value(json!(q)).unwrap();
    let proof = m.phone(q, t).unwrap();
    assert_eq!(
        proof,
        json!({"id":s.id,"mac":s.mac,"digest":d,"action":"once","state":"active","stopped":false,"recoveryRequired":false,"pauseSaved":null})
    );
    assert!(m.phone(copy, t).is_err());
    assert_eq!(m.snapshot(), before);
    assert!(!before.to_string().contains(&d));
    let op = json!({"id":s.id,"callId":"test"});
    m.local("session", "mac_perform", op, t).unwrap();
    m.finish("session");
    assert_eq!(m.snapshot()["grants"], json!([]));
    assert_eq!(m.phone(query(), t).unwrap()["state"], "spent");
    assert_eq!(
        m.phone(lookup(&s.mac, &d, t + 599, 1), t + 599).unwrap()["state"],
        "spent"
    );
    assert!(m.phone(lookup(&s.mac, &d, t + 600, 1), t + 600).is_err());
}

#[test]
fn confirmations_are_bounded_and_never_reactivate_ended_sessions() {
    use devkey_protocol::receipt::digest;
    let (mut m, s, t) = setup(Fake::default());
    let first = sign(&s, "once");
    let d = digest(&first);
    m.phone(first, t).unwrap();
    assert_eq!(
        m.phone(lookup(&s.mac, &d, t + 60, 1), t + 60).unwrap()["state"],
        "expired"
    );
    m.finish("session");
    // Advancing to expiry resets the manager's monotonic anchor. Keeping
    // wall time frozen throughout 64 debug signatures can trigger rollback
    // protection under load. Keep the original receipt within its 600 s TTL.
    let start = std::time::Instant::now();
    let clock = || t + 60 + start.elapsed().as_secs();
    let mut newest = String::new();
    for index in 0..64 {
        let at = clock();
        if index == 63 {
            assert_eq!(
                m.phone(lookup(&s.mac, &d, at, 1), at).unwrap()["state"],
                "expired"
            );
        }
        let v = m
            .local("session", "mac_request", json!({"reason":"same"}), at)
            .unwrap();
        let scope = serde_json::from_value(v["scope"].clone()).unwrap();
        let packet = sign(&scope, "deny");
        newest = digest(&packet);
        m.phone(packet, clock()).unwrap();
        m.finish("session");
    }
    let at = clock();
    assert!(at - t < 600);
    assert_eq!(m.snapshot()["stopped"], false);
    assert!(m.phone(lookup(&s.mac, &d, at, 1), at).is_err());
    assert_eq!(
        m.phone(lookup(&s.mac, &newest, at, 1), at).unwrap()["state"],
        "denied"
    );
    assert_eq!(m.snapshot()["grants"], json!([]));
    let phone = m.phone_id().to_owned();
    m.revoke_phone(&phone, |_| Ok(())).unwrap();
    assert!(m.phone(lookup(&s.mac, &newest, at, 1), at).is_err());
}

#[test]
fn confirmation_distinguishes_a_revocation_from_failed_network_recovery() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut m, s, t) = applied(&dir, &driver);
    driver.1.store(true, Ordering::SeqCst);
    let revoke = sign(&s, "revoke");
    let digest = devkey_protocol::receipt::digest(&revoke);
    assert!(m.phone(revoke, t).is_err());
    m.finish("a");
    let result = m.phone(lookup(&s.mac, &digest, t, 1), t).unwrap();
    assert_eq!(result["action"], "revoke");
    assert_eq!(result["state"], "revoked");
    assert_eq!(result["stopped"], true);
    assert_eq!(result["recoveryRequired"], true);
    assert!(dir.0.join("pending-network.json").exists());
    driver.1.store(false, Ordering::SeqCst);
    m.stop();
    assert_eq!(
        m.phone(lookup(&s.mac, &digest, t, 1), t).unwrap()["recoveryRequired"],
        false
    );
}

#[test]
fn clarify_preserves_scope_expiry_and_rejects_replayed_text_and_signatures() {
    let (mut m, old, t) = setup(Fake::default());
    let change = |expected: usize, text: &str| json!({"id":old.id, "expectedRevision":expected,"reason":text});
    let edit = "mac_update_reason";
    let first = change(0, "first build");
    let updated = m.local("session", edit, first.clone(), t + 3).unwrap();
    let mut current = old.clone();
    current.reason = "first build".into();
    assert_eq!(updated["scope"], json!(current));
    assert_eq!(updated["state"], "waiting");
    assert_eq!(updated["remaining"], 0);
    assert_eq!(updated["until"], t + 120);
    assert_eq!(updated["checkCode"], current.check_code());
    assert_eq!(updated["reasonRevision"], 1);
    assert_eq!(
        m.local("session", edit, first.clone(), t + 4).unwrap(),
        updated
    );
    assert!(
        m.local("session", edit, change(1, &old.reason), t + 4)
            .is_err()
    );
    assert!(
        m.local("session", edit, change(0, "competing change"), t + 4)
            .is_err()
    );
    assert!(m.phone(sign(&old, "session"), t + 4).is_err());
    assert!(m.phone(sign(&old, "once"), t + 4).is_err());
    for rev in 2..=devkey_protocol::MAX_REASON_REVISIONS {
        let reason = format!("build {rev}");
        let result = m
            .local("session", edit, change(rev - 1, &reason), t + 5)
            .unwrap();
        assert_eq!(result["reasonRevision"], rev);
        assert_eq!(result["until"], old.deadline);
        assert!(m.phone(sign(&current, "once"), t + 5).is_err());
        current.reason = reason;
    }
    assert!(m.local("session", edit, first, t + 5).is_err());
    assert!(
        m.local(
            "session",
            edit,
            change(devkey_protocol::MAX_REASON_REVISIONS, "more"),
            t + 5
        )
        .is_err()
    );
    let snapshot = m.snapshot();
    assert_eq!(snapshot["grants"].as_array().unwrap().len(), 1);
    assert!(!snapshot.to_string().contains("first build"));
    assert_eq!(
        m.phone(sign(&current, "once"), t + 6).unwrap()["state"],
        "active"
    );
    assert!(
        m.local("session", edit, change(3, "changed"), t + 6)
            .is_err()
    );
    m.phone(sign(&current, "revoke"), t + 6).unwrap();
    for text in [&old.reason, "first build", "build 2", &current.reason] {
        let retry = m
            .local("session", "mac_request", json!({"reason":text}), t + 6)
            .unwrap();
        assert_eq!(retry["scope"], json!(current));
        assert_eq!(retry["state"], "revoked");
    }
    assert_eq!(m.snapshot()["grants"].as_array().unwrap().len(), 1);
}

#[test]
fn clarify_requires_pending_owner_valid_input_and_audit() {
    let fake = Fake::default();
    let (mut m, old, t) = setup(fake.clone());
    let edit = "mac_update_reason";
    let args = json!({"id":old.id,"expectedRevision":0,"reason":"clarify"});
    let before = m.snapshot();
    assert!(m.local("other", edit, args.clone(), t).is_err());
    for invalid in [
        json!({"id":old.id,"reason":"missing"}),
        json!({"id":old.id,"expectedRevision":0,"reason":"more","operation":"network.dns"}),
        json!({"id":old.id,"expectedRevision":"0","reason":"more"}),
        json!({"id":old.id,"expectedRevision":-1,"reason":"more"}),
    ] {
        assert!(m.local("session", edit, invalid, t).is_err());
    }
    for reason in [
        "  ",
        "ok\nno",
        "a\u{2028}b",
        "a\u{061c}b",
        "a\u{2066}b",
        &"长".repeat(81),
    ] {
        let mut invalid = args.clone();
        invalid["reason"] = json!(reason);
        assert!(m.local("session", edit, invalid, t).is_err());
        assert!(
            m.local("other", "mac_request", json!({"reason":reason}), t)
                .is_err()
        );
    }
    fake.full.store(true, Ordering::SeqCst);
    assert!(m.local("session", edit, args.clone(), t).is_err());
    assert_eq!(before, m.snapshot());
    fake.full.store(false, Ordering::SeqCst);
    assert!(m.local("session", edit, args.clone(), t + 120).is_err());
    assert_eq!(m.snapshot()["grants"][0]["state"], "expired");
    for action in ["deny", "once", "session"] {
        let (mut m, old, t) = setup(Fake::default());
        m.phone(sign(&old, action), t).unwrap();
        let mut args = args.clone();
        args["id"] = json!(old.id);
        assert!(m.local("session", edit, args, t).is_err());
    }
}

#[test]
fn clarify_isolated_from_gateway_and_binds_catalog_decision() {
    let (m, s, t) = gateway_setup(Fake::default());
    let mut m = m
        .with_catalog(
            serde_json::from_str(include_str!("../macos/model-catalog.example.json")).unwrap(),
        )
        .unwrap();
    let change = |id: &str| json!({"id":id,"expectedRevision":0,"reason":"verify availability"});
    assert!(
        m.local("agent", "mac_update_reason", change(&s.id), t)
            .is_err()
    );
    let result = m
        .local(
            "other",
            "provider_request_models",
            json!({"provider":"openai","reason":"models"}),
            t,
        )
        .unwrap();
    let mut scope: Scope = serde_json::from_value(result["scope"].clone()).unwrap();
    m.local("other", "mac_update_reason", change(&scope.id), t)
        .unwrap();
    let action = devkey_protocol::catalog::ACTION;
    assert!(m.phone(sign(&scope, action), t).is_err());
    scope.reason = "verify availability".into();
    assert_eq!(m.phone(sign(&scope, action), t).unwrap()["state"], "active");
}

#[test]
fn discovery_describes_limits_without_granting_or_changing_settings() {
    let dir = Temp::new();
    let d = Driver::default();
    let fake = Fake::default();
    let t = now();
    let mut cfg = config();
    cfg.service = "devkey.test.worker".into();
    let mut m = Manager::new(cfg, fake.clone(), true)
        .unwrap()
        .with_network(controller(&dir, &d));
    let listed = m.local("a", "mac_list_operations", json!({}), t).unwrap();
    let ops = &listed["approvalPolicy"]["operations"];
    assert_eq!(ops.as_object().unwrap().len(), 2);
    assert_eq!(ops["service.restart"]["effect"], "serviceRestart");
    assert_eq!(ops["network.dns"]["effect"], "networkChange");
    assert_eq!(
        ops["network.dns"]["options"],
        json!([{"action":"once","maxUses":1,"validSeconds":60},{"action":"network-rounds","maxUses":3,"validSeconds":300}])
    );
    assert!(
        m.local(
            "a",
            "mac_request",
            json!({"reason":"test","action":"session"}),
            t
        )
        .is_err()
    );
    assert_eq!(m.snapshot()["grants"], json!([]));
    assert_eq!(
        ops["service.restart"]["options"].as_array().unwrap().len(),
        2
    );
    for option in ops["service.restart"]["options"].as_array().unwrap() {
        let session = option["action"].as_str().unwrap();
        let grant = m
            .local(session, "mac_request", json!({"reason":"test"}), t)
            .unwrap();
        let scope: Scope = serde_json::from_value(grant["scope"].clone()).unwrap();
        assert_eq!(
            scope.deadline - t,
            listed["approvalPolicy"]["decisionSeconds"]
        );
        m.phone(sign(&scope, session), t + 1).unwrap();
        let g = m
            .local(session, "mac_status", json!({"id":scope.id}), t + 1)
            .unwrap();
        assert_eq!(g["remaining"], option["maxUses"]);
        assert_eq!(
            g["until"].as_u64().unwrap() - (t + 1),
            option["validSeconds"]
        );
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    assert!(!d.0.load(Ordering::SeqCst));
}

#[test]
fn discovery_distinguishes_external_reads_in_preview() {
    let mut m = Manager::new(config(), Fake::default(), false)
        .unwrap()
        .with_catalog(
            serde_json::from_str(include_str!("../macos/model-catalog.example.json")).unwrap(),
        )
        .unwrap();
    let p = m
        .local("a", "mac_list_operations", json!({}), now())
        .unwrap();
    assert_eq!(p["preview"], true);
    let ops = &p["approvalPolicy"]["operations"];
    assert_eq!(ops["service.restart"]["effect"], "simulation");
    assert_eq!(
        ops["gateway.models"],
        json!({"effect":"externalHttpsRead","options":[{"action":"models","maxUses":1,"validSeconds":60}]})
    );
    assert_eq!(m.snapshot()["grants"], json!([]));
}

#[test]
fn shared_proxy_endpoint_does_not_share_approval_or_restore_the_other_switch() {
    #[derive(Clone)]
    struct Switches {
        http: Arc<AtomicBool>,
        https: Arc<AtomicBool>,
    }
    impl Switches {
        fn switch(&self, target: &Network) -> &AtomicBool {
            match target {
                Network::Http { .. } => &self.http,
                Network::Https { .. } => &self.https,
                _ => panic!("unexpected network setting"),
            }
        }
    }
    impl Platform for Switches {
        fn active(&mut self, target: &Network) -> anyhow::Result<bool> {
            Ok(self.switch(target).load(Ordering::SeqCst))
        }
        fn set(&mut self, target: &Network, on: bool) -> anyhow::Result<()> {
            assert_ne!(self.switch(target).swap(on, Ordering::SeqCst), on);
            Ok(())
        }
    }
    let http = Network::Http {
        service: "LAN".into(),
        port: 8080,
    };
    let https = Network::Https {
        service: "LAN".into(),
        port: 8080,
    };
    for (target, other) in [(&http, &https), (&https, &http)] {
        let dir = Temp::new();
        let driver = Switches {
            http: Arc::default(),
            https: Arc::default(),
        };
        // The other switch belongs to the operator, even on the same port.
        driver.switch(other).store(true, Ordering::SeqCst);
        let recover = || Controller::recover(&dir.0, Box::new(driver.clone())).unwrap();
        assert!(
            recover()
                .configure(vec![target.clone(), target.clone()])
                .is_err()
        );
        let mut manager = Manager::new(config(), Fake::default(), false)
            .unwrap()
            .with_network(
                recover()
                    .configure(vec![http.clone(), https.clone()])
                    .unwrap(),
            );
        let t = now();
        let ask = |p: &Network| json!({"operation":p.operation(),"reason":"test one switch"});
        assert!(
            manager
                .local("a", "mac_request_network", ask(other), t)
                .is_err()
        );
        let g = manager
            .local("a", "mac_request_network", ask(target), t)
            .unwrap();
        let scope: Scope = serde_json::from_value(g["scope"].clone()).unwrap();
        let mut wrong = scope.clone();
        wrong.operation = other.operation().into();
        assert_eq!(scope.resource, other.resource(true));
        assert!(manager.phone(sign(&wrong, "once"), t).is_err());
        assert!(manager.phone(sign(&scope, "session"), t).is_err());
        manager.phone(sign(&scope, "once"), t).unwrap();
        let reply = manager
            .local(
                "a",
                "mac_perform",
                json!({"id":scope.id,"callId":"apply"}),
                t,
            )
            .unwrap();
        assert_eq!(reply["state"], "applied");
        assert!(driver.switch(target).load(Ordering::SeqCst));
        assert!(driver.switch(other).load(Ordering::SeqCst));
        assert!(manager.phone(sign(&wrong, "revoke"), t).is_err());
        drop(manager);
        let fresh = recover();
        assert_eq!(fresh.startup_event(), Some("network_restored"));
        assert!(!driver.switch(target).load(Ordering::SeqCst));
        assert!(driver.switch(other).load(Ordering::SeqCst));
        assert!(!dir.0.join("pending-network.json").exists());
    }
}

mod alerts {
    use super::*;
    use devkey::alerts::Sender;
    use devkey_protocol::alerts::{ACTION, LIFETIME, Offer};

    fn sender(instance: &str) -> Sender {
        Sender {
            instance: instance.into(),
            environment: "development".into(),
            topic: "my.app.devkey".into(),
        }
    }
    fn offer(m: &mut Manager<Fake>, t: u64) -> Offer {
        let id = format!("{t}:{}", random());
        let mac = &m.snapshot()["mac"];
        let message = format!("devkey.inbox.v1\n{}\n{id}", mac.as_str().unwrap());
        let sig: Signature = key(1).sign(message.as_bytes());
        let reply = m
            .phone(
                Phone {
                    action: "inbox".into(),
                    id,
                    signature: B64.encode(sig.to_der().as_bytes()),
                },
                t,
            )
            .unwrap();
        serde_json::from_value(reply["alerts"].clone()).unwrap()
    }
    fn change(offer: &Offer, mac: &str, t: u64, token: &str, signer: u8) -> Phone {
        let id = format!("{t}:{token}");
        let sig: Signature = key(signer).sign(offer.message(mac, &id).unwrap().as_bytes());
        Phone {
            action: ACTION.into(),
            id,
            signature: B64.encode(sig.to_der().as_bytes()),
        }
    }
    #[test]
    fn lock_notice_yields_to_grants_and_cannot_follow_a_new_registration() {
        let (mut m, s, t) = setup(Fake::default());
        let client = random();
        let token = "deadbeef";
        let poll = |m: &mut Manager<Fake>, at, enrollment: &str| {
            m.poll_reminder(sender(&client), at, false, true, Some(enrollment))
                .unwrap()
        };
        assert!(poll(&mut m, t, "").is_null());
        let first = offer(&mut m, t);
        m.phone(change(&first, &s.mac, t, token, 2), t).unwrap();
        let active = offer(&mut m, t);
        assert_eq!(
            poll(&mut m, t, &active.nonce),
            json!({"token":token,"until":s.deadline})
        );
        assert!(poll(&mut m, t + 9, &active.nonce).is_null());
        assert_eq!(
            poll(&mut m, t + 10, &active.nonce),
            json!({"token":token,"until":t+18,"notice":true})
        );
        m.phone(change(&active, &s.mac, t + 11, "off", 2), t + 11)
            .unwrap();
        assert!(poll(&mut m, t + 20, &active.nonce).is_null());
        let off = offer(&mut m, t + 20);
        m.phone(change(&off, &s.mac, t + 20, token, 2), t + 20)
            .unwrap();
        assert_eq!(
            poll(&mut m, t + 20, &active.nonce),
            json!({"token":token,"until":s.deadline})
        );
        assert!(poll(&mut m, t + 30, &active.nonce).is_null());
        assert_eq!(m.snapshot()["grants"][0]["state"], "waiting");
    }

    #[test]
    fn registration_requires_fresh_approval_and_never_leaks_to_status_or_codex() {
        let (mut m, s, t) = setup(Fake::default());
        let client = random();
        let poll = || sender(&client);
        let token = "001122deadbeef";
        assert!(m.reminder(poll(), t).unwrap().is_null());
        let a = offer(&mut m, t);
        assert!(m.phone(change(&a, &s.mac, t, token, 1), t).is_err());
        assert!(m.phone(change(&a, &random(), t, token, 2), t).is_err());
        assert!(m.phone(change(&a, &s.mac, t - 31, token, 2), t).is_err());
        assert!(m.local("session", "reminder", json!({}), t).is_err());
        let enroll = || change(&a, &s.mac, t, token, 2);
        assert_eq!(m.phone(enroll(), t).unwrap()["until"], t + LIFETIME);
        assert!(m.phone(enroll(), t).is_err());
        assert!(m.reminder(sender(&random()), t).is_err());
        for view in [
            m.snapshot(),
            m.local("session", "mac_current_task", json!({}), t)
                .unwrap(),
            m.local("session", "mac_list_operations", json!({}), t)
                .unwrap(),
        ] {
            assert!(!view.to_string().contains(token));
            assert!(view.get("alerts").is_none());
        }
        assert_eq!(
            m.reminder(poll(), t).unwrap(),
            json!({"token":token,"until":s.deadline})
        );
        assert!(m.reminder(poll(), t + 10).unwrap().is_null());
        m.local(
            "session",
            "mac_update_reason",
            json!({"id":s.id,"expectedRevision":0,"reason":"changed"}),
            t + 11,
        )
        .unwrap();
        assert_eq!(m.reminder(poll(), t + 11).unwrap()["token"], token);
        m.local("other", "mac_request", json!({"reason":"next"}), t + 12)
            .unwrap();
        assert!(m.reminder(poll(), t + 13).unwrap().is_null());
        assert_eq!(m.reminder(poll(), t + 21).unwrap()["token"], token);
        let off = offer(&mut m, t + 21);
        assert_eq!(
            m.phone(change(&off, &s.mac, t + 21, "off", 2), t + 21)
                .unwrap()["until"],
            0
        );
        assert!(m.phone(enroll(), t + 21).is_err());
        assert!(m.reminder(poll(), t + 22).unwrap().is_null());
        assert_eq!(m.snapshot()["grants"][0]["state"], "waiting");
    }

    #[test]
    fn reminders_end_on_timeout_disconnect_revoke_or_stop() {
        for end in ["timeout", "disconnect", "revoke", "stop"] {
            let (mut m, s, t) = setup(Fake::default());
            let client = random();
            let poll = || sender(&client);
            assert!(m.reminder(poll(), t).unwrap().is_null());
            let a = offer(&mut m, t);
            m.phone(change(&a, &s.mac, t, "010203", 2), t).unwrap();
            match end {
                "timeout" => {
                    for i in (20..LIFETIME).step_by(20) {
                        m.reminder(poll(), t + i).unwrap();
                    }
                    let at = t + LIFETIME;
                    m.local("new", "mac_request", json!({"reason":"after expiry"}), at)
                        .unwrap();
                    assert!(m.reminder(poll(), at).unwrap().is_null());
                    assert_eq!(offer(&mut m, at).until, 0);
                }
                "disconnect" => {
                    assert!(m.reminder(poll(), t + 30).unwrap().is_null());
                    assert_eq!(offer(&mut m, t + 30).until, 0);
                    assert!(
                        m.phone(change(&a, &s.mac, t + 30, "010203", 2), t + 30)
                            .is_err()
                    );
                }
                _ => {
                    if end == "stop" {
                        m.stop()
                    } else {
                        let id = m.phone_id().to_owned();
                        m.revoke_phone(&id, |_| Ok(())).unwrap();
                    }
                    assert!(m.reminder(poll(), t).is_err());
                }
            }
        }
    }
}

mod discovery {
    use super::*;
    use serde_json::Value;
    fn read(m: &mut Manager<Fake>, s: &str, name: &str, t: u64) -> Value {
        m.local(s, name, json!({}), t).unwrap()
    }
    #[test]
    fn summaries_are_scoped_to_the_connection_and_never_renew_or_execute() {
        let fake = Fake::default();
        let (mut m, s, t) = setup(fake.clone());
        let before = m.snapshot();
        for name in ["get_deployment", "list_capabilities", "get_status"] {
            for bad in [
                Value::Null,
                json!([]),
                json!({"session":s.session}),
                json!({"env":"other"}),
                json!({"id":s.id}),
            ] {
                assert!(m.local("other", name, bad, t).is_err());
            }
            let hidden = read(&mut m, "other", name, t).to_string();
            for field in [
                &s.id,
                &s.check_code(),
                &s.mac,
                &m.config.reader,
                &m.config.approver,
                m.phone_id(),
            ] {
                assert!(!hidden.contains(field));
            }
        }
        let pending = read(&mut m, "session", "get_status", t);
        assert_eq!(
            pending["waiting"],
            json!([{"id":s.id,"deadline":s.deadline,"capability":"service.restart"}])
        );
        assert!(!pending.to_string().contains(&s.check_code()));
        assert_eq!(pending["task"]["secondsLeft"], 120);
        assert_eq!(pending["liveGrants"], 0);
        assert_eq!(m.snapshot(), before);
        m.phone(sign(&s, "session"), t).unwrap();
        let status = read(&mut m, "session", "get_status", t + 17);
        assert_eq!(status["task"]["temporaryUses"], 10);
        assert_eq!(status["task"]["secondsLeft"], 1783);
        assert_eq!(status["liveGrants"], 1);
        assert_eq!(status["capabilities"]["held"], json!([]));
        assert_eq!(status["renewsWithoutOwner"], false);
        assert_eq!(read(&mut m, "other", "get_status", t + 17)["liveGrants"], 0);
        assert_eq!(
            read(&mut m, "other", "list_capabilities", t + 17)["capabilities"][0]["temporaryUses"],
            0
        );
        assert_eq!(
            read(&mut m, "session", "list_capabilities", t + 17)["capabilities"][0]["temporaryUses"],
            10
        );
        let expired = read(&mut m, "session", "get_status", t + 1800);
        assert_eq!(expired["task"]["state"], "expired");
        assert_eq!(expired["liveGrants"], 0);
        assert_eq!(expired["task"]["secondsLeft"], 0);
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
        m.finish("session");
        assert!(read(&mut m, "session", "get_status", t + 1800)["task"].is_null());
    }

    #[test]
    fn stopped_service_exposes_only_deployment_diagnostics() {
        let mut c = config();
        c.service = "network-only".into();
        let mut m = Manager::new(c, Fake::default(), true).unwrap();
        let t = now();
        let d = read(&mut m, "a", "get_deployment", t);
        assert_eq!(d["scope"], "macConnection");
        assert_eq!(d["preview"], false);
        assert_eq!(d["app"], true);
        assert_eq!(d["stopped"], false);
        assert_eq!(d["deployApprovals"], false);
        assert!(d["approvalPage"].is_null());
        assert_eq!(
            read(&mut m, "a", "list_capabilities", t)["capabilities"],
            json!([])
        );
        let id = m.phone_id().to_owned();
        m.revoke_phone(&id, |_| Ok(())).unwrap();
        let d = read(&mut m, "a", "get_deployment", t);
        assert_eq!(d["stopped"], true);
        assert_eq!(d["app"], false);
        assert_eq!(d["phoneRevoked"], true);
        assert!(!d.to_string().contains(&id));
        for tool in [
            "get_status",
            "list_capabilities",
            "mac_request",
            "mac_list_operations",
        ] {
            assert!(m.local("a", tool, json!({}), t).is_err());
        }
    }

    #[test]
    fn provider_targets_never_share_permissions_or_expose_gateway_requests() {
        let (m, g, t) = gateway_setup(Fake::default());
        let mut m = m
            .with_catalog(
                serde_json::from_str(include_str!("../macos/model-catalog.example.json")).unwrap(),
            )
            .unwrap();
        let status = read(&mut m, "agent", "get_status", t);
        assert!(status["task"].is_null());
        assert!(!status.to_string().contains(&g.id));
        let grant = m
            .local(
                "models",
                "provider_request_models",
                json!({"provider":"openai","reason":"private text"}),
                t,
            )
            .unwrap();
        let scope: Scope = serde_json::from_value(grant["scope"].clone()).unwrap();
        m.phone(sign(&scope, devkey_protocol::catalog::ACTION), t)
            .unwrap();
        assert!(
            m.local(
                "models",
                "get_status",
                json!({"step":{"id":scope.id,"callId":"no"}}),
                t
            )
            .is_err()
        );
        let caps = read(&mut m, "models", "list_capabilities", t);
        assert!(!caps.to_string().contains("private text"));
        let caps = caps["capabilities"].as_array().unwrap();
        assert_eq!(caps.len(), 3);
        assert_eq!(caps[0]["tier"], "green");
        for (provider, count) in [("openai", 1), ("anthropic", 0)] {
            let target = caps.iter().find(|x| x["provider"] == provider).unwrap();
            assert_eq!(target["name"], format!("gateway.models.{provider}"));
            assert_eq!(target["tier"], "yellow");
            assert_eq!(target["temporaryUses"], count);
            assert_eq!(target["held"], false);
        }
        m.pause_environment("demo", t).unwrap();
        let status = read(&mut m, "models", "get_status", t);
        assert_eq!(status["task"]["state"], "revoked");
        assert_eq!(status["liveGrants"], 0);
        assert!(!status.to_string().contains("private text"));
        assert_eq!(
            read(&mut m, "models", "list_capabilities", t)["capabilities"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn live_system_targets_are_red_and_match_mac_policy() {
        let dir = Temp::new();
        let d = Driver::default();
        let mut c = config();
        c.service = "devkey.test.hello".into();
        let mut m = Manager::new(c, Fake::default(), true)
            .unwrap()
            .with_network(controller(&dir, &d));
        let t = now();
        let caps = read(&mut m, "a", "list_capabilities", t);
        let ops = read(&mut m, "a", "mac_list_operations", t);
        assert_eq!(caps["capabilities"].as_array().unwrap().len(), 2);
        for c in caps["capabilities"].as_array().unwrap() {
            assert_eq!(c["tier"], "red");
            assert_eq!(
                c["policy"],
                ops["approvalPolicy"]["operations"][c["operation"].as_str().unwrap()]
            );
            assert_eq!(c["temporaryUses"], 0);
            assert_ne!(c["effect"], "simulation");
        }
        assert!(!d.0.load(Ordering::SeqCst));
        assert_eq!(m.snapshot()["grants"], json!([]));
    }
}

mod tickets {
    use super::*;
    use serde_json::Value;
    const ASK: &str = "request_capability";
    fn restart() -> Value {
        json!({"capability":"service.restart","why":"verify local build"})
    }
    fn poll(m: &mut Manager<Fake>, reply: &Value, t: u64) -> Value {
        m.ticket_status("a", reply["ticket"].as_str().unwrap(), t)
            .unwrap()
    }
    fn scope(m: &mut Manager<Fake>, t: u64) -> Scope {
        serde_json::from_value(
            m.local("a", "mac_current_task", json!({}), t).unwrap()["grant"]["scope"].clone(),
        )
        .unwrap()
    }

    #[test]
    fn declared_task_and_spend_are_bound_to_the_signed_request_and_never_edited() {
        let mut m = Manager::new(config(), Fake::default(), false).unwrap();
        let t = now();
        let mut args = restart();
        args["title"] = json!("预览回归");
        args["spend"] = json!({"limitUsd":8.25,"estimateUsd":5.15,"services":["runpod","fal"]});
        let initial = m.local("a", ASK, args.clone(), t).unwrap();
        assert_eq!(initial["title"], args["title"]);
        assert_eq!(initial["spend"], args["spend"]);
        let s = scope(&mut m, t);
        assert_eq!(initial["checkCode"], s.check_code());
        assert_eq!(m.local("a", ASK, args.clone(), t + 1).unwrap(), initial);
        let mut altered = args.clone();
        altered["spend"]["limitUsd"] = json!(9);
        assert!(m.local("a", ASK, altered, t + 1).is_err());
        assert!(m.local("a", ASK, restart(), t + 1).is_err());
        let mut wire = serde_json::to_value(&s).unwrap();
        for change in [
            "/title",
            "/spend/limitUsd",
            "/spend/estimateUsd",
            "/spend/services/0",
        ] {
            let mut forged = wire.clone();
            *forged["details"].pointer_mut(change).unwrap() = if change.ends_with("Usd") {
                json!(6)
            } else {
                json!("fake")
            };
            let forged: Scope = serde_json::from_value(forged).unwrap();
            assert_ne!(s.check_code(), forged.check_code());
            assert!(m.phone(sign(&forged, "once"), t + 1).is_err());
        }
        wire.as_object_mut().unwrap().remove("details");
        let legacy: Scope = serde_json::from_value(wire).unwrap();
        assert!(legacy.message("once").starts_with("devkey.mac.v1\n"));
        assert!(m.phone(sign(&legacy, "once"), t + 1).is_err());
        let mut edit =
            json!({"ticket":initial["ticket"],"why":"clarification","spend":args["spend"]});
        assert!(m.local("a", "add_reason", edit.clone(), t + 2).is_err());
        edit.as_object_mut().unwrap().remove("spend");
        let revision = m.local("a", "add_reason", edit, t + 2).unwrap();
        assert_eq!(revision["title"], args["title"]);
        assert_eq!(revision["spend"], args["spend"]);
        assert_ne!(revision["checkCode"], initial["checkCode"]);
        assert!(m.phone(sign(&s, "once"), t + 3).is_err());
        let current = scope(&mut m, t + 3);
        m.phone(sign(&current, "once"), t + 4).unwrap();
        assert_eq!(poll(&mut m, &revision, t + 5)["spend"], args["spend"]);
    }

    #[test]
    fn invalid_declarations_never_create_a_ticket_or_silently_drop_the_amount() {
        let mut m = Manager::new(config(), Fake::default(), false).unwrap();
        let t = now();
        for title in [
            json!(""),
            json!(" "),
            json!(" prefix"),
            json!("a\nb"),
            json!("a\u{202e}b"),
            json!("测".repeat(81)),
            json!(42),
            Value::Null,
        ] {
            let mut ask = restart();
            ask["title"] = title;
            assert!(m.local("a", ASK, ask, t).is_err());
        }
        for bad in [
            Value::Null,
            json!({}),
            json!({"limitUsd":-1}),
            json!({"limitUsd":0.001}),
            json!([1, 0.5, ["api"]]),
            json!({"limitUsd":1,"estimateUsd":null}),
            json!({"limitUsd":1000000.01}),
            json!({"limitUsd":1,"estimateUsd":1.01}),
            json!({"limitUsd":"5"}),
            json!({"limitUsd":0,"currency":"EUR"}),
            json!({"limitUsd":2,"services":"api"}),
            json!({"limitUsd":2,"services":["-x"]}),
            json!({"limitUsd":2,"services":["api","api"]}),
            json!({"limitUsd":2,"services":["x.y"]}),
            json!({"limitUsd":2,"services":["x".repeat(42)]}),
            json!({"limitUsd":2,"services":(0..21).map(|n|n.to_string()).collect::<Vec<_>>()}),
        ] {
            let mut ask = restart();
            ask["spend"] = bad;
            assert!(m.local("a", ASK, ask, t).is_err());
        }
        assert!(m.snapshot()["grants"].as_array().unwrap().is_empty());
        let mut ask = restart();
        ask["title"] = json!("测".repeat(80));
        let title = m.local("a", ASK, ask, t).unwrap();
        assert!(title.get("spend").is_none());
        let mut ask = restart();
        ask["spend"] = json!({"limitUsd":1_000_000,"estimateUsd":0});
        let spend = m.local("b", ASK, ask, t).unwrap();
        assert!(spend.get("title").is_none());
        assert_eq!(spend["spend"]["estimateUsd"], 0.0);
    }

    #[test]
    fn disclosure_budget_preserves_space_for_a_full_encrypted_inbox() {
        let mut m = Manager::new(config(), Fake::default(), false).unwrap();
        let t = now();
        let mut full = restart();
        full["why"] = json!("\"".repeat(240));
        let mut declared = full.clone();
        declared["title"] = json!("🚀".repeat(80));
        declared["spend"] = json!({"limitUsd":1_000_000,"services":(0..20).map(|i|format!("{i:041}")).collect::<Vec<_>>()});
        let mut accepted = 0;
        for _ in 0..32 {
            let session = random();
            if m.local(&session, ASK, declared.clone(), t).is_ok() {
                accepted += 1;
            } else {
                m.local(&session, ASK, full.clone(), t).unwrap();
            }
        }
        assert!((1..32).contains(&accepted));
        let snap = m.snapshot();
        assert_eq!(snap["grants"].as_array().unwrap().len(), 32);
        let wire = serde_json::to_vec(&snap).unwrap();
        let identity = devkey_protocol::wire::Identity::generate().unwrap();
        let (req, pending) = devkey_protocol::wire::start(&identity.public(), b"inbox").unwrap();
        let (_, reply) = identity.open(&req).unwrap();
        assert_eq!(pending.finish(&reply.seal(&wire).unwrap()).unwrap(), wire);
    }

    #[test]
    fn tickets_are_local_private_and_never_executable() {
        let fake = Fake::default();
        let mut m = Manager::new(config(), fake.clone(), false).unwrap();
        let t = now();
        let ask = m.local("a", ASK, restart(), t).unwrap();
        let ticket = ask["ticket"].as_str().unwrap();
        let s = scope(&mut m, t);
        assert_eq!(ask["requestId"], s.id);
        assert_ne!(ticket, s.id);
        assert_eq!(ask["state"], "pending");
        assert_eq!(ask["checkCode"], s.check_code());
        assert_eq!(m.local("a", ASK, restart(), t + 1).unwrap(), ask);
        assert_eq!(m.snapshot()["grants"].as_array().unwrap().len(), 1);
        assert!(!m.snapshot().to_string().contains(ticket));
        for tool in [
            "mac_current_task",
            "get_status",
            "list_capabilities",
            "get_deployment",
        ] {
            assert!(
                !m.local("a", tool, json!({}), t + 1)
                    .unwrap()
                    .to_string()
                    .contains(ticket)
            );
        }
        assert!(m.ticket_status("b", ticket, t + 1).is_err());
        assert!(m.ticket_status("a", &s.id, t + 1).is_err());
        assert!(
            m.local(
                "b",
                "add_reason",
                json!({"ticket":ticket,"why":"other"}),
                t + 1
            )
            .is_err()
        );
        m.phone(sign(&s, "session"), t + 2).unwrap();
        assert_eq!(poll(&mut m, &ask, t + 3)["remaining"], 10);
        assert!(
            m.local(
                "a",
                "mac_perform",
                json!({"id":ticket,"callId":"oops"}),
                t + 3
            )
            .is_err()
        );
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
        fake.delay.store(3, Ordering::SeqCst);
        let receipt = m
            .local("a", "mac_perform", json!({"id":s.id,"callId":"r1"}), t + 3)
            .unwrap();
        assert_eq!(receipt["ok"], true);
        assert_eq!(receipt["auditRecorded"], true);
        assert_eq!(receipt["remaining"], 9);
        let active = poll(&mut m, &ask, t + 4);
        assert_eq!(active["state"], "approved");
        assert_eq!(active["remaining"], 9);
        assert_eq!(active["until"], t + 1802);
        m.phone(sign(&s, "revoke"), t + 5).unwrap();
        assert_eq!(poll(&mut m, &ask, t + 5)["state"], "lapsed");
        assert_eq!(
            m.local("a", ASK, restart(), t + 5).unwrap()["taskState"],
            "revoked"
        );
        m.finish("a");
        assert!(m.ticket_status("a", ticket, t + 6).is_err());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn edits_rotate_the_ticket_and_reject_stale_signatures_and_replays() {
        let mut m = Manager::new(config(), Fake::default(), false).unwrap();
        let t = now();
        let first = m.local("a", ASK, restart(), t).unwrap();
        let old = scope(&mut m, t);
        let edit = json!({"ticket":first["ticket"],"why":"updated build"});
        let next = m.local("a", "add_reason", edit.clone(), t + 1).unwrap();
        assert_ne!(next["ticket"], first["ticket"]);
        assert_eq!(next["decisionDeadline"], first["decisionDeadline"]);
        assert_ne!(next["checkCode"], first["checkCode"]);
        assert_eq!(
            m.local("a", "add_reason", edit.clone(), t + 2).unwrap(),
            next
        );
        assert_eq!(m.local("a", ASK, restart(), t + 2).unwrap(), next);
        assert!(
            m.ticket_status("a", first["ticket"].as_str().unwrap(), t + 2)
                .is_err()
        );
        assert!(
            m.local(
                "a",
                "add_reason",
                json!({"ticket":first["ticket"],"why":"different"}),
                t + 2
            )
            .is_err()
        );
        assert!(m.phone(sign(&old, "once"), t + 2).is_err());
        let mac = m
            .local(
                "a",
                "mac_update_reason",
                json!({"id":old.id,"expectedRevision":1,"reason":"updated again"}),
                t + 3,
            )
            .unwrap();
        assert!(
            m.ticket_status("a", next["ticket"].as_str().unwrap(), t + 4)
                .is_err()
        );
        assert!(m.local("a", "add_reason", edit, t + 4).is_err());
        let current = m.local("a", ASK, restart(), t + 5).unwrap();
        assert_eq!(current["checkCode"], mac["checkCode"]);
        assert_eq!(current["reasonRevision"], 2);
        assert_eq!(poll(&mut m, &current, t + 120)["taskState"], "expired");
        assert!(
            m.local(
                "a",
                "add_reason",
                json!({"ticket":current["ticket"],"why":"late"}),
                t + 121
            )
            .is_err()
        );
    }

    #[test]
    fn capabilities_enforce_registration_and_never_accept_extra_authority() {
        let mut m = Manager::new(config(), Fake::default(), false).unwrap();
        let t = now();
        for bad in [
            json!({"capability":"service.restart","why":"x","session":true}),
            json!({"capability":"service.restart","why":"x","resource":"devkey.test.other"}),
            json!({"capability":"network.http","why":"x"}),
            json!({"capability":"service.restart","why":" "}),
            json!({"capability":"service.restart","why":"x".repeat(241)}),
            json!({"capability":"service.restart","why":5}),
            json!({"capability":"gateway.models.openai","why":"x"}),
            json!({"capability":"gateway.grant","why":"x"}),
            json!({"capability":"mac_perform","why":"x"}),
        ] {
            assert!(m.local("a", ASK, bad, t).is_err());
        }
        assert_eq!(m.snapshot()["grants"], json!([]));
        let mut c = config();
        c.service = "network-only".into();
        let mut m = Manager::new(c, Fake::default(), true).unwrap();
        assert!(m.local("a", ASK, restart(), t).is_err());
        assert_eq!(m.snapshot()["grants"], json!([]));
    }

    #[test]
    fn named_targets_keep_the_network_guard_and_catalog_pause() {
        let dir = Temp::new();
        let d = Driver::default();
        let (m, s, t) = applied(&dir, &d);
        let mut m = m
            .with_catalog(
                serde_json::from_str(include_str!("../macos/model-catalog.example.json")).unwrap(),
            )
            .unwrap();
        let net = json!({"capability":"network.dns","why":"network test"});
        assert!(m.local("b", ASK, net.clone(), t).is_err());
        let existing = m.local("a", ASK, net, t).unwrap();
        assert_eq!(existing["state"], "lapsed");
        assert_eq!(existing["taskState"], "applied");
        assert_eq!(existing["requestId"], s.id);
        m.finish("a");
        assert!(!d.0.load(Ordering::SeqCst));
        let args = json!({"capability":"gateway.models.anthropic","why":"verify models"});
        let ask = m.local("a", ASK, args.clone(), t).unwrap();
        assert_eq!(ask["capability"], "gateway.models.anthropic");
        let s = scope(&mut m, t);
        assert!(s.resource.contains("|anthropic|"));
        assert!(m.phone(sign(&s, "once"), t).is_err());
        m.phone(sign(&s, "deny"), t).unwrap();
        assert_eq!(poll(&mut m, &ask, t)["state"], "rejected");
        assert_eq!(
            m.local("a", ASK, args.clone(), t).unwrap()["requestId"],
            s.id
        );
        m.finish("a");
        m.pause_environment("demo", t).unwrap();
        assert!(m.local("a", ASK, args, t).is_err());
    }
}

const VERIFY_TARGET: &str = "verify|demo|openai|gateway.example.com|once";
fn grant_manager(fake: Fake) -> Manager<Fake> {
    Manager::new(config(), fake, false)
        .unwrap()
        .with_gateway(serde_json::from_str(include_str!("../macos/gateway.example.json")).unwrap())
        .unwrap()
}
fn current_scope(manager: &Manager<Fake>) -> Scope {
    serde_json::from_value(manager.snapshot()["grants"][0]["scope"].clone()).unwrap()
}

fn grant_guard(
    m: &mut Manager<Fake>,
    session: &str,
    targets: &serde_json::Value,
    at: u64,
) -> String {
    let status = m
        .grant_profile_tool(session, targets, "get_status", &json!({}), at)
        .unwrap();
    assert!(status["grant"].is_null());
    status["requestGuard"].as_str().unwrap().to_owned()
}

#[test]
fn grant_guards_bind_idle_connection_targets_and_deadline() {
    let mut m = grant_manager(Fake::default());
    let t = now();
    let targets = json!(VERIFY_TARGET);
    let guard = grant_guard(&mut m, "s", &targets, t);
    let status = m
        .grant_tool("s", VERIFY_TARGET, "get_status", &json!({}), t)
        .unwrap();
    let end = status["requestGuardDeadline"].as_u64().unwrap();
    assert!(end > t);
    assert_eq!(grant_guard(&mut m, "s", &targets, end - 1), guard);
    let ask = json!({"why":"test","requestGuard":guard});
    let other = "verify|demo|anthropic|gateway.example.com|once";
    for (s, resource, args, at) in [
        ("s", VERIFY_TARGET, json!({"why":"test"}), end - 1),
        (
            "s",
            VERIFY_TARGET,
            json!({"why":"test","requestGuard":null}),
            end - 1,
        ),
        ("other", VERIFY_TARGET, ask.clone(), end - 1),
        ("s", other, ask.clone(), end - 1),
        ("s", VERIFY_TARGET, ask.clone(), end),
    ] {
        assert!(
            m.grant_tool(s, resource, "request_grant", &args, at)
                .is_err()
        );
    }
    assert!(m.snapshot()["grants"].as_array().unwrap().is_empty());
    let fresh = grant_guard(&mut m, "s", &targets, end);
    assert_ne!(fresh, guard);
    let args = json!({"why":"test","requestGuard":fresh});
    let result = m
        .grant_tool("s", VERIFY_TARGET, "request_grant", &args, end)
        .unwrap();
    assert!(!m.snapshot().to_string().contains(&fresh));
    assert!(!result.to_string().contains(&fresh));
    let status = m
        .grant_tool("s", VERIFY_TARGET, "get_status", &json!({}), end)
        .unwrap();
    assert!(status.get("requestGuard").is_none());
    assert!(
        m.grant_tool("s", VERIFY_TARGET, "request_grant", &ask, end)
            .is_err()
    );
    assert_eq!(
        m.grant_tool("s", VERIFY_TARGET, "request_grant", &args, end)
            .unwrap(),
        result
    );
    m.finish("s");
    assert_ne!(grant_guard(&mut m, "s", &targets, end), fresh);
    assert!(
        m.grant_tool("s", VERIFY_TARGET, "request_grant", &args, end)
            .is_err()
    );
    assert_eq!(m.snapshot()["grants"], json!([]));
}

#[test]
fn grant_guards_expire_on_sleep_disconnect_and_failed_audit() {
    for cause in ["sleep", "disconnect", "audit", "stop", "pause"] {
        let fake = Fake::default();
        let mut m = grant_manager(fake.clone());
        let t = now();
        let guard = grant_guard(&mut m, "s", &json!(VERIFY_TARGET), t);
        let ask = json!({"why":"test","requestGuard":guard});
        let submit =
            |m: &mut Manager<Fake>| m.grant_tool("s", VERIFY_TARGET, "request_grant", &ask, t);
        match cause {
            "sleep" => fake.slept.store(3, Ordering::SeqCst),
            "disconnect" => m.finish("s"),
            "stop" => m.stop(),
            "pause" => {
                m.pause_environment("demo", t).unwrap();
            }
            _ => {
                fake.full.store(true, Ordering::SeqCst);
                assert!(submit(&mut m).is_err());
                fake.full.store(false, Ordering::SeqCst);
            }
        }
        assert!(submit(&mut m).is_err(), "{cause}");
        let status = m
            .grant_tool("s", VERIFY_TARGET, "get_status", &json!({}), t)
            .unwrap();
        assert!(status["grant"].is_null());
        if matches!(cause, "stop" | "pause") {
            assert!(status.get("requestGuard").is_none());
        } else {
            assert_ne!(status["requestGuard"].as_str().unwrap(), guard);
        }
    }
}

#[test]
fn grant_declaration_binds_the_signed_verification_and_cannot_change_the_profile() {
    let mut m = grant_manager(Fake::default());
    let t = now();
    let guard = grant_guard(&mut m, "agent", &json!(VERIFY_TARGET), t);
    let base = json!({"requestGuard":guard,"why":"check test pool"});
    let mut ask = base.clone();
    ask["title"] = json!("测试签发器");
    ask["spend"] = json!({"limitUsd":2.5,"estimateUsd":0.09,"services":["anthropic","demo"]});
    let submit = |m: &mut Manager<Fake>, req: &serde_json::Value| {
        m.grant_tool("agent", VERIFY_TARGET, "request_grant", req, t)
    };
    for (field, value) in [
        ("title", json!("unsafe\nlabel")),
        ("title", json!(null)),
        ("spend", json!({"limitUsd":2,"estimateUsd":2.01})),
        ("spend", json!({"limitUsd":2,"estimateUsd":null})),
        ("spend", json!([0, 0, []])),
        ("spend", json!({"limitUsd":2,"services":["demo","demo"]})),
        ("spend", json!({"limitUsd":0.001})),
        ("spend", json!(null)),
        ("profile", json!("anthropic")),
        ("details", json!({"title":"other"})),
    ] {
        let mut bad = ask.clone();
        bad[field] = value;
        assert!(submit(&mut m, &bad).is_err());
    }
    assert_eq!(m.snapshot()["grants"], json!([]));
    let pending = submit(&mut m, &ask).unwrap();
    let original = current_scope(&m);
    assert_eq!(original.resource, VERIFY_TARGET);
    assert_eq!(pending["profile"], "openai");
    assert_eq!(pending["title"], ask["title"]);
    assert_eq!(pending["spend"], ask["spend"]);
    assert!(original.valid_details());
    assert!(submit(&mut m, &base).is_err());
    let mut edited = ask.clone();
    edited["spend"]["estimateUsd"] = json!(0.10);
    assert!(submit(&mut m, &edited).is_err());
    assert_eq!(submit(&mut m, &ask).unwrap(), pending);
    let private = m
        .grant_tool(
            "agent",
            VERIFY_TARGET,
            "get_status",
            &json!({"reviewId":original.id}),
            t,
        )
        .unwrap()
        .to_string();
    for secret in ["测试签发器", "anthropic", "limitUsd", "dk1-"] {
        assert!(!private.contains(secret));
    }
    let edit = json!({"ticket":pending["ticket"],"why":"review test issuer"});
    let mut injected = edit.clone();
    injected["title"] = ask["title"].clone();
    assert!(
        m.grant_tool("agent", VERIFY_TARGET, "add_reason", &injected, t)
            .is_err()
    );
    let revised = m
        .grant_tool("agent", VERIFY_TARGET, "add_reason", &edit, t)
        .unwrap();
    let current = current_scope(&m);
    assert_eq!(current.details, original.details);
    assert_eq!(current.deadline, original.deadline);
    assert_ne!(pending["checkCode"], revised["checkCode"]);
    assert!(m.phone(sign(&original, "verify-grant"), t).is_err());
    for change in [
        None,
        Some(json!({"title":"测试签发器"})),
        Some(json!({"title":"测试签发器","spend":edited["spend"]})),
        Some(
            json!({"title":"测试签发器","spend":{"limitUsd":2.5,"estimateUsd":0.09,"services":["demo","anthropic"]}}),
        ),
    ] {
        let mut other = current.clone();
        other.details = change.map(|c| serde_json::from_value(c).unwrap());
        assert_ne!(other.check_code(), current.check_code());
        assert!(m.phone(sign(&other, "verify-grant"), t).is_err());
    }
    m.phone(sign(&current, "verify-grant"), t).unwrap();
    let ticket = json!({"ticket":revised["ticket"]});
    let done = m
        .grant_tool("agent", VERIFY_TARGET, "verify_grant", &ticket, t)
        .unwrap();
    assert_eq!(done["verifiedAndRetired"], true);
    assert_eq!(done["profile"], "openai");
    assert_eq!(done["title"], ask["title"]);
    assert_eq!(done["spend"], ask["spend"]);
    assert!(!done.to_string().contains("sk1."));
    assert!(submit(&mut m, &edited).is_err());
    assert!(submit(&mut m, &base).is_err());
    assert_eq!(submit(&mut m, &ask).unwrap(), done);
}

#[test]
fn grant_tickets_are_bound_to_session_reason_target_and_signed_action() {
    let mut m = grant_manager(Fake::default());
    let t = now();
    let mut why = json!({"why":"check test pool"});
    for mut bad in [
        json!({"why":"test","env":"other"}),
        json!({"why":"test","profile":"anthropic"}),
        json!({"why":"test","capabilities":["network"]}),
        json!({"why":"test","enroll_code":"secret"}),
        json!({"why":"test","provider":"openai"}),
        json!({"why":""}),
        json!({"why":"one\ntwo"}),
    ] {
        bad["requestGuard"] = json!(grant_guard(&mut m, "agent", &json!(VERIFY_TARGET), t));
        assert!(
            m.grant_tool("agent", VERIFY_TARGET, "request_grant", &bad, t)
                .is_err()
        );
    }
    why["requestGuard"] = json!(grant_guard(&mut m, "agent", &json!(VERIFY_TARGET), t));
    for target in [
        "verify|other|openai|gateway.example.com|once",
        "verify|demo|openai|other.example.com|once",
        "test|demo|openai|gateway.example.com|300s|1800s",
        "verify|demo|unknown|gateway.example.com|once",
    ] {
        assert!(
            m.grant_tool("agent", target, "request_grant", &why, t)
                .is_err()
        );
    }
    assert!(m.snapshot()["grants"].as_array().unwrap().is_empty());
    let pending = m
        .grant_tool("agent", VERIFY_TARGET, "request_grant", &why, t)
        .unwrap();
    let old = current_scope(&m);
    let ticket = json!({"ticket":pending["ticket"]});
    for action in ["finish_grant", "verify_grant", "wait_for_approval"] {
        assert!(
            m.grant_tool("other", VERIFY_TARGET, action, &ticket, t)
                .is_err()
        );
    }
    assert!(
        m.grant_tool("agent", VERIFY_TARGET, "verify_grant", &ticket, t)
            .is_err()
    );
    assert!(
        m.ticket_status("agent", pending["ticket"].as_str().unwrap(), t)
            .is_err()
    );
    assert!(
        m.local(
            "agent",
            "mac_update_reason",
            json!({"id":old.id,"expectedRevision":0,"reason":"substitute"}),
            t
        )
        .is_err()
    );
    let edit = json!({"ticket":pending["ticket"],"why":"verify the configured preview"});
    let revised = m
        .grant_tool("agent", VERIFY_TARGET, "add_reason", &edit, t + 1)
        .unwrap();
    let new = current_scope(&m);
    assert_eq!(old.deadline, new.deadline);
    assert_ne!(pending["ticket"], revised["ticket"]);
    assert_ne!(pending["checkCode"], revised["checkCode"]);
    assert!(
        !m.snapshot()
            .to_string()
            .contains(revised["ticket"].as_str().unwrap())
    );
    assert_eq!(
        m.grant_tool("agent", VERIFY_TARGET, "add_reason", &edit, t + 1)
            .unwrap(),
        revised
    );
    for action in ["finish_grant", "verify_grant", "wait_for_approval"] {
        assert!(
            m.grant_tool("agent", VERIFY_TARGET, action, &ticket, t + 1)
                .is_err()
        );
    }
    for action in ["issue", "renewable", "once", "session"] {
        assert!(m.phone(sign(&new, action), t + 1).is_err());
    }
    assert!(m.phone(sign(&old, "verify-grant"), t + 1).is_err());
    m.phone(sign(&new, "verify-grant"), t + 2).unwrap();
    for action in ["collect", "renew"] {
        assert!(
            m.gateway("agent", json!({"action":action,"id":new.id}), t + 2)
                .is_err()
        );
    }
    let verify = json!({"ticket":revised["ticket"]});
    let result = m
        .grant_tool("agent", VERIFY_TARGET, "verify_grant", &verify, t + 3)
        .unwrap();
    assert_eq!(result["verifiedAndRetired"], true);
    assert_eq!(result["state"], "verified");
    assert!(!result.to_string().contains("sk1."));
    assert_eq!(
        m.grant_tool("agent", VERIFY_TARGET, "verify_grant", &verify, t + 4)
            .unwrap(),
        result
    );
    assert_eq!(
        m.grant_tool("agent", VERIFY_TARGET, "request_grant", &why, t + 4)
            .unwrap(),
        result
    );
    assert!(m.phone(sign(&new, "verify-grant"), t + 4).is_err());
    m.grant_tool("agent", VERIFY_TARGET, "finish_grant", &verify, t + 4)
        .unwrap();
    assert!(
        m.grant_tool("agent", VERIFY_TARGET, "request_grant", &why, t + 5)
            .is_err()
    );
    why["requestGuard"] = json!(grant_guard(&mut m, "agent", &json!(VERIFY_TARGET), t + 5));
    let other = m
        .grant_tool("agent", VERIFY_TARGET, "request_grant", &why, t + 5)
        .unwrap();
    assert_ne!(other["requestId"], result["requestId"]);
    assert!(
        m.grant_tool("agent", VERIFY_TARGET, "finish_grant", &verify, t + 5)
            .is_err()
    );
    assert_eq!(
        m.grant_tool("agent", VERIFY_TARGET, "get_status", &json!({}), t + 5)
            .unwrap()["grant"],
        other
    );
}

#[test]
fn grant_verification_fails_closed_on_loss_of_permission() {
    for reason in [
        "deny",
        "revoke",
        "expiry",
        "pause",
        "sleep",
        "stop",
        "disk",
        "disconnect",
    ] {
        let fake = Fake::default();
        let mut m = grant_manager(fake.clone());
        let t = now();
        let request =
            json!({"why":"test","requestGuard":grant_guard(&mut m,"s",&json!(VERIFY_TARGET),t)});
        let grant = m
            .grant_tool("s", VERIFY_TARGET, "request_grant", &request, t)
            .unwrap();
        let ticket = json!({"ticket":grant["ticket"]});
        let scope = current_scope(&m);
        m.phone(
            sign(
                &scope,
                if reason == "deny" {
                    "deny"
                } else {
                    "verify-grant"
                },
            ),
            t,
        )
        .unwrap();
        match reason {
            "revoke" => {
                m.phone(sign(&scope, "revoke"), t).unwrap();
            }
            "pause" => {
                m.phone(sign(&scope, devkey_protocol::PAUSE_ENVIRONMENT), t)
                    .unwrap();
            }
            "sleep" => fake.slept.store(3, Ordering::SeqCst),
            "stop" => m.stop(),
            "disk" => fake.full.store(true, Ordering::SeqCst),
            "disconnect" => m.finish("s"),
            _ => {}
        }
        let at = if reason == "expiry" { t + 60 } else { t + 1 };
        assert!(
            m.grant_tool("s", VERIFY_TARGET, "verify_grant", &ticket, at)
                .is_err(),
            "{reason}"
        );
        let state = m
            .grant_tool("s", VERIFY_TARGET, "get_status", &json!({}), at)
            .unwrap();
        if reason == "disconnect" {
            assert!(state["grant"].is_null());
            continue;
        }
        if reason == "disk" {
            assert_eq!(state["grant"]["taskState"], "failed");
            fake.full.store(false, Ordering::SeqCst);
            assert!(
                m.grant_tool("s", VERIFY_TARGET, "verify_grant", &ticket, at)
                    .is_err()
            );
            continue;
        }
        assert!(matches!(
            state["grant"]["state"].as_str(),
            Some("lapsed" | "rejected")
        ));
        if let Ok(late) = m.grant_tool("s", VERIFY_TARGET, "request_grant", &request, at) {
            assert_eq!(late, state["grant"]);
        }
    }
}

fn round_task(dir: &Temp, d: &Driver, handler: Fake) -> (Manager<Fake>, Scope, u64) {
    round_grant(controller(dir, d), handler)
}
fn round_grant(network: Controller, handler: Fake) -> (Manager<Fake>, Scope, u64) {
    let mut m = Manager::new(config(), handler, false)
        .unwrap()
        .with_network(network);
    let t = now();
    let args = json!({"operation":"network.dns","reason":"repeat test"});
    let proposal = m.local("a", "mac_request_network", args, t).unwrap();
    assert_eq!(proposal["networkRounds"], true);
    let scope: Scope = serde_json::from_value(proposal["scope"].clone()).unwrap();
    let mut altered = sign(&scope, "once");
    altered.action = "network-rounds".into();
    assert!(m.phone(altered, t).is_err());
    m.phone(sign(&scope, "network-rounds"), t).unwrap();
    assert!(m.phone(sign(&scope, "network-rounds"), t).is_err());
    (m, scope, t)
}

#[test]
fn round_readback_is_private_and_expires_at_the_next_reservation() {
    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = round_task(&dir, &d, Fake::default());
    let current = |m: &mut Manager<Fake>| m.local("a", "mac_current_task", json!({}), t).unwrap();
    let args = |call| json!({"id":s.id,"callId":call});
    assert!(current(&mut m).get("lastRoundRestore").is_none());
    let run = m.local("a", "mac_perform", args("first"), t).unwrap();
    let restore = m
        .local("a", "mac_restore_network", args("first"), t)
        .unwrap();
    assert_eq!(
        restore,
        json!({"id":s.id,"preview":true,"callId":"first","restored":true,
        "confirmedBeforeRestore":true,"auditRecorded":true,"remaining":2,"until":t+300,"state":"active"})
    );
    for _ in 0..2 {
        let task = current(&mut m);
        assert_eq!(task["lastRoundRestore"], restore);
        assert_eq!(task["receipts"]["first"], run);
        assert_eq!(task["baselineConfirmed"], true);
        assert_eq!(task["networkConfirmed"], false);
        assert!(task["appliedCallId"].is_null());
        assert_eq!(task["grant"]["remaining"], 2);
        assert_eq!(task["grant"]["until"], t + 300);
        assert!(
            m.local("a", "mac_restore_network", args("first"), t)
                .is_err()
        );
        assert_eq!(m.local("a", "mac_perform", args("first"), t).unwrap(), run);
    }
    for redacted in [
        m.snapshot(),
        m.local("a", "mac_status", json!({"id":s.id}), t).unwrap(),
        m.local("a", "get_status", json!({}), t).unwrap(),
        m.local("b", "mac_current_task", json!({}), t).unwrap(),
    ] {
        let content = redacted.to_string();
        assert!(!content.contains("lastRoundRestore") && !content.contains("first"));
    }
    m.local("a", "mac_perform", args("second"), t).unwrap();
    assert!(
        m.local("a", "mac_restore_network", args("first"), t)
            .is_err()
    );
    let live = current(&mut m);
    assert!(live.get("lastRoundRestore").is_none() && live.get("baselineConfirmed").is_none());
    assert_eq!(live["appliedCallId"], "second");
    let second = m
        .local("a", "mac_restore_network", args("second"), t)
        .unwrap();
    assert_eq!(current(&mut m)["lastRoundRestore"], second);
    // A failed, reserved attempt must not expose the last successful
    // restoration as evidence for another attempt.
    d.0.store(true, Ordering::SeqCst);
    let failed = m.local("a", "mac_perform", args("third"), t).unwrap();
    assert_eq!(failed["ok"], false);
    let terminal = current(&mut m);
    assert!(terminal.get("lastRoundRestore").is_none());
    assert_eq!(terminal["grant"]["state"], "spent");
    assert!(d.0.load(Ordering::SeqCst));
}

#[test]
fn round_readback_distinguishes_history_from_current_baseline_and_permission() {
    for fault in [
        "changed",
        "unknown",
        "journal",
        "revoked",
        "expired",
        "local",
        "finish",
        "unaudited",
        "manual",
    ] {
        let dir = Temp::new();
        let d = Driver::default();
        let h = Fake::default();
        let (mut m, s, t) = round_task(&dir, &d, h.clone());
        let args = json!({"id":s.id,"callId":"cycle"});
        m.local("a", "mac_perform", args.clone(), t).unwrap();
        if fault == "unaudited" {
            h.full.store(true, Ordering::SeqCst);
        }
        if fault == "manual" {
            d.0.store(false, Ordering::SeqCst);
        }
        let receipt = m.local("a", "mac_restore_network", args, t).unwrap();
        h.full.store(false, Ordering::SeqCst);
        let journal = dir.0.join("pending-network.json");
        match fault {
            "changed" => d.0.store(true, Ordering::SeqCst),
            "unknown" => d.1.store(true, Ordering::SeqCst),
            "journal" => fs::write(&journal, "unexpected").unwrap(),
            "revoked" => {
                m.phone(sign(&s, "revoke"), t).unwrap();
            }
            "local" => {
                m.revoke_task(&s.id, &s.check_code(), true, t).unwrap();
            }
            "expired" => h.delay.store(301, Ordering::SeqCst),
            "finish" => {
                m.local("a", "mac_finish", json!({"id":s.id}), t).unwrap();
            }
            _ => (),
        }
        let task = m.local("a", "mac_current_task", json!({}), t).unwrap();
        if fault == "finish" {
            assert!(task["grant"].is_null() && task.get("lastRoundRestore").is_none());
            continue;
        }
        assert_eq!(task["lastRoundRestore"], receipt);
        assert_eq!(task["baselineConfirmed"], false, "{fault}");
        assert_eq!(task["networkConfirmed"], false);
        assert_eq!(receipt["auditRecorded"], fault != "unaudited");
        assert_eq!(receipt["confirmedBeforeRestore"], fault != "manual");
        assert_eq!(d.0.load(Ordering::SeqCst), fault == "changed");
        if fault == "journal" {
            assert_eq!(fs::read_to_string(journal).unwrap(), "unexpected");
        }
        assert_eq!(task["grant"]["remaining"], 0, "{fault}");
        assert_eq!(task["secondsLeft"], 0, "{fault}");
        if matches!(fault, "changed" | "unknown" | "journal") {
            assert_eq!(task["grant"]["state"], "revoked");
        }
    }
}

#[test]
fn lost_round_baseline_cannot_revive_after_settings_or_audit_recover() {
    for fault in ["drift", "unreadable"] {
        let dir = Temp::new();
        let d = Driver::default();
        let h = Fake::default();
        let (mut m, s, t) = round_task(&dir, &d, h.clone());
        let args = json!({"id":s.id,"callId":"first"});
        m.local("a", "mac_perform", args.clone(), t).unwrap();
        let receipt = m.local("a", "mac_restore_network", args, t).unwrap();
        assert_eq!(receipt["remaining"], 2);
        d.0.store(fault == "drift", Ordering::SeqCst);
        d.1.store(fault == "unreadable", Ordering::SeqCst);
        h.full.store(fault == "unreadable", Ordering::SeqCst);
        let lost = m.local("a", "mac_current_task", json!({}), t).unwrap();
        assert_eq!(lost["grant"]["state"], "revoked");
        assert_eq!(d.0.load(Ordering::SeqCst), fault == "drift");
        h.full.store(false, Ordering::SeqCst);
        d.0.store(false, Ordering::SeqCst);
        d.1.store(false, Ordering::SeqCst);
        let again = m.local("a", "mac_current_task", json!({}), t).unwrap();
        assert_eq!(again["lastRoundRestore"], receipt);
        assert_eq!(again["baselineConfirmed"], false);
        assert_eq!(again["grant"]["remaining"], 0);
        assert!(
            m.local(
                "a",
                "mac_perform",
                json!({"id":s.id,"callId":"second","expectedRemaining":2}),
                t
            )
            .is_err()
        );
        assert!(!d.0.load(Ordering::SeqCst));
    }
}

#[test]
fn round_readback_rechecks_wake_expiry_and_journal_after_os_read() {
    struct Observe {
        on: bool,
        armed: Arc<AtomicBool>,
        fault: &'static str,
        h: Fake,
        path: PathBuf,
    }
    impl Platform for Observe {
        fn active(&mut self, _: &Network) -> anyhow::Result<bool> {
            if self.armed.swap(false, Ordering::SeqCst) {
                match self.fault {
                    "wake" => self.h.slept.store(8, Ordering::SeqCst),
                    "expiry" => self.h.delay.store(310, Ordering::SeqCst),
                    "journal" => fs::write(&self.path, "unexpected")?,
                    _ => unreachable!(),
                }
            }
            Ok(self.on)
        }
        fn set(&mut self, _: &Network, on: bool) -> anyhow::Result<()> {
            self.on = on;
            Ok(())
        }
    }
    for fault in ["wake", "expiry", "journal"] {
        let dir = Temp::new();
        let h = Fake::default();
        let armed = Arc::new(AtomicBool::new(false));
        let path = dir.0.join("pending-network.json");
        let driver = Observe {
            on: false,
            armed: armed.clone(),
            fault,
            h: h.clone(),
            path: path.clone(),
        };
        let network = Controller::recover(&dir.0, Box::new(driver))
            .unwrap()
            .configure(vec![Network::Vpn { uuid: random() }])
            .unwrap();
        let mut m = Manager::new(config(), h, false)
            .unwrap()
            .with_network(network);
        let t = now();
        let p = m
            .local(
                "a",
                "mac_request_network",
                json!({"operation":"network.vpn","reason":"two cycles"}),
                t,
            )
            .unwrap();
        let s: Scope = serde_json::from_value(p["scope"].clone()).unwrap();
        m.phone(sign(&s, "network-rounds"), t).unwrap();
        let args = json!({"id":s.id,"callId":"one"});
        m.local("a", "mac_perform", args.clone(), t).unwrap();
        let done = m.local("a", "mac_restore_network", args, t).unwrap();
        armed.store(true, Ordering::SeqCst);
        let read = m.local("a", "mac_current_task", json!({}), t).unwrap();
        assert!(!armed.load(Ordering::SeqCst));
        assert_eq!(read["baselineConfirmed"], false, "{fault}");
        assert_eq!(read["lastRoundRestore"], done);
        if fault == "journal" {
            assert_eq!(fs::read_to_string(path).unwrap(), "unexpected");
        } else {
            assert_eq!(
                read["grant"]["state"],
                if fault == "wake" {
                    "revoked"
                } else {
                    "expired"
                }
            );
            assert_eq!(read["grant"]["remaining"], 0);
            assert_eq!(read["secondsLeft"], 0);
        }
    }
}

#[test]
fn network_round_check_cannot_switch_sessions_or_revive_after_drift() {
    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = round_task(&dir, &d, Fake::default());
    let args = json!({"id":s.id,"callId":"first"});
    let run = m.local("a", "mac_perform", args.clone(), t).unwrap();
    let task = m.local("a", "mac_current_task", json!({}), t).unwrap();
    let pin = task["roundCheck"].as_str().unwrap();
    assert!(pin.starts_with("nr1-"));
    for value in [
        run.clone(),
        m.snapshot(),
        task["grant"].clone(),
        task["receipts"].clone(),
        m.local("b", "mac_current_task", json!({}), t).unwrap(),
        m.local("a", "mac_status", json!({"id":s.id}), t).unwrap(),
    ] {
        assert!(!value.to_string().contains(pin));
    }
    d.1.store(true, Ordering::SeqCst);
    for (op, key, preview) in [
        ("network.dns", pin, false),
        ("network.http", pin, true),
        ("network.dns", "other", true),
    ] {
        assert!(m.check_network_round(op, key, preview, t).is_err());
    }
    // An unrelated observer must not trigger the failing getter.
    d.1.store(false, Ordering::SeqCst);
    for _ in 0..2 {
        assert_eq!(
            m.check_network_round("network.dns", pin, true, t).unwrap(),
            t + 300
        );
        assert_eq!(m.local("a", "mac_perform", args.clone(), t).unwrap(), run);
    }
    d.1.store(true, Ordering::SeqCst);
    assert!(m.check_network_round("network.dns", pin, true, t).is_err());
    d.1.store(false, Ordering::SeqCst);
    assert!(m.check_network_round("network.dns", pin, true, t).is_err());
    let lost = m.local("a", "mac_current_task", json!({}), t).unwrap();
    assert!(lost.get("roundCheck").is_none());
    assert_eq!(lost["networkConfirmed"], false);
    assert_eq!(lost["grant"]["remaining"], 0);
    assert_eq!(lost["receipts"]["first"], run);
    assert_eq!(lost["appliedCallId"], "first");
    let restored = m.local("a", "mac_restore_network", args, t).unwrap();
    assert_eq!(restored["state"], "spent");
    assert_eq!(restored["restored"], true);
    assert!(!d.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
    assert!(
        m.local("a", "mac_perform", json!({"id":s.id,"callId":"another"}), t)
            .is_err()
    );
}

#[test]
fn three_rounds_share_deadline_and_each_cleanup_matches_the_live_call() {
    let dir = Temp::new();
    let d = Driver::default();
    let h = Fake::default();
    let (mut m, s, t) = round_task(&dir, &d, h.clone());
    let restore = "mac_restore_network";
    let args = |call| json!({"id":s.id,"callId":call});
    for (i, name) in ["one", "two", "three"].into_iter().enumerate() {
        h.delay.store(i * 100, Ordering::SeqCst);
        let at = t + i as u64 * 100;
        let run = m.local("a", "mac_perform", args(name), at).unwrap();
        assert_eq!(run["remaining"], 2 - i);
        assert_eq!(run["until"], t + 300);
        assert_eq!(run["state"], "applied");
        assert_eq!(m.local("a", "mac_perform", args(name), at).unwrap(), run);
        assert!(m.local("a", "mac_perform", args("extra"), at).is_err());
        assert!(m.local("b", restore, args(name), at).is_err());
        if i > 0 {
            assert!(m.local("a", restore, args("one"), at).is_err());
        }
        let task = m.local("a", "mac_current_task", json!({}), at).unwrap();
        assert_eq!(task["appliedCallId"], name);
        assert_eq!(task["networkConfirmed"], true);
        assert_eq!(task["receipts"].as_object().unwrap().len(), i + 1);
        assert!(d.0.load(Ordering::SeqCst));
        let done = m.local("a", restore, args(name), at).unwrap();
        assert_eq!(done["state"], if i < 2 { "active" } else { "spent" });
        assert_eq!(done["remaining"], 2 - i);
        assert_eq!(done["until"], t + 300);
        assert!(m.local("a", restore, args(name), at).is_err());
        assert_eq!(m.local("a", "mac_perform", args(name), at).unwrap(), run);
        assert!(!d.0.load(Ordering::SeqCst));
        assert!(!dir.0.join("pending-network.json").exists());
        assert!(
            m.local("a", "mac_current_task", json!({}), at).unwrap()["appliedCallId"].is_null()
        );
    }
    assert!(m.local("a", "mac_perform", args("four"), t + 200).is_err());
    let (mut other, service, at) = setup(Fake::default());
    assert!(other.phone(sign(&service, "network-rounds"), at).is_err());
    let (mut once, s, at) = applied(&dir, &d);
    assert!(
        once.local("a", restore, json!({"id":s.id,"callId":"a1"}), at)
            .is_err()
    );
    once.finish("a");
    assert!(!d.0.load(Ordering::SeqCst));
}

#[test]
fn network_rounds_end_on_loss_of_authority_or_recovery_evidence() {
    for reason in [
        "applied-expiry",
        "between-expiry",
        "wake",
        "revoke",
        "audit",
        "conflict",
        "manual",
        "removed",
        "recheck",
        "exit",
    ] {
        let dir = Temp::new();
        let d = Driver::default();
        let h = Fake::default();
        let (mut m, s, t) = round_task(&dir, &d, h.clone());
        let args = json!({"id":s.id,"callId":"first"});
        let path = dir.0.join("pending-network.json");
        m.local("a", "mac_perform", args.clone(), t).unwrap();
        match reason {
            "applied-expiry" => m.tick(t + 300),
            "exit" => m.finish("a"),
            _ => {
                match reason {
                    "audit" => h.full.store(true, Ordering::SeqCst),
                    "conflict" => d.1.store(true, Ordering::SeqCst),
                    "manual" => d.0.store(false, Ordering::SeqCst),
                    "removed" => fs::remove_file(&path).unwrap(),
                    _ => (),
                }
                let r = m.local("a", "mac_restore_network", args, t);
                if reason == "conflict" {
                    assert!(
                        r.is_err() && m.snapshot()["recoveryRequired"] == true && path.exists()
                    );
                    assert_eq!(m.snapshot()["stopped"], true);
                    d.1.store(false, Ordering::SeqCst);
                    m.stop();
                } else {
                    let restored = r.unwrap();
                    if matches!(reason, "audit" | "manual" | "removed") {
                        assert_eq!(restored["remaining"], 0);
                        assert_eq!(restored["state"], "spent");
                    }
                    match reason {
                        "wake" => {
                            h.slept.store(8, Ordering::SeqCst);
                            m.tick(t)
                        }
                        "between-expiry" => m.tick(t + 300),
                        "revoke" => {
                            m.phone(sign(&s, "revoke"), t).unwrap();
                        }
                        "audit" => h.full.store(false, Ordering::SeqCst),
                        "recheck" => {
                            d.0.store(true, Ordering::SeqCst);
                            let failed = m
                                .local("a", "mac_perform", json!({"id":s.id,"callId":"changed"}), t)
                                .unwrap();
                            assert_eq!(failed["ok"], false);
                            assert_eq!(failed["remaining"], 0);
                            assert!(d.0.swap(false, Ordering::SeqCst));
                        }
                        _ => (),
                    }
                }
            }
        }
        assert!(!path.exists() && !d.0.load(Ordering::SeqCst), "{reason}");
        let at = if reason.ends_with("expiry") {
            t + 300
        } else {
            t
        };
        assert!(
            m.local("a", "mac_perform", json!({"id":s.id,"callId":"again"}), at)
                .is_err(),
            "{reason}"
        );
    }
}

#[test]
fn round_restore_never_rearms_after_external_cleanup_or_lost_marker() {
    struct Interruption {
        fault: &'static str,
        path: PathBuf,
        restoring: bool,
        on: bool,
        undos: Arc<AtomicUsize>,
    }
    impl Platform for Interruption {
        fn active_for_restore(&mut self, _: &Network) -> anyhow::Result<bool> {
            self.restoring = true;
            match self.fault {
                "manual" => self.on = false,
                "lost-undo" => fs::remove_file(&self.path)?,
                "consumed" => {
                    fs::write(
                        &self.path,
                        json!({"verifyOnly":{"kind":"dns","service":"Wi-Fi"}}).to_string(),
                    )?;
                    self.on = false;
                }
                _ => (),
            }
            Ok(self.on)
        }
        fn active(&mut self, _: &Network) -> anyhow::Result<bool> {
            if self.restoring && self.fault == "manual-after-sync" {
                self.on = false;
            }
            Ok(self.on)
        }
        fn set(&mut self, _: &Network, on: bool) -> anyhow::Result<()> {
            if !on {
                self.undos.fetch_add(1, Ordering::SeqCst);
                match self.fault {
                    "lost-marker" => fs::remove_file(&self.path)?,
                    "rewritten-marker" => {
                        // Same target, but no longer the bytes we published.
                        let mut bytes = fs::read(&self.path)?;
                        bytes.push(b' ');
                        fs::write(&self.path, bytes)?;
                    }
                    _ => (),
                }
            }
            self.on = on;
            Ok(())
        }
    }
    for fault in [
        "manual",
        "manual-after-sync",
        "consumed",
        "lost-undo",
        "lost-marker",
        "rewritten-marker",
    ] {
        let dir = Temp::new();
        let path = dir.0.join("pending-network.json");
        let undos = Arc::new(AtomicUsize::new(0));
        let driver = Interruption {
            fault,
            path: path.clone(),
            restoring: false,
            on: false,
            undos: undos.clone(),
        };
        let network = Controller::recover(&dir.0, Box::new(driver))
            .unwrap()
            .configure(vec![Network::Dns {
                service: "Wi-Fi".into(),
            }])
            .unwrap();
        let (mut m, s, t) = round_grant(network, Fake::default());
        let args = |call| json!({"id":s.id,"callId":call});
        m.local("a", "mac_perform", args("first"), t).unwrap();
        let r = m
            .local("a", "mac_restore_network", args("first"), t)
            .unwrap();
        assert_eq!(r["restored"], true, "{fault}");
        assert_eq!(r["auditRecorded"], true, "{fault}");
        assert_eq!(r["remaining"], 0, "{fault}");
        assert_eq!(r["state"], "spent", "{fault}");
        assert_eq!(r["confirmedBeforeRestore"], false, "{fault}");
        assert!(
            m.local("a", "mac_perform", args("second"), t).is_err(),
            "{fault}"
        );
        assert_eq!(
            undos.load(Ordering::SeqCst),
            usize::from(matches!(
                fault,
                "lost-undo" | "lost-marker" | "rewritten-marker"
            )),
            "{fault}"
        );
        assert!(!path.exists(), "{fault}");
        assert_eq!(m.snapshot()["recoveryRequired"], false, "{fault}");
    }
}

#[test]
fn either_missing_restore_event_ends_round_authority_without_blocking_recovery() {
    for event in ["network_restored", "round_restored"] {
        let dir = Temp::new();
        let d = Driver::default();
        let (mut m, s, t) = round_task(
            &dir,
            &d,
            Fake {
                lost_event: Some(event),
                ..Default::default()
            },
        );
        let args = json!({"id":s.id,"callId":"first"});
        m.local("a", "mac_perform", args.clone(), t).unwrap();
        let report = m.local("a", "mac_restore_network", args, t).unwrap();
        assert_eq!(report["restored"], true);
        assert!(!dir.0.join("pending-network.json").exists());
        assert!(!d.0.load(Ordering::SeqCst));
        assert_eq!(report["auditRecorded"], false, "{event}");
        assert_eq!(report["remaining"], 0);
        assert_eq!(report["state"], "spent");
        assert!(
            m.local("a", "mac_perform", json!({"id":s.id,"callId":"again"}), t)
                .is_err()
        );
    }
}

#[test]
fn guarded_finish_only_accepts_the_current_connection_and_request() {
    let (mut m, s, t) = setup(Fake::default());
    let close = json!({"id":s.id});
    for bad in [
        json!({"id":null}),
        json!({"id":""}),
        json!({"id":random()}),
        json!({"id":s.id,"extra":false}),
        json!({"ticket":s.id}),
        json!(false),
    ] {
        assert!(m.local("session", "mac_finish", bad, t).is_err());
    }
    assert!(m.local("other", "mac_finish", close.clone(), t).is_err());
    assert_eq!(m.snapshot()["grants"][0]["state"], "waiting");
    let receipt = m.local("session", "mac_finish", close.clone(), t).unwrap();
    assert_eq!(
        receipt,
        json!({"finished":true,"id":s.id,"stateBeforeFinish":"waiting",
        "preview":true,"appliedCallId":null,"restoredOnFinish":false,"auditRecorded":true})
    );
    assert!(m.phone(sign(&s, "once"), t).is_err());
    assert!(m.local("other", "mac_finish", close.clone(), t).is_err());
    assert_eq!(
        m.local("session", "mac_finish", close.clone(), t).unwrap(),
        receipt
    );
    assert!(!m.snapshot().to_string().contains(&s.id));
    assert!(
        m.local("session", "mac_current_task", json!({}), t)
            .unwrap()["grant"]
            .is_null()
    );
    let next = m
        .local("session", "mac_request", json!({"reason":"test"}), t)
        .unwrap();
    let newer: Scope = serde_json::from_value(next["scope"].clone()).unwrap();
    assert_ne!(s.id, newer.id);
    m.phone(sign(&newer, "session"), t).unwrap();
    assert!(m.local("session", "mac_finish", close, t).is_err());
    assert_eq!(m.snapshot()["grants"][0]["remaining"], 10);
    let finish = json!({"id":newer.id});
    assert_eq!(
        m.local("session", "mac_finish", finish.clone(), t).unwrap()["stateBeforeFinish"],
        "active"
    );
    m.finish("session");
    assert!(m.local("session", "mac_finish", finish, t).is_err());
}

#[test]
fn guarded_finish_replays_no_effects_and_does_not_touch_another_network_task() {
    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = applied(&dir, &d);
    let second = m
        .local("b", "mac_request", json!({"reason":"separate removal"}), t)
        .unwrap();
    let args = json!({"id":second["scope"]["id"]});
    let done = m.local("b", "mac_finish", args.clone(), t).unwrap();
    assert_eq!(done["restoredOnFinish"], false);
    assert!(d.0.load(Ordering::SeqCst));
    let finish = json!({"id":s.id});
    let result = m.local("a", "mac_finish", finish.clone(), t).unwrap();
    assert_eq!(
        result,
        json!({"finished":true,"preview":true,"id":s.id,"appliedCallId":"a1",
        "stateBeforeFinish":"applied","auditRecorded":true,"restoredOnFinish":true})
    );
    assert!(!d.0.load(Ordering::SeqCst));
    let grant = m
        .local(
            "c",
            "mac_request_network",
            json!({"operation":"network.dns","reason":"next"}),
            t,
        )
        .unwrap();
    let scope: Scope = serde_json::from_value(grant["scope"].clone()).unwrap();
    m.phone(sign(&scope, "once"), t).unwrap();
    m.local(
        "c",
        "mac_perform",
        json!({"id":scope.id,"callId":"third"}),
        t,
    )
    .unwrap();
    assert_eq!(m.local("a", "mac_finish", finish, t).unwrap(), result);
    assert_eq!(m.local("b", "mac_finish", args, t).unwrap(), done);
    assert!(d.0.load(Ordering::SeqCst));
    assert_eq!(
        m.local("c", "mac_current_task", json!({}), t).unwrap()["networkConfirmed"],
        true
    );
    m.finish("c");
    assert!(!d.0.load(Ordering::SeqCst));
}

#[test]
fn guarded_finish_reports_partial_audit_but_never_caches_failed_recovery() {
    for event in ["network_restored", "finished", "conflict"] {
        let dir = Temp::new();
        let d = Driver::default();
        let (mut m, s, t) = applied_with(
            &dir,
            &d,
            Fake {
                lost_event: Some(event),
                ..Fake::default()
            },
        );
        d.1.store(event == "conflict", Ordering::SeqCst);
        let close = json!({"id":s.id});
        let result = m.local("a", "mac_finish", close.clone(), t);
        if event == "conflict" {
            assert!(result.is_err());
            assert!(d.0.load(Ordering::SeqCst));
            assert_eq!(m.snapshot()["recoveryRequired"], true);
            assert_eq!(m.snapshot()["stopped"], true);
            assert!(m.local("a", "mac_finish", close, t).is_err());
            d.1.store(false, Ordering::SeqCst);
            m.stop();
        } else {
            let receipt = result.unwrap();
            assert_eq!(receipt["auditRecorded"], false);
            assert_eq!(receipt["restoredOnFinish"], true);
            assert_eq!(m.local("a", "mac_finish", close, t).unwrap(), receipt);
        }
        assert!(!d.0.load(Ordering::SeqCst));
        assert!(!dir.0.join("pending-network.json").exists());
    }
}

#[test]
fn missing_completion_audit_ends_restart_session_and_restores_one_shot_network() {
    let fake = Fake {
        lost_event: Some("completed"),
        ..Fake::default()
    };
    let (mut m, s, t) = setup(fake.clone());
    m.phone(sign(&s, "session"), t).unwrap();
    let args = json!({"id":s.id,"callId":"first"});
    let first = m.local("session", "mac_perform", args.clone(), t).unwrap();
    assert_eq!(first["ok"], true);
    assert_eq!(first["auditRecorded"], false);
    assert_eq!(first["remaining"], 0);
    assert_eq!(first["state"], "spent");
    assert_eq!(m.local("session", "mac_perform", args, t).unwrap(), first);
    assert!(
        m.local(
            "session",
            "mac_perform",
            json!({"id":s.id,"callId":"second"}),
            t
        )
        .is_err()
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    let dir = Temp::new();
    let d = Driver::default();
    let mut m = Manager::new(config(), fake, false)
        .unwrap()
        .with_network(controller(&dir, &d));
    let grant = m
        .local(
            "a",
            "mac_request_network",
            json!({"operation":"network.dns","reason":"single"}),
            t,
        )
        .unwrap();
    let scope: Scope = serde_json::from_value(grant["scope"].clone()).unwrap();
    m.phone(sign(&scope, "once"), t).unwrap();
    let args = json!({"id":scope.id,"callId":"once"});
    let done = m.local("a", "mac_perform", args.clone(), t).unwrap();
    assert_eq!(done["auditRecorded"], false);
    assert_eq!(done["state"], "spent");
    assert_eq!(m.local("a", "mac_perform", args, t).unwrap(), done);
    assert_eq!(
        m.local("a", "mac_current_task", json!({}), t).unwrap()["networkConfirmed"],
        false
    );
    assert!(!d.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
}

fn network_lookup(mac: &str, digest: &str, at: u64) -> Phone {
    use devkey_protocol::receipt;
    let id = format!("{at}:{}:{digest}", random());
    let sig: Signature = key(1).sign(receipt::network_message(mac, &id).as_bytes());
    Phone {
        action: receipt::NETWORK_QUERY.into(),
        id,
        signature: B64.encode(sig.to_der()),
    }
}

#[test]
fn network_evidence_is_domain_separated_bounded_and_read_only() {
    use devkey_protocol::receipt;
    let (mut restart, first, at) = setup(Fake::default());
    let packet = sign(&first, "once");
    let digest = receipt::digest(&packet);
    restart.phone(packet, at).unwrap();
    assert!(
        restart
            .check_network_recovery(&first.id, &first.check_code(), true, at)
            .is_err()
    );
    assert!(
        restart
            .phone(network_lookup(&first.mac, &digest, at), at)
            .is_err()
    );

    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = applied(&dir, &d);
    let digest = receipt::digest(&sign(&s, "once"));
    let query = |at| network_lookup(&s.mac, &digest, at);
    let mut forged = lookup(&s.mac, &digest, t, 1);
    forged.action = receipt::NETWORK_QUERY.into();
    assert!(m.phone(forged, t).is_err());
    let mut downgrade = query(t);
    downgrade.action = receipt::QUERY.into();
    assert!(m.phone(downgrade, t).is_err());
    assert!(m.phone(query(t - 61), t).is_err());
    let before = m.snapshot();
    let q = query(t);
    let replay = serde_json::from_value(json!(q)).unwrap();
    let proof = m.phone(q, t).unwrap();
    assert!(m.phone(replay, t).is_err());
    assert_eq!(m.snapshot(), before);
    let legacy = m.phone(lookup(&s.mac, &digest, t, 1), t).unwrap();
    assert!(legacy.get("progress").is_none());
    assert_eq!(
        proof,
        json!({"decision":legacy,"preview":true,"progress":{"attempt":1,"recovery":"pending"}})
    );
    m.local("a", "mac_finish", json!({"id":s.id}), t).unwrap();
    assert_eq!(
        m.phone(query(t + 599), t + 599).unwrap()["progress"]["recovery"],
        "restored"
    );
    assert!(m.phone(query(t + 600), t + 600).is_err());
}

#[test]
fn network_readback_tracks_wake_expiry_disconnect_and_missing_restore_log() {
    use devkey_protocol::receipt::digest;
    for end in ["wake", "expiry", "disconnect", "audit", "stop"] {
        let dir = Temp::new();
        let d = Driver::default();
        let h = Fake {
            lost_event: (end == "audit").then_some("network_restored"),
            ..Fake::default()
        };
        let (mut m, s, t) = applied_with(&dir, &d, h.clone());
        let at = if end == "expiry" { t + 300 } else { t };
        let expected = match end {
            "wake" => {
                h.slept.store(9, Ordering::SeqCst);
                "revoked"
            }
            "expiry" => "expired",
            "stop" => {
                m.stop();
                "revoked"
            }
            _ => {
                m.finish("a");
                "finished"
            }
        };
        let q = || network_lookup(&s.mac, &digest(&sign(&s, "once")), at);
        let proof = m.phone(q(), at).unwrap();
        assert_eq!(proof["decision"]["state"], expected, "{end}");
        assert_eq!(proof["progress"]["attempt"], 1);
        assert_eq!(
            proof["progress"]["recovery"],
            if end == "audit" {
                "restoredWithoutLog"
            } else {
                "restored"
            }
        );
        let local = m
            .check_network_recovery(&s.id, &s.check_code(), true, at)
            .unwrap();
        assert_eq!(local.state, expected);
        assert_eq!(json!(local.progress), proof["progress"]);
        assert_eq!(local.confirmed(), !matches!(end, "stop" | "audit"), "{end}");
        assert!(!d.0.load(Ordering::SeqCst));
        assert!(!dir.0.join("pending-network.json").exists());
        m.finish("a");
        assert_eq!(m.phone(q(), at).unwrap(), proof);
    }
}

#[test]
fn recovery_retry_updates_only_its_own_decisions_even_after_disconnect() {
    use devkey_protocol::receipt::digest;
    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = applied(&dir, &d);
    m.finish("a");
    let q = || network_lookup(&s.mac, &digest(&sign(&s, "once")), t);
    let next = m
        .local(
            "b",
            "mac_request_network",
            json!({"operation":"network.dns","reason":"second"}),
            t,
        )
        .unwrap();
    let next: Scope = serde_json::from_value(next["scope"].clone()).unwrap();
    m.phone(sign(&next, "once"), t).unwrap();
    m.local("b", "mac_perform", json!({"id":next.id,"callId":"one"}), t)
        .unwrap();
    let next_query = |action| network_lookup(&next.mac, &digest(&sign(&next, action)), t);
    assert_eq!(
        m.phone(next_query("once"), t).unwrap()["progress"]["recovery"],
        "pending"
    );
    d.1.store(true, Ordering::SeqCst);
    assert!(m.phone(sign(&next, "revoke"), t).is_err());
    m.finish("b");
    let previous = m.phone(q(), t).unwrap();
    assert_eq!(previous["progress"]["recovery"], "restored");
    assert_eq!(previous["decision"]["recoveryRequired"], true);
    for scope in [&s, &next] {
        let r = m
            .check_network_recovery(&scope.id, &scope.check_code(), true, t)
            .unwrap();
        assert!(!r.confirmed() && r.recovery_required);
        assert_eq!(
            json!(r.progress)["recovery"],
            if scope.id == s.id {
                "restored"
            } else {
                "needsRecovery"
            }
        );
    }
    for action in ["once", "revoke"] {
        let proof = m.phone(next_query(action), t).unwrap();
        assert_eq!(proof["progress"]["recovery"], "needsRecovery");
        assert_eq!(proof["decision"]["state"], "revoked");
    }
    assert!(d.0.load(Ordering::SeqCst));
    d.1.store(false, Ordering::SeqCst);
    m.stop();
    for action in ["once", "revoke"] {
        let proof = m.phone(next_query(action), t).unwrap();
        assert_eq!(proof["progress"]["recovery"], "restored");
        assert_eq!(proof["decision"]["recoveryRequired"], false);
    }
    assert!(!d.0.load(Ordering::SeqCst));
}

#[test]
fn local_revoke_binds_mode_id_and_latest_reason_and_blocks_late_approval() {
    let (mut m, s, t) = setup(Fake::default());
    let old = s.check_code();
    let changed = m
        .local(
            "session",
            "mac_update_reason",
            json!({"id":s.id,"expectedRevision":0,"reason":"updated build"}),
            t,
        )
        .unwrap();
    let scope: Scope = serde_json::from_value(changed["scope"].clone()).unwrap();
    let code = scope.check_code();
    let before = m.snapshot();
    assert!(m.revoke_task(&s.id, &old, true, t).is_err());
    assert!(m.revoke_task(&s.id, &code, false, t).is_err());
    assert!(m.revoke_task(&random(), &code, true, t).is_err());
    assert!(
        m.local(
            "session",
            "revoke-task",
            json!({"id":s.id,"checkCode":code}),
            t
        )
        .is_err()
    );
    assert_eq!(m.snapshot(), before);
    let receipt = m.revoke_task(&s.id, &code, true, t).unwrap();
    assert_eq!(
        receipt,
        json!({"id":s.id,"checkCode":code,"preview":true,"stateBeforeRevoke":"waiting","state":"revoked","auditRecorded":true,"restoredOnRevoke":false,"replayed":false,"recoveryRequired":false})
    );
    assert!(m.phone(sign(&scope, "once"), t).is_err());
    assert_eq!(m.snapshot()["grants"][0]["revokedByPhone"], false);
    assert!(!m.snapshot().to_string().contains("stateBeforeRevoke"));
    let next = m
        .local(
            "session",
            "mac_request",
            json!({"reason":"different task"}),
            t,
        )
        .unwrap();
    assert_eq!(
        m.revoke_task(&s.id, &code, true, t).unwrap()["replayed"],
        true
    );
    assert_eq!(
        m.local("session", "mac_current_task", json!({}), t)
            .unwrap()["grant"],
        next
    );
    m.finish("session");
    assert!(m.revoke_task(&s.id, &code, true, t).is_err());
}

#[test]
fn local_revoke_isolates_parallel_work_and_reports_restore_to_phone() {
    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = applied(&dir, &d);
    let ask = |m: &mut Manager<Fake>, session: &str| -> Scope {
        let task = m
            .local(session, "mac_request", json!({"reason":"build"}), t)
            .unwrap();
        let job = serde_json::from_value(task["scope"].clone()).unwrap();
        m.phone(sign(&job, "session"), t).unwrap();
        job
    };
    let a = ask(&mut m, "other");
    let b = ask(&mut m, "kept");
    let r = m.revoke_task(&a.id, &a.check_code(), true, t).unwrap();
    assert_eq!(r["stateBeforeRevoke"], "active");
    assert_eq!(r["restoredOnRevoke"], false);
    assert!(d.0.load(Ordering::SeqCst));
    assert!(
        m.local(
            "other",
            "mac_perform",
            json!({"id":a.id,"callId":"after"}),
            t
        )
        .is_err()
    );
    let res = m.revoke_task(&s.id, &s.check_code(), true, t).unwrap();
    assert_eq!(res["restoredOnRevoke"], true);
    assert_eq!(res["auditRecorded"], true);
    assert!(!d.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
    assert_eq!(m.snapshot()["stopped"], false);
    let query = || {
        network_lookup(
            &s.mac,
            &devkey_protocol::receipt::digest(&sign(&s, "once")),
            t,
        )
    };
    for finish in [false, true] {
        if finish {
            m.finish("a");
        }
        let result = m.phone(query(), t).unwrap();
        assert_eq!(result["decision"]["state"], "revoked");
        assert_eq!(result["progress"]["recovery"], "restored");
    }
    assert_eq!(
        m.local("kept", "mac_perform", json!({"id":b.id,"callId":"kept"}), t)
            .unwrap()["ok"],
        true
    );
}

#[test]
fn local_revoke_never_skips_recovery_on_audit_loss_or_retries_a_conflict() {
    for failure in ["local_revoke", "network_restored", "conflict"] {
        let dir = Temp::new();
        let d = Driver::default();
        let (mut m, s, t) = applied_with(
            &dir,
            &d,
            Fake {
                lost_event: Some(failure),
                ..Fake::default()
            },
        );
        let conflict = failure == "conflict";
        d.1.store(conflict, Ordering::SeqCst);
        let result = m.revoke_task(&s.id, &s.check_code(), true, t).unwrap();
        assert_eq!(result["state"], "revoked");
        assert_eq!(result["auditRecorded"], false);
        assert_eq!(result["restoredOnRevoke"], !conflict);
        assert_eq!(result["recoveryRequired"], conflict);
        assert_eq!(m.snapshot()["stopped"], conflict);
        d.1.store(false, Ordering::SeqCst);
        let again = m.revoke_task(&s.id, &s.check_code(), true, t).unwrap();
        assert_eq!(again["replayed"], true);
        assert_eq!(again["recoveryRequired"], conflict);
        assert_eq!(d.0.load(Ordering::SeqCst), conflict);
        assert_eq!(dir.0.join("pending-network.json").exists(), conflict);
        m.stop();
        assert!(!d.0.load(Ordering::SeqCst));
    }
}

#[test]
fn local_revoke_retires_test_token_without_pausing_environment() {
    let (mut m, s, t) = gateway_setup(Fake::default());
    m.phone(sign(&s, "renewable"), t).unwrap();
    let token = m
        .gateway("agent", json!({"action":"collect","id":s.id}), t)
        .unwrap();
    assert!(online_status(&mut m, &token, t));
    let result = m.revoke_task(&s.id, &s.check_code(), true, t).unwrap();
    assert_eq!(result["state"], "revoked");
    assert!(!result.to_string().contains("sk1."));
    assert!(!online_status(&mut m, &token, t));
    assert!(
        m.gateway("agent", json!({"action":"renew","id":s.id}), t + 240)
            .is_err()
    );
    assert_eq!(m.snapshot()["pausedEnvironments"], json!([]));
}

#[test]
fn local_revoke_system_policy_handles_both_orderings_without_real_network_changes() {
    for approved_first in [true, false] {
        let dir = Temp::new();
        let driver = Driver::default();
        let mut config = config();
        config.service = "network-only".into();
        let mut m = Manager::new(config, Fake::default(), true)
            .unwrap()
            .with_network(controller(&dir, &driver));
        let t = now();
        let request = m
            .local(
                "caller",
                "mac_request_network",
                json!({"operation":"network.dns","reason":"policy test"}),
                t,
            )
            .unwrap();
        let scope: Scope = serde_json::from_value(request["scope"].clone()).unwrap();
        let code = scope.check_code();
        let approval = sign(&scope, "once");
        if approved_first {
            m.phone(sign(&scope, "once"), t).unwrap();
        }
        assert!(m.revoke_task(&scope.id, &code, true, t).is_err());
        let result = m.revoke_task(&scope.id, &code, false, t).unwrap();
        assert_eq!(result["preview"], false);
        assert_eq!(
            result["stateBeforeRevoke"],
            if approved_first { "active" } else { "waiting" }
        );
        assert!(m.phone(approval, t).is_err());
        assert!(
            m.local(
                "caller",
                "mac_perform",
                json!({"id":scope.id,"callId":"blocked"}),
                t
            )
            .is_err()
        );
        assert!(!driver.0.load(Ordering::SeqCst));
        assert!(!dir.0.join("pending-network.json").exists());
    }
}

#[test]
fn guarded_step_replays_exactly_once_without_spending_the_next_restart() {
    let fake = Fake::default();
    let (mut m, s, t) = setup(fake.clone());
    let query = |name: &str| json!({"step":{"id":s.id,"callId":name}});
    let read = |m: &mut Manager<Fake>, name: &str| {
        m.local("session", "get_status", query(name), t).unwrap()["step"].clone()
    };
    let run = |m: &mut Manager<Fake>, args| m.local("session", "mac_perform", args, t);
    assert_eq!(
        read(&mut m, "one"),
        json!({"id":s.id,"callId":"one","guardRequired":false,"receipt":null,"expectedRemaining":null})
    );
    let first = json!({"id":s.id,"callId":"one","expectedRemaining":10});
    assert!(run(&mut m, first.clone()).is_err());
    m.phone(sign(&s, "session"), t).unwrap();
    assert_eq!(read(&mut m, "one")["expectedRemaining"], 10);
    assert_eq!(read(&mut m, "two")["expectedRemaining"], 10);
    let receipt = run(&mut m, first.clone()).unwrap();
    assert_eq!(receipt["expectedRemaining"], 10);
    assert_eq!(receipt["remaining"], 9);
    let observed = read(&mut m, "one");
    assert_eq!(observed["receipt"], receipt);
    assert_eq!(observed["guardRequired"], true);
    assert!(observed["expectedRemaining"].is_null());
    let before = m.snapshot();
    for invalid in [
        json!({"id":s.id,"callId":"one","expectedRemaining":9}),
        json!({"id":s.id,"callId":"two","expectedRemaining":10}),
        json!({"id":s.id,"callId":"one"}),
        json!({"id":s.id,"callId":"two"}),
    ] {
        assert!(run(&mut m, invalid).is_err());
    }
    assert_eq!(m.snapshot(), before);
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    assert_eq!(read(&mut m, "two")["expectedRemaining"], 9);
    let second = run(
        &mut m,
        json!({"id":s.id,"callId":"two","expectedRemaining":9}),
    )
    .unwrap();
    assert_eq!(second["until"], receipt["until"]);
    assert_eq!(second["remaining"], 8);
    m.phone(sign(&s, "revoke"), t).unwrap();
    assert_eq!(run(&mut m, first).unwrap(), receipt);
    assert_eq!(read(&mut m, "two")["receipt"], second);
    assert!(read(&mut m, "three")["expectedRemaining"].is_null());
    assert!(
        run(
            &mut m,
            json!({"id":s.id,"callId":"three","expectedRemaining":8})
        )
        .is_err()
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
    m.finish("session");
    assert!(m.local("session", "get_status", query("one"), t).is_err());
}

#[test]
fn guarded_step_rejects_ambiguous_inputs_wrong_connections_and_expired_counts() {
    let fake = Fake::default();
    let (mut m, s, t) = setup(fake.clone());
    m.phone(sign(&s, "once"), t).unwrap();
    let args = json!({"id":s.id,"callId":"alpha"});
    let query = json!({"step":args});
    for bad in [
        json!({"step":null}),
        json!({"step":args,"mode":"system"}),
        json!({"step":{"id":s.id,"callId":"a","extra":1}}),
        json!({"step":{"id":s.id}}),
        json!({"step":{"callId":"alpha"}}),
        json!({"step":{"id":random(),"callId":"alpha"}}),
        json!({"step":{"id":s.id,"callId":"x/y"}}),
        json!({"step":{"id":s.id,"callId":"a".repeat(91)}}),
    ] {
        assert!(m.local("session", "get_status", bad, t).is_err());
    }
    for name in ["get_deployment", "list_capabilities"] {
        assert!(m.local("session", name, query.clone(), t).is_err());
    }
    assert!(m.local("other", "get_status", query.clone(), t).is_err());
    let valid = json!({"id":s.id,"callId":"alpha","expectedRemaining":1});
    assert!(m.local("other", "mac_perform", valid.clone(), t).is_err());
    for bad in [
        json!(null),
        json!(true),
        json!("1"),
        json!(1.0),
        json!(2),
        json!(-1),
        json!(0),
        json!(11),
        json!(u64::MAX),
    ] {
        let mut changed = valid.clone();
        changed["expectedRemaining"] = bad;
        assert!(m.local("session", "mac_perform", changed, t).is_err());
    }
    for name in [
        "mac_restore_network",
        "mac_status",
        "get_status",
        "mac_finish",
    ] {
        assert!(m.local("session", name, valid.clone(), t).is_err());
    }
    let reply = m
        .local("session", "get_status", query.clone(), t + 59)
        .unwrap();
    assert_eq!(reply["step"]["expectedRemaining"], 1);
    for hidden in [
        "checkCode",
        "reason",
        "ticket",
        "resource",
        "receipts",
        "session",
    ] {
        assert!(!reply.to_string().contains(hidden));
    }
    assert!(m.local("session", "mac_perform", valid, t + 60).is_err());
    let expired = m.local("session", "get_status", query, t + 60).unwrap();
    assert_eq!(expired["task"]["state"], "expired");
    assert!(expired["step"]["expectedRemaining"].is_null());
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn guarded_step_stops_after_failed_effect_or_missing_audit() {
    for fail in [true, false] {
        let fake = Fake {
            fail,
            lost_event: (!fail).then_some("completed"),
            ..Default::default()
        };
        let (mut m, s, t) = setup(fake.clone());
        m.phone(sign(&s, "session"), t).unwrap();
        let args = json!({"id":s.id,"callId":"build","expectedRemaining":10});
        let result = m.local("session", "mac_perform", args.clone(), t).unwrap();
        assert_eq!(result["ok"], !fail);
        assert_eq!(result["auditRecorded"], fail);
        assert_eq!(result["state"], "spent");
        assert_eq!(result["remaining"], 0);
        assert_eq!(m.local("session", "mac_perform", args, t).unwrap(), result);
        let other = json!({"id":s.id,"callId":"other"});
        let status = m
            .local("session", "get_status", json!({"step":other}), t)
            .unwrap();
        assert!(status["step"]["expectedRemaining"].is_null());
        assert!(m.local("session", "mac_perform", other, t).is_err());
        assert!(
            m.local(
                "session",
                "mac_perform",
                json!({"id":s.id,"callId":"new","expectedRemaining":9}),
                t
            )
            .is_err()
        );
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn guarded_step_network_rejects_delayed_calls_between_rounds_and_preserves_recovery() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut m, s, t) = round_task(&dir, &driver, Fake::default());
    let args = |name| json!({"id":s.id,"callId":name});
    let check = |m: &mut Manager<Fake>, name| {
        m.local("a", "get_status", json!({"step":args(name)}), t)
            .unwrap()["step"]
            .clone()
    };
    let execute = |m: &mut Manager<Fake>, name, count| {
        m.local(
            "a",
            "mac_perform",
            json!({"id":s.id,"callId":name,"expectedRemaining":count}),
            t,
        )
    };
    assert_eq!(check(&mut m, "one")["expectedRemaining"], 3);
    let first = execute(&mut m, "one", 3).unwrap();
    assert!(check(&mut m, "two")["expectedRemaining"].is_null());
    assert!(execute(&mut m, "two", 2).is_err());
    assert!(driver.0.load(Ordering::SeqCst));
    m.local("a", "mac_restore_network", args("one"), t).unwrap();
    assert_eq!(check(&mut m, "one")["receipt"], first);
    assert_eq!(check(&mut m, "two")["expectedRemaining"], 2);
    assert!(execute(&mut m, "late", 3).is_err());
    assert!(m.local("a", "mac_perform", args("late"), t).is_err());
    assert_eq!(execute(&mut m, "one", 3).unwrap(), first);
    assert!(!driver.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
    let current = m.local("a", "mac_current_task", json!({}), t).unwrap();
    assert_eq!(current["baselineConfirmed"], true);
    assert_eq!(current["lastRoundRestore"]["callId"], "one");
    let second = execute(&mut m, "two", 2).unwrap();
    assert_eq!(second["until"], first["until"]);
    assert_eq!(second["remaining"], 1);
    assert_eq!(check(&mut m, "one")["receipt"], first);
    assert!(driver.0.load(Ordering::SeqCst));
    m.finish("a");
    assert!(!driver.0.load(Ordering::SeqCst));
    assert!(!dir.0.join("pending-network.json").exists());
}

#[test]
fn codex_binding_covers_authority_and_policy_but_never_grants_permission() {
    let dir = Temp::new();
    let base = config();
    let build = |cfg: Config, targets: Vec<Network>| {
        let system = cfg.service != "preview";
        let net = Controller::recover(&dir.0, Box::<Driver>::default())
            .unwrap()
            .configure(targets)
            .unwrap();
        Manager::new(cfg, Fake::default(), system)
            .unwrap()
            .with_network(net)
    };
    let target = Network::Https {
        service: "Wi-Fi".into(),
        port: 8080,
    };
    let compute = |cfg: Config| build(cfg, vec![target.clone()]).codex_binding("bridge", "tools");
    let expected = compute(base.clone());
    assert_eq!(expected.len(), 64);
    assert_eq!(expected, compute(base.clone()));
    for key in ["mac", "project", "uid", "service", "reader", "approver"] {
        let mut changed = base.clone();
        match key {
            "mac" => changed.mac = random(),
            "project" => changed.project = "Demo".into(),
            "uid" => changed.uid += 1,
            "service" => changed.service = "network-only".into(),
            "reader" => changed.reader = public(5),
            "approver" => changed.approver = public(6),
            _ => unreachable!(),
        }
        assert_ne!(compute(changed), expected, "{key}");
    }
    for targets in [
        vec![],
        vec![Network::Https {
            service: "Wi-Fi".into(),
            port: 8081,
        }],
        vec![Network::Http {
            service: "Wi-Fi".into(),
            port: 8080,
        }],
    ] {
        assert_ne!(
            build(base.clone(), targets).codex_binding("bridge", "tools"),
            expected
        );
    }
    let mut m = build(base.clone(), vec![target.clone()]);
    assert_ne!(m.codex_binding("new-bridge", "tools"), expected);
    assert_ne!(m.codex_binding("bridge", "new-tools"), expected);
    assert_eq!(m.snapshot()["grants"], json!([]));
    let t = now();
    let g = m
        .local("a", "mac_request", json!({"reason":"Test project"}), t)
        .unwrap();
    assert_eq!(m.codex_binding("bridge", "tools"), expected);
    assert!(
        m.local(
            "a",
            "mac_perform",
            json!({"id":g["scope"]["id"],"callId":"a"}),
            t
        )
        .is_err()
    );
    m.stop();
    assert_eq!(m.codex_binding("bridge", "tools"), expected);
    let policy = serde_json::from_str(include_str!("../macos/model-catalog.example.json")).unwrap();
    let expanded = build(base, vec![target]).with_catalog(policy).unwrap();
    assert_ne!(expanded.codex_binding("bridge", "tools"), expected);
}

#[test]
fn network_preflight_is_target_bound_read_only_and_session_scoped() {
    let dir = Temp::new();
    let driver = Driver::default();
    let mut m = Manager::new(config(), Fake::default(), false)
        .unwrap()
        .with_network(controller(&dir, &driver));
    let at = now();
    let name = "mac_check_network";
    let args = json!({"operation":"network.dns","resource":"preview|Wi-Fi|127.0.0.1|300s"});
    let expected = |state: &str| {
        json!({"project":"Test","scope":"macConnection","preview":true,
        "operation":"network.dns","resource":args["resource"],"readiness":state})
    };
    for bad in [
        json!({}),
        json!({"operation":"network.dns"}),
        json!({"resource":args["resource"]}),
        json!({"operation":"network.dns","resource":"system|Wi-Fi|127.0.0.1|300s"}),
        json!({"operation":"network.vpn","resource":args["resource"]}),
        json!({"operation":"network.dns","resource":args["resource"],"session":"other"}),
        json!({"operation":"network.dns","resource":args["resource"],"reason":"test"}),
    ] {
        assert!(m.local("a", name, bad, at).is_err());
    }
    for (active, failed, state) in [
        (true, false, "already_active"),
        (false, true, "unknown"),
        (false, false, "ready"),
    ] {
        driver.0.store(active, Ordering::SeqCst);
        driver.1.store(failed, Ordering::SeqCst);
        assert_eq!(
            m.local("a", name, args.clone(), at).unwrap(),
            expected(state)
        );
        assert_eq!(driver.0.load(Ordering::SeqCst), active);
        assert!(m.snapshot()["grants"].as_array().unwrap().is_empty());
        assert!(!dir.0.join("pending-network.json").exists());
    }
    // A previously clean check does not reserve the setting or bypass a live check.
    let ask = json!({"capability":"network.dns","why":"private reason"});
    driver.0.store(true, Ordering::SeqCst);
    assert!(m.local("a", "request_capability", ask.clone(), at).is_err());
    driver.0.store(false, Ordering::SeqCst);
    m.local("a", "request_capability", ask, at).unwrap();
    let before = m.snapshot();
    assert_eq!(
        m.local("a", name, args.clone(), at).unwrap(),
        expected("current_task")
    );
    assert_eq!(
        m.local("b", name, args.clone(), at).unwrap(),
        expected("busy")
    );
    assert_eq!(before, m.snapshot());
    let scope: Scope = serde_json::from_value(before["grants"][0]["scope"].clone()).unwrap();
    m.phone(sign(&scope, "deny"), at).unwrap();
    assert_eq!(
        m.local("a", name, args.clone(), at).unwrap(),
        expected("current_task")
    );
    assert_eq!(
        m.local("b", name, args.clone(), at).unwrap(),
        expected("ready")
    );
    m.stop();
    assert!(m.local("b", name, args, at).is_err());
}

#[test]
fn network_preflight_cannot_publish_ready_if_recovery_appears_during_read() {
    struct Race(PathBuf);
    impl Platform for Race {
        fn active(&mut self, _: &Network) -> anyhow::Result<bool> {
            fs::write(&self.0, "unexpected")?;
            Ok(false)
        }
        fn set(&mut self, _: &Network, _: bool) -> anyhow::Result<()> {
            panic!("unexpected change")
        }
    }
    let dir = Temp::new();
    let path = dir.0.join("pending-network.json");
    let target = Network::Vpn { uuid: random() };
    let network = Controller::recover(&dir.0, Box::new(Race(path.clone())))
        .unwrap()
        .configure(vec![target.clone()])
        .unwrap();
    let mut c = config();
    c.service = "network-only".into();
    let mut m = Manager::new(c, Fake::default(), true)
        .unwrap()
        .with_network(network);
    let args = json!({"operation":"network.vpn","resource":target.resource(false)});
    let t = now();
    let result = m.local("a", "mac_check_network", args, t).unwrap();
    assert_eq!(result["preview"], false);
    assert_eq!(result["readiness"], "unknown");
    assert!(
        m.local(
            "a",
            "mac_request_network",
            json!({"operation":"network.vpn","reason":"test"}),
            t
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "unexpected");
    assert_eq!(m.snapshot()["grants"], json!([]));
}

#[test]
fn activation_cannot_report_success_when_its_recovery_record_is_lost() {
    struct Unstable {
        driver: Driver,
        path: PathBuf,
        fault: &'static str,
        writes: Arc<AtomicUsize>,
    }
    impl Platform for Unstable {
        fn active(&mut self, target: &Network) -> anyhow::Result<bool> {
            let state = self.driver.active(target)?;
            if state && self.fault == "readback" && self.path.exists() {
                fs::remove_file(&self.path)?;
            }
            Ok(state)
        }
        fn set(&mut self, target: &Network, on: bool) -> anyhow::Result<()> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            self.driver.set(target, on)?;
            if on {
                match self.fault {
                    "removed" => fs::remove_file(&self.path)?,
                    "replaced" => fs::write(&self.path, r#"{"kind":"dns","service":"Other"}"#)?,
                    "corrupt" => fs::write(&self.path, "invalid")?,
                    _ => (),
                }
            }
            Ok(())
        }
    }
    for action in ["once", "network-rounds"] {
        for fault in ["removed", "replaced", "corrupt", "readback"] {
            let dir = Temp::new();
            let driver = Driver::default();
            let writes = Arc::new(AtomicUsize::new(0));
            let path = dir.0.join("pending-network.json");
            let network = Controller::recover(
                &dir.0,
                Box::new(Unstable {
                    driver: driver.clone(),
                    path: path.clone(),
                    fault,
                    writes: writes.clone(),
                }),
            )
            .unwrap()
            .configure(vec![Network::Dns {
                service: "Wi-Fi".into(),
            }])
            .unwrap();
            let mut m = Manager::new(config(), Fake::default(), false)
                .unwrap()
                .with_network(network);
            let t = now();
            let p = m
                .local(
                    "a",
                    "mac_request_network",
                    json!({"operation":"network.dns","reason":"verify"}),
                    t,
                )
                .unwrap();
            let scope: Scope = serde_json::from_value(p["scope"].clone()).unwrap();
            m.phone(sign(&scope, action), t).unwrap();
            let args = json!({"id":scope.id,"callId":"first"});
            let result = m.local("a", "mac_perform", args.clone(), t);
            assert!(!driver.0.load(Ordering::SeqCst), "{action} {fault}");
            assert_eq!(writes.load(Ordering::SeqCst), 2);
            if matches!(fault, "corrupt" | "replaced") {
                assert!(result.is_err());
                assert_eq!(m.snapshot()["recoveryRequired"], true);
                assert_eq!(m.snapshot()["stopped"], true);
                assert_eq!(
                    fs::read_to_string(&path).unwrap(),
                    if fault == "corrupt" {
                        "invalid"
                    } else {
                        r#"{"kind":"dns","service":"Other"}"#
                    }
                );
            } else {
                let receipt = result.unwrap();
                assert_eq!(receipt["ok"], false);
                assert_eq!(receipt["remaining"], 0);
                assert_eq!(receipt["state"], "spent");
                assert_eq!(m.local("a", "mac_perform", args, t).unwrap(), receipt);
                assert!(!path.exists());
            }
            assert_eq!(writes.load(Ordering::SeqCst), 2);
        }
    }
}

#[test]
fn retry_after_aborted_preparation_clears_only_the_record() {
    use devkey_protocol::receipt::digest;
    struct Interrupted {
        driver: Driver,
        journal: PathBuf,
        cleared: Arc<AtomicBool>,
    }
    impl Handler for Interrupted {
        fn wall_time(&self) -> u64 {
            if self.journal.exists() && !self.driver.0.swap(true, Ordering::SeqCst) {
                // External change plus an unusable record at the last expiry check.
                fs::write(&self.journal, "unexpected").unwrap();
                return now() + 301;
            }
            now()
        }
        fn record(&mut self, _: u64, _: &str, event: &str) -> anyhow::Result<()> {
            assert_ne!(event, "network_restored");
            if event == "network_preparation_cleared" {
                self.cleared.store(true, Ordering::SeqCst);
            }
            Ok(())
        }
        fn restart(&mut self) -> anyhow::Result<()> {
            panic!()
        }
    }
    let dir = Temp::new();
    let driver = Driver::default();
    let journal = dir.0.join("pending-network.json");
    let cleared = Arc::new(AtomicBool::new(false));
    let handler = Interrupted {
        driver: driver.clone(),
        journal: journal.clone(),
        cleared: cleared.clone(),
    };
    let mut m = Manager::new(config(), handler, false)
        .unwrap()
        .with_network(controller(&dir, &driver));
    let t = now();
    let p = m
        .local(
            "a",
            "mac_request_network",
            json!({"operation":"network.dns","reason":"verify"}),
            t,
        )
        .unwrap();
    let s: Scope = serde_json::from_value(p["scope"].clone()).unwrap();
    let query = || network_lookup(&s.mac, &digest(&sign(&s, "network-rounds")), t);
    m.phone(sign(&s, "network-rounds"), t).unwrap();
    assert!(
        m.local("a", "mac_perform", json!({"id":s.id,"callId":"first"}), t)
            .is_err()
    );
    m.finish("a");
    assert!(driver.0.load(Ordering::SeqCst));
    assert_eq!(fs::read_to_string(&journal).unwrap(), "unexpected");
    assert_eq!(
        m.phone(query(), t).unwrap()["progress"]["recovery"],
        "needsRecovery"
    );
    assert!(!cleared.load(Ordering::SeqCst));
    // Simulate resolution by the operator, then retry explicit cleanup.
    fs::write(&journal, br#"{"kind":"dns","service":"Wi-Fi"}"#).unwrap();
    m.stop();
    assert!(driver.0.load(Ordering::SeqCst));
    assert!(!journal.exists());
    assert!(cleared.load(Ordering::SeqCst));
    let proof = m.phone(query(), t).unwrap();
    assert_eq!(proof["decision"]["state"], "spent");
    assert_eq!(proof["decision"]["recoveryRequired"], false);
    assert_eq!(
        proof["progress"],
        json!({"attempt":1,"recovery":"noRecord"})
    );
}

mod proposals {
    use super::*;

    fn guard(m: &mut Manager<Fake>, session: &str, t: u64) -> String {
        let status = m.local(session, "get_status", json!({}), t).unwrap();
        assert!(status["task"].is_null());
        let value = status["requestGuard"].as_str().unwrap();
        assert_eq!(uuid::Uuid::parse_str(value).unwrap().to_string(), value);
        value.to_owned()
    }

    #[test]
    fn one_idle_guard_cannot_prompt_twice_across_finish_or_disconnect() {
        let fake = Fake::default();
        let mut m = Manager::new(config(), fake.clone(), false).unwrap();
        let t = now();
        let first = guard(&mut m, "a", t);
        assert_eq!(first, guard(&mut m, "a", t));
        let other = guard(&mut m, "b", t);
        assert_ne!(first, other);
        let ask = json!({"reason":"build","requestGuard":first});
        assert!(m.local("b", "mac_request", ask.clone(), t).is_err());
        assert_eq!(other, guard(&mut m, "b", t));
        let g = m.local("a", "mac_request", ask.clone(), t).unwrap();
        assert!(!g.to_string().contains(&first));
        assert!(!m.snapshot().to_string().contains(&first));
        let s: Scope = serde_json::from_value(g["scope"].clone()).unwrap();
        assert!(m.local("a", "mac_request", ask.clone(), t).is_err());
        m.phone(sign(&s, "deny"), t).unwrap();
        assert!(
            m.local("a", "get_status", json!({}), t)
                .unwrap()
                .get("requestGuard")
                .is_none()
        );
        let finish = m.local("a", "mac_finish", json!({"id":s.id}), t).unwrap();
        let second = guard(&mut m, "a", t);
        assert_ne!(first, second);
        for a in [
            ask.clone(),
            json!({"reason":"unrelated","requestGuard":first}),
        ] {
            assert!(m.local("a", "mac_request", a, t).is_err());
        }
        assert_eq!(guard(&mut m, "a", t), second);
        let lookup = json!({"finishId":s.id});
        assert_eq!(
            m.local("a", "get_status", lookup.clone(), t).unwrap()["finishReceipt"],
            finish
        );
        m.finish("a");
        assert!(m.local("a", "get_status", lookup, t).is_err());
        assert!(
            m.local(
                "a",
                "mac_request",
                json!({"reason":"build","requestGuard":second}),
                t
            )
            .is_err()
        );
        assert!(m.snapshot()["grants"].as_array().unwrap().is_empty());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn every_request_entry_consumes_only_its_own_connection_guard() {
        let dir = Temp::new();
        let d = Driver::default();
        let mut m = Manager::new(config(), Fake::default(), false)
            .unwrap()
            .with_network(controller(&dir, &d))
            .with_catalog(
                serde_json::from_str(include_str!("../macos/model-catalog.example.json")).unwrap(),
            )
            .unwrap();
        let t = now();
        for (name, mut args) in [
            ("mac_request", json!({"reason":"test"})),
            (
                "mac_request_network",
                json!({"operation":"network.dns","reason":"test"}),
            ),
            (
                "request_capability",
                json!({"capability":"network.dns","why":"test"}),
            ),
            (
                "provider_request_models",
                json!({"provider":"anthropic","reason":"test"}),
            ),
        ] {
            let first = guard(&mut m, "a", t);
            for invalid in [
                json!(null),
                json!(1),
                json!(""),
                json!(random()),
                json!([first]),
            ] {
                args["requestGuard"] = invalid;
                assert!(m.local("a", name, args.clone(), t).is_err());
            }
            assert_eq!(guard(&mut m, "a", t), first);
            args["requestGuard"] = json!(first);
            let result = m.local("a", name, args.clone(), t).unwrap();
            assert!(!result.to_string().contains(&first));
            let s = current_scope(&m);
            assert!(m.local("a", name, args.clone(), t).is_err());
            assert_eq!(m.snapshot()["grants"].as_array().unwrap().len(), 1);
            m.local("a", "mac_finish", json!({"id":s.id}), t).unwrap();
            assert!(m.local("a", name, args, t).is_err());
            assert_ne!(guard(&mut m, "a", t), first);
        }
        assert!(!d.0.load(Ordering::SeqCst));
    }

    #[test]
    fn failed_preflight_and_legacy_proposals_discard_stale_guards() {
        let mut m = Manager::new(config(), Fake::default(), false).unwrap();
        let t = now();
        let first = guard(&mut m, "a", t);
        assert!(
            m.local(
                "a",
                "mac_request_network",
                json!({"reason":"test","operation":"network.vpn","requestGuard":first}),
                t
            )
            .is_err()
        );
        let second = guard(&mut m, "a", t);
        assert_ne!(second, first);
        let legacy = json!({"reason":"legacy"});
        let task = m.local("a", "mac_request", legacy.clone(), t).unwrap();
        assert_eq!(m.local("a", "mac_request", legacy, t).unwrap(), task);
        m.local("a", "mac_finish", json!({"id":task["scope"]["id"]}), t)
            .unwrap();
        assert!(
            m.local(
                "a",
                "mac_request",
                json!({"reason":"late","requestGuard":second}),
                t
            )
            .is_err()
        );
        assert_ne!(guard(&mut m, "a", t), second);
        assert!(m.snapshot()["grants"].as_array().unwrap().is_empty());
    }

    #[test]
    fn finish_lookup_is_read_only_scoped_and_keeps_audit_failures_visible() {
        let dir = Temp::new();
        let d = Driver::default();
        let (mut m, s, t) = applied_with(
            &dir,
            &d,
            Fake {
                lost_event: Some("network_restored"),
                ..Default::default()
            },
        );
        let query = json!({"finishId":s.id});
        let original = m.snapshot();
        assert!(m.local("a", "get_status", query.clone(), t).is_err());
        assert_eq!(m.snapshot(), original);
        assert!(d.0.load(Ordering::SeqCst));
        let end = m.local("a", "mac_finish", json!({"id":s.id}), t).unwrap();
        assert_eq!(end["restoredOnFinish"], true);
        assert_eq!(end["auditRecorded"], false);
        let ready = guard(&mut m, "a", t);
        for bad in [
            json!({"finishId":null}),
            json!({"finishId":random()}),
            json!({"finishId":s.id,"step":{}}),
            json!({"finishId":s.id,"requestGuard":ready}),
        ] {
            assert!(m.local("a", "get_status", bad, t).is_err());
        }
        assert!(m.local("b", "get_status", query.clone(), t).is_err());
        assert!(m.local("a", "list_capabilities", query.clone(), t).is_err());
        for _ in 0..2 {
            let report = m.local("a", "get_status", query.clone(), t).unwrap();
            assert_eq!(report["finishReceipt"], end);
            assert!(report.get("requestGuard").is_none());
            assert!(!report.to_string().contains(&s.reason));
        }
        assert_eq!(guard(&mut m, "a", t), ready);
        m.local(
            "a",
            "mac_request",
            json!({"reason":"next","requestGuard":ready}),
            t,
        )
        .unwrap();
        assert!(m.local("a", "get_status", query, t).is_err());
        assert_eq!(m.snapshot()["grants"][0]["state"], "waiting");
        assert!(!d.0.load(Ordering::SeqCst));
    }
}

#[test]
fn review_links_bound_to_pending_session_mode_and_unchanged_reason() {
    use devkey_protocol::pairing::ReviewLink;
    let (mut m, old, t) = setup(Fake::default());
    let query = json!({"reviewId":old.id});
    let hint = ReviewLink::new(&old, true);
    let url = hint.url();
    assert!(ReviewLink::parse(url) == Some(hint.clone()));
    assert!(ReviewLink::new(&old, false) != hint);
    for bad in [
        url.to_uppercase(),
        format!("{url}?approve"),
        format!("{url}#"),
        url[1..].into(),
        url[..url.len() - 1].into(),
        url.replace("review", "mac"),
        url.replace("v1", "v2"),
    ] {
        assert!(ReviewLink::parse(&bad).is_none());
    }
    let lookup = |m: &mut Manager<Fake>, at| m.local("session", "get_status", query.clone(), at);
    assert!(m.local("other", "get_status", query.clone(), t).is_err());
    assert!(
        m.local(
            "session",
            "get_status",
            json!({"reviewId":old.id,"finishId":old.id}),
            t
        )
        .is_err()
    );
    assert!(
        m.local("session", "get_status", json!({"reviewId":random()}), t)
            .is_err()
    );
    let before = m.snapshot();
    let reply = lookup(&mut m, t).unwrap();
    assert_eq!(
        reply["review"],
        json!({"url":url,"id":old.id,"deadline":old.deadline,"checkCode":old.check_code()})
    );
    assert!(!before.to_string().contains(url) && !url.contains(&old.id));
    assert_eq!(m.snapshot(), before);
    assert!(
        m.local("session", "get_status", json!({}), t)
            .unwrap()
            .get("review")
            .is_none()
    );
    m.local(
        "session",
        "mac_update_reason",
        json!({"id":old.id,"expectedRevision":0,"reason":"updated reason"}),
        t + 1,
    )
    .unwrap();
    let changed = lookup(&mut m, t + 2).unwrap();
    assert_ne!(changed["review"]["url"], url);
    assert_eq!(changed["review"]["deadline"], old.deadline);
    assert!(lookup(&mut m, old.deadline).is_err());
}

#[test]
fn local_network_recovery_requires_matching_history_and_current_baseline() {
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut m, s, t) = round_task(&dir, &driver, Fake::default());
    let code = s.check_code();
    let args = json!({"id":s.id,"callId":"first"});
    m.local("a", "mac_perform", args.clone(), t).unwrap();
    m.local("a", "mac_restore_network", args, t).unwrap();
    let before = m.snapshot();
    assert!(m.check_network_recovery(&random(), &code, true, t).is_err());
    assert!(m.check_network_recovery(&s.id, &code, false, t).is_err());
    assert!(m.check_network_recovery(&s.id, "stale", true, t).is_err());
    let r = m.check_network_recovery(&s.id, &code, true, t).unwrap();
    assert_eq!(json!(r.progress)["recovery"], "restored");
    assert!(!r.confirmed());
    assert_eq!(json!(r.readiness), "busy");
    assert_eq!(before, m.snapshot());
    m.finish("a");
    let before = m.snapshot();
    for (on, error, expected) in [
        (false, false, "ready"),
        (true, false, "already_active"),
        (true, true, "unknown"),
    ] {
        driver.0.store(on, Ordering::SeqCst);
        driver.1.store(error, Ordering::SeqCst);
        let current = m
            .check_network_recovery(&s.id, &code, true, t + 599)
            .unwrap();
        assert_eq!(json!(current.readiness), expected);
        assert_eq!(current.confirmed(), expected == "ready");
        assert_eq!(driver.0.load(Ordering::SeqCst), on);
        assert_eq!(m.snapshot(), before);
    }
    assert!(
        m.check_network_recovery(&s.id, &code, true, t + 600)
            .is_err()
    );
}

#[test]
fn local_recovery_round_matches_only_the_last_activation_even_after_disconnect() {
    for outcome in ["revoke", "disconnected", "failed", "stopped", "expired"] {
        let dir = Temp::new();
        let driver = Driver::default();
        let (mut m, s, t) = round_task(&dir, &driver, Fake::default());
        let args = |call| json!({"id":s.id,"callId":call});
        let current = |m: &mut Manager<Fake>| {
            m.local("a", "mac_current_task", json!({}), t).unwrap()["roundCheck"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let check = |m: &mut Manager<Fake>, pin: &str, at| {
            m.check_network_recovery_for(
                &s.id,
                &s.check_code(),
                true,
                at,
                Some(("network.dns", pin)),
            )
        };
        m.local("a", "mac_perform", args("first"), t).unwrap();
        let first = current(&mut m);
        assert!(!check(&mut m, &first, t).unwrap().confirmed());
        m.local("a", "mac_restore_network", args("first"), t)
            .unwrap();
        assert!(!check(&mut m, &first, t).unwrap().confirmed());
        if outcome == "failed" {
            driver.0.store(true, Ordering::SeqCst);
        }
        let result = m.local("a", "mac_perform", args("second"), t).unwrap();
        assert!(check(&mut m, &first, t).is_err());
        if outcome == "failed" {
            assert_eq!(result["ok"], false);
            driver.0.store(false, Ordering::SeqCst);
            m.finish("a");
            assert!(check(&mut m, &first, t).is_err());
            continue;
        }
        let last = current(&mut m);
        assert_ne!(first, last);
        assert!(
            m.check_network_recovery_for(
                &s.id,
                &s.check_code(),
                true,
                t,
                Some(("network.vpn", &last))
            )
            .is_err()
        );
        match outcome {
            "revoke" => {
                m.phone(sign(&s, "revoke"), t).unwrap();
            }
            "expired" => m.tick(t + 300),
            "stopped" => m.stop(),
            _ => (),
        }
        m.finish("a");
        let before = m.snapshot();
        assert!(check(&mut m, &first, t + 301).is_err());
        let report = check(&mut m, &last, t + 301).unwrap();
        assert_eq!(report.confirmed(), outcome != "stopped", "{outcome}");
        assert_eq!(report.progress.attempt, 2);
        assert!(!json!(report).to_string().contains(&last));
        assert_eq!(before, m.snapshot());
        driver.0.store(true, Ordering::SeqCst);
        assert!(!check(&mut m, &last, t + 302).unwrap().confirmed());
        assert!(check(&mut m, &last, t + 600).is_err());
    }
}

fn restart_lookup(mac: &str, digest: &str, t: u64) -> Phone {
    use devkey_protocol::receipt;
    let id = format!("{t}:{}:{digest}", random());
    let sig: Signature = key(1).sign(receipt::restart_message(mac, &id).as_bytes());
    Phone {
        id,
        action: receipt::RESTART_QUERY.into(),
        signature: B64.encode(sig.to_der().as_bytes()),
    }
}

#[test]
fn restart_receipt_is_scoped_fresh_and_keeps_counts_across_revoke_and_finish() {
    use devkey_protocol::receipt;
    let fake = Fake::default();
    let (mut m, s, t) = setup(fake.clone());
    let packet = sign(&s, "session");
    let digest = receipt::digest(&packet);
    let query = |time| restart_lookup(&s.mac, &digest, time);
    m.phone(packet, t).unwrap();
    let mut cross = lookup(&s.mac, &digest, t, 1);
    cross.action = receipt::RESTART_QUERY.into();
    assert!(m.phone(cross, t).is_err());
    let mut downgrade = query(t);
    downgrade.action = receipt::QUERY.into();
    assert!(m.phone(downgrade, t).is_err());
    assert!(m.phone(network_lookup(&s.mac, &digest, t), t).is_err());
    assert!(m.phone(query(t - 61), t).is_err());
    let q = query(t);
    let replay = serde_json::from_value(json!(q)).unwrap();
    let before = m.snapshot();
    let legacy = m.phone(lookup(&s.mac, &digest, t, 1), t).unwrap();
    assert_eq!(
        m.phone(q, t).unwrap(),
        json!({"decision":legacy,"preview":true,"progress":{"attempts":0,"succeeded":0,"auditMissing":false}})
    );
    assert!(m.phone(replay, t).is_err());
    assert_eq!(before, m.snapshot());
    for (name, count) in [("a", 10), ("a", 10), ("b", 9)] {
        m.local(
            "session",
            "mac_perform",
            json!({"id":s.id,"callId":name,"expectedRemaining":count}),
            t,
        )
        .unwrap();
    }
    let revoke = sign(&s, "revoke");
    let rev = receipt::digest(&revoke);
    m.phone(revoke, t).unwrap();
    m.finish("session");
    for (d, action) in [(&digest, "session"), (&rev, "revoke")] {
        let proof = m.phone(restart_lookup(&s.mac, d, t), t).unwrap();
        let decision = m.phone(lookup(&s.mac, d, t, 1), t).unwrap();
        assert_eq!(decision["action"], action);
        assert_eq!(decision["state"], "revoked");
        assert_eq!(
            proof,
            json!({"decision":decision,"preview":true,"progress":{"attempts":2,"succeeded":2,"auditMissing":false}})
        );
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
    assert!(m.phone(query(t + 600), t + 600).is_err());
    let dir = Temp::new();
    let (mut network, s, t) = applied(&dir, &Driver::default());
    assert!(
        network
            .phone(
                restart_lookup(&s.mac, &receipt::digest(&sign(&s, "once")), t),
                t
            )
            .is_err()
    );
}

#[test]
fn restart_receipt_distinguishes_reservation_failure_unknown_result_and_missing_audit() {
    for (lost, fail, attempts, success) in [
        (Some("reserved"), false, 0, 0),
        (None, true, 1, 0),
        (Some("failed"), true, 1, 0),
        (Some("completed"), false, 1, 1),
    ] {
        let fake = Fake {
            lost_event: lost,
            fail,
            ..Fake::default()
        };
        let (mut m, s, t) = setup(fake.clone());
        let approval = sign(&s, "once");
        let digest = devkey_protocol::receipt::digest(&approval);
        m.phone(approval, t).unwrap();
        let result = m.local(
            "session",
            "mac_perform",
            json!({"id":s.id,"callId":"step"}),
            t,
        );
        assert_eq!(result.is_ok(), attempts == 1);
        m.finish("session");
        let reply = m.phone(restart_lookup(&s.mac, &digest, t), t).unwrap();
        assert_eq!(
            reply["progress"],
            json!({"attempts":attempts,"succeeded":success,"auditMissing":lost.is_some() && attempts==1})
        );
        assert_eq!(fake.calls.load(Ordering::SeqCst), attempts);
    }
}

#[test]
fn finished_round_requires_original_connection_and_checks_the_current_baseline() {
    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = applied(&dir, &d);
    let live = m.local("a", "mac_current_task", json!({}), t).unwrap();
    let pin = live["roundCheck"].as_str().unwrap();
    let query = json!({"recovery":{"id":s.id,"checkCode":s.check_code(),"operation":s.operation,"roundCheck":pin}});
    assert!(m.local("a", "get_status", query.clone(), t).is_err());
    assert!(d.0.load(Ordering::SeqCst));
    let end = m.local("a", "mac_finish", json!({"id":s.id}), t).unwrap();
    assert!(!d.0.load(Ordering::SeqCst));
    let idle = m.local("a", "get_status", json!({}), t).unwrap();
    let original = m.snapshot();
    for (key, value) in [
        ("id", json!(random())),
        ("checkCode", json!("invalid")),
        ("operation", json!("network.vpn")),
        ("roundCheck", json!(format!("nr1-{}", random()))),
        ("target", json!(s.resource)),
        ("roundCheck", json!(null)),
    ] {
        let mut bad = query.clone();
        bad["recovery"][key] = value;
        let err = m.local("a", "get_status", bad, t).unwrap_err();
        assert!(!err.to_string().contains(pin));
    }
    for bad in [
        json!({"recovery":null}),
        json!({"recovery":{"id":s.id}}),
        json!({"recovery":query["recovery"],"finishId":s.id}),
    ] {
        assert!(m.local("a", "get_status", bad, t).is_err());
    }
    assert!(m.local("b", "get_status", query.clone(), t).is_err());
    assert!(m.local("a", "list_capabilities", query.clone(), t).is_err());
    for (on, error, expected) in [
        (false, false, "ready"),
        (true, false, "already_active"),
        (true, true, "unknown"),
    ] {
        d.0.store(on, Ordering::SeqCst);
        d.1.store(error, Ordering::SeqCst);
        let report = m.local("a", "get_status", query.clone(), t).unwrap();
        assert_eq!(report["finishReceipt"], end);
        assert_eq!(
            report["networkRecovery"],
            json!({
                "id":s.id,"preview":true,"operation":s.operation,"state":"finished",
                "progress":{"attempt":1,"recovery":"restored"},"readiness":expected,
                "roundMatched":true,"confirmed":expected=="ready"
            })
        );
        assert_eq!(report["liveGrants"], 0);
        assert!(report["task"].is_null() && report.get("requestGuard").is_none());
        for value in [pin, &s.check_code(), &s.resource, &s.reason] {
            assert!(!report.to_string().contains(value));
        }
        assert_eq!(d.0.load(Ordering::SeqCst), on);
        assert_eq!(m.snapshot(), original);
    }
    assert_eq!(m.local("a", "get_status", json!({}), t).unwrap(), idle);
    m.finish("a");
    assert!(m.local("a", "get_status", query, t).is_err());
}

#[test]
fn finished_round_never_confirms_missing_audit_or_expired_evidence() {
    for lost_event in [Some("network_restored"), Some("finished"), None] {
        let dir = Temp::new();
        let d = Driver::default();
        let fake = Fake {
            lost_event,
            ..Default::default()
        };
        let (mut m, s, t) = applied_with(&dir, &d, fake.clone());
        let live = m.local("a", "mac_current_task", json!({}), t).unwrap();
        let query = json!({"recovery":{"id":s.id,"checkCode":s.check_code(),"operation":s.operation,"roundCheck":live["roundCheck"]}});
        let end = m.local("a", "mac_finish", json!({"id":s.id}), t).unwrap();
        let report = m.local("a", "get_status", query.clone(), t).unwrap();
        assert_eq!(report["finishReceipt"], end);
        assert_eq!(end["auditRecorded"], lost_event.is_none());
        assert_eq!(report["networkRecovery"]["confirmed"], lost_event.is_none());
        assert_eq!(
            report["networkRecovery"]["progress"]["recovery"],
            if lost_event == Some("network_restored") {
                "restoredWithoutLog"
            } else {
                "restored"
            }
        );
        fake.delay.store(601, Ordering::SeqCst);
        assert!(m.local("a", "get_status", query, t).is_err());
        assert_eq!(
            m.local("a", "get_status", json!({"finishId":s.id}), t)
                .unwrap()["finishReceipt"],
            end
        );
    }
}

#[test]
fn finished_round_after_expiry_refuses_busy_network_and_superseded_task() {
    let dir = Temp::new();
    let d = Driver::default();
    let (mut m, s, t) = applied(&dir, &d);
    let live = m.local("a", "mac_current_task", json!({}), t).unwrap();
    let query = json!({"recovery":{"id":s.id,"checkCode":s.check_code(),"operation":s.operation,"roundCheck":live["roundCheck"]}});
    let at = t + 300;
    let end = m.local("a", "mac_finish", json!({"id":s.id}), at).unwrap();
    assert_eq!(end["stateBeforeFinish"], "expired");
    assert_eq!(end["restoredOnFinish"], false);
    let first = m.local("a", "get_status", query.clone(), at).unwrap();
    assert_eq!(first["networkRecovery"]["state"], "expired");
    assert_eq!(first["networkRecovery"]["confirmed"], true);
    m.local(
        "b",
        "mac_request_network",
        json!({"operation":s.operation,"reason":"next test"}),
        at,
    )
    .unwrap();
    let busy = m.local("a", "get_status", query.clone(), at).unwrap();
    assert_eq!(busy["networkRecovery"]["readiness"], "busy");
    assert_eq!(busy["networkRecovery"]["confirmed"], false);
    m.finish("b");
    m.local("a", "mac_request", json!({"reason":"next task"}), at)
        .unwrap();
    assert!(m.local("a", "get_status", query, at).is_err());
    assert!(!d.0.load(Ordering::SeqCst));
}

#[test]
fn successful_undo_cannot_repeat_after_a_lost_readback() {
    #[derive(Clone, Default)]
    struct LostReadback(Driver, Arc<AtomicUsize>, bool);
    impl Platform for LostReadback {
        fn active(&mut self, target: &Network) -> anyhow::Result<bool> {
            self.0.active(target)
        }
        fn set(&mut self, target: &Network, on: bool) -> anyhow::Result<()> {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.set(target, on)
        }
        fn wait_for_change(&mut self, _: &Network, on: bool) -> anyhow::Result<()> {
            if !on {
                anyhow::ensure!(!self.2, "disconnect timed out");
                // Poll succeeded, but the following independent read failed.
                self.0.1.store(true, Ordering::SeqCst);
            }
            Ok(())
        }
    }
    for (restart, timeout) in [(false, false), (true, false), (false, true), (true, true)] {
        let dir = Temp::new();
        let platform = LostReadback(Driver::default(), Arc::default(), timeout);
        let make = || Controller::recover(&dir.0, Box::new(platform.clone())).unwrap();
        let journal = dir.0.join("pending-network.json");
        let target = Network::Dns {
            service: "Wi-Fi".into(),
        };
        let mut controller = make().configure(vec![target.clone()]).unwrap();
        controller.apply(&target).unwrap();
        assert!(controller.restore().is_err());
        assert_eq!(platform.1.load(Ordering::SeqCst), 2);
        let record = fs::read(&journal).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&record).unwrap(),
            serde_json::json!({"verifyOnly": target})
        );
        assert!(serde_json::from_slice::<Network>(&record).is_err());

        // The user selected the exact same value again. It is no longer ours.
        platform.0.0.store(true, Ordering::SeqCst);
        platform.0.1.store(false, Ordering::SeqCst);
        if restart {
            drop(controller);
            controller = make();
            assert_eq!(controller.startup_event(), Some("recovery_required"));
        }
        for _ in 0..2 {
            assert!(controller.restore().is_err());
            assert!(
                platform.0.0.load(Ordering::SeqCst),
                "retry overwrote a later setting"
            );
            assert_eq!(platform.1.load(Ordering::SeqCst), 2);
            assert_eq!(controller.pending(), Some(&target));
            assert!(journal.exists());
        }
        platform.0.0.store(false, Ordering::SeqCst);
        controller.restore().unwrap();
        assert_eq!(platform.1.load(Ordering::SeqCst), 2);
        assert!(!journal.exists());
        assert!(controller.pending().is_none());
    }
}

#[test]
fn failed_marker_validation_blocks_undo_even_after_permission_repair() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Temp::new();
    let driver = Driver::default();
    let (mut m, _, _) = applied(&dir, &driver);
    let path = dir.0.join("pending-network.json");
    let original = fs::read(&path).unwrap();

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    m.stop();
    assert!(driver.0.load(Ordering::SeqCst));
    assert_eq!(m.recovery_verify_recorded(), Some(false));
    assert_eq!(fs::read(&path).unwrap(), original);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    m.stop();
    assert!(driver.0.load(Ordering::SeqCst));
    assert_eq!(m.recovery_verify_recorded(), Some(true));
    assert!(m.snapshot()["recoveryRequired"].as_bool().unwrap());

    driver.0.store(false, Ordering::SeqCst);
    m.stop();
    assert!(!path.exists());
    assert_eq!(m.recovery_verify_recorded(), None);
    assert_eq!(m.snapshot()["recoveryRequired"], false);
}

#[test]
fn uncertain_undo_never_replays_and_local_marker_status_is_rechecked() {
    #[derive(Clone)]
    struct Ambiguous {
        driver: Driver,
        calls: Arc<AtomicUsize>,
        path: PathBuf,
        took_effect: bool,
    }
    impl Platform for Ambiguous {
        fn active(&mut self, t: &Network) -> anyhow::Result<bool> {
            self.driver.active(t)
        }
        fn set(&mut self, t: &Network, on: bool) -> anyhow::Result<()> {
            if on {
                return self.driver.set(t, true);
            }
            self.calls.fetch_add(1, Ordering::SeqCst);
            let marker: serde_json::Value = serde_json::from_slice(&fs::read(&self.path)?)?;
            assert_eq!(marker, json!({"verifyOnly":t}));
            if self.took_effect {
                self.driver.set(t, false)?;
            }
            anyhow::bail!("command result unknown")
        }
    }
    for took_effect in [false, true] {
        let dir = Temp::new();
        let target = Network::Dns {
            service: "Wi-Fi".into(),
        };
        let driver = Ambiguous {
            driver: Driver::default(),
            calls: Arc::default(),
            path: dir.0.join("pending-network.json"),
            took_effect,
        };
        let open = || Controller::recover(&dir.0, Box::new(driver.clone())).unwrap();
        let mut c = open().configure(vec![target.clone()]).unwrap();
        c.apply(&target).unwrap();
        assert!(c.restore().is_err());
        assert_eq!(driver.driver.0.load(Ordering::SeqCst), !took_effect);
        // Even the identical setting could now belong to someone else.
        driver.driver.0.store(true, Ordering::SeqCst);
        assert!(c.restore().is_err());
        drop(c);
        let mut m = Manager::new(config(), Fake::default(), false)
            .unwrap()
            .with_network(open());
        assert!(m.recovery_verify_only());
        assert_eq!(m.recovery_verify_recorded(), Some(true));
        let deployed = m
            .local("other", "get_deployment", json!({}), now())
            .unwrap();
        assert_eq!(deployed["recoveryRequired"], true);
        assert!(deployed.get("recoveryVerifyRecorded").is_none());
        assert!(m.snapshot().get("recoveryVerifyRecorded").is_none());
        let marker = fs::read(&driver.path).unwrap();
        fs::write(&driver.path, "invalid").unwrap();
        assert_eq!(m.recovery_verify_recorded(), Some(false));
        assert_eq!(fs::read(&driver.path).unwrap(), b"invalid");
        fs::write(&driver.path, marker).unwrap();
        m.stop();
        assert!(driver.driver.0.load(Ordering::SeqCst));
        assert_eq!(m.recovery_verify_recorded(), Some(true));
        driver.driver.0.store(false, Ordering::SeqCst);
        m.stop();
        assert_eq!(m.recovery_verify_recorded(), None);
        assert_eq!(m.snapshot()["recoveryRequired"], false);
        assert_eq!(driver.calls.load(Ordering::SeqCst), 1);
        assert!(!driver.path.exists());
    }
}

#[test]
fn undo_rechecks_the_live_target_and_marker_before_the_command() {
    struct Drift {
        path: PathBuf,
        fault: &'static str,
        driver: Driver,
        calls: Arc<AtomicUsize>,
    }
    impl Platform for Drift {
        fn active(&mut self, t: &Network) -> anyhow::Result<bool> {
            if let Ok(bytes) = fs::read(&self.path)
                && serde_json::from_slice::<serde_json::Value>(&bytes)?["verifyOnly"] == json!(t)
            {
                match self.fault {
                    "baseline" => self.driver.0.store(false, Ordering::SeqCst),
                    "record" => fs::write(&self.path, "changed")?,
                    "unknown" => anyhow::bail!("state changed"),
                    "consumed" => (),
                    _ => unreachable!(),
                }
            }
            self.driver.active(t)
        }
        fn set(&mut self, t: &Network, on: bool) -> anyhow::Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.driver.set(t, on)
        }
    }
    for fault in ["baseline", "record", "unknown", "consumed"] {
        let dir = Temp::new();
        let path = dir.0.join("pending-network.json");
        let driver = Driver::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut c = Controller::recover(
            &dir.0,
            Box::new(Drift {
                path: path.clone(),
                fault,
                driver: driver.clone(),
                calls: calls.clone(),
            }),
        )
        .unwrap()
        .configure(vec![Network::Dns {
            service: "Wi-Fi".into(),
        }])
        .unwrap();
        let target = c.targets()[0].clone();
        c.apply(&target).unwrap();
        if fault == "consumed" {
            fs::write(
                &path,
                serde_json::to_vec(&json!({"verifyOnly":target})).unwrap(),
            )
            .unwrap();
        }
        assert_eq!(c.restore().is_ok(), fault == "baseline", "{fault}");
        assert_eq!(driver.0.load(Ordering::SeqCst), fault != "baseline");
        assert_eq!(path.exists(), fault != "baseline");
        if fault == "record" {
            assert_eq!(fs::read(&path).unwrap(), b"changed");
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn grant_deployment_tracks_local_pairing_without_creating_a_request() {
    let mut m = grant_manager(Fake::default());
    let t = now();
    let read = |m: &mut Manager<Fake>| {
        m.grant_tool("s", VERIFY_TARGET, "get_deployment", &json!({}), t)
            .unwrap()
    };
    let view = read(&mut m);
    assert_eq!(view.get("approvalPage"), Some(&serde_json::Value::Null));
    assert_eq!(view["app"], true);
    assert_eq!(view["newEnvironments"], "localPairingRequired");
    assert_eq!(view["deployApprovals"], false);
    assert_eq!(view["remoteChecked"], false);
    assert_eq!(view["recoveryRequired"], false);
    assert!(view.get("requestGuard").is_none());
    assert!(view.get("grant").is_none());
    assert_eq!(view["profiles"], json!(["openai"]));
    assert_eq!(m.snapshot()["grants"], json!([]));
    let id = m.phone_id().to_owned();
    m.revoke_phone(&id, |_| Ok(())).unwrap();
    let revoked = read(&mut m);
    assert_eq!(revoked["app"], false);
    assert_eq!(revoked["stopped"], true);
    assert_eq!(revoked["phoneRevoked"], true);
    assert!(!revoked.to_string().contains(&id));
}

#[test]
fn grant_profiles_require_explicit_selection_and_keep_one_signed_target() {
    let mut m = grant_manager(Fake::default());
    let t = now();
    let other = "verify|demo|anthropic|gateway.example.com|once";
    let targets = json!([VERIFY_TARGET, other]);
    let ask = json!({"why":"test verification","profile":"anthropic","requestGuard":grant_guard(&mut m,"agent",&targets,t)});
    for bad in [
        json!([]),
        json!([other]),
        json!([other, other]),
        json!([other, null]),
        json!([other, "verify|demo|unknown|gateway.example.com|once"]),
        json!([other, "verify|other|openai|gateway.example.com|once"]),
        json!([other, "verify|demo|openai|other.example.com|once"]),
        json!([other, "test|demo|openai|gateway.example.com|300s|1800s"]),
    ] {
        for (name, args) in [
            ("get_deployment", json!({})),
            ("request_grant", ask.clone()),
        ] {
            assert!(m.grant_profile_tool("agent", &bad, name, &args, t).is_err());
        }
    }
    let view = m
        .grant_profile_tool("agent", &targets, "get_deployment", &json!({}), t)
        .unwrap();
    assert_eq!(view["profiles"], json!(["openai", "anthropic"]));
    assert_eq!(view.get("profile"), Some(&serde_json::Value::Null));
    assert_eq!(view["profileRequired"], true);
    for mut invalid in [
        json!({"why":"test"}),
        json!({"why":"test","profile":null}),
        json!({"why":"test","profile":"unknown"}),
        json!({"why":"test","profile":"anthropic","env":"other"}),
    ] {
        invalid["requestGuard"] = ask["requestGuard"].clone();
        assert!(
            m.grant_profile_tool("agent", &targets, "request_grant", &invalid, t)
                .is_err()
        );
    }
    assert_eq!(m.snapshot()["grants"], json!([]));
    let pending = m
        .grant_profile_tool("agent", &targets, "request_grant", &ask, t)
        .unwrap();
    let original = current_scope(&m);
    assert_eq!(original.resource, other);
    assert!(!m.snapshot().to_string().contains("openai"));
    let ticket = json!({"ticket":pending["ticket"]});
    let mut switch =
        json!({"why":ask["why"],"profile":"openai","requestGuard":ask["requestGuard"]});
    assert!(
        m.grant_profile_tool("agent", &targets, "request_grant", &switch, t)
            .is_err()
    );
    assert_eq!(
        m.grant_profile_tool("agent", &targets, "request_grant", &ask, t)
            .unwrap(),
        pending
    );
    let mut changed = original.clone();
    changed.resource = VERIFY_TARGET.into();
    assert!(m.phone(sign(&changed, "verify-grant"), t).is_err());
    m.phone(sign(&original, "verify-grant"), t).unwrap();
    assert!(
        m.grant_profile_tool(
            "agent",
            &targets,
            "verify_grant",
            &json!({"ticket":pending["ticket"],"profile":"openai"}),
            t
        )
        .is_err()
    );
    assert!(
        m.grant_profile_tool("other", &targets, "verify_grant", &ticket, t)
            .is_err()
    );
    let verified = m
        .grant_profile_tool("agent", &targets, "verify_grant", &ticket, t)
        .unwrap();
    assert_eq!(verified["profile"], "anthropic");
    assert_eq!(verified["verifiedAndRetired"], true);
    assert!(
        m.grant_profile_tool("agent", &targets, "request_grant", &switch, t)
            .is_err()
    );
    m.grant_profile_tool("agent", &targets, "finish_grant", &ticket, t)
        .unwrap();
    assert!(
        m.grant_profile_tool("agent", &targets, "request_grant", &switch, t)
            .is_err()
    );
    switch["requestGuard"] = json!(grant_guard(&mut m, "agent", &targets, t));
    let fresh = m
        .grant_profile_tool("agent", &targets, "request_grant", &switch, t)
        .unwrap();
    assert_ne!(fresh["requestId"], pending["requestId"]);
    assert_eq!(fresh["profile"], "openai");
    assert_eq!(fresh["state"], "pending");
    assert!(
        m.grant_profile_tool("agent", &targets, "verify_grant", &ticket, t)
            .is_err()
    );
}

#[test]
fn grant_lookup_is_pending_only_and_tracks_the_exact_revision() {
    use devkey_protocol::pairing::ReviewLink;
    let t = now();
    for action in ["approved", "expired", "paused", "stopped", "finished"] {
        let mut m = grant_manager(Fake::default());
        let ask = json!({"why":"private test reason","requestGuard":grant_guard(&mut m,"s",&json!(VERIFY_TARGET),t)});
        let pending = m
            .grant_tool("s", VERIFY_TARGET, "request_grant", &ask, t)
            .unwrap();
        let original = current_scope(&m);
        let query = json!({"reviewId":original.id});
        let read =
            |m: &mut Manager<Fake>, at| m.grant_tool("s", VERIFY_TARGET, "get_status", &query, at);
        for (session, name, args) in [
            ("other", "get_status", query.clone()),
            ("s", "get_deployment", query.clone()),
            ("s", "get_status", json!({"reviewId":"wrong"})),
            (
                "s",
                "get_status",
                json!({"reviewId":original.id,"ticket":pending["ticket"]}),
            ),
        ] {
            assert!(
                m.grant_tool(session, VERIFY_TARGET, name, &args, t)
                    .is_err()
            );
        }
        assert!(
            !m.grant_tool("s", VERIFY_TARGET, "get_status", &json!({}), t)
                .unwrap()
                .to_string()
                .contains("devkey-pair:")
        );
        let first = read(&mut m, t).unwrap();
        assert_eq!(
            first,
            json!({"review":{"id":original.id,"url":ReviewLink::new(&original,true).url(),"checkCode":original.check_code(),"deadline":original.deadline}})
        );
        let edit = json!({"ticket":pending["ticket"],"why":"updated test reason"});
        m.grant_tool("s", VERIFY_TARGET, "add_reason", &edit, t + 1)
            .unwrap();
        let revised = current_scope(&m);
        let next = read(&mut m, t + 1).unwrap();
        assert_ne!(first["review"]["url"], next["review"]["url"]);
        assert_eq!(next["review"]["url"], ReviewLink::new(&revised, true).url());
        let mut at = t + 2;
        match action {
            "approved" => {
                m.phone(sign(&revised, "verify-grant"), at).unwrap();
            }
            "expired" => at = revised.deadline,
            "paused" => {
                m.pause_environment("demo", at).unwrap();
            }
            "stopped" => m.stop(),
            _ => m.finish("s"),
        }
        assert!(read(&mut m, at).is_err());
    }
}

#[test]
fn observed_baseline_prevents_disabling_a_later_external_activation() {
    for exit in [
        "finish",
        "stop",
        "disconnect",
        "revoke",
        "wake",
        "expiry",
        "restore",
    ] {
        let dir = Temp::new();
        let driver = Driver::default();
        let h = Fake::default();
        let (mut m, scope, t) = round_task(&dir, &driver, h.clone());
        let args = json!({"id":scope.id,"callId":"first"});
        m.local("a", "mac_perform", args.clone(), t).unwrap();
        let current =
            |m: &mut Manager<Fake>| m.local("a", "mac_current_task", json!({}), t).unwrap();
        let task = current(&mut m);
        let pin = task["roundCheck"].as_str().unwrap();
        let journal = dir.0.join("pending-network.json");
        driver.0.store(false, Ordering::SeqCst);
        if exit == "stop" {
            assert!(m.check_network_round("network.dns", pin, true, t).is_err());
        } else {
            assert_eq!(current(&mut m)["networkConfirmed"], false);
        }
        // A crash now must not leave an instruction to disable the next activation.
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(&journal).unwrap()).unwrap(),
            json!({"verifyOnly": {"kind":"dns","service":"Wi-Fi"}})
        );
        // Another application now enables the exact same target.
        driver.0.store(true, Ordering::SeqCst);
        let lost = current(&mut m);
        assert_eq!(lost["grant"]["remaining"], 0);
        assert!(lost.get("roundCheck").is_none());
        assert_eq!(lost["networkConfirmed"], false);
        match exit {
            "finish" => {
                assert!(
                    m.local("a", "mac_finish", json!({"id":scope.id}), t)
                        .is_err()
                );
            }
            "stop" => m.stop(),
            "disconnect" => m.finish("a"),
            "revoke" => {
                assert!(m.phone(sign(&scope, "revoke"), t).is_err());
            }
            "wake" => {
                h.slept.store(10, Ordering::SeqCst);
                m.tick(t);
            }
            "expiry" => m.tick(t + 300),
            "restore" => {
                assert!(m.local("a", "mac_restore_network", args, t).is_err());
            }
            _ => unreachable!(),
        }
        assert!(
            driver.0.load(Ordering::SeqCst),
            "{exit} disabled a later activation"
        );
        assert_eq!(m.snapshot()["recoveryRequired"], true, "{exit}");
        assert_eq!(m.snapshot()["stopped"], true, "{exit}");
        assert!(m.recovery_verify_only());
        assert_eq!(m.recovery_verify_recorded(), Some(true));
        m.stop();
        assert!(driver.0.load(Ordering::SeqCst));
        assert!(journal.exists());
        driver.0.store(false, Ordering::SeqCst);
        m.stop();
        assert_eq!(m.snapshot()["recoveryRequired"], false);
        assert!(!journal.exists());
    }
}

#[test]
fn observed_baseline_survives_marker_failure_before_cleanup_and_repair() {
    use std::os::unix::fs::PermissionsExt;
    struct Reopened {
        driver: Driver,
        armed: Arc<AtomicBool>,
        journal: PathBuf,
    }
    impl Platform for Reopened {
        fn active(&mut self, target: &Network) -> anyhow::Result<bool> {
            if self.armed.swap(false, Ordering::SeqCst) {
                // The OS sampled the baseline. The setting reappears before
                // the caller can process that read. The file is no longer safe
                // to replace, so only the live process can remember this.
                self.driver.0.store(false, Ordering::SeqCst);
                let observation = self.driver.active(target)?;
                fs::set_permissions(&self.journal, fs::Permissions::from_mode(0o644))?;
                self.driver.0.store(true, Ordering::SeqCst);
                return Ok(observation);
            }
            self.driver.active(target)
        }
        fn set(&mut self, target: &Network, on: bool) -> anyhow::Result<()> {
            assert!(on, "must never disable an external activation");
            self.driver.set(target, on)
        }
    }

    for repair_before_stop in [true, false] {
        let dir = Temp::new();
        let journal = dir.0.join("pending-network.json");
        let driver = Driver::default();
        let armed = Arc::new(AtomicBool::new(false));
        let target = Network::Https {
            service: "Wi-Fi".into(),
            port: 8888,
        };
        let network = Controller::recover(
            &dir.0,
            Box::new(Reopened {
                driver: driver.clone(),
                armed: armed.clone(),
                journal: journal.clone(),
            }),
        )
        .unwrap()
        .configure(vec![target.clone()])
        .unwrap();
        let mut m = Manager::new(config(), Fake::default(), false)
            .unwrap()
            .with_network(network);
        let t = now();
        let proposal = m
            .local(
                "a",
                "mac_request_network",
                json!({"operation":"network.https","reason":"check"}),
                t,
            )
            .unwrap();
        let scope: Scope = serde_json::from_value(proposal["scope"].clone()).unwrap();
        m.phone(sign(&scope, "once"), t).unwrap();
        m.local(
            "a",
            "mac_perform",
            json!({"id":scope.id,"callId":"first"}),
            t,
        )
        .unwrap();
        let original = fs::read(&journal).unwrap();
        assert_eq!(
            serde_json::from_slice::<Network>(&original).unwrap(),
            target
        );
        armed.store(true, Ordering::SeqCst);
        let reply = m.local("a", "mac_current_task", json!({}), t).unwrap();
        assert_eq!(reply["networkConfirmed"], false);
        assert!(!armed.load(Ordering::SeqCst));
        if !repair_before_stop {
            m.stop();
            assert_eq!(m.recovery_verify_recorded(), Some(false));
        }
        assert_eq!(fs::read(&journal).unwrap(), original);
        fs::set_permissions(&journal, fs::Permissions::from_mode(0o600)).unwrap();
        m.stop();
        assert_eq!(m.recovery_verify_recorded(), Some(true));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&fs::read(&journal).unwrap()).unwrap(),
            json!({"verifyOnly":target})
        );
        assert!(driver.0.load(Ordering::SeqCst));
        driver.0.store(false, Ordering::SeqCst);
        m.stop();
        assert!(!journal.exists());
    }
}

#[test]
fn phone_baseline_is_fresh_scoped_rate_limited_and_never_restores() {
    use devkey_protocol::receipt;
    for (on, error, expected) in [
        (false, false, "ready"),
        (true, false, "alreadyActive"),
        (true, true, "unknown"),
    ] {
        let dir = Temp::new();
        let driver = Driver::default();
        let (mut m, s, t) = round_task(&dir, &driver, Fake::default());
        let digest = receipt::digest(&sign(&s, "network-rounds"));
        let query = |at| {
            let id = format!("{at}:{}:{digest}", random());
            let sig: Signature = key(1).sign(receipt::baseline_message(&s.mac, &id).as_bytes());
            Phone {
                action: receipt::BASELINE_QUERY.into(),
                id,
                signature: B64.encode(sig.to_der()),
            }
        };
        let args = json!({"id":s.id,"callId":"test"});
        m.local("a", "mac_perform", args.clone(), t).unwrap();
        assert_eq!(m.phone(query(t), t).unwrap()["baseline"], "notChecked");
        m.local("a", "mac_restore_network", args, t).unwrap();
        assert_eq!(m.phone(query(t), t).unwrap()["baseline"], "notChecked");
        m.finish("a");
        driver.0.store(on, Ordering::SeqCst);
        driver.1.store(error, Ordering::SeqCst);
        let before = m.snapshot();
        let mut forged = network_lookup(&s.mac, &digest, t);
        forged.action = receipt::BASELINE_QUERY.into();
        assert!(m.phone(forged, t).is_err());
        let mut downgrade = query(t);
        downgrade.action = receipt::NETWORK_QUERY.into();
        assert!(m.phone(downgrade, t).is_err());
        assert!(m.phone(query(t - 61), t).is_err());
        let q = query(t);
        let replay = serde_json::from_value(json!(q)).unwrap();
        let observation = m.phone(q, t).unwrap();
        assert!(m.phone(replay, t).is_err());
        let proof = m.phone(network_lookup(&s.mac, &digest, t), t).unwrap();
        assert_eq!(proof["progress"]["recovery"], "restored");
        assert_eq!(observation, json!({"receipt":proof,"baseline":expected}));
        assert_eq!(m.phone(query(t), t).unwrap()["baseline"], "cooldown");
        assert!(m.phone(query(t + 600), t + 600).is_err());
        assert_eq!(driver.0.load(Ordering::SeqCst), on);
        assert_eq!(before, m.snapshot());
    }
}
