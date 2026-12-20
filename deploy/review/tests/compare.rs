mod common;
use devkey_protocol::deployment::digest;
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::symlink,
    process::{Command, Output},
};

const OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const SQL: &str = "migrations/0003_registration_approvals.sql";

fn call(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_devkey-review"))
        .arg("compare-accounts")
        .args(args)
        .output()
        .unwrap()
}

fn report(a: &[u8], b: &[u8], next: &str, exit: i32) -> Value {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("never-print-old");
    let new = tmp.path().join("never-print-new");
    fs::write(&old, a).unwrap();
    fs::write(&new, b).unwrap();
    let out = call(&[
        OLD,
        &digest(a),
        old.to_str().unwrap(),
        next,
        &digest(b),
        new.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(exit), "{out:?}");
    assert!(out.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("never-print"));
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["format"], "devkey.accounts.compare.v1");
    assert_eq!(json["current"]["sha256"], digest(a));
    assert_eq!(json["candidate"]["revision"], next);
    assert_eq!(json["candidate"]["sha256"], digest(b));
    assert_eq!(json["stop"], exit == 2);
    assert_eq!(json["databaseChecked"], false);
    assert_eq!(json["deploymentAuthorized"], false);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    assert_eq!(fs::read(old).unwrap(), a);
    assert_eq!(fs::read(new).unwrap(), b);
    json
}

#[test]
fn compare_accounts_distinguishes_worker_template_and_revision_conflicts() {
    let a = common::customized(OLD, &[], false);
    let noop = report(&a, &a, OLD, 0);
    assert_eq!(noop["changedFiles"], json!([]));
    assert_eq!(noop["workerChanged"], false);
    assert_eq!(noop["templateChanged"], false);
    for name in ["build/index.js", "build/index_bg.wasm"] {
        let b = common::customized(NEW, &[(name, "never-print-worker")], false);
        let result = report(&a, &b, NEW, 0);
        assert_eq!(result["changedFiles"], json!(["REVISION", name]));
        assert_eq!(result["workerChanged"], true);
        assert_eq!(result["buildMetadataChanged"], false);
        assert_eq!(result["migrationsChanged"], false);
    }
    let changes = [
        ("wrangler.example.toml", "never-print-host"),
        ("build/package.json", "never-print-metadata"),
    ];
    let b = common::customized(NEW, &changes, false);
    let result = report(&a, &b, NEW, 0);
    assert_eq!(result["templateChanged"], true);
    assert_eq!(result["workerChanged"], false);
    assert_eq!(result["buildMetadataChanged"], true);
    let conflict = common::package(OLD, "never-print-docs", false);
    assert_eq!(report(&a, &conflict, OLD, 2)["revisionConflict"], true);
}

#[test]
fn compare_accounts_detects_rewritten_migrations_even_when_both_packages_agree() {
    let a = common::customized(OLD, &[], false);
    let b = common::customized(NEW, &[], false);
    let drift = [(SQL, "never-print-sql")];
    let x = common::customized(OLD, &drift, false);
    let y = common::customized(NEW, &drift, false);
    let one = report(&a, &y, NEW, 2);
    assert_eq!(one["migrationsChanged"], true);
    assert_eq!(one["current"]["migrationMismatches"], json!([]));
    assert_eq!(one["candidate"]["migrationMismatches"], json!([SQL]));
    assert_eq!(
        report(&x, &b, NEW, 2)["current"]["migrationMismatches"],
        json!([SQL])
    );
    let both = report(&x, &y, NEW, 2);
    assert_eq!(both["migrationsChanged"], false);
    for side in ["current", "candidate"] {
        assert_eq!(both[side]["migrationMismatches"], json!([SQL]));
    }
}

#[test]
fn compare_accounts_rejects_unpinned_or_unsafe_inputs_without_disclosure() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("never-print-file");
    let link = tmp.path().join("never-print-link");
    let bad = tmp.path().join("never-print-bad");
    symlink(&file, &link).unwrap();
    let bytes = common::package(OLD, "never-print-data", false);
    fs::write(&file, &bytes).unwrap();
    let hash = digest(&bytes);
    let path = file.to_str().unwrap();
    let reject = |args: &[&str]| {
        let out = call(args);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.starts_with("Comparison failed."));
        assert!(!err.contains("never-print"));
    };
    reject(&[]);
    reject(&[OLD, &hash, path, OLD, &hash, path, "never-print-extra"]);
    for (rev, pin, other) in [
        (NEW, hash.clone(), path),
        (OLD, hash.to_uppercase(), path),
        (OLD, "0".repeat(64), path),
        (OLD, hash.clone(), link.to_str().unwrap()),
        ("never-print-invalid", hash.clone(), path),
    ] {
        reject(&[OLD, &hash, path, rev, &pin, other]);
        reject(&[rev, &pin, other, OLD, &hash, path]);
    }
    for bytes in [
        common::package(OLD, "extra file", true),
        vec![0; 8 * 1024 * 1024 + 1],
        b"never-print-data".to_vec(),
    ] {
        fs::write(&bad, &bytes).unwrap();
        reject(&[
            OLD,
            &hash,
            path,
            OLD,
            &digest(&bytes),
            bad.to_str().unwrap(),
        ]);
    }
}
