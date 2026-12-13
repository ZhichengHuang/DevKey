use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_pools::{MAX_INPUT, inspect};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
const NOW: u64 = 1_709_164_800_000; // 2024-02-29 00:00 UTC
const DAY: u64 = 86_400_000;
fn public() -> String {
    B64.encode(SigningKey::from_bytes(&[3; 32]).verifying_key().as_bytes())
}
fn sign(body: &str, domain: &str) -> String {
    let doc = B64.encode(body);
    let sig = SigningKey::from_bytes(&[3; 32]).sign(format!("{domain}{doc}").as_bytes());
    json!({"doc":doc,"sig":B64.encode(sig.to_bytes())}).to_string()
}
fn signed(input: Value) -> String {
    sign(&input.to_string(), "shipkey-pools:v1.")
}
fn sample() -> Value {
    json!({"v":1,"at":NOW,"pools":{"a":{"provider":"openai","origin":"test","members":[
      {"id":"last","secret":"HIDDEN_NAME","account":"private-account","kind":"paid"},
      {"id":"gift","secret":"ALPHA","kind":"credit","creditExpires":"2024-03-01"},
      {"id":"first","secret":"BETA","kind":"plan"},
      {"id":"today","secret":"GAMMA","kind":"credit","creditExpires":"2024-02-29"},
      {"id":"paused","secret":"PAUSED","kind":"plan","paused":true},
      {"id":"old","secret":"OLD","kind":"credit","creditExpires":"2024-02-28"},
      {"id":"later","secret":"LATER","kind":"credit"}
    ]}}})
}
fn check(input: &str, now: u64, floor: u64) -> bool {
    inspect(
        input.as_bytes(),
        &public(),
        "openai",
        "test",
        now,
        floor,
        None,
    )
    .is_some()
}
fn preview(ctx: &Value) -> Option<Value> {
    serde_json::to_value(inspect(
        signed(sample()).as_bytes(),
        &public(),
        "openai",
        "test",
        NOW,
        NOW,
        Some(ctx.to_string().as_bytes()),
    )?)
    .ok()
}
#[test]
fn pool_signature_origin_and_freshness() {
    let doc = signed(sample());
    assert!(check(&doc, NOW, NOW));
    assert!(check(&doc, NOW + DAY - 1, NOW));
    for (n, f) in [
        (NOW, 0),
        (NOW - 1, NOW),
        (NOW + 2, NOW + 1),
        (NOW + DAY, NOW),
    ] {
        assert!(!check(&doc, n, f))
    }
    for (provider, origin) in [
        ("openai", "prod"),
        ("anthropic", "test"),
        ("openai", "custom"),
    ] {
        assert!(inspect(doc.as_bytes(), &public(), provider, origin, NOW, NOW, None).is_none());
    }
    let bad = B64.encode(SigningKey::from_bytes(&[4; 32]).verifying_key().as_bytes());
    assert!(inspect(doc.as_bytes(), &bad, "openai", "test", NOW, NOW, None).is_none());
    assert!(!check(&sign(&sample().to_string(), "sk1."), NOW, NOW));
    let mut changed: Value = serde_json::from_str(&doc).unwrap();
    changed["doc"] = json!(B64.encode(sample().to_string().replace("paid", "plan")));
    assert!(!check(&changed.to_string(), NOW, NOW));
    assert!(!check(&" ".repeat(MAX_INPUT + 1), NOW, NOW));
}
#[test]
fn pool_rejects_ambiguous_or_cross_origin_configuration() {
    let base = sample();
    let raw = base.to_string();
    for duplicate in [
        raw.replace("\"a\":", &format!("\"a\":{},\"a\":", base["pools"]["a"])),
        raw.replace("\"v\":1", "\"v\":1,\"v\":1"),
        raw.replace("\"kind\":\"paid\"", "\"kind\":\"plan\",\"kind\":\"paid\""),
    ] {
        assert!(!check(&sign(&duplicate, "shipkey-pools:v1."), NOW, NOW))
    }
    for (path, value) in [
        ("/v", json!(2)),
        ("/pools/a/members/1/id", json!("last")),
        ("/pools/a/members/1/secret", json!("HIDDEN_NAME")),
        ("/pools/a/members/1/secret", json!("a-invalid")),
        ("/pools/a/members/1/kind", json!({"credit":null})),
        ("/pools/a/members/1/creditExpires", json!("2100-02-29")),
        ("/pools/a/members/1/creditExpires", json!("2024-02-30")),
        ("/pools/a/members/1/creditExpires", Value::Null),
        ("/pools/a/members/1", json!(["gift", "ALPHA", "credit"])),
        ("/pools/a/members", json!([])),
    ] {
        let mut doc = sample();
        *doc.pointer_mut(path).unwrap() = value;
        assert!(!check(&signed(doc), NOW, NOW), "{path}");
    }
    for weight in [json!(0), json!(-1), json!(1001), Value::Null] {
        let mut doc = sample();
        doc["pools"]["a"]["members"][0]["weight"] = weight;
        assert!(!check(&signed(doc), NOW, NOW));
    }
    let mut doc = sample();
    doc["pools"]["b"] = json!({"provider":"openai","origin":"prod","members":[{"id":"primary","secret":"HIDDEN_NAME","kind":"paid"}]});
    assert!(!check(&signed(doc.clone()), NOW, NOW));
    doc["pools"]["b"]["members"][0]["secret"] = json!("SEPARATE");
    assert!(check(&signed(doc.clone()), NOW, NOW));
    doc["pools"]["b"]["origin"] = json!("test");
    assert!(!check(&signed(doc), NOW, NOW));
}
#[test]
fn pool_order_and_redaction() {
    let mut ctx = json!({"gid":"sample-gid","available":[1,2,3,4,5,6,7],"cooling":[]});
    let report = preview(&ctx).unwrap();
    assert_eq!(report["expired"], 1);
    assert_eq!(report["paused"], 1);
    let order = |r: &Value| {
        r["order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["position"].as_u64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(order(&report), [3, 4, 2, 7, 1]);
    for secret in [
        "sample-gid",
        "HIDDEN_NAME",
        "private-account",
        "gift",
        "first",
    ] {
        assert!(!report.to_string().contains(secret))
    }
    ctx["cooling"] = json!([3, 4]);
    ctx["available"] = json!([1, 3, 4, 5, 6, 7]);
    assert_eq!(order(&preview(&ctx).unwrap()), [7, 1]);
    ctx["available"] = json!([]);
    assert!(order(&preview(&ctx).unwrap()).is_empty());
    for positions in [json!([0]), json!([8]), json!([2, 2]), json!([1.5])] {
        ctx["available"] = positions;
        assert!(preview(&ctx).is_none());
    }
}

#[test]
fn pool_cli_verifies_without_reading_secret_bindings() {
    use std::{
        io::Write,
        process::{Command, Stdio},
        time::{SystemTime, UNIX_EPOCH},
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - 1000;
    let mut body = sample();
    body["at"] = json!(now);
    let doc = signed(body);
    let ctx = json!({"gid":"sample-gid","available":[1,3],"cooling":[]});
    let invoke = |mode: &str, floor: u64, input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_devkey-pools"))
            .env_clear()
            .env("HIDDEN_NAME", "binding-must-be-ignored")
            .args([mode, &public(), "openai", "test", &floor.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            for marker in [
                "binding-must-be-ignored",
                "private-account",
                "HIDDEN_NAME",
                "sample-gid",
                "sensitive-test",
            ] {
                assert!(!String::from_utf8_lossy(bytes).contains(marker));
            }
        }
        out
    };
    let checked = invoke("verify", now, &doc);
    assert!(checked.status.success() && checked.stderr.is_empty());
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert!(report.get("order").is_none());
    let request = format!("{doc}\n{ctx}\n");
    let checked = invoke("preview", now, &request);
    assert!(checked.status.success() && checked.stderr.is_empty());
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(
        report["order"],
        json!([{"position":3,"kind":"plan"},{"position":1,"kind":"paid"}])
    );
    for invalid in [
        invoke("verify", now + 1, &doc),
        invoke("preview", now, &doc),
        invoke("verify", now, &request),
        invoke("preview", now, &format!("{doc}\nsensitive-test")),
    ] {
        assert!(!invalid.status.success() && invalid.stdout.is_empty());
    }
}

#[test]
fn pool_cli_pin_covers_exact_bytes_and_reserved_slots() {
    use sha2::{Digest, Sha256};
    use std::{
        io::Write,
        process::{Command, Stdio},
        time::{SystemTime, UNIX_EPOCH},
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - 1000;
    let mut body = sample();
    body["at"] = json!(now);
    let pin = |input: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_devkey-pools"))
            .env_clear()
            .args(["pin", &public(), "openai", "test", &now.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    assert!(!pin(&signed(body.clone())).status.success());
    for (i, m) in body["pools"]["a"]["members"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        m["secret"] = json!(format!("DEVKEY_OPENAI_TEST_SLOT_{}", i + 1));
    }
    let doc = signed(body.clone());
    for input in [doc.clone(), format!("{doc}\n")] {
        let r = pin(&input);
        assert!(r.status.success() && r.stderr.is_empty());
        let j: Value = serde_json::from_slice(&r.stdout).unwrap();
        assert_eq!(
            j["POOL_DOCUMENT_SHA256"],
            format!("{:x}", Sha256::digest(input))
        );
        assert!(!j.to_string().contains("SLOT_"));
    }
    body["pools"]["a"]["members"][4]["secret"] = json!("DEVKEY_OPENAI_PROD_SLOT_5");
    let r = pin(&signed(body));
    assert!(!r.status.success() && r.stdout.is_empty());
}

#[test]
fn registry_cli_pins_policy_and_emits_only_checked_sql() {
    use sha2::{Digest, Sha256};
    use std::{
        io::Write,
        process::{Command, Stdio},
        time::{SystemTime, UNIX_EPOCH},
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - 1000;
    let issuer = B64.encode(SigningKey::from_bytes(&[9; 32]).verifying_key().as_bytes());
    let config = json!({"host":"registry.example.com","environment":"demo","provider":"openai",
        "origin":"test","issuer":issuer,"signer":public(),"registry":"ab".repeat(32),"paid":false,"minimumAt":now});
    let profile = config.to_string();
    let raw = signed(
        json!({"v":1,"at":now,"pools":{"a":{"provider":"openai","origin":"test","members":[
        {"id":"one","kind":"plan","secret":"DEVKEY_OPENAI_TEST_SLOT_1"}]}}}),
    ) + "\n";
    let hash = format!("{:x}", Sha256::digest(&raw));
    let input = format!("{profile}\n{raw}");
    let run = |args: &[&str], text: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_devkey-pools"))
            .env_clear()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        let r = child.wait_with_output().unwrap();
        if r.status.success() {
            assert!(r.stderr.is_empty());
            let s = String::from_utf8(r.stdout).unwrap();
            assert_eq!(s.lines().count(), 1);
            return Some(s.trim().to_string());
        }
        assert!(r.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&r.stderr).contains("SLOT_"));
        None
    };
    let scope = run(&["scope"], &profile).unwrap();
    let args = ["activate", &scope, "initial", &hash];
    let sql = run(&args, &input).unwrap();
    assert_eq!(
        sql,
        format!(
            "INSERT INTO pool_history(stamp,scope,digest,prior,payload) VALUES ({now},'{scope}','{hash}','initial','{}');",
            B64.encode(&raw)
        )
    );
    let retire = run(&["retire", &scope, &hash], &profile).unwrap();
    assert!(retire.ends_with(&format!("'{scope}','','{hash}','');")));
    for bad in [
        run(&args, input.trim_end()),
        run(&args, &input.replace("demo", "different")),
        run(
            &args,
            &input.replace(&now.to_string(), &(now + 1).to_string()),
        ),
        run(&["activate", &scope, "initial", &"e".repeat(64)], &input),
        run(&["activate", &scope, &hash, &hash], &input),
        run(
            &["activate", &scope, "'); DROP TABLE pool_history; --", &hash],
            &input,
        ),
        run(&["retire", &scope, "initial"], &profile),
        run(&["retire", &scope, "';"], &profile),
        run(&["retire", &hash, &hash], &profile),
        run(&["scope"], &profile.replace("demo", "demo\\n")),
        run(&["scope"], &profile.replace(&issuer, &public())),
        run(&["scope"], &profile.replace("{", "{\"extra\":1,")),
        run(&["scope"], &profile.replace("{", "{\"paid\":true,")),
        run(&["scope"], &format!("{profile}{}", " ".repeat(4096))),
    ] {
        assert!(bad.is_none());
    }
}
