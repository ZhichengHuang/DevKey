use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_gateway::{Error, Gateway, MAX_TOKEN, Pool};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
const NOW: u64 = 1_700_000_050_000;
fn policy(key: &str) -> Value {
    json!([{"key":key,"gidPrefix":"cg-","maxSeconds":900,"providers":["openai","example"],
        "environments":["demo"],"audience":"https://gateway.example","origin":"test"}])
}
fn bytes(value: Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}
fn claims() -> Value {
    json!({"v":1,"gid":"cg-fixture000123","env":"demo","exp":1700000900,"p":["openai","anthropic"],
        "aud":["https://gateway.example","another"],"iat":1700000000,"kid":"untrusted"})
}
fn fixture() -> (&'static str, &'static str) {
    include_str!("shipkey.fixture")
        .trim_end()
        .split_once('\n')
        .unwrap()
}
fn sign(key: &SigningKey, value: Value) -> String {
    let signed = format!("sk1.{}", B64.encode(bytes(value)));
    let sig = key.sign(signed.as_bytes());
    format!("{signed}.{}", B64.encode(sig.to_bytes()))
}
fn public(key: &SigningKey) -> String {
    B64.encode(key.verifying_key().to_bytes())
}
fn store() -> Vec<u8> {
    bytes(json!({"at":NOW,"revoked":[]}))
}
#[test]
fn shipkey_issuer_fixture_and_provider_intersection() {
    let (key, token) = fixture();
    let g = Gateway::from_policy(&bytes(policy(key))).unwrap();
    let call = |t: &str, e: &str, p: &str| g.authorize(t, e, p, Some(&store()), NOW);
    assert_eq!(call(token, "demo", "openai"), Ok(Pool::Test));
    for (env, p) in [
        ("other", "openai"),
        ("demo", "anthropic"),
        ("demo", "example"),
        ("demo", "OpenAI"),
    ] {
        assert_eq!(call(token, env, p), Err(Error::Denied));
    }
    let mut tampered = token.to_string();
    tampered.replace_range(7..8, if &token[7..8] == "a" { "b" } else { "a" });
    for bad in [
        &tampered[..],
        &format!("{token}."),
        &token[1..],
        "sk1..",
        "",
        &"X".repeat(MAX_TOKEN + 1),
    ] {
        assert_eq!(call(bad, "demo", "openai"), Err(Error::Denied));
    }
}
#[test]
fn rotation_uses_signing_key_rule_and_never_token_kid_or_origin() {
    let key = SigningKey::from_bytes(&[19; 32]);
    let (other, old) = fixture();
    let mut rules = policy(other);
    rules[0]["origin"] = json!("prod");
    rules
        .as_array_mut()
        .unwrap()
        .push(policy(&public(&key))[0].clone());
    let g = Gateway::from_policy(&bytes(rules)).unwrap();
    let call = |t: &str| g.authorize(t, "demo", "openai", Some(&store()), NOW);
    assert_eq!(call(old), Ok(Pool::Prod));
    assert_eq!(call(&sign(&key, claims())), Ok(Pool::Test));
    assert_eq!(
        call(&sign(&SigningKey::from_bytes(&[22; 32]), claims())),
        Err(Error::Denied)
    );
    for (field, value) in [
        ("origin", json!("prod")),
        ("env", json!("other")),
        ("aud", json!("other")),
        ("iat", json!(1_700_000_051)),
        ("iat", json!(1_699_999_999)),
        ("exp", json!(1_700_000_050)),
        ("exp", json!(u64::MAX)),
        ("gid", json!("pg-something")),
        ("v", json!(2)),
        ("p", json!(["example"])),
    ] {
        let mut c = claims();
        c[field] = value;
        assert_eq!(call(&sign(&key, c)), Err(Error::Denied), "{field}");
    }
}
#[test]
fn missing_future_malformed_or_stale_revocations_block_access() {
    let (key, t) = fixture();
    let g = Gateway::from_policy(&bytes(policy(key))).unwrap();
    let call = |s: Option<&[u8]>| g.authorize(t, "demo", "openai", s, NOW);
    assert_eq!(call(None), Err(Error::RevocationsUnavailable));
    for bad in [
        json!({}),
        json!({"at":NOW,"revoked":[42]}),
        json!({"at":NOW+1,"revoked":[]}),
        json!({"at":NOW-120001,"revoked":[]}),
        json!({"at":NOW,"revoked":[],"typo":[]}),
    ] {
        assert_eq!(call(Some(&bytes(bad))), Err(Error::RevocationsUnavailable));
    }
    for blocked in [
        json!({"at":NOW,"revoked":["cg-fixture000123"]}),
        json!({"at":NOW,"revoked":[],"environments":["demo"]}),
    ] {
        assert_eq!(call(Some(&bytes(blocked))), Err(Error::Denied));
    }
    assert_eq!(
        call(Some(&bytes(
            json!({"at":NOW-120000,"revoked":["cg-other"]})
        ))),
        Ok(Pool::Test)
    );
}
#[test]
fn rejects_weak_duplicate_or_misconfigured_trust() {
    let (key, _) = fixture();
    for (field, value) in [
        ("key", json!(B64.encode([0; 32]))),
        ("key", json!("invalid")),
        ("maxSecond", json!(90)),
        ("maxSeconds", json!(0)),
        ("origin", json!("unknown")),
        ("providers", json!([])),
        ("environments", json!(["*"])),
        ("audience", json!("")),
    ] {
        let mut p = policy(key);
        p[0][field] = value;
        assert!(matches!(
            Gateway::from_policy(&bytes(p)),
            Err(Error::Configuration)
        ));
    }
    let mut p = policy(key);
    let duplicate = p[0].clone();
    p.as_array_mut().unwrap().push(duplicate);
    assert!(Gateway::from_policy(&bytes(p)).is_err());
}
#[test]
fn cli_reads_secret_from_pipe_and_rechecks_store_on_each_invocation() {
    let tmp = tempfile::tempdir().unwrap();
    let key = SigningKey::from_bytes(&[33; 32]);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut c = claims();
    c["iat"] = json!(now);
    c["exp"] = json!(now + 300);
    let token = sign(&key, c);
    let path = tmp.path().join("store");
    fs::write(tmp.path().join("rules"), bytes(policy(&public(&key)))).unwrap();
    let check = || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_devkey-grant-check"))
            .current_dir(tmp.path())
            .args(["rules", "store", "demo", "openai"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{token}").unwrap();
        let out = child.wait_with_output().unwrap();
        if out.status.success() {
            assert_eq!(out.stdout, b"allowed test\n");
            assert!(out.stderr.is_empty());
        } else {
            assert!(out.stdout.is_empty());
            assert_eq!(out.stderr, b"denied\n");
        }
        out.status.success()
    };
    assert!(!check());
    fs::write(&path, bytes(json!({"at":now*1000,"revoked":[]}))).unwrap();
    assert!(check());
    fs::write(
        path,
        bytes(json!({"at":now*1000,"revoked":["cg-fixture000123"]})),
    )
    .unwrap();
    assert!(!check());
}

#[test]
fn live_revocations_require_explicit_positive_confirmation() {
    let (key, t) = fixture();
    let g = Gateway::from_policy(&bytes(policy(key))).unwrap();
    let verify = |v| {
        g.authorize_live(t, "demo", "openai", NOW, |gid| {
            assert_eq!(gid, "cg-fixture000123");
            v
        })
    };
    assert_eq!(verify(None), Err(Error::RevocationsUnavailable));
    assert_eq!(verify(Some(false)), Err(Error::Denied));
    assert_eq!(verify(Some(true)), Ok(Pool::Test));
    assert!(
        g.authorize_live(t, "demo", "other", NOW, |_| panic!(
            "invalid grant reached store"
        ))
        .is_err()
    );
}
