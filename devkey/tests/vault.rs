//! Test-only, private projects and synthetic CLI output. No vault access.
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::PathBuf,
    process::{Command, Output, Stdio},
};

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Project {
    fn new() -> Self {
        let path = std::env::temp_dir().join(devkey::random());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn configure(&self, v: &Value) {
        let path = self.0.join("shipkey.json");
        fs::write(&path, serde_json::to_vec(v).unwrap()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn run(&self, args: &[&str], input: &[u8], ok: bool) -> Output {
        let mut child = Command::new(
            std::env::var_os("DEVKEY_TEST_HELPER")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into()),
        )
        .env_clear()
        .current_dir(&self.0)
        .arg("vault")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input);
        let out = child.wait_with_output().unwrap();
        for bytes in [&out.stdout, &out.stderr] {
            let text = String::from_utf8_lossy(bytes);
            for forbidden in [
                "CANARY",
                "op://",
                "panicked",
                "example.invalid",
                "KEY_NAME",
                "Demo Vault",
            ] {
                assert!(!text.contains(forbidden));
            }
        }
        assert_eq!(out.status.success(), ok, "{args:?}");
        if ok {
            assert!(out.stderr.is_empty());
        }
        out
    }
    fn check(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.run(args, b"", true).stdout).unwrap()
    }
    fn refuses(&self, args: &[&str]) {
        assert!(self.run(args, b"", false).stdout.is_empty());
    }
}
fn sample() -> Value {
    json!({"project":"sample-app","vault":"Demo Vault","providers":{"Sample (Test) [API]":{"fields":["KEY_NAME","A_CANARY"]}},"targets":{"github":{"example/demo":{"CANARY":"CANARY-EXTRA"}}}})
}
#[test]
fn onepassword_references_match_shipkey_and_never_read_environment_files() {
    let p = Project::new();
    let c = sample();
    p.configure(&c);
    fs::write(p.0.join(".env"), "CANARY=unrelated").unwrap();
    let path = p.0.join(".devkey-dev.refs");
    assert_eq!(
        p.check(&["plan", "dev"]),
        json!({"backend":"1password","inlineReferences":true,"fields":2,"items":1,"created":false,"checked":false,"vaultAccessed":false})
    );
    assert!(!path.exists());
    assert_eq!(p.check(&["refs", "dev"])["created"], true);
    let expected = "A_CANARY=\"op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY\"\nKEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"\n";
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(p.check(&["check", "dev"])["checked"], true);
    p.refuses(&["refs", "dev"]);
    p.refuses(&["check", "prod"]);
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    fs::write(&path, expected.replace("-dev/", "-prod/")).unwrap();
    p.refuses(&["check", "dev"]);
    fs::write(&path, expected).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    p.refuses(&["check", "dev"]);
    assert_eq!(
        fs::read_to_string(p.0.join(".env")).unwrap(),
        "CANARY=unrelated"
    );
    assert_eq!(
        fs::read(p.0.join("shipkey.json")).unwrap(),
        serde_json::to_vec(&c).unwrap()
    );
}

#[test]
fn bitwarden_preserves_item_and_custom_field_identity_with_no_inline_secret() {
    let p = Project::new();
    let mut c = sample();
    c["backend"] = json!("bitwarden");
    p.configure(&c);
    let r = p.check(&["refs", "staging"]);
    assert_eq!(r["inlineReferences"], false);
    assert_eq!(r["backend"], "bitwarden");
    let path = p.0.join(".devkey-staging.fields.json");
    let data = fs::read(&path).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&data).unwrap(),
        json!({
        "backend":"bitwarden","folder":"Demo Vault","version":1,"fields":[
            {"item":"Sample (Test) [API]","field":"A_CANARY","customField":"sample-app-staging.A_CANARY"},
            {"item":"Sample (Test) [API]","field":"KEY_NAME","customField":"sample-app-staging.KEY_NAME"}
        ]})
    );
    assert!(!p.0.join(".devkey-staging.refs").exists());
    p.check(&["check", "staging"]);
    c["project"] = json!("sample-app-other");
    p.configure(&c);
    p.refuses(&["check", "staging"]);
    c["project"] = json!("sample.app");
    p.configure(&c);
    p.refuses(&["plan", "dev"]);
    assert_eq!(fs::read(&path).unwrap(), data);
}

#[test]
fn vault_rejects_ambiguous_placements_unsafe_names_links_and_drafts() {
    let p = Project::new();
    fs::write(
        p.0.join("shipkey.draft.json"),
        serde_json::to_vec(&sample()).unwrap(),
    )
    .unwrap();
    let args = ["refs", "dev"];
    p.refuses(&args);
    p.configure(&sample());
    for env in ["", "../outside", "a-b", "dev\n", "CANARY", "dev/other"] {
        p.refuses(&["refs", env]);
    }
    p.refuses(&["refs", "dev", "another"]);
    for (k, v) in [
        ("vault", json!("bad\nCANARY")),
        ("vault", json!("wrong/path")),
        ("project", json!("bad?key")),
        ("backend", json!("CANARY")),
        (
            "providers",
            json!({"A":{"fields":["X"]},"B":{"fields":["x"]}}),
        ),
        ("providers", json!({"A":{"fields":["X","X"]}})),
        (
            "providers",
            json!({"A [B]":{"fields":["X"]},"A B":{"fields":["Y"]}}),
        ),
        ("providers", json!({"..":{"fields":["X"]}})),
        ("providers", json!({"A":{"fields":["bad=value"]}})),
        ("providers", json!({"A":{"fields":["KEY_NAME\nother"]}})),
        ("providers", json!({})),
    ] {
        let mut c = sample();
        c[k] = v;
        p.configure(&c);
        p.refuses(&args);
    }
    let config = p.0.join("shipkey.json");
    p.configure(&sample());
    fs::set_permissions(&config, fs::Permissions::from_mode(0o666)).unwrap();
    p.refuses(&args);
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(
        &config,
        r#"{"vault":"a","project":"x","providers":{"x":{"fields":["A"]}},"vault":"CANARY"}"#,
    )
    .unwrap();
    p.refuses(&args);
    fs::remove_file(&config).unwrap();
    symlink("shipkey.draft.json", &config).unwrap();
    p.refuses(&args);
    fs::remove_file(&config).unwrap();
    p.configure(&sample());
    symlink("missing", p.0.join(".devkey-dev.refs")).unwrap();
    p.refuses(&args);
    p.refuses(&["check", "dev"]);
    assert!(!p.0.join("missing").exists());
}

#[test]
fn status_redacts_identity_and_never_confuses_backends_or_locked_states() {
    let p = Project::new();
    let mut c = sample();
    p.configure(&c);
    let who=br#"{"account_uuid":"CANARY","user_uuid":"CANARY","url":"example.invalid","email":"CANARY"}"#;
    let bw = br#"{"status":"unlocked","userEmail":"CANARY"}"#;
    let status = |input: &[u8], ok| p.run(&["status"], input, ok).stdout;
    assert_eq!(
        serde_json::from_slice::<Value>(&status(who, true)).unwrap(),
        json!({"backend":"1password","reported":"signedIn","verifiedFields":false})
    );
    assert!(status(bw, false).is_empty());
    c["backend"] = json!("bitwarden");
    p.configure(&c);
    assert!(status(who, false).is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&status(bw, true)).unwrap()["reported"],
        "unlocked"
    );
    for state in ["locked", "unauthenticated"] {
        let buf = serde_json::to_vec(&json!({"status":state,"userEmail":"CANARY"})).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&status(&buf, false)).unwrap()["reported"],
            state
        );
    }
    for invalid in [
        "",
        "{CANARY",
        "null",
        r#"{"status":"CANARY"}"#,
        r#"{"status":"locked","status":"unlocked"}"#,
    ] {
        assert!(status(invalid.as_bytes(), false).is_empty());
    }
    let mut large = bw.to_vec();
    large.resize(16385, b' ');
    assert!(status(&large, false).is_empty());
}
