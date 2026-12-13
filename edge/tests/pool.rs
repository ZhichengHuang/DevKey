use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_edge::Pinned;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const NOW: u64 = 1_709_164_800_000;
const DAY: u64 = 86_400_000;
fn sign(members: &Value, at: u64) -> (Vec<u8>, String, String) {
    let signer = SigningKey::from_bytes(&[13; 32]);
    let body = json!({"v":1,"at":at,"pools":{"demo":{"provider":"openai","origin":"test","members":members}}});
    let doc = B64.encode(body.to_string());
    let sig = B64.encode(
        signer
            .sign(format!("shipkey-pools:v1.{doc}").as_bytes())
            .to_bytes(),
    );
    let envelope = json!({"doc":doc,"sig":sig}).to_string().into_bytes();
    let hash = format!("{:x}", Sha256::digest(&envelope));
    (
        envelope,
        B64.encode(signer.verifying_key().as_bytes()),
        hash,
    )
}
fn members() -> Value {
    json!([
        {"kind":"credit","id":"gift","creditExpires":"2024-02-29","secret":"DEVKEY_OPENAI_TEST_SLOT_1"},
        {"kind":"plan","id":"priority","secret":"DEVKEY_OPENAI_TEST_SLOT_2"},
        {"kind":"paid","id":"paid","secret":"DEVKEY_OPENAI_TEST_SLOT_3"},
        {"kind":"plan","id":"paused","secret":"DEVKEY_OPENAI_TEST_SLOT_4","paused":true}
    ])
}

#[test]
fn pool_catalog_requires_trusted_route_and_exact_envelope() {
    let (bytes, key, pin) = sign(&members(), NOW);
    let load = |data: &[u8], k: &str, p: &str, provider: &str, origin: &str, time| {
        Pinned::load(data, k, p, provider, origin, time, false)
    };
    let pool = load(&bytes, &key, &pin, "openai", "test", NOW).unwrap();
    assert!(pool.unchanged(&bytes));
    let mut other = bytes.clone();
    other.push(b'\n');
    assert!(!pool.unchanged(&other));
    assert!(load(&other, &key, &pin, "openai", "test", NOW).is_none());
    for (provider, origin) in [
        ("anthropic", "test"),
        ("openai", "prod"),
        ("OPENAI", "test"),
        ("openai", "any"),
    ] {
        assert!(load(&bytes, &key, &pin, provider, origin, NOW).is_none());
    }
    for t in [NOW - 1, NOW + DAY] {
        assert!(load(&bytes, &key, &pin, "openai", "test", t).is_none());
    }
    let wrong = B64.encode(SigningKey::from_bytes(&[14; 32]).verifying_key().as_bytes());
    assert!(load(&bytes, &wrong, &pin, "openai", "test", NOW).is_none());
    assert!(load(&bytes, &key, &pin.to_uppercase(), "openai", "test", NOW).is_none());
}
#[test]
fn pool_catalog_restricts_every_binding_even_if_paused() {
    for binding in [
        "OPENAI_API_KEY",
        "DEVKEY_ANTHROPIC_TEST_SLOT_1",
        "DEVKEY_OPENAI_PROD_SLOT_1",
        "DEVKEY_OPENAI_TEST_SLOT_9",
        "DEVKEY_OPENAI_TEST_SLOT_0",
        "DEVKEY_OPENAI_TEST_SLOT_01",
        "DEVKEY_OPENAI_TEST_SLOT_1",
    ] {
        let mut m = members();
        m[3]["secret"] = json!(binding);
        let (bytes, key, pin) = sign(&m, NOW);
        assert!(Pinned::load(&bytes, &key, &pin, "openai", "test", NOW, false).is_none());
    }
}
#[test]
fn pool_catalog_checks_paid_and_utc_cutover() {
    let (bytes, key, pin) = sign(&members(), NOW + 1);
    let load = |paid| Pinned::load(&bytes, &key, &pin, "openai", "test", NOW + 2, paid).unwrap();
    let pool = load(false);
    assert_eq!(
        pool.candidates("cg-1", NOW + DAY - 1).unwrap(),
        ["DEVKEY_OPENAI_TEST_SLOT_2", "DEVKEY_OPENAI_TEST_SLOT_1"]
    );
    assert_eq!(
        pool.candidates("cg-1", NOW + DAY).unwrap(),
        ["DEVKEY_OPENAI_TEST_SLOT_2"]
    );
    assert_eq!(
        load(true).candidates("cg-1", NOW + DAY).unwrap(),
        ["DEVKEY_OPENAI_TEST_SLOT_2", "DEVKEY_OPENAI_TEST_SLOT_3"]
    );
    assert!(pool.candidates("cg-1", NOW + DAY + 1).is_none());
    assert!(pool.candidates("cg-1", NOW + 1).is_none());
    assert!(pool.candidates("bad\nid", NOW + 3).is_none());
}
