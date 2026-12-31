//! Only public fixtures. The two snapshots are actual upstream signDeployRules
//! outputs at b4feafb, generated with the isolated cases in shipkey-rules.cjs.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::{Command, Output},
};

const PIN: &str = include_str!("rules/signer.pub");
const ROUTES: &str = include_str!("rules/routes.txt");
const ACCOUNT: &str = include_str!("rules/account.txt");

fn run(dir: &Path, files: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_devkey-review"))
        .env_clear()
        .current_dir(dir)
        .args(["shipkey-rules", "public"])
        .args(files)
        .output()
        .unwrap()
}
fn rejected(out: Output) {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty());
    assert_eq!(
        String::from_utf8(out.stderr).unwrap(),
        "Offline ShipKey review failed. Check the pinned public key, original signed files, supported rule format, order and clock. No deployment authorized.\n"
    );
}
fn report(out: Output, status: i32) -> Value {
    assert_eq!(out.status.code(), Some(status), "{out:?}");
    assert!(out.stderr.is_empty());
    let view: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(view["format"], "devkey.shipkey.rules.v1");
    assert_eq!(view["deploymentAuthorized"], false);
    assert_eq!(view["livePolicyChecked"], false);
    view
}

#[test]
fn upstream_signatures_bind_both_snapshots_and_expose_account_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::write(dir.join("public"), PIN).unwrap();
    fs::write(dir.join("a"), ROUTES).unwrap();
    fs::write(dir.join("b"), ACCOUNT).unwrap();
    let e: Value = serde_json::from_str(ROUTES).unwrap();
    fs::write(dir.join("array"), json!([e["doc"], e["sig"]]).to_string()).unwrap();
    rejected(run(dir, &["array"]));
    let single = report(run(dir, &["a"]), 0);
    assert_eq!(single["current"]["accountWideWrites"], json!([]));
    assert!(single["previous"].is_null() && single["changes"].is_null());
    let pair = report(run(dir, &["a", "b"]), 2);
    assert_eq!(pair["previous"], single["current"]);
    assert_eq!(
        pair["changes"]["changed"],
        json!(["p-sample", "p-sample-stage"])
    );
    assert_eq!(
        pair["current"]["accountWideWrites"],
        pair["changes"]["changed"]
    );
    let policies = &pair["current"]["rules"]["p-sample-stage"]["cloudflare"];
    assert_eq!(policies[0]["workers"], json!(["b".repeat(32)]));
    assert_eq!(
        policies[1]["permissions"],
        json!(["Workers Routes Write", "Zone Read"])
    );
    assert_eq!(
        policies[2],
        json!({"scope":"account","permissions":["D1 Write"]})
    );
    assert_eq!(
        policies[3],
        json!({"scope":"account","permissions":["Containers Write","Cloudchamber Write"]})
    );
    rejected(run(dir, &["b", "a"]));
    symlink("b", dir.join("private-canary")).unwrap();
    rejected(run(dir, &["private-canary"]));
    let mut modified: Value = serde_json::from_str(ROUTES).unwrap();
    modified["sig"] = serde_json::from_str::<Value>(ACCOUNT).unwrap()["sig"].clone();
    fs::write(dir.join("bad"), modified.to_string()).unwrap();
    rejected(run(dir, &["bad"]));
    rejected(run(dir, &["bad", "b"]));
    rejected(run(dir, &["a", "bad"]));
    fs::write(dir.join("public"), B64.encode([1u8; 32])).unwrap();
    rejected(run(dir, &["a"]));
}

fn sign(key: &Ed25519KeyPair, body: &str) -> String {
    let doc = B64.encode(body);
    let sig = key.sign(format!("shipkey-deploy-rules:v1.{doc}").as_bytes());
    json!({"doc":doc,"sig":B64.encode(sig.as_ref())}).to_string()
}
fn setup() -> (tempfile::TempDir, Ed25519KeyPair, Value) {
    let tmp = tempfile::tempdir().unwrap();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    fs::write(
        tmp.path().join("public"),
        B64.encode(key.public_key().as_ref()),
    )
    .unwrap();
    let envelope: Value = serde_json::from_str(ROUTES).unwrap();
    let body = B64.decode(envelope["doc"].as_str().unwrap()).unwrap();
    (tmp, key, serde_json::from_slice(&body).unwrap())
}

#[test]
fn additions_removals_and_reordered_zones_are_distinct_from_a_rollback() {
    let (tmp, key, mut doc) = setup();
    let dir = tmp.path();
    let store =
        |name: &str, doc: &Value| fs::write(dir.join(name), sign(&key, &doc.to_string())).unwrap();
    store("a", &doc);
    doc["rules"][0]["zones"].as_array_mut().unwrap().reverse();
    doc["rules"][1]["containers"] = json!(false);
    store("same-time", &doc);
    rejected(run(dir, &["a", "same-time"]));
    doc["at"] = json!(1700000000010u64);
    store("b", &doc);
    let unchanged = json!({"changed":[],"added":[],"removed":[],"accountWritesAdded":{},"accountWritesRemoved":{}});
    assert_eq!(report(run(dir, &["a", "b"]), 0)["changes"], unchanged);
    assert_eq!(report(run(dir, &["b", "b"]), 0)["changes"], unchanged);
    doc["rules"] = json!([]);
    doc["at"] = json!(1700000000020u64);
    store("empty", &doc);
    assert_eq!(
        report(run(dir, &["b", "empty"]), 0)["changes"]["removed"],
        json!(["p-sample", "p-sample-stage"])
    );
    doc["at"] = json!(1700000000000u64);
    store("start", &doc);
    assert_eq!(
        report(run(dir, &["start", "b"]), 0)["changes"]["added"],
        json!(["p-sample", "p-sample-stage"])
    );
}

#[test]
fn flag_new_account_permissions_even_when_the_rule_was_already_broad() {
    let (tmp, key, mut doc) = setup();
    let dir = tmp.path();
    for (index, (d1, containers)) in [(true, false), (true, true), (false, true), (false, false)]
        .into_iter()
        .enumerate()
    {
        doc["at"] = json!(1700000000000u64 + index as u64);
        doc["rules"][0]["d1"] = json!(d1);
        doc["rules"][0]["containers"] = json!(containers);
        fs::write(dir.join(index.to_string()), sign(&key, &doc.to_string())).unwrap();
    }
    let new = report(run(dir, &["0", "1"]), 2);
    assert_eq!(
        new["changes"]["accountWritesAdded"],
        json!({"p-sample":["Containers Write","Cloudchamber Write"]})
    );
    assert_eq!(new["changes"]["accountWritesRemoved"], json!({}));
    let reduced = report(run(dir, &["1", "2"]), 2);
    assert_eq!(reduced["changes"]["accountWritesAdded"], json!({}));
    assert_eq!(
        reduced["changes"]["accountWritesRemoved"],
        json!({"p-sample":["D1 Write"]})
    );
    let clear = report(run(dir, &["2", "3"]), 0);
    assert_eq!(
        clear["changes"]["accountWritesRemoved"],
        new["changes"]["accountWritesAdded"]
    );
}

#[test]
fn signed_but_ambiguous_or_unsupported_documents_fail_as_a_unit() {
    let (tmp, key, doc) = setup();
    let dir = tmp.path();
    let invalid = |text: String| {
        fs::write(dir.join("candidate"), sign(&key, &text)).unwrap();
        rejected(run(dir, &["candidate"]));
    };
    for (field, value) in [
        ("containers", json!("yes")),
        ("containers", Value::Null),
        ("d1", json!(1)),
        ("workerId", json!("F".repeat(32))),
        ("worker", json!("other")),
        ("gitServer", json!("https://github.com.example.org")),
        ("repository", json!("forgejo:team/project")),
        ("repository", json!("../project")),
        ("check", json!("deploy")),
        ("ref", json!("refs/heads/other")),
        ("permissions", json!(["private-canary"])),
        ("zones", json!(vec!["a".repeat(32); 2])),
        (
            "zones",
            json!((1..=6).map(|i| format!("{i:032x}")).collect::<Vec<_>>()),
        ),
    ] {
        let mut bad = doc.clone();
        bad["rules"][1][field] = value;
        invalid(bad.to_string());
    }
    invalid(doc.to_string().replace("\"d1\":", "\"d1\":true,\"d1\":"));
    invalid(json!({"v":1,"at":1,"rules":vec![&doc["rules"][0];2]}).to_string());
    invalid(json!({"v":1,"at":u64::MAX,"rules":[]}).to_string());
    invalid(json!({"v":2,"at":1,"rules":[]}).to_string());
    invalid(json!([1, 1, []]).to_string());
    let r = &doc["rules"][0];
    invalid(
        json!({"v":1,"at":1,"rules":[[
            r["name"],r["request"],r["product"],r["repository"],r["gitServer"],
            r["ref"],r["check"],r["worker"],r["workerId"],r["zones"],false,true
        ]]})
        .to_string(),
    );
    invalid(json!({"v":1,"at":1,"rules":vec![r;257]}).to_string());
}
