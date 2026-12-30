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

#[test]
fn github_target_review_matches_aliases_and_environment_bound_references() {
    let p = Project::new();
    let mut c = sample();
    c["targets"]["github"]["example/demo"] = json!({
        "SECOND_CANARY":"KEY_NAME",
        "A_CANARY":"A_CANARY",
        "FINAL_CANARY":"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME"
    });
    p.configure(&c);
    let plan = ["target", "dev", "github", "example/demo"];
    let audit = ["audit", "dev", "github", "example/demo"];
    let planned = p.check(&plan);
    assert_eq!(
        planned,
        json!({"target":"github","backend":"1password","requiredNames":3,"sourceFields":2,
        "renamed":2,"directReferences":1,"checkedNames":false,"sourceIdentityVerified":false,"valuesVerified":false,"changed":false})
    );
    let report = |rows: Value, ok: bool| {
        serde_json::from_slice::<Value>(
            &p.run(&audit, &serde_json::to_vec(&rows).unwrap(), ok)
                .stdout,
        )
        .unwrap()
    };
    let accepted = report(
        json!([{"name":"a_canary"},{"name":"FINAL_CANARY"},{"name":"Second_canary"},{"name":"OTHER"}]),
        true,
    );
    assert_eq!(accepted["missingPositions"], json!([]));
    assert_eq!(accepted["matchedNames"], 3);
    assert_eq!(accepted["additionalNames"], 1);
    assert_eq!(accepted["valuesVerified"], false);
    assert_eq!(accepted["sourceIdentityVerified"], false);
    assert_eq!(accepted["changed"], false);
    let absent = report(json!([{"name":"SECOND_CANARY"}]), false);
    assert_eq!(absent["missingPositions"], json!([1, 2]));
    assert_eq!(absent["matchedNames"], 1);
    assert_eq!(
        report(json!([]), false)["missingPositions"],
        json!([1, 2, 3])
    );
    p.refuses(&["target", "prod", "github", "example/demo"]);
    p.refuses(&["target", "dev", "github", "example/other"]);
    c["backend"] = json!("bitwarden");
    p.configure(&c);
    p.refuses(&plan);
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
}

#[test]
fn worker_target_preserves_case_and_array_positions_for_both_backends() {
    let p = Project::new();
    for backend in ["bitwarden", "1password"] {
        let mut c = sample();
        c["backend"] = json!(backend);
        c["targets"] = json!({"cloudflare":{"demo-worker":["KEY_NAME","A_CANARY"]}});
        p.configure(&c);
        let args = ["audit", "dev", "cloudflare", "demo-worker"];
        let rows=br#"[{"type":"secret_text","name":"KEY_NAME"},{"type":"secret_text","name":"A_CANARY"}]"#;
        let result: Value = serde_json::from_slice(&p.run(&args, rows, true).stdout).unwrap();
        assert_eq!(result["backend"], backend);
        assert_eq!(result["matchedNames"], 2);
        let wrong=br#"[{"type":"secret_text","name":"key_name"},{"type":"secret_text","name":"A_CANARY"}]"#;
        let result: Value = serde_json::from_slice(&p.run(&args, wrong, false).stdout).unwrap();
        assert_eq!(result["missingPositions"], json!([1]));
        assert_eq!(result["additionalNames"], 1);
        for malformed in [
            r#"[{"name":"KEY_NAME"}]"#,
            r#"[{"name":"KEY_NAME","type":"plain_text"}]"#,
            r#"[{"name":"KEY_NAME","type":"secret_text","text":"CANARY"}]"#,
        ] {
            assert!(p.run(&args, malformed.as_bytes(), false).stdout.is_empty());
        }
    }
}

#[test]
fn target_refuses_unknown_sources_duplicate_names_and_wrong_cli_shapes() {
    let p = Project::new();
    let mut c = sample();
    let plan = ["target", "dev", "github", "example/demo"];
    for mapping in [
        json!([]),
        json!({}),
        json!(["KEY_NAME", "KEY_NAME"]),
        json!(["MISSING"]),
        json!({"KEY_NAME":"UNKNOWN"}),
        json!({"GITHUB_TOKEN":"KEY_NAME"}),
        json!({"x":"KEY_NAME","X":"A_CANARY"}),
        json!({"X":"op://Other/Sample Test API/sample-app-dev/KEY_NAME"}),
        json!({"X":"op://Demo Vault/Other/sample-app-dev/KEY_NAME"}),
        json!({"X":"op://Demo Vault/Sample Test API/sample-app-dev/UNKNOWN"}),
        json!(["op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME"]),
    ] {
        c["targets"]["github"]["example/demo"] = mapping;
        p.configure(&c);
        p.refuses(&plan);
    }
    c["targets"]["github"] = json!({"example/demo":["KEY_NAME"],"EXAMPLE/DEMO":["KEY_NAME"]});
    p.configure(&c);
    p.refuses(&plan);
    c["targets"]["github"] = json!({"example/demo":["KEY_NAME"]});
    p.configure(&c);
    for input in [
        r#"[{"name":"KEY_NAME","value":"CANARY"}]"#,
        r#"[{"name":"KEY_NAME","name":"CANARY"}]"#,
        r#"[{"name":"key_NAME"},{"name":"KEY_NAME"}]"#,
        r#"{"name":"KEY_NAME"}"#,
        r#"[{"type":"secret_text","name":"KEY_NAME"}]"#,
        r#"[{"name":"KEY_NAME"}][]"#,
        "",
        "CANARY",
        "null",
    ] {
        assert!(
            p.run(
                &["audit", "dev", "github", "example/demo"],
                input.as_bytes(),
                false
            )
            .stdout
            .is_empty()
        );
    }
    p.refuses(&["target", "dev", "github", "-user/demo"]);
    p.refuses(&["audit", "dev", "github", "example/demo", "CANARY"]);
    p.refuses(&["target", "dev", "other", "example/demo"]);
}

#[test]
fn inventory_matches_exact_shipkey_scope_and_refuses_ambiguous_items() {
    let p = Project::new();
    let args = ["inventory", "dev"];
    let mut config = sample();
    for (backend, title) in [
        ("1password", "Sample Test API"),
        ("bitwarden", "Sample (Test) [API]"),
    ] {
        config["backend"] = json!(backend);
        p.configure(&config);
        let row = |item: &str, field: &str| json!({"vault":"Demo Vault","provider":item,"project":"sample-app","env":"dev","field":field});
        let a = row(title, "A_CANARY");
        let b = row(title, "KEY_NAME");
        let run = |rows: Value, ok: bool| -> Value {
            serde_json::from_slice(&p.run(&args, &serde_json::to_vec(&rows).unwrap(), ok).stdout)
                .unwrap()
        };
        assert_eq!(
            run(json!([b, row(title, "OTHER"), a]), true),
            json!({"backend":backend,"matchedFields":2,"requiredFields":2,
            "vaultNameCompared":true,"sourceVerified":false,"valuesVerified":false,"changed":false,"missingPositions":[],"ambiguousPositions":[],"wrongItemPositions":[],"additionalEntries":1})
        );
        let report = run(json!([row("Wrong", "KEY_NAME")]), false);
        assert_eq!(report["missingPositions"], json!([1]));
        assert_eq!(report["wrongItemPositions"], json!([2]));
        assert_eq!(
            run(json!([a, row("Other", "A_CANARY"), b]), false)["ambiguousPositions"],
            json!([1])
        );
        assert_eq!(run(json!([]), false)["missingPositions"], json!([1, 2]));
        for prop in ["vault", "env", "project", "value", "unknown"] {
            let mut bad = a.clone();
            bad[prop] = json!("CANARY");
            assert!(
                p.run(&args, &serde_json::to_vec(&[&b, &bad]).unwrap(), false)
                    .stdout
                    .is_empty()
            );
        }
        for invalid in [
            json!([a, a]),
            json!([row("CANARY/illegal", "KEY_NAME")]),
            json!([{"ref":a,"value":"CANARY"}]),
            json!([null]),
            json!([row(title, "op://CANARY")]),
        ] {
            assert!(
                p.run(&args, &serde_json::to_vec(&invalid).unwrap(), false)
                    .stdout
                    .is_empty()
            );
        }
    }
    for input in [br#"[{"vault":"CANARY","vault":"Demo Vault","provider":"item","project":"sample-app","env":"dev","field":"KEY_NAME"}]"#.as_slice(), &vec![b' ';131073],b""] {
        assert!(p.run(&args,input,false).stdout.is_empty());
    }
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
}

#[test]
fn inspect_reports_only_positions_and_flags_cross_environment_references() {
    let p = Project::new();
    p.configure(&sample());
    let path = p.0.join(".env.dev.local");
    let args = ["inspect", "dev", ".env.dev.local"];
    let data = "# Test\r\nexport KEY_NAME='op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME' # comment\r\nA_CANARY=\"op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY\"\r\n";
    fs::write(&path, data).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        p.check(&args),
        json!({"backend":"1password","matchedReferences":2,"absentPositions":[],"changed":false,"valuesVerified":false,"vaultAccessed":false,"lines":[{"line":2,"state":"reference"},{"line":3,"state":"reference"}]})
    );
    p.refuses(&["inspect", "prod", ".env.dev.local"]);
    for (from, to) in [
        ("sample-app-dev", "sample-app-prod"),
        ("Demo Vault", "Other"),
        ("Sample Test API", "Other"),
        ("/A_CANARY", "/KEY_NAME"),
    ] {
        fs::write(&path, data.replace(from, to)).unwrap();
        let r: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
        assert_eq!(r["lines"][1]["state"], "wrongReference");
    }
    let raw = "A_CANARY='CANARY\nCANARY'\nUNRELATED=CANARY\n";
    fs::write(&path, raw).unwrap();
    let report: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
    assert_eq!(report["absentPositions"], json!([2]));
    assert_eq!(
        report["lines"],
        json!([{"line":1,"state":"literal"},{"line":3,"state":"unconfigured"}])
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    fs::write(&path, "A_CANARY=\n").unwrap();
    let report: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
    assert_eq!(report["lines"][0]["state"], "empty");
    fs::write(&path, format!("{data}KEY_NAME=\n")).unwrap();
    p.refuses(&args);
    fs::write(&path, data).unwrap();
    let mut bw = sample();
    bw["backend"] = json!("bitwarden");
    p.configure(&bw);
    let report: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
    assert_eq!(report["matchedReferences"], 0);
    assert_eq!(report["lines"][0]["state"], "wrongReference");
}

#[test]
fn selection_limits_both_backends_to_reviewed_blank_template_and_preserves_originals() {
    let p = Project::new();
    let mut config = sample();
    let input = p.0.join(".dev.vars.dev.example");
    let template = "# CANARY\nexport KEY_NAME=''\n";
    let create = ["select", "dev", ".dev.vars.dev.example"];
    let verify = ["select-check", "dev", ".dev.vars.dev.example"];
    for (backend, suffix) in [("1password", "refs"), ("bitwarden", "fields.json")] {
        config["backend"] = json!(backend);
        p.configure(&config);
        fs::write(&input, template).unwrap();
        fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
        let dest = p.0.join(format!(".devkey-dev.selected.{suffix}"));
        let full = p.0.join(format!(".devkey-dev.{suffix}"));
        fs::write(&full, "CANARY").unwrap();
        assert_eq!(
            p.check(&create),
            json!({"backend":backend,"selected":1,"omitted":1,"items":1,"created":true,"checked":false,"vaultAccessed":false})
        );
        assert_eq!(p.check(&verify)["checked"], true);
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let data = fs::read_to_string(&dest).unwrap();
        assert!(!data.contains("CANARY"));
        if backend == "1password" {
            assert_eq!(
                data,
                "KEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"\n"
            );
        } else {
            let rows: Value = serde_json::from_str(&data).unwrap();
            assert_eq!(
                rows["fields"],
                json!([{"item":"Sample (Test) [API]","field":"KEY_NAME","customField":"sample-app-dev.KEY_NAME"}])
            );
        }
        p.refuses(&create);
        assert_eq!(fs::read_to_string(&input).unwrap(), template);
        fs::write(&input, "A_CANARY=\n").unwrap();
        p.refuses(&verify);
        p.refuses(&create);
        assert_eq!(fs::read_to_string(&dest).unwrap(), data);
        assert_eq!(fs::read_to_string(&full).unwrap(), "CANARY");
        fs::write(&input, template).unwrap();
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o644)).unwrap();
        p.refuses(&verify);
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&dest, "CANARY").unwrap();
        p.refuses(&verify);
    }
}

#[test]
fn selection_refuses_unreviewed_fields_values_and_links() {
    let p = Project::new();
    p.configure(&sample());
    let args = ["select", "dev", ".env.example"];
    let file = p.0.join(".env.example");
    let output = p.0.join(".devkey-dev.selected.refs");
    for invalid in [
        "",
        "KEY_NAME=CANARY",
        "KEY_NAME=op://demo/a/b",
        "UNKNOWN=",
        "KEY_NAME=\nKEY_NAME=\n",
        "KEY_NAME='CANARY\nSECRET='",
    ] {
        fs::write(&file, invalid).unwrap();
        p.refuses(&args);
        assert!(!output.exists());
    }
    fs::write(&file, "KEY_NAME=\n").unwrap();
    for bad in [
        ".env.prod.example",
        ".env",
        "../.env.example",
        ".env.dev.template.extra",
    ] {
        p.refuses(&["select", "dev", bad]);
    }
    symlink(&file, p.0.join(".env.template")).unwrap();
    p.refuses(&["select", "dev", ".env.template"]);
    symlink(&file, &output).unwrap();
    p.refuses(&args);
    p.refuses(&["select-check", "dev", ".env.example"]);
    assert!(output.is_symlink());
    assert_eq!(fs::read_to_string(&file).unwrap(), "KEY_NAME=\n");
}

#[test]
fn shipkey_list_requires_complete_groups_scope_and_explicit_text_mode() {
    let p = Project::new();
    p.configure(&sample());
    let args = ["inventory", "dev", "--shipkey-list"];
    let text =
        "Found 2 keys:\n\n  Sample Test API (sample-app.dev)\n    · A_CANARY\n    · KEY_NAME\n";
    let report: Value =
        serde_json::from_slice(&p.run(&args, text.as_bytes(), true).stdout).unwrap();
    assert_eq!(report["matchedFields"], 2);
    for field in [
        "sourceVerified",
        "valuesVerified",
        "vaultNameCompared",
        "changed",
    ] {
        assert_eq!(report[field], false);
    }
    assert!(p.run(&args[..2], text.as_bytes(), false).stdout.is_empty());
    let empty = p.run(&args, b"No keys found for sample-app.dev.\n", false);
    assert_eq!(
        serde_json::from_slice::<Value>(&empty.stdout).unwrap()["missingPositions"],
        json!([1, 2])
    );
    let grouped = text.replace(
        "    · KEY_NAME",
        "  Another (sample-app.dev)\n    · KEY_NAME",
    );
    let wrong = p.run(&args, grouped.as_bytes(), false);
    assert_eq!(
        serde_json::from_slice::<Value>(&wrong.stdout).unwrap()["wrongItemPositions"],
        json!([2])
    );
    for bad in [
        text.trim_end().to_owned(),
        text.replace("2 keys", "1 keys"),
        text.replace("2 keys", "3 keys"),
        text.replace(".dev)", ".prod)"),
        text.replace("sample-app.", "other."),
        text.replace("KEY_NAME", "KEY_NAME=CANARY"),
        text.replace("KEY_NAME", "A_CANARY"),
        text.replace("  Sample Test API (sample-app.dev)\n", ""),
        grouped.replace("Another", "Sample Test API"),
        format!("{text}  Extra (sample-app.dev)\n"),
        format!("{text}\n"),
        "No keys found for sample-app.prod.\n".to_owned(),
        "[]".to_owned(),
        text.replace("    · ", "    - "),
    ] {
        assert!(p.run(&args, bad.as_bytes(), false).stdout.is_empty());
    }
}

fn rotation_config() -> Value {
    let mut config = sample();
    config["rotation"] = json!({"KEY_NAME":{"rotator":"manual","options":{"guide_url":"https://example.invalid/CANARY"}}});
    config["targets"] = json!({
       "github":{"owner/a":["A_CANARY"],"owner/b":{"ALIAS":"KEY_NAME","B":"A_CANARY","COPY":"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME"}},
       "cloudflare":{"test-worker":["A_CANARY","KEY_NAME"]}
    });
    config
}
const ROTATION: &str = ".devkey-rotation.json";
const GITHUB: &[u8] = br#"[{"name":"alias"},{"name":"COPY"}]"#;
const WORKER: &[u8] = br#"[{"name":"KEY_NAME","type":"secret_text"}]"#;
impl Project {
    fn rotate(&self, extra: &[&str], input: &[u8], ok: bool) -> Value {
        let mut args = vec!["rotation", "dev", "KEY_NAME"];
        args.extend_from_slice(extra);
        let out = self.run(&args, input, ok);
        if !ok {
            assert!(out.stdout.is_empty());
            return Value::Null;
        }
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["operatorReported"], true);
        assert_eq!(report["remoteChangedByDevKey"], false);
        assert_eq!(report["valuesVerified"], false);
        report
    }
}

#[test]
fn rotation_alias_layout_counts_names_and_rejects_unsupported_automatic_links() {
    let p = Project::new();
    let mut config = rotation_config();
    for (count, supported) in [(3, true), (2, true), (1, true), (8, true), (9, false)] {
        if count != 3 {
            let mut mapping = json!({});
            for n in 1..=count {
                mapping[format!("SLOT_{n}")] = json!("KEY_NAME");
            }
            config["targets"] = json!({"github":{"owner/demo":mapping}});
        }
        p.configure(&config);
        let plan = p.rotate(&[], b"", true);
        assert_eq!(
            plan["syncLayout"],
            json!({"positions":count,"supported":supported})
        );
    }
    for (count, supported) in [(1, true), (2, true), (8, true), (9, false)] {
        let mut mapping = json!({});
        for n in 1..=count {
            mapping[format!("CF_{n}")] = json!("KEY_NAME");
        }
        config["targets"] = json!({"cloudflare":{"demo":mapping}});
        p.configure(&config);
        let plan = p.rotate(&[], b"", true);
        assert_eq!(
            plan["syncLayout"],
            json!({"positions":count,"supported":supported})
        );
        assert_eq!(plan["targets"].as_array().unwrap().len(), 1);
    }
    config["targets"] = json!({"cloudflare":{"demo":{"FIRST":"KEY_NAME","first":"KEY_NAME"}}});
    p.configure(&config);
    assert_eq!(
        p.rotate(&[], b"", true)["syncLayout"],
        json!({"positions":2,"supported":false})
    );
    assert!(!p.0.join(ROTATION).exists());
}

#[test]
fn rotation_resumes_partial_alias_updates_and_requires_test_before_retirement() {
    let p = Project::new();
    let config = rotation_config();
    p.configure(&config);
    let path = p.0.join(ROTATION);
    let plan = p.rotate(&[], b"", true);
    assert_eq!(
        plan["targets"],
        json!([
            {"kind":"github","step":"target-1","destinationPosition":2,"namePositions":[1,3],"recorded":false},
            {"kind":"cloudflare","step":"target-2","destinationPosition":1,"namePositions":[2],"recorded":false}
        ])
    );
    assert!(!path.exists());
    let start = p.rotate(&["start"], b"", true);
    assert_eq!(start["next"], json!(["saved"]));
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
        0o600
    );
    let id = start["run"].as_str().unwrap();
    let record = |step: &str, bytes: &[u8], ok| p.rotate(&["record", id, step], bytes, ok);
    p.rotate(&["start"], b"", false);
    p.rotate(&["record", "wrong", "saved"], b"", false);
    record("target-1", GITHUB, false);
    assert_eq!(
        record("saved", b"", true)["next"],
        json!(["target-1", "target-2"])
    );
    record("saved", b"", false);
    record("retired", b"", false);
    record(
        "target-2",
        br#"[{"name":"key_name","type":"secret_text"}]"#,
        false,
    );
    record("target-2", GITHUB, false);
    let partial = record("target-2", WORKER, true);
    assert_eq!(partial["next"], json!(["target-1"]));
    let saved = fs::read_to_string(&path).unwrap();
    for invalid in [
        "CANARY",
        "KEY_NAME",
        "op://",
        "alias",
        "test-worker",
        "Demo Vault",
        "example.invalid",
        "owner/",
    ] {
        assert!(!saved.contains(invalid));
    }
    record("target-1", br#"[{"name":"ALIAS"}]"#, false);
    record(
        "target-1",
        br#"[{"name":"ALIAS","value":"CANARY"},{"name":"COPY"}]"#,
        false,
    );
    record("tested", b"", false);
    record("target-2", WORKER, false);
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    assert_eq!(p.rotate(&[], b"", true), partial);
    assert_eq!(record("target-1", GITHUB, true)["next"], json!(["tested"]));
    record("retired", b"", false);
    assert_eq!(record("tested", b"", true)["next"], json!(["retired"]));
    assert_eq!(record("retired", b"", true)["checklistComplete"], true);
    record("retired", b"", false);
    p.rotate(&["start"], b"", false);
    assert_eq!(
        fs::read(p.0.join("shipkey.json")).unwrap(),
        serde_json::to_vec(&config).unwrap()
    );
}

#[test]
fn rotation_cloudflare_distinguishes_immediate_invalidation_and_manual_override() {
    let p = Project::new();
    let mut c = sample();
    c["backend"] = json!("bitwarden");
    c["targets"] = json!({});
    c["rotation"] = json!({"KEY_NAME":{"rotator":"cloudflare","admin_field":"A_CANARY","options":{"account_id":"a".repeat(32)}}});
    p.configure(&c);
    let manual = p.rotate(&["--manual"], b"", true);
    assert_eq!(manual["oldValueInvalidatedOnRoll"], false);
    let start = p.rotate(&["start"], b"", true);
    assert_eq!(start["next"], json!(["rolled-and-saved"]));
    for flag in ["accountScope", "adminField", "oldValueInvalidatedOnRoll"] {
        assert_eq!(start[flag], true);
    }
    let id = start["run"].as_str().unwrap();
    p.rotate(&["--manual"], b"", false);
    p.rotate(&["record", id, "saved"], b"", false);
    let result = p.rotate(&["record", id, "rolled-and-saved"], b"", true);
    assert_eq!(result["next"], json!(["tested"]));
    assert_eq!(
        p.rotate(&["record", id, "tested"], b"", true)["next"],
        json!([])
    );
    p.rotate(&["record", id, "retired"], b"", false);
}

#[test]
fn rotation_rejects_mixed_scopes_unsafe_journals_and_configuration_drift() {
    let p = Project::new();
    let c = rotation_config();
    let path = p.0.join(ROTATION);
    for spec in [
        json!({"rotator":"manual","options":{"guide_url":"file:///CANARY"}}),
        json!({"rotator":"cloudflare","options":{"admin_token":"CANARY"}}),
        json!({"rotator":"cloudflare","options":{"account_id":"CANARY"}}),
        json!({"rotator":"cloudflare","admin_field":"KEY_NAME"}),
        json!({"rotator":"cloudflare","admin_field":"UNKNOWN"}),
        json!({"rotator":"CANARY"}),
    ] {
        let mut bad = c.clone();
        bad["rotation"]["KEY_NAME"] = spec;
        p.configure(&bad);
        p.rotate(&["start"], b"", false);
    }
    for targets in [
        json!({"unknown":{"demo":["KEY_NAME"]}}),
        json!({"github":{"owner/demo":{"KEY_NAME":"WRONG"}}}),
        json!({"github":{"owner/demo":{"KEY_NAME":"op://Demo Vault/Sample Test API/sample-app-prod/KEY_NAME"}}}),
        json!({"github":{"owner/demo":{"KEY_NAME":"op://Demo Vault/Other/sample-app-dev/KEY_NAME"}}}),
        json!({"github":{"owner/demo":["KEY_NAME"],"Owner/Demo":["A_CANARY"]}}),
    ] {
        let mut bad = c.clone();
        bad["targets"] = targets;
        p.configure(&bad);
        p.rotate(&["start"], b"", false);
    }
    assert!(!path.exists());
    p.configure(&c);
    symlink("absent", &path).unwrap();
    p.rotate(&["start"], b"", false);
    assert!(path.is_symlink());
    fs::remove_file(&path).unwrap();
    let start = p.rotate(&["start"], b"", true);
    let before = fs::read(&path).unwrap();
    let other = Project::new();
    other.configure(&c);
    fs::copy(&path, other.0.join(ROTATION)).unwrap();
    other.rotate(&[], b"", false);
    p.refuses(&["rotation", "dev", "A_CANARY", "--manual"]);
    let mut drift = c.clone();
    drift["targets"]["cloudflare"] = json!({});
    p.configure(&drift);
    p.rotate(
        &["record", start["run"].as_str().unwrap(), "saved"],
        b"",
        false,
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    p.configure(&c);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    p.rotate(&[], b"", false);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut j: Value = serde_json::from_slice(&before).unwrap();
    j["journal"]["steps"] = json!(["retired"]);
    fs::write(&path, serde_json::to_vec(&j).unwrap()).unwrap();
    p.rotate(&[], b"", false);
    p.rotate(&["start"], b"", false);
}

#[test]
fn rotation_archives_only_completed_receipts_and_never_replays_an_old_run() {
    let p = Project::new();
    let mut c = sample();
    c["targets"] = json!({});
    p.configure(&c);
    p.rotate(&[], b"", false);
    let start = p.rotate(&["--manual", "start"], b"", true);
    let id = start["run"].as_str().unwrap();
    let archive = ["--manual", "archive", id];
    let record = |step| p.rotate(&["--manual", "record", id, step], b"", true);
    p.rotate(&archive, b"", false);
    record("saved");
    record("tested");
    p.rotate(&archive, b"", false);
    record("retired");
    let data = fs::read(p.0.join(ROTATION)).unwrap();
    let path = p.0.join(format!(".devkey-rotation-{id}.json"));
    fs::write(&path, "CANARY").unwrap();
    p.rotate(&archive, b"", false);
    assert_eq!(fs::read_to_string(&path).unwrap(), "CANARY");
    assert_eq!(fs::read(p.0.join(ROTATION)).unwrap(), data);
    fs::remove_file(&path).unwrap();
    assert_eq!(p.rotate(&archive, b"", true)["archived"], true);
    assert!(!p.0.join(ROTATION).exists());
    assert_eq!(fs::read(path).unwrap(), data);
    let new = p.rotate(&["--manual", "start"], b"", true);
    assert_ne!(new["run"], id);
    p.rotate(&["--manual", "record", id, "saved"], b"", false);
    p.rotate(&archive, b"", false);
    assert_eq!(p.rotate(&["--manual"], b"", true), new);
}

#[test]
fn rotation_concurrent_progress_never_accepts_the_same_receipt_twice() {
    let p = Project::new();
    p.configure(&rotation_config());
    let start = p.rotate(&["start"], b"", true);
    let id = start["run"].as_str().unwrap();
    let launch = || {
        Command::new(
            std::env::var_os("DEVKEY_TEST_HELPER")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into()),
        )
        .env_clear()
        .current_dir(&p.0)
        .args([
            "vault", "rotation", "dev", "KEY_NAME", "record", id, "saved",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
    };
    let lock = fs::File::open(&p.0).unwrap();
    lock.try_lock().unwrap();
    assert!(!launch().wait().unwrap().success());
    drop(lock);
    let children = (0..6).map(|_| launch()).collect::<Vec<_>>();
    let mut successes = 0;
    for child in children {
        let output = child.wait_with_output().unwrap();
        if output.status.success() {
            successes += 1;
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap()["recorded"],
                json!(["saved"])
            );
        } else {
            assert!(output.stdout.is_empty())
        }
    }
    assert_eq!(successes, 1);
    assert_eq!(p.rotate(&[], b"", true)["recorded"], json!(["saved"]));
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 2);
}

#[test]
fn op_commands_refuse_noninteractive_input_and_do_not_touch_the_project() {
    let p = Project::new();
    p.configure(&sample());
    let config = fs::read(p.0.join("shipkey.json")).unwrap();
    for mode in ["op-check", "op-create"] {
        let output = p.run(
            &[
                mode,
                "dev",
                "KEY_NAME",
                "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "bbbbbbbbbbbbbbbbbbbbbbbbbb",
            ],
            b"CANARY",
            false,
        );
        assert!(
            output.stdout.is_empty()
                && String::from_utf8_lossy(&output.stderr).contains("terminal")
        );
    }
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    assert_eq!(fs::read(p.0.join("shipkey.json")).unwrap(), config);
}

#[test]
fn sync_run_rejects_noninteractive_workflows_without_writing_records() {
    let p = Project::new();
    p.configure(&sample());
    let config = fs::read(p.0.join("shipkey.json")).unwrap();
    for args in [
        vec!["sync-run", "start", "dev", "KEY_NAME"],
        vec!["sync-run", "start", "--single", "dev", "KEY_NAME"],
        vec!["sync-github", "--record", "create", "dev", "KEY_NAME"],
        vec!["sync-worker", "--record", "replace", "dev", "KEY_NAME"],
        vec!["sync-run", "send", "id", "1", "--single", "dev", "KEY_NAME"],
        vec!["sync-run", "send", "id", "1"],
        vec!["sync-run", "start-rotation", "rotation", "dev", "KEY_NAME"],
        vec![
            "sync-run",
            "record-rotation",
            "rotation",
            "id",
            "dev",
            "KEY_NAME",
        ],
        vec!["sync-run", "history"],
        vec!["sync-run", "status"],
        vec!["sync-run", "status", "id"],
        vec!["sync-run", "review", "id", "dev", "KEY_NAME"],
        vec!["sync-run", "archive", "id"],
        vec!["sync-run", "abandon", "id"],
    ] {
        let output = p.run(&args, b"CANARY", false);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.stdout.is_empty() && error.contains("terminal") && !error.contains("CANARY")
        );
        assert_eq!(fs::read(p.0.join("shipkey.json")).unwrap(), config);
        assert!(!p.0.join(".devkey-sync.json").exists());
        assert!(!p.0.join(ROTATION).exists());
    }
}

#[test]
fn worker_sync_rejects_noninteractive_checks_and_writes() {
    let p = Project::new();
    p.configure(&sample());
    let config = fs::read(p.0.join("shipkey.json")).unwrap();
    for action in ["check", "create", "replace"] {
        let output = p.run(
            &[
                "sync-worker",
                action,
                "dev",
                "demo-worker",
                &"a".repeat(32),
                &"b".repeat(32),
                "ALIAS",
                "KEY_NAME",
                "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "cccccccccccccccccccccccccc",
                "dddddddddddddddddddddddddd",
            ],
            b"CANARY",
            false,
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.stdout.is_empty() && error.contains("terminal") && !error.contains("CANARY")
        );
    }
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    assert_eq!(fs::read(p.0.join("shipkey.json")).unwrap(), config);
}

#[test]
fn github_sync_rejects_noninteractive_checks_and_writes() {
    let p = Project::new();
    p.configure(&sample());
    let config = fs::read(p.0.join("shipkey.json")).unwrap();
    for action in ["check", "create", "replace"] {
        let output = p.run(
            &[
                "sync-github",
                action,
                "dev",
                "owner/repository",
                "42",
                "ALIAS",
                "KEY_NAME",
                "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "cccccccccccccccccccccccccc",
                "dddddddddddddddddddddddddd",
                &"0".repeat(64),
            ],
            b"CANARY",
            false,
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.stdout.is_empty() && error.contains("terminal") && !error.contains("CANARY")
        );
    }
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    assert_eq!(fs::read(p.0.join("shipkey.json")).unwrap(), config);
}

#[test]
fn op_replace_refuses_noninteractive_input_without_reading_a_value() {
    let p = Project::new();
    p.configure(&sample());
    let config = fs::read(p.0.join("shipkey.json")).unwrap();
    let output = p.run(
        &[
            "op-replace",
            "dev",
            "KEY_NAME",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "cccccccccccccccccccccccccc",
            "dddddddddddddddddddddddddd",
        ],
        b"CANARY",
        false,
    );
    assert!(
        output.stdout.is_empty() && String::from_utf8_lossy(&output.stderr).contains("terminal")
    );
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    assert_eq!(fs::read(p.0.join("shipkey.json")).unwrap(), config);
}

impl Project {
    fn private_source(&self, name: &str, source: &str) {
        let path = self.0.join(name);
        fs::write(&path, source).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn blocked_push(&self, args: &[&str]) -> Value {
        let output = self.run(args, b"", false);
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["ready"], false);
        assert_eq!(value["created"], false);
        value
    }
}

#[test]
fn push_plan_prioritizes_environment_files_and_never_opens_excluded_sources() {
    let p = Project::new();
    p.configure(&sample());
    p.private_source(".env", "KEY_NAME=CANARY-OLD\nA_CANARY=CANARY-SECOND\n");
    p.private_source(".dev.vars.development.local","# CANARY\nexport KEY_NAME='op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME'\r\nA_CANARY=\r\n");
    symlink("missing", p.0.join(".env.production.local")).unwrap();
    let report = p.check(&[
        "push-plan",
        "dev",
        ".env",
        ".dev.vars.development.local",
        ".env.production.local",
        ".env.example",
        ".dev.vars.prod",
    ]);
    assert_eq!(report["selected"], 2);
    assert_eq!(report["otherEnvironmentFiles"], json!([3, 5]));
    assert_eq!(report["templateFiles"], json!([4]));
    assert_eq!(report["literalSources"], json!([{"file":1,"line":2}]));
    assert_eq!(report["referenceSources"], json!([{"file":2,"line":2}]));
    assert_eq!(report["shadowed"], json!([{"file":1,"line":1}]));
    assert_eq!(report["empty"], json!([{"file":2,"line":3}]));
    assert_eq!(report["vaultAccessed"], false);
    assert_eq!(report["created"], false);
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 4);
    p.refuses(&["push-plan", "prod", ".env.production.local"]);
    let reverse = p.check(&["push-plan", "dev", ".dev.vars.development.local", ".env"]);
    assert_eq!(reverse["referenceSources"], json!([{"file":1,"line":2}]));
    assert_eq!(reverse["literalSources"], json!([{"file":2,"line":2}]));
}

#[test]
fn push_conflicting_values_references_and_unconfigured_rows_block_staging() {
    let p = Project::new();
    p.configure(&sample());
    p.private_source(".env", "KEY_NAME=CANARY-OLD\n");
    p.private_source(".dev.vars", "KEY_NAME=CANARY-SECOND\n");
    let report = p.blocked_push(&["push-stage", "dev", ".env", ".dev.vars"]);
    assert_eq!(
        report["conflicts"],
        json!([[{"file":1,"line":1},{"file":2,"line":1}]])
    );
    p.private_source(".env.dev", "KEY_NAME=CANARY-NEW\n");
    let selected = p.check(&["push-plan", "dev", ".env", ".dev.vars", ".env.dev"]);
    assert_eq!(selected["shadowed"].as_array().unwrap().len(), 2);
    p.private_source(
        ".dev.vars.dev",
        "KEY_NAME=op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\n",
    );
    let report = p.blocked_push(&["push-stage", "dev", ".env.dev", ".dev.vars.dev"]);
    assert_eq!(report["conflicts"].as_array().unwrap().len(), 1);
    for bad in [
        "op://bad",
        "op://Demo Vault/Sample Test API/sample-app-prod/KEY_NAME",
        "op://Demo Vault/Other/sample-app-dev/KEY_NAME",
    ] {
        p.private_source(".env", &format!("KEY_NAME={bad}\nUNKNOWN_CANARY=bad\n"));
        let r = p.blocked_push(&["push-stage", "dev", ".env", ".env.dev"]);
        assert_eq!(r["invalidReferences"], json!([{"file":1,"line":1}]));
        assert_eq!(r["unconfigured"], json!([{"file":1,"line":2}]));
    }
    p.blocked_push(&["push-stage", "dev", ".env.production", ".env.template"]);
    assert!(!p.0.join(".devkey-dev.push.refs").exists());
}

#[test]
fn push_stages_private_mappings_without_literals_comments_or_source_changes() {
    for bw in [false, true] {
        let p = Project::new();
        let mut c = sample();
        if bw {
            c["backend"] = json!("bitwarden");
        }
        p.configure(&c);
        let file = ".env.production.local";
        let data = "# DO_NOT_INCLUDE\nKEY_NAME='CANARY-LINE-ONE\nSECOND'\n";
        p.private_source(file, data);
        p.private_source(".dev.vars.prod", data);
        let args = ["push-stage", "prod", file, ".dev.vars.prod"];
        let r = p.check(&args);
        assert_eq!(r["sameValues"], json!([{"file":1,"line":2}]));
        assert_eq!(r["literalSources"], json!([{"file":2,"line":2}]));
        assert_eq!(r["created"], true);
        assert_eq!(r["valuesVerified"], false);
        assert_eq!(r["sourceFilesWritten"], false);
        let dest = p.0.join(if bw {
            ".devkey-prod.push.fields.json"
        } else {
            ".devkey-prod.push.refs"
        });
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let out = fs::read_to_string(&dest).unwrap();
        for value in ["DO_NOT_INCLUDE", "CANARY", "SECOND"] {
            assert!(!out.contains(value));
        }
        if bw {
            let value: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(
                value["fields"],
                json!([{"field":"KEY_NAME","item":"Sample (Test) [API]","customField":"sample-app-prod.KEY_NAME"}])
            );
        } else {
            assert_eq!(
                out,
                "KEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-prod/KEY_NAME\"\n"
            );
        }
        p.refuses(&args);
        assert_eq!(p.check(&["push-check", "prod", file])["checked"], true);
        assert_eq!(fs::read_to_string(p.0.join(file)).unwrap(), data);
        assert_eq!(
            fs::read_to_string(p.0.join(".dev.vars.prod")).unwrap(),
            data
        );
        p.private_source(file, "KEY_NAME=CANARY-CHANGED\n");
        assert_eq!(
            p.check(&["push-check", "prod", file])["valuesVerified"],
            false
        );
        p.private_source(file, "A_CANARY=CANARY-DIFFERENT\n");
        p.refuses(&["push-check", "prod", file]);
        assert_eq!(fs::read_to_string(&dest).unwrap(), out);
        fs::set_permissions(dest, fs::Permissions::from_mode(0o644)).unwrap();
        p.refuses(&["push-check", "prod", ".dev.vars.prod"]);
    }
}

#[test]
fn push_rejects_unsafe_inputs_ambiguous_files_and_linked_output() {
    let p = Project::new();
    p.configure(&sample());
    let file = p.0.join(".env");
    let dest = p.0.join(".devkey-dev.push.refs");
    for value in [
        "KEY_NAME=1\nKEY_NAME=2",
        "KEY_NAME='CANARY",
        "KEY_NAME=CANARY\0",
    ] {
        p.private_source(".env", value);
        p.refuses(&["push-stage", "dev", ".env"]);
    }
    p.private_source(".env", "KEY_NAME=CANARY\n");
    p.refuses(&["push-plan", "dev", ".env", ".env"]);
    for env in ["local", "development", "production", "example", "template"] {
        p.refuses(&["push-plan", env, ".env"]);
    }
    for bad in [
        "../.env",
        ".env.dev..local",
        ".env.dev.more",
        ".env.local.local",
        "bad",
    ] {
        p.refuses(&["push-plan", "dev", bad]);
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    p.refuses(&["push-stage", "dev", ".env"]);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&file, p.0.join("copy")).unwrap();
    p.refuses(&["push-stage", "dev", ".env"]);
    fs::remove_file(p.0.join("copy")).unwrap();
    symlink(&file, p.0.join(".dev.vars")).unwrap();
    p.refuses(&["push-stage", "dev", ".dev.vars"]);
    assert!(!dest.exists());
    symlink(&file, &dest).unwrap();
    p.refuses(&["push-stage", "dev", ".env"]);
    p.refuses(&["push-check", "dev", ".env"]);
    assert_eq!(fs::read_to_string(file).unwrap(), "KEY_NAME=CANARY\n");
}

#[test]
fn push_aliases_also_work_in_reference_inspection_and_template_selection() {
    let p = Project::new();
    p.configure(&sample());
    p.private_source(".env.production.local.example", "KEY_NAME=\n");
    p.check(&["select", "prod", ".env.production.local.example"]);
    p.refuses(&["select", "dev", ".env.production.local.example"]);
    p.private_source(".dev.vars.development","KEY_NAME=op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\nA_CANARY=op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY\n");
    assert_eq!(
        p.check(&["inspect", "dev", ".dev.vars.development"])["matchedReferences"],
        2
    );
    p.refuses(&["inspect", "prod", ".dev.vars.development"]);
    let mut c = sample();
    c["backend"] = json!("bitwarden");
    p.configure(&c);
    let r = p.blocked_push(&["push-stage", "dev", ".dev.vars.development"]);
    assert_eq!(r["invalidReferences"].as_array().unwrap().len(), 2);
}

#[test]
fn reference_plan_is_private_scope_bound_and_never_invokes_a_vault() {
    let project = Project::new();
    let mut config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]}}});
    project.configure(&config);
    let name = ".env.development.local";
    let data = b"# header\r\nexport KEY_NAME='CANARY_VALUE' # test\r\nOTHER=local";
    let file = project.0.join(name);
    fs::write(&file, data).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let invoke = |env: &str, field: &str, file: &str, ok: bool| {
        let out = project.run(&["reference-plan", env, field, file], b"", ok);
        if ok {
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap(),
                json!({"line":2,"otherLiterals":1,"changed":false,"vaultChecked":false,"sharedFile":false})
            );
        } else {
            assert!(out.stdout.is_empty());
        }
    };
    invoke("dev", "KEY_NAME", name, true);
    for (env, key, path) in [
        ("prod", "KEY_NAME", name),
        ("dev", "unknown", name),
        ("dev", "KEY_NAME", "../.env"),
        ("development", "KEY_NAME", name),
    ] {
        invoke(env, key, path, false);
    }
    for action in ["op-reference", "op-undo-reference"] {
        let out = project.run(
            &[
                action, "dev", "KEY_NAME", name, "invalid", "invalid", "invalid", ".",
            ],
            b"",
            false,
        );
        assert!(
            out.stdout.is_empty()
                && String::from_utf8(out.stderr)
                    .unwrap()
                    .contains("interactive macOS terminal")
        );
    }
    config["backend"] = json!("bitwarden");
    project.configure(&config);
    invoke("dev", "KEY_NAME", name, false);
    assert_eq!(fs::read(&file).unwrap(), data);
    assert_eq!(fs::read_dir(&project.0).unwrap().count(), 2);
}

#[test]
fn multi_field_item_edits_require_a_local_terminal_without_disclosing_input() {
    let p = Project::new();
    p.configure(&json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","PEER"]}}}));
    for action in ["op-add-field", "op-update-field"] {
        for preserve in [false, true] {
            let mut args = vec![
                action,
                "dev",
                "KEY_NAME",
                "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "cccccccccccccccccccccccccc",
                "dddddddddddddddddddddddddd",
            ];
            if preserve {
                args.extend(["--preserve", "staging"]);
            }
            let out = p.run(&args, b"CANARY", false);
            assert!(
                out.stdout.is_empty() && String::from_utf8_lossy(&out.stderr).contains("terminal")
            );
            assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
        }
    }
}

fn status_case() -> (Value, Value) {
    let mut config = sample();
    config["targets"] = json!({
        "github":{"example/two":["KEY_NAME"],"example/one":{
            "SECOND":"A_CANARY","FIRST":"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME",
            "ALT":"KEY_NAME"}},
        "cloudflare":{"worker-canary":["KEY_NAME","A_CANARY"]}
    });
    let fields: Vec<_> = ["KEY_NAME","A_CANARY"].iter().map(|field|
        json!({"vault":"Demo Vault","project":"sample-app","env":"dev","provider":"Sample Test API","field":field})).collect();
    (
        config,
        json!({"vault":"Demo Vault","project":"sample-app","env":"dev","backend":"1password","fields":fields,
        "targets":{"github":{"example/one":[{"name":"second"},{"name":"first"},{"name":"alt"}],"example/two":[{"name":"KEY_NAME"}]},
            "cloudflare":{"worker-canary":[{"name":"KEY_NAME","type":"secret_text"},{"name":"A_CANARY","type":"secret_text"}]}}}),
    )
}

const PROJECT_STATUS: &[&str] = &["project-status", "dev"];

fn project_report(p: &Project, input: &Value, ok: bool) -> Value {
    serde_json::from_slice(
        &p.run(PROJECT_STATUS, &serde_json::to_vec(input).unwrap(), ok)
            .stdout,
    )
    .unwrap()
}

#[test]
fn project_status_follows_aliases_and_attributes_vault_and_destination_gaps_separately() {
    let p = Project::new();
    let (config, mut input) = status_case();
    p.configure(&config);
    let full = project_report(&p, &input, true);
    assert_eq!(full["allRequiredNamesMatched"], true);
    assert_eq!(full["valuesVerified"], false);
    assert_eq!(full["sourceIdentityVerified"], false);
    assert_eq!(full["changed"], false);
    assert_eq!(
        full["destinations"][0]["sourceFieldPositions"],
        json!([2, 2, 1])
    );
    assert_eq!(full["destinations"][1]["destinationPosition"], 2);
    assert_eq!(full["destinations"][2]["target"], "cloudflare");
    input["fields"][0]["provider"] = json!("Different");
    input["targets"]["cloudflare"]["worker-canary"][1]["name"] = json!("a_canary");
    let gaps = project_report(&p, &input, false);
    assert_eq!(gaps["knownGaps"], true);
    assert_eq!(gaps["allListsSupplied"], true);
    assert_eq!(gaps["inventory"]["wrongItemPositions"], json!([2]));
    assert_eq!(
        gaps["destinations"][0]["unmatchedSourcePositions"],
        json!([1, 2])
    );
    assert_eq!(
        gaps["destinations"][1]["unmatchedSourcePositions"],
        json!([1])
    );
    assert_eq!(gaps["destinations"][2]["missingPositions"], json!([2]));
    assert_eq!(gaps["destinations"][2]["additionalNames"], 1);
    let other = status_case().1["fields"][0].clone();
    input["fields"].as_array_mut().unwrap().push(other);
    assert_eq!(
        project_report(&p, &input, false)["inventory"]["ambiguousPositions"],
        json!([2])
    );
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
}

#[test]
fn project_status_distinguishes_unknown_from_empty_on_both_sides() {
    let p = Project::new();
    let (config, mut input) = status_case();
    p.configure(&config);
    input["fields"] = Value::Null;
    input["targets"]["github"]
        .as_object_mut()
        .unwrap()
        .remove("example/one");
    let unknown = project_report(&p, &input, false);
    assert_eq!(unknown["knownGaps"], false);
    assert_eq!(unknown["allListsSupplied"], false);
    assert!(unknown["inventory"].is_null());
    assert!(unknown["destinations"][0]["missingPositions"].is_null());
    assert!(unknown["destinations"][1]["unmatchedSourcePositions"].is_null());
    input["fields"] = json!([]);
    input["targets"]["github"]["example/one"] = json!([]);
    let empty = project_report(&p, &input, false);
    assert_eq!(empty["knownGaps"], true);
    assert_eq!(empty["allListsSupplied"], true);
    assert_eq!(empty["inventory"]["missingPositions"], json!([1, 2]));
    assert_eq!(
        empty["destinations"][0]["missingPositions"],
        json!([1, 2, 3])
    );
}

#[test]
fn project_status_rejects_bad_scope_unexpected_fields_and_ambiguous_names_without_output() {
    let p = Project::new();
    let (mut config, input) = status_case();
    p.configure(&config);
    for (key, value) in [
        ("env", "prod"),
        ("project", "other"),
        ("backend", "bitwarden"),
        ("vault", "wrong"),
        ("value", "CANARY"),
    ] {
        let mut bad = input.clone();
        bad[key] = json!(value);
        assert!(
            p.run(PROJECT_STATUS, bad.to_string().as_bytes(), false)
                .stdout
                .is_empty()
        );
    }
    for (pointer, value) in [
        ("/fields/1/env", json!("prod")),
        ("/fields/0", json!({"value":"CANARY"})),
        (
            "/targets/github/example~1two",
            json!([{"name":"key_name"},{"name":"KEY_NAME"}]),
        ),
        (
            "/targets/cloudflare/worker-canary",
            json!([{"name":"A_CANARY","type":"secret_text","value":"CANARY"}]),
        ),
        ("/targets/github", json!({"example/extra":[]})),
    ] {
        let mut bad = input.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert!(
            p.run(PROJECT_STATUS, bad.to_string().as_bytes(), false)
                .stdout
                .is_empty()
        );
    }
    let duplicate = input.to_string().replacen('{', r#"{"env":"dev","#, 1);
    assert!(
        p.run(PROJECT_STATUS, duplicate.as_bytes(), false)
            .stdout
            .is_empty()
    );
    let large = format!("{input}{}", " ".repeat(128 * 1024));
    assert!(
        p.run(PROJECT_STATUS, large.as_bytes(), false)
            .stdout
            .is_empty()
    );
    config["targets"]["github"]["example/one"]["FIRST"] =
        json!("op://Demo Vault/Sample Test API/sample-app-prod/KEY_NAME");
    p.configure(&config);
    assert!(
        p.run(PROJECT_STATUS, input.to_string().as_bytes(), false)
            .stdout
            .is_empty()
    );
}

#[test]
fn op_list_refuses_pipes_and_unrecognized_options_without_project_changes() {
    let p = Project::new();
    p.configure(&sample());
    let config = fs::read(p.0.join("shipkey.json")).unwrap();
    for flags in [
        vec![],
        vec!["--show-items"],
        vec!["--unknown"],
        vec!["--show-items", "--show-items"],
    ] {
        let mut args = vec![
            "op-list",
            "dev",
            "aaaaaaaaaaaaaaaaaaaaaaaaaa",
            "bbbbbbbbbbbbbbbbbbbbbbbbbb",
        ];
        args.extend(&flags);
        let out = p.run(&args, b"CANARY", false);
        assert!(out.stdout.is_empty());
        let error = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            error.contains("interactive macOS terminal"),
            flags.is_empty() || flags == ["--show-items"]
        );
        assert!(!error.contains("CANARY") && !error.contains("aaaaaaaaaaaaaaaaaaaaaaaaaa"));
    }
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
    assert_eq!(fs::read(p.0.join("shipkey.json")).unwrap(), config);
}

#[test]
fn inventory_all_isolates_projects_and_reports_in_requested_order() {
    let p = Project::new();
    let mut config = sample();
    for (backend, item) in [
        ("1password", "Sample Test API"),
        ("bitwarden", "Sample (Test) [API]"),
    ] {
        config["backend"] = json!(backend);
        p.configure(&config);
        let text = format!(
            "Found 8 keys:\n\n  {item} (sample-app.dev)\n    · KEY_NAME\n    · A_CANARY\n  {item} (sample-app.prod)\n    · KEY_NAME\n  Other (sample-app.prod)\n    · A_CANARY\n    · KEY_NAME\n  {item} (Sample-app.test_2)\n    · KEY_NAME\n    · A_CANARY\n  Other (sample-app.qa)\n    · A_CANARY\n"
        );
        let args = ["inventory-all", "prod", "test_2", "dev", "--shipkey-list"];
        let out = p.run(&args, text.as_bytes(), false);
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["completeEnvironments"], 1);
        assert_eq!(report["ignoredEntries"], 3);
        for k in [
            "vaultNameCompared",
            "changed",
            "sourceVerified",
            "valuesVerified",
        ] {
            assert_eq!(report[k], false);
        }
        let results = &report["environments"];
        assert_eq!(results[0]["wrongItemPositions"], json!([1]));
        assert_eq!(results[0]["ambiguousPositions"], json!([2]));
        assert_eq!(results[1]["missingPositions"], json!([1, 2]));
        assert_eq!(results[2]["matchedFields"], 2);
        for (i, count) in [3, 0, 2].into_iter().enumerate() {
            assert_eq!(results[i]["position"], i + 1);
            assert_eq!(results[i]["observedEntries"], count);
        }
        for name in ["sample-app", "Sample-app", "test_2", item, "Other"] {
            assert!(!report.to_string().contains(name));
        }
        p.run(
            &["inventory-all", "dev", "--shipkey-list"],
            text.as_bytes(),
            true,
        );
        assert!(
            p.run(
                &["inventory", "dev", "--shipkey-list"],
                text.as_bytes(),
                false
            )
            .stdout
            .is_empty()
        );
    }
}

#[test]
fn inventory_all_validates_unselected_rows_and_requires_unambiguous_scope() {
    let p = Project::new();
    let mut config = sample();
    config["project"] = json!("sample.app");
    p.configure(&config);
    let row = |project: &str, field: &str| json!({"vault":"Demo Vault","provider":"Sample Test API","project":project,"env":"dev","field":field});
    let a = row("sample.app", "A_CANARY");
    let b = row("sample.app", "KEY_NAME");
    let foreign = row("sample", "KEY_NAME");
    let data = serde_json::to_vec(&[&a, &b, &foreign]).unwrap();
    let args = ["inventory-all", "dev"];
    let result: Value = serde_json::from_slice(&p.run(&args, &data, true).stdout).unwrap();
    assert_eq!(result["ignoredEntries"], 1);
    assert_eq!(result["vaultNameCompared"], true);
    assert!(p.run(&["inventory", "dev"], &data, false).stdout.is_empty());
    for (key, bad) in [
        ("project", "../CANARY"),
        ("vault", "CANARY"),
        ("env", "app.dev"),
        ("value", "CANARY"),
        ("field", "A=CANARY"),
        ("provider", "[CANARY]"),
    ] {
        let mut invalid = foreign.clone();
        invalid[key] = json!(bad);
        let data = serde_json::to_vec(&[&a, &b, &invalid]).unwrap();
        assert!(p.run(&args, &data, false).stdout.is_empty());
    }
    let dup = serde_json::to_vec(&[&a, &b, &foreign, &foreign]).unwrap();
    assert!(p.run(&args, &dup, false).stdout.is_empty());
    for cmd in ["inventory-all", "inventory"] {
        assert!(p.run(&[cmd,"dev","--shipkey-list"],"Found 2 keys:\n\n  Sample Test API (sample.app.dev)\n    · KEY_NAME\n    · A_CANARY\n".as_bytes(),false).stdout.is_empty());
    }
}

#[test]
fn inventory_all_rejects_truncation_duplicates_and_excessive_input() {
    let p = Project::new();
    p.configure(&sample());
    let args = ["inventory-all", "dev", "--shipkey-list"];
    let empty = p.run(&args, b"No keys found for any project.\n", false);
    let report: Value = serde_json::from_slice(&empty.stdout).unwrap();
    assert_eq!(report["environments"][0]["missingPositions"], json!([1, 2]));
    let text = "Found 3 keys:\n\n  Sample Test API (sample-app.dev)\n    · KEY_NAME\n    · A_CANARY\n  Sample Test API (foreign.dev)\n    · KEY_NAME\n";
    for bad in [
        text.trim_end().to_owned(),
        text.replace("3 keys", "4 keys"),
        text.replace("foreign", "sample-app"),
        text.replace("foreign.dev", "foreign.D"),
        text.replace("KEY_NAME\n", "KEY_NAME=CANARY\n"),
        format!("{text}  Another (foreign.prod)\n"),
        "No keys found for sample-app.dev.\n".to_string(),
        " ".repeat(128 * 1024 + 1),
    ] {
        assert!(p.run(&args, bad.as_bytes(), false).stdout.is_empty());
    }
    for invalid in [
        &["inventory-all"][..],
        &["inventory-all", "--shipkey-list"],
        &["inventory-all", "dev", "dev"],
        &["inventory-all", "Prod"],
        &["inventory-all", "--shipkey-list", "dev"],
    ] {
        assert!(p.run(invalid, b"[]", false).stdout.is_empty());
    }
    let mut envs = vec![
        "inventory-all",
        "a",
        "b",
        "c",
        "d",
        "e",
        "f",
        "g",
        "h",
        "i",
        "j",
        "k",
        "l",
        "m",
        "n",
        "o",
        "p",
    ];
    let report: Value = serde_json::from_slice(&p.run(&envs, b"[]", false).stdout).unwrap();
    assert_eq!(report["environments"].as_array().unwrap().len(), 16);
    envs.push("q");
    assert!(p.run(&envs, b"[]", false).stdout.is_empty());
    for n in [1024, 1025] {
        let mut list = format!("Found {n} keys:\n\n  Other (foreign.dev)\n");
        for i in 0..n {
            list.push_str(&format!("    · EXTRA_{i}\n"));
        }
        let out = p.run(&args, list.as_bytes(), false);
        assert_eq!(out.stdout.is_empty(), n > 1024);
    }
}

#[test]
fn pull_refs_pins_shipkey_target_and_writes_only_complete_private_references() {
    for marker in [
        None,
        Some("wrangler.toml"),
        Some("wrangler.jsonc"),
        Some("wrangler.json"),
    ] {
        let p = Project::new();
        p.configure(&sample());
        if let Some(file) = marker {
            fs::write(p.0.join(file), "CANARY").unwrap();
        }
        for (env, normal, worker) in [
            ("dev", ".env.development.local", ".dev.vars"),
            ("prod", ".env.production.local", ".dev.vars.production"),
            ("test_2", ".env.test_2.local", ".dev.vars.test_2"),
        ] {
            let target = if marker.is_some() { worker } else { normal };
            let input = format!(
                "Found 2 keys:\n\n  Sample Test API (sample-app.{env})\n    · KEY_NAME\n    · A_CANARY\n"
            );
            let run = |args: &[&str], ok| -> Value {
                serde_json::from_slice(&p.run(args, input.as_bytes(), ok).stdout).unwrap()
            };
            let dest = p.0.join(target);
            let plan = run(&["pull-plan", env, "--shipkey-list"], true);
            assert_eq!(plan["target"], target);
            assert_eq!(plan["ready"], true);
            assert_eq!(plan["inventory"]["vaultNameCompared"], false);
            assert!(!dest.exists());
            let create = ["pull-refs", env, target, "--shipkey-list"];
            let check = ["pull-check", env, target, "--shipkey-list"];
            assert_eq!(run(&check, false)["checked"], false);
            assert_eq!(run(&create, true)["created"], true);
            assert_eq!(run(&check, true)["checked"], true);
            assert_eq!(run(&create, false)["created"], false);
            assert_eq!(
                fs::metadata(&dest).unwrap().permissions().mode() & 0o7777,
                0o600
            );
            assert_eq!(p.check(&["inspect", env, target])["matchedReferences"], 2);
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(run(&check, false)["ready"], false);
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o600)).unwrap();
            fs::write(&dest, "CANARY=local\n").unwrap();
            assert_eq!(run(&check, false)["checked"], false);
            assert_eq!(run(&create, false)["created"], false);
            assert_eq!(fs::read_to_string(&dest).unwrap(), "CANARY=local\n");
        }
        assert!(!p.0.join(".envrc").exists());
    }
}

#[test]
fn pull_refs_rejects_extra_missing_or_misplaced_names_and_unsafe_files() {
    let p = Project::new();
    p.configure(&sample());
    let row = |field: &str| json!({"vault":"Demo Vault","project":"sample-app","env":"dev","provider":"Sample Test API","field":field});
    let a = row("KEY_NAME");
    let b = row("A_CANARY");
    let mut other = b.clone();
    other["provider"] = json!("Other");
    let target = ".env.development.local";
    let dest = p.0.join(target);
    let create = ["pull-refs", "dev", target];
    for batch in [
        json!([a]),
        json!([a, other]),
        json!([a, b, other]),
        json!([a, b, row("UNKNOWN")]),
        json!([a, a, b]),
    ] {
        p.run(&create, &serde_json::to_vec(&batch).unwrap(), false);
        assert!(!dest.exists());
    }
    let data = serde_json::to_vec(&[a, b]).unwrap();
    let plan: Value =
        serde_json::from_slice(&p.run(&["pull-plan", "dev"], &data, true).stdout).unwrap();
    assert_eq!(plan["inventory"]["vaultNameCompared"], true);
    let wrangler = p.0.join("wrangler.toml");
    fs::write(&wrangler, "").unwrap();
    p.run(&create, &data, false);
    assert!(!dest.exists() && !p.0.join(".dev.vars").exists());
    fs::remove_file(&wrangler).unwrap();
    symlink("missing", &wrangler).unwrap();
    p.run(&create, &data, false);
    fs::remove_file(&wrangler).unwrap();
    symlink("missing", &dest).unwrap();
    p.run(&create, &data, false);
    p.run(&["pull-check", "dev", target], &data, false);
    assert!(dest.is_symlink() && !p.0.join("missing").exists());
    fs::remove_file(dest).unwrap();
    for bad in [
        "development",
        "production",
        "example",
        "template",
        "local",
        "../dev",
    ] {
        p.run(&["pull-plan", bad], &data, false);
    }
    for bad in ["../.env.development.local", ".env", ".envrc", ".dev.vars"] {
        p.run(&["pull-refs", "dev", bad], &data, false);
    }
    let mut config = sample();
    config["backend"] = json!("bitwarden");
    p.configure(&config);
    p.run(&create, &data, false);
    p.configure(&sample());
    p.run(&create, &data, true);
    p.run(&["pull-check", "dev", target], &data, true);
}

const MERGE_FILE: &str = ".env.development.local";
const MERGE_LIST: &str =
    "Found 2 keys:\n\n  Sample Test API (sample-app.dev)\n    · A_CANARY\n    · KEY_NAME\n";

fn merge_project(original: &str) -> (Project, Project) {
    let p = Project::new();
    p.configure(&sample());
    let path = p.0.join(MERGE_FILE);
    fs::write(&path, original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    (p, Project::new())
}

#[test]
fn pull_merge_preserves_local_bytes_and_restores_the_original_inode() {
    use std::os::unix::fs::MetadataExt;
    let text = "\u{feff}# CANARY\r\nX=\"a\r\nKEY_NAME=not-an-assignment\"\r\n  export A_CANARY  =  ''  # retain\r\nOTHER=CANARY";
    let output = text.replace(
        "''",
        "\"op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY\"",
    ) + "\r\nKEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"\r\n";
    let (p, r) = merge_project(text);
    let dir = r.0.to_str().unwrap();
    let file = p.0.join(MERGE_FILE);
    let inode = fs::metadata(&file).unwrap().ino();
    let plan = ["pull-merge-plan", "dev", MERGE_FILE, "--shipkey-list"];
    let apply = ["pull-merge", "dev", MERGE_FILE, dir, "--shipkey-list"];
    let check = ["pull-merge-check", "dev", MERGE_FILE, dir];
    let undo = ["pull-undo", "dev", MERGE_FILE, dir];
    let run = |args: &[&str], ok| -> Value {
        serde_json::from_slice(&p.run(args, MERGE_LIST.as_bytes(), ok).stdout).unwrap()
    };
    let report = run(&plan, true);
    assert_eq!(report["fillPositions"], json!([1]));
    assert_eq!(report["appendPositions"], json!([2]));
    assert_eq!(report["changed"], false);
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    assert_eq!(run(&apply, true)["changed"], true);
    assert_eq!(fs::read_to_string(&file).unwrap(), output);
    assert_eq!(fs::metadata(r.0.join("DevKey.swap")).unwrap().ino(), inode);
    assert_eq!(p.check(&check)["checked"], true);
    assert_eq!(run(&plan, false)["matchedReferences"], 2);
    p.run(&apply, MERGE_LIST.as_bytes(), false);
    assert_eq!(p.check(&undo)["restored"], true);
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    assert_eq!(fs::metadata(&file).unwrap().ino(), inode);
    assert_eq!(fs::read_to_string(r.0.join("DevKey.swap")).unwrap(), output);
    p.refuses(&undo);
    p.refuses(&check);
}

#[test]
fn pull_merge_refuses_drift_and_partial_recovery_without_overwriting_edits() {
    for changed in [
        "target",
        "copy",
        "seal",
        "partial",
        "extra",
        "config",
        "wrangler",
        "link",
        "permissions",
        "other",
    ] {
        let (p, r) = merge_project("A_CANARY=  # comment\n");
        let dir = r.0.to_str().unwrap();
        let file = p.0.join(MERGE_FILE);
        let copy = r.0.join("DevKey.swap");
        let seal = r.0.join("DevKey.check");
        p.run(
            &["pull-merge", "dev", MERGE_FILE, dir, "--shipkey-list"],
            MERGE_LIST.as_bytes(),
            true,
        );
        let s = fs::read_to_string(&file).unwrap();
        assert!(s.contains(
            "A_CANARY=\"op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY\"  # comment"
        ));
        let other = Project::new();
        match changed {
            "target" => fs::write(&file, "KEY_NAME=changed").unwrap(),
            "copy" => fs::write(&copy, "KEY_NAME=changed").unwrap(),
            "seal" => fs::write(&seal, b"invalid").unwrap(),
            "partial" => fs::remove_file(&seal).unwrap(),
            "extra" => fs::write(r.0.join("extra"), "").unwrap(),
            "config" => {
                let mut c = sample();
                c["project"] = json!("changed");
                p.configure(&c);
            }
            "wrangler" => fs::write(p.0.join("wrangler.json"), "{}").unwrap(),
            "link" => fs::hard_link(&copy, r.0.join("hard-link")).unwrap(),
            "permissions" => fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap(),
            "other" => {
                for path in [&copy, &seal] {
                    fs::rename(path, other.0.join(path.file_name().unwrap())).unwrap();
                }
            }
            _ => unreachable!(),
        }
        let recovery = if changed == "other" {
            other.0.to_str().unwrap()
        } else {
            dir
        };
        let before = fs::read(&file).unwrap();
        for action in ["pull-merge-check", "pull-undo"] {
            p.refuses(&[action, "dev", MERGE_FILE, recovery]);
            assert_eq!(fs::read(&file).unwrap(), before);
        }
    }
}

#[test]
fn pull_merge_rejects_conflicts_unsafe_files_and_unreviewed_placements() {
    let apply = |p: &Project, dir: &str, list: &str| {
        p.run(
            &["pull-merge", "dev", MERGE_FILE, dir, "--shipkey-list"],
            list.as_bytes(),
            false,
        )
    };
    for text in [
        "KEY_NAME=CANARY\n",
        "KEY_NAME=op://Demo/Different/P-prod/KEY_NAME",
        "key_name=",
        "OTHER=1\nother=2",
        "A_CANARY=\nA_CANARY=",
        "INVALID",
    ] {
        let (p, r) = merge_project(text);
        let out = apply(&p, r.0.to_str().unwrap(), MERGE_LIST);
        if text.starts_with("KEY_NAME") || text.starts_with("key_name") {
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap()["conflictPositions"],
                json!([2])
            );
        }
        assert_eq!(fs::read_to_string(p.0.join(MERGE_FILE)).unwrap(), text);
        assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    }
    let (p, r) = merge_project("OTHER=CANARY");
    let dir = r.0.to_str().unwrap();
    for text in [
        MERGE_LIST.replace(".dev)", ".prod)"),
        MERGE_LIST.replace("KEY_NAME", "EXTRA"),
        MERGE_LIST.replace("2 keys", "3 keys") + "    · EXTRA\n",
    ] {
        apply(&p, dir, &text);
    }
    apply(&p, p.0.to_str().unwrap(), MERGE_LIST);
    let sub = p.0.join("nested");
    fs::DirBuilder::new().mode(0o700).create(&sub).unwrap();
    apply(&p, sub.to_str().unwrap(), MERGE_LIST);
    let link = p.0.join("link");
    symlink(&r.0, &link).unwrap();
    apply(&p, link.to_str().unwrap(), MERGE_LIST);
    let lock = fs::File::open(&r.0).unwrap();
    lock.try_lock().unwrap();
    apply(&p, dir, MERGE_LIST);
    drop(lock);
    fs::set_permissions(&r.0, fs::Permissions::from_mode(0o755)).unwrap();
    apply(&p, dir, MERGE_LIST);
    fs::set_permissions(&r.0, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(r.0.join("DevKey.swap"), "partial").unwrap();
    apply(&p, dir, MERGE_LIST);
    assert_eq!(
        fs::read_to_string(r.0.join("DevKey.swap")).unwrap(),
        "partial"
    );
    assert_eq!(
        fs::read_to_string(p.0.join(MERGE_FILE)).unwrap(),
        "OTHER=CANARY"
    );
}

const PRIMARY_REFS: &str = "EXTRA=CANARY\nA_CANARY=\"op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY\"\nKEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"\n";
const COMPANION: &str = ".dev.vars";

#[test]
fn pull_companion_requires_explicit_existing_file_and_never_copies_local_values() {
    use std::os::unix::fs::MetadataExt;
    let (p, r) = merge_project(PRIMARY_REFS);
    let file = p.0.join(COMPANION);
    let primary = p.0.join(MERGE_FILE);
    let dir = r.0.to_str().unwrap();
    let apply = [
        "pull-merge",
        "dev",
        COMPANION,
        dir,
        "--from",
        MERGE_FILE,
        "--shipkey-list",
    ];
    let check = [
        "pull-merge-check",
        "dev",
        COMPANION,
        dir,
        "--from",
        MERGE_FILE,
    ];
    let undo = ["pull-undo", "dev", COMPANION, dir, "--from", MERGE_FILE];
    let input = MERGE_LIST.as_bytes();
    p.run(&apply, input, false);
    assert!(!file.exists());
    let original = "# preserve\r\nPORT=8080\r\nexport KEY_NAME='' # local\r\n";
    fs::write(&file, original).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let inode = fs::metadata(&file).unwrap().ino();
    p.run(
        &["pull-merge", "dev", COMPANION, dir, "--shipkey-list"],
        input,
        false,
    );
    let plan = [
        "pull-merge-plan",
        "dev",
        COMPANION,
        "--from",
        MERGE_FILE,
        "--shipkey-list",
    ];
    let report: Value = serde_json::from_slice(&p.run(&plan, input, true).stdout).unwrap();
    assert_eq!(report["companionOf"], MERGE_FILE);
    assert_eq!(report["primaryChecked"], true);
    assert_eq!(report["fillPositions"], json!([2]));
    assert_eq!(report["appendPositions"], json!([1]));
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    p.run(&apply, input, true);
    let merged = fs::read_to_string(&file).unwrap();
    assert!(merged.starts_with("# preserve\r\nPORT=8080\r\nexport KEY_NAME=\"op://"));
    assert!(merged.contains("\" # local\r\nA_CANARY=\"op://"));
    assert!(!merged.contains("EXTRA="));
    assert_eq!(fs::read_to_string(&primary).unwrap(), PRIMARY_REFS);
    assert_eq!(
        fs::read_to_string(r.0.join("DevKey.swap")).unwrap(),
        original
    );
    p.refuses(&["pull-undo", "dev", COMPANION, dir]);
    fs::write(&file, format!("{merged}OTHER=local\n")).unwrap();
    p.refuses(&check);
    p.refuses(&undo);
    fs::write(&file, &merged).unwrap();
    // Once the companion is written its undo doesn't depend on the primary.
    fs::remove_file(&primary).unwrap();
    let verified = p.check(&check);
    assert_eq!(verified["checked"], true);
    assert_eq!(verified["primaryChecked"], false);
    // A subsequent Wrangler project must not interpret this as a primary backup.
    let marker = p.0.join("wrangler.toml");
    fs::write(&marker, "").unwrap();
    p.refuses(&["pull-undo", "dev", COMPANION, dir]);
    p.refuses(&undo);
    fs::remove_file(marker).unwrap();
    assert_eq!(p.check(&undo)["restored"], true);
    assert_eq!(fs::metadata(&file).unwrap().ino(), inode);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert!(!primary.exists());
    p.refuses(&undo);
}

#[test]
fn pull_companion_refuses_wrong_primary_unverified_references_links_and_conflicts() {
    let (p, r) = merge_project(PRIMARY_REFS);
    let dir = r.0.to_str().unwrap();
    let primary = p.0.join(MERGE_FILE);
    let file = p.0.join(COMPANION);
    let original = "KEY_NAME=\n";
    fs::write(&file, original).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let refuse = |target: &str, source: &str, list: &str| {
        p.run(
            &[
                "pull-merge",
                "dev",
                target,
                dir,
                "--from",
                source,
                "--shipkey-list",
            ],
            list.as_bytes(),
            false,
        );
        assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    };
    for source in [
        COMPANION,
        ".env.production.local",
        "./.env.development.local",
        "../other",
    ] {
        refuse(COMPANION, source, MERGE_LIST);
    }
    for target in [MERGE_FILE, "./.dev.vars", ".dev.vars.production"] {
        refuse(target, MERGE_FILE, MERGE_LIST);
    }
    refuse(
        COMPANION,
        MERGE_FILE,
        &MERGE_LIST.replace(".dev)", ".prod)"),
    );
    for text in [
        original.to_string(),
        PRIMARY_REFS.replace("-dev/", "-prod/"),
        format!("{PRIMARY_REFS}KEY_NAME=CANARY\n"),
    ] {
        fs::write(&primary, text).unwrap();
        refuse(COMPANION, MERGE_FILE, MERGE_LIST);
    }
    fs::write(&primary, PRIMARY_REFS).unwrap();
    fs::set_permissions(&primary, fs::Permissions::from_mode(0o644)).unwrap();
    refuse(COMPANION, MERGE_FILE, MERGE_LIST);
    fs::set_permissions(&primary, fs::Permissions::from_mode(0o600)).unwrap();
    for marker in ["wrangler.jsonc", "wrangler.json", "wrangler.toml"] {
        fs::write(p.0.join(marker), "").unwrap();
        refuse(COMPANION, MERGE_FILE, MERGE_LIST);
        fs::remove_file(p.0.join(marker)).unwrap();
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    fs::write(&file, "KEY_NAME=CANARY").unwrap();
    refuse(COMPANION, MERGE_FILE, MERGE_LIST);
    assert_eq!(fs::read_to_string(&file).unwrap(), "KEY_NAME=CANARY");
    fs::write(&file, original).unwrap();
    for path in [&file, &primary] {
        let saved = path.with_extension("original");
        fs::rename(path, &saved).unwrap();
        symlink(&saved, path).unwrap();
        refuse(COMPANION, MERGE_FILE, MERGE_LIST);
        fs::rename(saved, path).unwrap();
    }
    assert_eq!(fs::read_to_string(&primary).unwrap(), PRIMARY_REFS);
}

#[test]
fn envrc_pins_reviewed_references_without_executing_or_replacing_any_file() {
    let p = Project::new();
    p.configure(&sample());
    let file = p.0.join(".envrc");
    let list = MERGE_LIST.as_bytes();
    let plan = ["envrc-plan", "dev", "KEY_NAME", "--shipkey-list"];
    let report: Value = serde_json::from_slice(&p.run(&plan, list, true).stdout).unwrap();
    assert_eq!(report["fields"], 1);
    assert_eq!(report["inventoryChecked"], true);
    assert_eq!(report["vaultNameCompared"], false);
    assert_eq!(report["created"], false);
    let pin = report["sha256"].as_str().unwrap();
    assert_eq!(pin.len(), 64);
    let create = ["envrc-create", "dev", pin, "KEY_NAME", "--shipkey-list"];
    let check = ["envrc-check", "dev", "KEY_NAME"];
    p.refuses(&check);
    p.run(
        &["envrc-create", "dev", pin, "A_CANARY", "--shipkey-list"],
        list,
        false,
    );
    p.run(
        &[
            "envrc-create",
            "dev",
            pin,
            "KEY_NAME",
            "A_CANARY",
            "--shipkey-list",
        ],
        list,
        false,
    );
    p.run(
        &create,
        MERGE_LIST.replace("2 keys", "1 keys").as_bytes(),
        false,
    );
    let mut changed = sample();
    changed["vault"] = json!("Different Vault");
    p.configure(&changed);
    p.run(&create, list, false);
    p.configure(&sample());
    assert!(!file.exists());
    for original in [
        "",
        "export KEY_NAME=CANARY\n",
        "# Auto-generated by shipkey\n",
    ] {
        fs::write(&file, original).unwrap();
        p.run(&plan, list, false);
        p.run(&create, list, false);
        assert_eq!(fs::read_to_string(&file).unwrap(), original);
    }
    fs::remove_file(&file).unwrap();
    symlink("missing", &file).unwrap();
    p.run(&create, list, false);
    p.refuses(&check);
    assert!(file.is_symlink() && !p.0.join("missing").exists());
    fs::remove_file(&file).unwrap();
    let result: Value = serde_json::from_slice(&p.run(&create, list, true).stdout).unwrap();
    assert_eq!(result["created"], true);
    assert_eq!(result["sha256"], pin);
    assert_eq!(result["direnvInvoked"], false);
    assert_eq!(result["vaultAccessed"], false);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o7777,
        0o600
    );
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(
        text.lines().skip(1).collect::<Vec<_>>(),
        ["export KEY_NAME='op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME'"]
    );
    let checked = p.check(&check);
    assert_eq!(checked["checked"], true);
    assert_eq!(checked["inventoryChecked"], false);
    assert_eq!(checked["sha256"], pin);
    p.run(&create, list, false);
    p.refuses(&["envrc-check", "prod", "KEY_NAME"]);
    p.refuses(&["envrc-check", "dev", "KEY_NAME", "A_CANARY"]);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    p.refuses(&check);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&file, p.0.join("alias")).unwrap();
    p.refuses(&check);
    fs::remove_file(p.0.join("alias")).unwrap();
    fs::write(&file, format!("{text}touch CANARY\n")).unwrap();
    p.refuses(&check);
    assert!(!p.0.join("CANARY").exists());
}

#[test]
fn envrc_refuses_ambiguous_selection_control_variables_and_unsafe_names() {
    let p = Project::new();
    let input = MERGE_LIST.as_bytes();
    p.configure(&sample());
    for fields in [
        vec![],
        vec!["KEY_NAME", "KEY_NAME"],
        vec!["MISSING"],
        vec!["--"],
        vec!["key_name"],
    ] {
        let mut args = vec!["envrc-plan", "dev"];
        args.extend(fields);
        args.push("--shipkey-list");
        p.run(&args, input, false);
    }
    for field in [
        "PATH",
        "HOME",
        "BASH_ENV",
        "OP_SERVICE_ACCOUNT_TOKEN",
        "LD_PRELOAD",
        "DYLD_INSERT_LIBRARIES",
        "GIT_SSH_COMMAND",
        "DIRENV_CONFIG",
        "PS4",
        "PROMPT_COMMAND",
        "DEVKEY_HOME",
        "CODEX_HOME",
        "_",
        "1KEY",
        "bad",
        "X;touch CANARY",
    ] {
        let mut c = sample();
        c["providers"]["Sample (Test) [API]"]["fields"][0] = json!(field);
        p.configure(&c);
        let list = MERGE_LIST.replace("KEY_NAME", field);
        p.run(
            &["envrc-plan", "dev", field, "--shipkey-list"],
            list.as_bytes(),
            false,
        );
    }
    for bad in [
        "bad'quote",
        "$(touch CANARY)",
        "unsafe\nexport X=x",
        "evil; touch CANARY",
    ] {
        let mut c = sample();
        c["vault"] = json!(bad);
        p.configure(&c);
        p.run(
            &["envrc-plan", "dev", "KEY_NAME", "--shipkey-list"],
            input,
            false,
        );
    }
    let mut c = sample();
    c["backend"] = json!("bitwarden");
    p.configure(&c);
    p.run(
        &["envrc-plan", "dev", "KEY_NAME", "--shipkey-list"],
        input,
        false,
    );
    assert_eq!(fs::read_dir(&p.0).unwrap().count(), 1);
}

fn ledger_project() -> (Project, Value, String) {
    let p = Project::new();
    p.configure(&json!({"project":"sample","vault":"Demo Vault","providers":{"Example":{"fields":["KEY_NAME"]}},
        "targets":{"github":{"owner/demo":{"Alias":"KEY_NAME"}},"cloudflare":{"worker":["KEY_NAME"]}}}));
    let row = json!({"env":"dev","at":"2025-02-17T05:10:00.000Z","fp":"8f56485f"});
    let ledger = json!({"salt":"a".repeat(32),"entries":{
        "sample\0github\0owner/demo\0Alias":row,"sample\0cloudflare\0worker\0KEY_NAME":row,
        "another\0github\0owner/demo\0Alias":{"env":"dev","at":"2025-02-17T05:10:00.001Z","fp":"00000000"}
    }});
    p.private_source("synced.json", &ledger.to_string());
    let path = p.0.join("synced.json").to_str().unwrap().to_owned();
    (p, ledger, path)
}

fn ledger_inventory() -> Value {
    json!({"vault":"Demo Vault","project":"sample","backend":"1password","env":"dev",
        "fields":[{"vault":"Demo Vault","project":"sample","provider":"Example","field":"KEY_NAME","env":"dev"}],
        "targets":{"github":{"owner/demo":[{"name":"ALIAS"}]},"cloudflare":{"worker":[{"name":"KEY_NAME","type":"secret_text"}]}}})
}

#[test]
fn project_status_adds_history_only_on_request_and_checks_the_same_source_twice() {
    let (p, _, path) = ledger_project();
    let input = ledger_inventory();
    let plain = project_report(&p, &input, true);
    assert!(plain.get("attentionRequired").is_none());
    assert!(plain["destinations"][0].get("entries").is_none());
    let args = ["project-status", "dev", "--ledger", &path];
    let bytes = input.to_string();
    let read = |args: &[&str], ok| {
        let result = p.run(args, bytes.as_bytes(), ok);
        for secret in [
            "8f56485f",
            "owner/demo",
            "Alias",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            path.as_str(),
        ] {
            assert!(!String::from_utf8_lossy(&result.stdout).contains(secret));
            assert!(!String::from_utf8_lossy(&result.stderr).contains(secret));
        }
        serde_json::from_slice::<Value>(&result.stdout).unwrap()
    };
    let report = read(&args, true);
    assert_eq!(report["allRecordsFound"], true);
    assert_eq!(report["localFileCompared"], false);
    assert_eq!(report["attentionEntryCount"], 0);
    assert_eq!(report["attentionRequired"], false);
    assert!(report["differentCount"].is_null());
    assert!(
        report["destinations"][1]["entries"][0]
            .get("localComparison")
            .is_none()
    );
    let compare = [
        "project-status",
        "dev",
        "--ledger",
        &path,
        "--compare",
        ".env.dev",
    ];
    for (value, issue, compared) in [
        ("CANARY-42", json!([]), "same-short-fingerprint"),
        (
            "CANARY-new",
            json!(["local-different"]),
            "different-short-fingerprint",
        ),
        (
            "op://Demo Vault/Entry/KEY_NAME",
            json!(["local-uncompared"]),
            "reference",
        ),
        ("", json!(["local-uncompared"]), "empty"),
    ] {
        p.private_source(".env.dev", &format!("KEY_NAME=\"{value}\"\n"));
        let ok = issue == json!([]);
        let report = read(&compare, ok);
        assert_eq!(report["allRequiredNamesMatched"], true);
        assert_eq!(report["knownGaps"], false);
        assert_eq!(report["attentionEntryCount"], if ok { 0 } else { 2 });
        assert_eq!(report["attentionRequired"], !ok);
        for target in report["destinations"].as_array().unwrap() {
            let entry = &target["entries"][0];
            assert_eq!(entry["issues"], issue);
            assert_eq!(entry["localComparison"], compared);
            assert_eq!(entry["sourceFieldPosition"], 1);
        }
    }
}

#[test]
fn project_status_keeps_all_issues_when_history_and_inventories_disagree() {
    let (p, mut data, path) = ledger_project();
    data["entries"]["sample\0github\0owner/demo\0Alias"]["env"] = json!("prod");
    data["entries"]
        .as_object_mut()
        .unwrap()
        .remove("sample\0cloudflare\0worker\0KEY_NAME");
    p.private_source("synced.json", &data.to_string());
    let mut input = ledger_inventory();
    input["fields"] = json!([]);
    input["targets"]["github"]["owner/demo"] = json!([]);
    input["targets"]["cloudflare"] = json!({});
    let args = ["project-status", "dev", "--ledger", &path];
    let out = p.run(&args, input.to_string().as_bytes(), false);
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["attentionEntryCount"], 2);
    assert_eq!(
        r["destinations"][0]["entries"][0]["issues"],
        json!(["source-unmatched", "target-missing", "other-environment"])
    );
    assert_eq!(
        r["destinations"][1]["entries"][0]["issues"],
        json!(["source-unmatched", "target-unknown", "no-record"])
    );
    assert!(!r.to_string().contains("syncedAt"));
    assert_eq!(r["allRecordsFound"], false);
}

#[test]
fn project_status_preserves_unmapped_source_gaps_without_inventing_target_issues() {
    let (p, _, path) = ledger_project();
    let mut config: Value =
        serde_json::from_slice(&fs::read(p.0.join("shipkey.json")).unwrap()).unwrap();
    config["providers"]["Example"]["fields"] = json!(["KEY_NAME", "UNUSED_CANARY"]);
    p.configure(&config);
    let input = ledger_inventory().to_string();
    let out = p.run(
        &["project-status", "dev", "--ledger", &path],
        input.as_bytes(),
        false,
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["inventory"]["missingPositions"], json!([2]));
    assert_eq!(report["attentionEntryCount"], 0);
    assert_eq!(report["attentionRequired"], true);
    assert_eq!(report["allRecordsFound"], true);
    config["targets"] = json!({});
    p.configure(&config);
    let mut empty = ledger_inventory();
    empty["targets"] = json!({});
    assert!(
        p.run(
            &["project-status", "dev", "--ledger", &path],
            empty.to_string().as_bytes(),
            false
        )
        .stdout
        .is_empty()
    );
}

#[test]
fn project_status_never_falls_back_on_invalid_or_untrusted_history() {
    let (p, _, path) = ledger_project();
    let input = ledger_inventory().to_string();
    let refused = |tail: &[&str]| {
        let args = [PROJECT_STATUS, tail].concat();
        assert!(p.run(&args, input.as_bytes(), false).stdout.is_empty());
    };
    for tail in [
        &["--compare", ".env.dev"][..],
        &["--ledger", "synced.json"],
        &["--ledger", &path, "--peer", &path],
        &["--ledger", &path, "--ledger", &path],
        &["--ledger", &path, "--compare"],
        &["--ledger", &path, "--compare", ".env.prod"],
        &["--ledger", &path, "--compare", ".env"],
    ] {
        refused(tail);
    }
    let compare = ["--ledger", &path, "--compare", ".env.dev"];
    symlink("synced.json", p.0.join(".env.dev")).unwrap();
    refused(&compare);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    refused(&["--ledger", &path]);
    p.private_source("synced.json", r#"{"salt":"CANARY","entries":{}}"#);
    refused(&["--ledger", &path]);
    assert_eq!(
        project_report(&p, &ledger_inventory(), true)["allRequiredNamesMatched"],
        true
    );
}

#[test]
fn ledger_status_keeps_exact_alias_case_scope_and_masks_values() {
    let (p, mut ledger, path) = ledger_project();
    let args = ["ledger-status", "dev", &path];
    let report = p.check(&args);
    assert_eq!(report["allRecordsFound"], true);
    assert_eq!(report["localFileCompared"], false);
    assert!(report["differentCount"].is_null());
    assert_eq!(
        report["destinations"][0]["entries"][0]["syncedAt"],
        "2025-02-17T05:10:00.000Z"
    );
    p.private_source(".env.development", "KEY_NAME='CANARY-42'\n");
    let args = [
        "ledger-status",
        "dev",
        &path,
        "--compare",
        ".env.development",
    ];
    let matched = p.check(&args);
    assert_eq!(matched["differentCount"], 0);
    assert_eq!(matched["uncomparedCount"], 0);
    assert_eq!(matched["localFileCompared"], true);
    for key in [
        "valuesVerified",
        "vaultAccessed",
        "remoteChecked",
        "changed",
        "attentionRequired",
    ] {
        assert_eq!(matched[key], false);
    }
    for name in [
        "sample",
        "owner/demo",
        "Alias",
        "8f56485f",
        "aaaaaaaaaaaa",
        ".001Z",
    ] {
        assert!(!matched.to_string().contains(name));
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), ledger.to_string());
    let entries = ledger["entries"].as_object_mut().unwrap();
    let row = entries.remove("sample\0github\0owner/demo\0Alias").unwrap();
    entries.insert("sample\0github\0owner/demo\0ALIAS".into(), row);
    ledger["entries"]["sample\0cloudflare\0worker\0KEY_NAME"]["env"] = json!("prod");
    p.private_source("synced.json", &ledger.to_string());
    let partial: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
    assert_eq!(partial["uncomparedCount"], 2);
    assert_eq!(
        partial["destinations"][0]["entries"][0]["record"],
        "no-record"
    );
    assert_eq!(
        partial["destinations"][1]["entries"][0]["record"],
        "other-environment"
    );
    assert!(!partial.to_string().contains("syncedAt"));
}

#[test]
fn ledger_status_distinguishes_changed_literal_from_unavailable_comparison() {
    let (p, _, path) = ledger_project();
    let args = ["ledger-status", "dev", &path, "--compare", ".dev.vars.dev"];
    for (data, expected) in [
        ("KEY_NAME=CANARY-CHANGED", "different-short-fingerprint"),
        (
            "KEY_NAME=op://Demo Vault/Example/sample-dev/KEY_NAME",
            "reference",
        ),
        ("KEY_NAME=${OTHER}", "unsupported"),
        ("OTHER=CANARY", "absent"),
        ("KEY_NAME=", "empty"),
    ] {
        p.private_source(".dev.vars.dev", data);
        let report: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
        let changed = expected == "different-short-fingerprint";
        assert_eq!(report["differentCount"], if changed { 2 } else { 0 });
        assert_eq!(report["uncomparedCount"], if changed { 0 } else { 2 });
        assert_eq!(
            report["destinations"][1]["entries"][0]["localComparison"],
            expected
        );
        assert_eq!(fs::read_to_string(p.0.join(".dev.vars.dev")).unwrap(), data);
    }
    p.private_source(".dev.vars.dev", "KEY_NAME=one\nkey_name=two");
    p.refuses(&args);
    for name in [".env", ".env.prod", ".env.dev.example", "../.env.dev"] {
        p.refuses(&["ledger-status", "dev", &path, "--compare", name]);
    }
    fs::set_permissions(p.0.join(".dev.vars.dev"), fs::Permissions::from_mode(0o644)).unwrap();
    p.refuses(&args);
}

#[test]
fn ledger_status_refuses_untrusted_files_bad_schema_and_invalid_time_without_output() {
    let (p, ledger, path) = ledger_project();
    let args = ["ledger-status", "dev", &path];
    p.refuses(&["ledger-status", "dev", "synced.json"]);
    p.refuses(&["ledger-status", "dev", &path, "--compare"]);
    for (key, value) in [
        ("at", "2100-01-20T10:10:00.000Z"),
        ("at", "2024-02-30T01:00:00.000Z"),
        ("at", "CANARY"),
        ("fp", "XXXXXXXX"),
        ("fp", "0"),
        ("env", ""),
        ("value", "CANARY"),
    ] {
        let mut bad = ledger.clone();
        bad["entries"]["sample\0github\0owner/demo\0Alias"][key] = json!(value);
        p.private_source("synced.json", &bad.to_string());
        p.refuses(&args);
    }
    for invalid in [
        ledger.to_string().replacen("{", "{\"entries\":{},", 1),
        ledger.to_string().replace(&"a".repeat(32), "bad"),
        ledger.to_string().replace("sample\\u0000github", "missing"),
    ] {
        p.private_source("synced.json", &invalid);
        p.refuses(&args);
    }
    p.private_source("synced.json", &ledger.to_string());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    p.refuses(&args);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let backup = p.0.join("backup");
    fs::hard_link(&path, &backup).unwrap();
    p.refuses(&args);
    fs::remove_file(&path).unwrap();
    symlink(backup, &path).unwrap();
    p.refuses(&args);
}

fn second_ledger(p: &Project, data: &Value) -> String {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(p.0.join("second"))
        .unwrap();
    p.private_source("second/synced.json", &data.to_string());
    p.0.join("second/synced.json").to_str().unwrap().to_owned()
}

#[test]
fn ledger_peer_reports_coverage_without_crossing_project_or_environment() {
    let (p, mut first, path) = ledger_project();
    let gh = "sample\0github\0owner/demo\0Alias";
    let cf = "sample\0cloudflare\0worker\0KEY_NAME";
    let mut second = first.clone();
    second["entries"].as_object_mut().unwrap().remove(gh);
    second["entries"]["sample\0github\0owner/demo\0ALIAS"] = first["entries"][gh].clone();
    first["entries"][cf]["env"] = json!("prod");
    first["entries"][cf]["at"] = json!("2025-03-01T00:00:00.000Z");
    p.private_source("synced.json", &first.to_string());
    let peer = second_ledger(&p, &second);
    let args = ["ledger-status", "dev", &path, "--peer", &peer];
    let report = || serde_json::from_slice::<Value>(&p.run(&args, b"", false).stdout).unwrap();
    let r = report();
    assert_eq!(
        r["coverage"],
        json!({"both":0,"primaryOnly":1,"peerOnly":1,"neither":0})
    );
    assert_eq!(r["attentionCount"], 2);
    assert_eq!(r["allRecordsFound"], false);
    assert_eq!(
        r["destinations"][0]["entries"][0]["peer"],
        json!({"record":"no-record"})
    );
    assert_eq!(
        r["destinations"][1]["entries"][0]["record"],
        "other-environment"
    );
    for text in [
        "2025-03-01",
        "timestampOrder",
        "prod",
        "Alias",
        "owner/demo",
        "8f56485f",
        "00000000",
        "sample",
        "aaaaaaaaaa",
    ] {
        assert!(!r.to_string().contains(text));
    }
    second["entries"][cf]["env"] = json!("staging");
    p.private_source("second/synced.json", &second.to_string());
    let r = report();
    assert_eq!(r["coverage"]["neither"], 1);
    assert_eq!(
        r["destinations"][1]["entries"][0]["peer"],
        json!({"record":"other-environment"})
    );
    assert!(!r.to_string().contains("staging"));
}

#[test]
fn ledger_peer_timestamps_never_override_fingerprint_differences() {
    let (p, mut second, path) = ledger_project();
    let gh = "sample\0github\0owner/demo\0Alias";
    let cf = "sample\0cloudflare\0worker\0KEY_NAME";
    let peer = second_ledger(&p, &second);
    let args = ["ledger-status", "dev", &path, "--peer", &peer];
    let same = p.check(&args);
    assert_eq!(same["attentionCount"], 0);
    assert_eq!(
        same["destinations"][0]["entries"][0]["timestampOrder"],
        "equal"
    );
    assert_eq!(
        same["destinations"][0]["entries"][0]["fingerprintComparison"],
        "same-short-fingerprint"
    );
    second["entries"][gh]["at"] = json!("2025-02-17T05:10:00.001Z");
    second["entries"][cf]["at"] = json!("2025-02-17T05:09:59.999Z");
    second["entries"][gh]["fp"] = json!("01020304");
    p.private_source("second/synced.json", &second.to_string());
    let r: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
    assert_eq!(r["attentionCount"], 1);
    assert_eq!(
        r["destinations"][0]["entries"][0]["timestampOrder"],
        "peer-later"
    );
    assert_eq!(
        r["destinations"][1]["entries"][0]["timestampOrder"],
        "primary-later"
    );
    assert_eq!(
        r["destinations"][0]["entries"][0]["fingerprintComparison"],
        "different-short-fingerprint"
    );
    assert!(!r.to_string().contains("01020304"));
    assert_eq!(fs::read_to_string(&peer).unwrap(), second.to_string());
}

#[test]
fn ledger_peer_independent_salts_require_separate_local_comparisons() {
    use sha2::{Digest, Sha256};
    let (p, mut second, path) = ledger_project();
    second["salt"] = json!("b".repeat(32));
    let peer = second_ledger(&p, &second);
    let args = [
        "ledger-status",
        "dev",
        &path,
        "--peer",
        &peer,
        "--compare",
        ".env.dev",
    ];
    // Even coincidentally identical short fingerprints mean nothing under different salts.
    let r: Value = serde_json::from_slice(&p.run(&args[..5], b"", false).stdout).unwrap();
    assert_eq!(r["attentionCount"], 2);
    assert_eq!(r["allRecordsFound"], true);
    assert_eq!(
        r["destinations"][0]["entries"][0]["fingerprintComparison"],
        "independent-salts"
    );
    p.private_source(".env.dev", "KEY_NAME=CANARY-42\n");
    let diverged: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
    let row = &diverged["destinations"][0]["entries"][0];
    assert_eq!(row["localComparison"], "same-short-fingerprint");
    assert_eq!(
        row["peer"]["localComparison"],
        "different-short-fingerprint"
    );
    let fp = format!(
        "{:x}",
        Sha256::digest(format!("{}\0CANARY-42", "b".repeat(32)))
    );
    for r in second["entries"].as_object_mut().unwrap().values_mut() {
        r["fp"] = json!(&fp[..8]);
    }
    p.private_source("second/synced.json", &second.to_string());
    let checked = p.check(&args);
    assert_eq!(checked["attentionCount"], 0);
    assert_eq!(checked["localFileCompared"], true);
    assert!(checked.get("differentCount").is_none());
    for k in [
        "valuesVerified",
        "vaultAccessed",
        "remoteChecked",
        "changed",
        "attentionRequired",
    ] {
        assert_eq!(checked[k], false);
    }
    for text in [&fp[..8], "bbbbbbbb", "Alias", "8f56485f", "second/"] {
        assert!(!checked.to_string().contains(text));
    }
    p.private_source(".env.dev", "OTHER=CANARY\n");
    let r: Value = serde_json::from_slice(&p.run(&args, b"", false).stdout).unwrap();
    assert_eq!(
        r["destinations"][0]["entries"][0]["peer"]["localComparison"],
        "absent"
    );
    assert_eq!(r["attentionCount"], 2);
}

#[test]
fn ledger_peer_refuses_aliases_duplicate_flags_and_untrusted_second_input() {
    let (p, second, path) = ledger_project();
    let peer = second_ledger(&p, &second);
    let args = ["ledger-status", "dev", &path, "--peer", &peer];
    p.refuses(&args[..4]);
    p.refuses(&["ledger-status", "dev", &path, "--peer", &path]);
    p.refuses(&[
        "ledger-status",
        "dev",
        &path,
        "--peer",
        "second/synced.json",
    ]);
    p.refuses(&[
        "ledger-status",
        "dev",
        &path,
        "--peer",
        &peer,
        "--peer",
        &peer,
    ]);
    p.refuses(&[
        "ledger-status",
        "dev",
        &path,
        "--peer",
        &peer,
        "--compare",
        ".env.prod",
    ]);
    fs::set_permissions(&peer, fs::Permissions::from_mode(0o644)).unwrap();
    p.refuses(&args);
    p.private_source(
        "second/synced.json",
        r#"{"salt":"CANARY","salt":"","entries":{}}"#,
    );
    p.refuses(&args);
    fs::remove_file(&peer).unwrap();
    symlink(&path, &peer).unwrap();
    p.refuses(&args);
}

const BLANK: &str = ".env.dev.example";
fn blank(p: &Project, text: &str) {
    let path = p.0.join(BLANK);
    fs::write(&path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn pull_template_merge_preserves_unselected_values_and_binds_undo() {
    use std::os::unix::fs::MetadataExt;
    let text = "A_CANARY=KEEP_PRIVATE\r\nexport KEY_NAME='' # keep\r\n";
    let (p, r) = merge_project(text);
    let path = p.0.join(MERGE_FILE);
    let id = fs::metadata(&path).unwrap().ino();
    blank(&p, "KEY_NAME=\n");
    let dir = r.0.to_str().unwrap();
    let data = MERGE_LIST.as_bytes();
    let plan = [
        "pull-merge-plan",
        "dev",
        MERGE_FILE,
        "--template",
        BLANK,
        "--shipkey-list",
    ];
    let reviewed: Value = serde_json::from_slice(&p.run(&plan, data, true).stdout).unwrap();
    assert_eq!(reviewed["selectedPositions"], json!([2]));
    assert_eq!(reviewed["fillPositions"], json!([2]));
    assert_eq!(reviewed["appendPositions"], json!([]));
    assert_eq!(reviewed["conflictPositions"], json!([]));
    let pin = reviewed["selectionSha256"].as_str().unwrap();
    assert_eq!(pin.len(), 64);
    let apply = [
        "pull-merge",
        "dev",
        MERGE_FILE,
        dir,
        "--template",
        BLANK,
        pin,
        "--shipkey-list",
    ];
    let check = [
        "pull-merge-check",
        "dev",
        MERGE_FILE,
        dir,
        "--template",
        BLANK,
    ];
    let undo = ["pull-undo", "dev", MERGE_FILE, dir, "--template", BLANK];
    blank(&p, "# ignored\nexport KEY_NAME=\"\"\n");
    let made: Value = serde_json::from_slice(&p.run(&apply, data, true).stdout).unwrap();
    assert_eq!(made["selectionSha256"], pin);
    assert_eq!(made["changed"], true);
    let output = text.replace(
        "''",
        "\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"",
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), output);
    assert_eq!(p.check(&check)["checked"], true);
    // Editing any unselected assignment after the exchange must block undo.
    fs::write(&path, output.replace("KEEP_PRIVATE", "new")).unwrap();
    p.refuses(&undo);
    fs::write(&path, &output).unwrap();
    blank(&p, "A_CANARY=\n");
    p.refuses(&check);
    p.refuses(&undo);
    blank(&p, "KEY_NAME=\n");
    assert_eq!(p.check(&undo)["restored"], true);
    assert_eq!(fs::metadata(&path).unwrap().ino(), id);
    assert_eq!(fs::read_to_string(path).unwrap(), text);
    p.refuses(&undo);
}

#[test]
fn pull_template_merge_rejects_stale_plans_and_equivalent_recovery_substitution() {
    let original = "A_CANARY=\"op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY\"\n";
    let (p, r) = merge_project(original);
    let target = p.0.join(MERGE_FILE);
    let dir = r.0.to_str().unwrap();
    let data = MERGE_LIST.as_bytes();
    let plan = [
        "pull-merge-plan",
        "dev",
        MERGE_FILE,
        "--template",
        BLANK,
        "--shipkey-list",
    ];
    for text in [
        "",
        "KEY_NAME=CANARY\n",
        "KEY_NAME=\nKEY_NAME=",
        "UNREGISTERED=\n",
    ] {
        blank(&p, text);
        assert!(p.run(&plan, data, false).stdout.is_empty());
    }
    blank(&p, "KEY_NAME=\n");
    let report: Value = serde_json::from_slice(&p.run(&plan, data, true).stdout).unwrap();
    assert_eq!(report["appendPositions"], json!([2]));
    let pin = report["selectionSha256"].as_str().unwrap();
    let apply = [
        "pull-merge",
        "dev",
        MERGE_FILE,
        dir,
        "--template",
        BLANK,
        pin,
        "--shipkey-list",
    ];
    let incomplete = MERGE_LIST
        .replace("2 keys", "1 keys")
        .replace("    · A_CANARY\n", "");
    p.run(&apply, incomplete.as_bytes(), false);
    p.run(
        &[
            "pull-merge",
            "dev",
            MERGE_FILE,
            dir,
            "--template",
            BLANK,
            "--shipkey-list",
        ],
        data,
        false,
    );
    let mut bad = apply;
    bad[6] = "wrong";
    p.run(&bad, data, false);
    fs::write(&target, format!("{original}KEY_NAME=\n")).unwrap();
    p.run(&apply, data, false);
    fs::write(&target, original).unwrap();
    let alternate = ".env.template";
    fs::copy(p.0.join(BLANK), p.0.join(alternate)).unwrap();
    let mut other = apply;
    other[5] = alternate;
    p.run(&other, data, false);
    blank(&p, "KEY_NAME=\nA_CANARY=\n");
    p.run(&apply, data, false);
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    blank(&p, "KEY_NAME=\n");
    p.run(&apply, data, true);
    let after = fs::read_to_string(&target).unwrap();
    // The unselected field was already correct. All of these choices
    // generate identical final bytes but none identifies the original plan.
    blank(&p, "KEY_NAME=\nA_CANARY=\n");
    for action in ["pull-merge-check", "pull-undo"] {
        let command = [action, "dev", MERGE_FILE, dir, "--template", BLANK];
        p.refuses(&command);
        p.refuses(&command[..4]);
        p.refuses(&[action, "dev", MERGE_FILE, dir, "--template", alternate]);
        assert_eq!(fs::read_to_string(&target).unwrap(), after);
    }
    blank(&p, "KEY_NAME=\n");
    p.check(&["pull-undo", "dev", MERGE_FILE, dir, "--template", BLANK]);
    assert_eq!(fs::read_to_string(target).unwrap(), original);
}

#[test]
fn pull_template_companion_checks_only_selected_references_and_has_separate_undo() {
    let (p, r) = merge_project("KEY_NAME=\n");
    let primary = p.0.join(MERGE_FILE);
    let file = p.0.join(COMPANION);
    let dir = r.0.to_str().unwrap();
    let text = "A_CANARY=\n";
    fs::write(&file, text).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    blank(&p, "KEY_NAME=\n");
    let data = MERGE_LIST.as_bytes();
    let plan = [
        "pull-merge-plan",
        "dev",
        COMPANION,
        "--template",
        BLANK,
        "--from",
        MERGE_FILE,
        "--shipkey-list",
    ];
    p.run(&plan, data, false);
    let reference = "KEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"\n";
    fs::write(&primary, format!("EXTRA=CANARY\n{reference}")).unwrap();
    let report: Value = serde_json::from_slice(&p.run(&plan, data, true).stdout).unwrap();
    assert_eq!(report["primaryChecked"], true);
    let pin = report["selectionSha256"].as_str().unwrap();
    let apply = [
        "pull-merge",
        "dev",
        COMPANION,
        dir,
        "--template",
        BLANK,
        pin,
        "--from",
        MERGE_FILE,
        "--shipkey-list",
    ];
    fs::write(&primary, "KEY_NAME=CANARY\n").unwrap();
    p.run(&apply, data, false);
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    fs::write(&primary, reference).unwrap();
    p.run(&apply, data, true);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        format!("{text}{reference}")
    );
    fs::remove_file(&primary).unwrap();
    let undo = [
        "pull-undo",
        "dev",
        COMPANION,
        dir,
        "--template",
        BLANK,
        "--from",
        MERGE_FILE,
    ];
    assert_eq!(p.check(&undo)["primaryChecked"], false);
    assert_eq!(fs::read_to_string(file).unwrap(), text);
}

#[test]
fn pull_explicit_fields_preserve_local_values_and_bind_recovery_to_the_selection() {
    use std::os::unix::fs::MetadataExt;
    let original = "A_CANARY=KEEP_PRIVATE\r\nexport KEY_NAME='' # retain\r\n";
    let (p, r) = merge_project(original);
    let file = p.0.join(MERGE_FILE);
    let id = fs::metadata(&file).unwrap().ino();
    let dir = r.0.to_str().unwrap();
    let data = MERGE_LIST.as_bytes();
    blank(&p, "KEY_NAME=\n");
    let plan = |mode: &str, field: &str| -> Value {
        let command = [
            "pull-merge-plan",
            "dev",
            MERGE_FILE,
            mode,
            field,
            "--shipkey-list",
        ];
        serde_json::from_slice(&p.run(&command, data, true).stdout).unwrap()
    };
    let named = plan("--fields", "KEY_NAME");
    let template = plan("--template", BLANK);
    assert_eq!(named["selectedPositions"], json!([2]));
    assert_eq!(named["fillPositions"], json!([2]));
    assert_eq!(named["conflictPositions"], json!([]));
    let pin = named["selectionSha256"].as_str().unwrap();
    let other = template["selectionSha256"].as_str().unwrap();
    assert_ne!(pin, other);
    let mut apply = [
        "pull-merge",
        "dev",
        MERGE_FILE,
        dir,
        "--fields",
        "KEY_NAME",
        "--sha256",
        other,
        "--shipkey-list",
    ];
    p.run(&apply, data, false);
    apply[7] = pin;
    fs::write(&file, "A_CANARY=KEEP_PRIVATE\r\n").unwrap();
    p.run(&apply, data, false);
    fs::write(&file, original).unwrap();
    p.run(
        &apply,
        MERGE_LIST.replace("    · A_CANARY\n", "").as_bytes(),
        false,
    );
    for choice in [
        vec!["--fields"],
        vec!["--fields", "KEY_NAME"],
        vec!["--fields", "--sha256", pin],
        vec!["--fields", "KEY_NAME", "KEY_NAME", "--sha256", pin],
        vec!["--fields", "KEY_NAME", "A_CANARY", "--sha256", pin],
        vec!["--fields", "UNKNOWN", "--sha256", pin],
        vec!["--template", BLANK, pin],
        vec!["--fields", "KEY_NAME", "--template", BLANK, "--sha256", pin],
    ] {
        let mut args = vec!["pull-merge", "dev", MERGE_FILE, dir];
        args.extend(choice);
        args.push("--shipkey-list");
        p.run(&args, data, false);
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    let made: Value = serde_json::from_slice(&p.run(&apply, data, true).stdout).unwrap();
    assert_eq!(made["selectionSha256"], pin);
    let output = original.replace(
        "''",
        "\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"",
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), output);
    for action in ["pull-merge-check", "pull-undo"] {
        p.refuses(&[action, "dev", MERGE_FILE, dir]);
        p.refuses(&[action, "dev", MERGE_FILE, dir, "--template", BLANK]);
        p.refuses(&[action, "dev", MERGE_FILE, dir, "--fields", "A_CANARY"]);
        p.refuses(&[
            action, "dev", MERGE_FILE, dir, "--fields", "KEY_NAME", "--sha256", pin,
        ]);
    }
    let check = [
        "pull-merge-check",
        "dev",
        MERGE_FILE,
        dir,
        "--fields",
        "KEY_NAME",
    ];
    let undo = ["pull-undo", "dev", MERGE_FILE, dir, "--fields", "KEY_NAME"];
    fs::remove_file(p.0.join(BLANK)).unwrap();
    assert_eq!(p.check(&check)["checked"], true);
    fs::write(&file, output.replace("KEEP_PRIVATE", "EDITED")).unwrap();
    p.refuses(&undo);
    fs::write(&file, output).unwrap();
    assert_eq!(p.check(&undo)["restored"], true);
    assert_eq!(fs::metadata(&file).unwrap().ino(), id);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    p.refuses(&undo);
}

#[test]
fn pull_explicit_fields_companion_requires_selected_primary_and_independent_undo() {
    let (p, r) = merge_project("KEY_NAME=\n");
    let path = p.0.join(COMPANION);
    let primary = p.0.join(MERGE_FILE);
    let original = "A_CANARY=LOCAL\n";
    fs::write(&path, original).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let dir = r.0.to_str().unwrap();
    let data = MERGE_LIST.as_bytes();
    let plan = [
        "pull-merge-plan",
        "dev",
        COMPANION,
        "--fields",
        "KEY_NAME",
        "--from",
        MERGE_FILE,
        "--shipkey-list",
    ];
    p.run(&plan, data, false);
    let reference = "KEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"\n";
    fs::write(&primary, format!("A_CANARY=OTHER\n{reference}")).unwrap();
    let report: Value = serde_json::from_slice(&p.run(&plan, data, true).stdout).unwrap();
    assert_eq!(report["primaryChecked"], true);
    let pin = report["selectionSha256"].as_str().unwrap();
    let apply = [
        "pull-merge",
        "dev",
        COMPANION,
        dir,
        "--fields",
        "KEY_NAME",
        "--sha256",
        pin,
        "--from",
        MERGE_FILE,
        "--shipkey-list",
    ];
    fs::write(&primary, "KEY_NAME=CHANGED\n").unwrap();
    p.run(&apply, data, false);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    fs::write(&primary, reference).unwrap();
    p.run(&apply, data, true);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{original}{reference}")
    );
    fs::remove_file(&primary).unwrap();
    for action in ["pull-merge-check", "pull-undo"] {
        let args = [
            action, "dev", COMPANION, dir, "--fields", "KEY_NAME", "--from", MERGE_FILE,
        ];
        p.refuses(&args[..6]);
        p.check(&args);
    }
    assert_eq!(fs::read_to_string(path).unwrap(), original);
    assert!(!primary.exists());
}

#[test]
fn pull_refresh_replaces_only_the_prior_assignment_and_binds_both_mappings() {
    use std::os::unix::fs::MetadataExt;
    let old = "op://Previous Vault/Sample Test API/sample-app-dev/KEY_NAME";
    let current = "op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME";
    let original = format!(
        "\u{feff}# {old}\r\nOTHER=\"value\r\nKEY_NAME={old}\"\r\n  export KEY_NAME =  \"{old}\" # {old}"
    );
    let (project, recovery) = merge_project(&original);
    let target = project.0.join(MERGE_FILE);
    let prior = project.0.join("shipkey.previous.json");
    let inode = fs::metadata(&target).unwrap().ino();
    let directory = recovery.0.to_str().unwrap();
    let mut previous = sample();
    previous["vault"] = json!("Previous Vault");
    fs::write(&prior, serde_json::to_vec(&previous).unwrap()).unwrap();
    fs::set_permissions(&prior, fs::Permissions::from_mode(0o600)).unwrap();
    let plan = [
        "pull-merge-plan",
        "dev",
        MERGE_FILE,
        "--refresh-refs",
        "KEY_NAME",
        "--shipkey-list",
    ];
    let data = MERGE_LIST.as_bytes();
    let report: Value = serde_json::from_slice(&project.run(&plan, data, true).stdout).unwrap();
    assert_eq!(report["refreshPositions"], json!([2]));
    let pin = report["selectionSha256"].as_str().unwrap();
    let write = [
        "pull-merge",
        "dev",
        MERGE_FILE,
        directory,
        "--refresh-refs",
        "KEY_NAME",
        "--sha256",
        pin,
        "--shipkey-list",
    ];
    // A grouped list does not record a vault. The digest must still bind it.
    let mut new = sample();
    new["vault"] = json!("Different Vault");
    project.configure(&new);
    project.run(&write, data, false);
    project.configure(&sample());
    for wrong in [
        "PRIVATE_CANARY",
        "",
        "op://Previous Vault/Sample Test API/sample-app-prod/KEY_NAME",
    ] {
        let drift = original.replace(&format!("\"{old}\""), &format!("\"{wrong}\""));
        fs::write(&target, &drift).unwrap();
        project.run(&write, data, false);
        assert_eq!(fs::read_to_string(&target).unwrap(), drift);
        assert_eq!(fs::read_dir(&recovery.0).unwrap().count(), 0);
    }
    fs::write(&target, &original).unwrap();
    project.run(&write, data, true);
    let updated = original.replace(&format!("\"{old}\""), &format!("\"{current}\""));
    assert_eq!(fs::read_to_string(&target).unwrap(), updated);
    let undo = [
        "pull-undo",
        "dev",
        MERGE_FILE,
        directory,
        "--refresh-refs",
        "KEY_NAME",
    ];
    fs::remove_file(&prior).unwrap();
    project.run(&undo, b"", false);
    assert_eq!(fs::read_to_string(&target).unwrap(), updated);
    fs::write(&prior, serde_json::to_vec(&previous).unwrap()).unwrap();
    fs::set_permissions(&prior, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(project.check(&undo)["restored"], true);
    assert_eq!(fs::read_to_string(&target).unwrap(), original);
    assert_eq!(fs::metadata(&target).unwrap().ino(), inode);
}

const RC_BEFORE: &str = "# DevKey references only. Review before direnv allow.\nexport KEY_NAME='op://Previous Vault/Sample Test API/sample-app-dev/KEY_NAME'\n";
const RC_PRIMARY: &str =
    "LOCAL=CANARY\nKEY_NAME=\"op://Demo Vault/Sample Test API/sample-app-dev/KEY_NAME\"\n";
const RC_PLAN: &[&str] = &[
    "pull-merge-plan",
    "dev",
    ".envrc",
    "--refresh-refs",
    "KEY_NAME",
    "--from",
    MERGE_FILE,
    "--shipkey-list",
];

fn refresh_project() -> (Project, Project) {
    let (project, recovery) = merge_project(RC_PRIMARY);
    let mut previous = sample();
    previous["vault"] = json!("Previous Vault");
    for (name, bytes) in [
        (
            "shipkey.previous.json",
            serde_json::to_vec(&previous).unwrap(),
        ),
        (".envrc", RC_BEFORE.as_bytes().to_vec()),
    ] {
        let file = project.0.join(name);
        fs::write(&file, bytes).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    (project, recovery)
}

#[test]
fn pull_refresh_envrc_only_exchanges_the_exact_old_script_after_primary_review() {
    use std::os::unix::fs::MetadataExt;
    let (p, r) = refresh_project();
    let dir = r.0.to_str().unwrap();
    let rc = p.0.join(".envrc");
    let inode = fs::metadata(&rc).unwrap().ino();
    let primary = p.0.join(MERGE_FILE);
    let data = MERGE_LIST.as_bytes();
    let plan: Value = serde_json::from_slice(&p.run(RC_PLAN, data, true).stdout).unwrap();
    assert_eq!(plan["refreshPositions"], json!([2]));
    assert_eq!(plan["companionOf"], MERGE_FILE);
    assert_eq!(plan["primaryChecked"], true);
    assert_eq!(plan["direnvInvoked"], false);
    assert_eq!(plan["changed"], false);
    let pin = plan["selectionSha256"].as_str().unwrap();
    let mut write = [
        "pull-merge",
        "dev",
        ".envrc",
        dir,
        "--refresh-refs",
        "KEY_NAME",
        "--sha256",
        pin,
        "--from",
        MERGE_FILE,
        "--shipkey-list",
    ];
    for changed in [
        RC_BEFORE.replace("Previous Vault", "Unrelated Vault"),
        RC_BEFORE.replace("-dev/", "-prod/"),
        format!("{RC_BEFORE}# local comment\n"),
        format!("{RC_BEFORE}touch CANARY\n"),
        RC_BEFORE.replace("KEY_NAME=", "A_CANARY="),
    ] {
        fs::write(&rc, &changed).unwrap();
        p.run(&write, data, false);
        assert_eq!(fs::read_to_string(&rc).unwrap(), changed);
        assert!(!p.0.join("CANARY").exists());
    }
    fs::write(&rc, RC_BEFORE).unwrap();
    fs::write(&primary, RC_PRIMARY.replace("Demo Vault", "Previous Vault")).unwrap();
    p.run(&write, data, false);
    fs::write(&primary, RC_PRIMARY).unwrap();
    let mut wrong = write;
    wrong[7] = "invalid";
    p.run(&wrong, data, false);
    fs::write(p.0.join("wrangler.toml"), "").unwrap();
    write[9] = ".dev.vars";
    fs::rename(&primary, p.0.join(".dev.vars")).unwrap();
    p.run(&write, data, false);
    fs::remove_file(p.0.join("wrangler.toml")).unwrap();
    fs::rename(p.0.join(".dev.vars"), &primary).unwrap();
    write[9] = MERGE_FILE;
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(&rc).unwrap(), RC_BEFORE);
    p.run(&write, data, true);
    let after = RC_BEFORE.replace("Previous Vault", "Demo Vault");
    assert_eq!(fs::read_to_string(&rc).unwrap(), after);
    assert_eq!(fs::read_to_string(&primary).unwrap(), RC_PRIMARY);
    let mut verify = [
        "pull-merge-check",
        "dev",
        ".envrc",
        dir,
        "--refresh-refs",
        "KEY_NAME",
        "--from",
        MERGE_FILE,
    ];
    fs::remove_file(&primary).unwrap();
    assert_eq!(p.check(&verify)["checked"], true);
    verify[0] = "pull-undo";
    fs::write(p.0.join("wrangler.toml"), "").unwrap();
    verify[7] = ".dev.vars";
    p.refuses(&verify);
    fs::remove_file(p.0.join("wrangler.toml")).unwrap();
    verify[7] = MERGE_FILE;
    fs::write(&rc, format!("{after}# local edits\n")).unwrap();
    p.refuses(&verify);
    fs::write(&rc, after).unwrap();
    let report = p.check(&verify);
    assert_eq!(report["restored"], true);
    assert_eq!(report["primaryChecked"], false);
    assert_eq!(fs::metadata(&rc).unwrap().ino(), inode);
    assert_eq!(fs::read_to_string(&rc).unwrap(), RC_BEFORE);
    assert!(!primary.exists());
    p.refuses(&verify);
}

#[test]
fn pull_refresh_envrc_rejects_implicit_modes_extra_exports_and_unsafe_files() {
    let (p, _r) = refresh_project();
    let data = MERGE_LIST.as_bytes();
    let rc = p.0.join(".envrc");
    for args in [
        vec!["--fields", "KEY_NAME", "--from", MERGE_FILE],
        vec!["--from", MERGE_FILE],
        vec!["--refresh-refs", "KEY_NAME"],
        vec!["--refresh-refs", "KEY_NAME", "--from", ".dev.vars"],
        vec![
            "--refresh-refs",
            "KEY_NAME",
            "KEY_NAME",
            "--from",
            MERGE_FILE,
        ],
    ] {
        let mut plan = RC_PLAN[..3].to_vec();
        plan.extend(args);
        plan.push("--shipkey-list");
        p.run(&plan, data, false);
    }
    let extra = RC_BEFORE.replace("export KEY_NAME", "export A_CANARY='op://Previous Vault/Sample Test API/sample-app-dev/A_CANARY'\nexport KEY_NAME");
    fs::write(&rc, extra).unwrap();
    p.run(RC_PLAN, data, false);
    fs::write(&rc, RC_BEFORE).unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o644)).unwrap();
    p.run(RC_PLAN, data, false);
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
    let backup = p.0.join("linked");
    fs::hard_link(&rc, &backup).unwrap();
    p.run(RC_PLAN, data, false);
    fs::remove_file(&rc).unwrap();
    symlink(&backup, &rc).unwrap();
    p.run(RC_PLAN, data, false);
    assert_eq!(fs::read_to_string(backup).unwrap(), RC_BEFORE);
}

#[test]
fn worker_environment_pins_scope_review_status_and_rotation() {
    let p = Project::new();
    let (mut config, mut input) = status_case();
    config["rotation"] = rotation_config()["rotation"].clone();
    config["targets"]["cloudflare"]["live"] = json!(["KEY_NAME"]);
    config["devkeyWorkerEnvironments"] = json!({"live":"prod","worker-canary":"dev"});
    p.configure(&config);
    p.refuses(&["target", "prod", "cloudflare", "worker-canary"]);
    p.refuses(&["target", "dev", "cloudflare", "live"]);
    p.refuses(&["target", "production", "cloudflare", "live"]);
    assert_eq!(
        p.check(&["target", "prod", "cloudflare", "live"])["requiredNames"],
        1
    );
    assert!(
        p.run(&["audit", "dev", "cloudflare", "live"], WORKER, false)
            .stdout
            .is_empty()
    );
    let report = project_report(&p, &input, true);
    assert_eq!(
        report["workerEnvironments"],
        json!({"boundHere":1,"excluded":1,"unbound":0})
    );
    assert_eq!(
        p.check(&["target", "dev", "cloudflare", "worker-canary"])["environmentBound"],
        true
    );
    config["devkeyWorkerEnvironments"] = json!({"live":"prod"});
    p.configure(&config);
    assert_eq!(
        p.check(&["target", "dev", "cloudflare", "worker-canary"])["environmentBound"],
        false
    );
    assert_eq!(
        project_report(&p, &input, true)["workerEnvironments"],
        json!({"boundHere":0,"excluded":1,"unbound":1})
    );
    assert_eq!(report["destinations"].as_array().unwrap().len(), 3);
    assert_eq!(report["destinations"][2]["destinationPosition"], 2);
    input["targets"]["cloudflare"]["live"] = json!([]);
    assert!(
        p.run(PROJECT_STATUS, &serde_json::to_vec(&input).unwrap(), false)
            .stdout
            .is_empty()
    );
    let rotation = p.rotate(&[], b"", true);
    let workers: Vec<_> = rotation["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["kind"] == "cloudflare")
        .collect();
    assert_eq!(workers.len(), 1);
    assert_eq!(workers[0]["destinationPosition"], 2);
    for invalid in [
        json!(null),
        json!([]),
        json!({}),
        json!({"live":null}),
        json!({"live":"production"}),
        json!({"unknown":"dev"}),
        json!({"live":"../prod"}),
    ] {
        config["devkeyWorkerEnvironments"] = invalid;
        p.configure(&config);
        p.refuses(&["target", "dev", "cloudflare", "worker-canary"]);
    }
}

#[test]
fn github_source_scopes_audit_status_and_rotation_with_stable_positions() {
    let p = Project::new();
    let (mut config, mut input) = status_case();
    config["rotation"] = rotation_config()["rotation"].clone();
    config["devkeyGitHubSources"] = json!({"example/one":"prod","example/two":"dev"});
    config["devkeyWorkerEnvironments"] = json!({"worker-canary":"dev"});
    p.configure(&config);
    p.refuses(&["target", "dev", "github", "example/one"]);
    p.refuses(&["target", "prod", "github", "example/two"]);
    assert!(
        p.run(
            &["audit", "prod", "github", "example/two"],
            br#"[{"name":"KEY_NAME"}]"#,
            false
        )
        .stdout
        .is_empty()
    );
    assert_eq!(
        p.check(&["target", "dev", "github", "example/two"])["environmentBound"],
        true
    );
    assert!(
        p.run(PROJECT_STATUS, &serde_json::to_vec(&input).unwrap(), false)
            .stdout
            .is_empty()
    );
    input["targets"]["github"]
        .as_object_mut()
        .unwrap()
        .remove("example/one");
    let report = project_report(&p, &input, true);
    assert_eq!(
        report["githubSources"],
        json!({"boundHere":1,"excluded":1,"unbound":0})
    );
    assert_eq!(
        report["workerEnvironments"],
        json!({"boundHere":1,"excluded":0,"unbound":0})
    );
    assert_eq!(report["destinations"][0]["destinationPosition"], 2);
    let rotation = p.rotate(&[], b"", true);
    let repos: Vec<_> = rotation["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["kind"] == "github")
        .collect();
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0]["destinationPosition"], 2);
    config["devkeyGitHubSources"] = json!({"example/one":"prod"});
    p.configure(&config);
    assert_eq!(
        p.check(&["target", "dev", "github", "example/two"])["environmentBound"],
        false
    );
    assert_eq!(
        project_report(&p, &input, true)["githubSources"],
        json!({"boundHere":0,"excluded":1,"unbound":1})
    );
    for invalid in [
        json!(null),
        json!({}),
        json!({"example/one":"production"}),
        json!({"EXAMPLE/one":"dev"}),
        json!({"example/missing":"dev"}),
        json!({"example/one":5}),
    ] {
        config["devkeyGitHubSources"] = invalid;
        p.configure(&config);
        p.refuses(&["target", "dev", "github", "example/two"]);
    }
    config["devkeyGitHubSources"] = json!({"example/one":"prod"});
    config["targets"]["github"]["EXAMPLE/one"] = json!(["KEY_NAME"]);
    p.configure(&config);
    p.refuses(&["target", "dev", "github", "example/two"]);
}

#[test]
fn worker_pin_comparison_is_offline_explicit_and_redacted() {
    let p = Project::new();
    let mut cfg = sample();
    cfg["targets"]["cloudflare"] = json!({"demo-worker":["KEY_NAME"],"demo-other":["KEY_NAME"]});
    let account = "a".repeat(32);
    let tag = "b".repeat(32);
    let digest = "df03719faf34507bd466029bc8f7702dbfa920c8a0eb1c527e0304e85f80473d";
    let mut check = [
        "target",
        "dev",
        "cloudflare",
        "demo-worker",
        "--worker-pin",
        &account,
        &tag,
    ];
    p.configure(&cfg);
    p.refuses(&check);
    cfg["devkeyWorkerEnvironments"] = json!({"demo-worker":"dev"});
    cfg["devkeyWorkerIdentities"] = json!({"demo-worker":digest});
    p.configure(&cfg);
    let untested = p.check(&check[..4]);
    assert_eq!(untested["workerIdentityBound"], true);
    assert!(untested.get("workerPinMatched").is_none());
    assert_eq!(
        p.check(&["target", "dev", "cloudflare", "demo-other"])["workerIdentityBound"],
        false
    );
    for action in ["target", "audit"] {
        check[0] = action;
        let out = p.run(&check, WORKER, true);
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["workerPinMatched"], true);
        assert_eq!(report["environmentBound"], true);
        assert_eq!(report["checkedNames"], action == "audit");
        assert_eq!(report["valuesVerified"], false);
        for word in [account.as_str(), tag.as_str(), digest, "demo-worker"] {
            assert!(!report.to_string().contains(word));
        }
        for (index, value) in [
            (1, "prod"),
            (2, "github"),
            (3, "demo-other"),
            (5, "cccccccccccccccccccccccccccccccc"),
            (6, "dddddddddddddddddddddddddddddddd"),
        ] {
            let mut bad = check;
            bad[index] = value;
            let err = p.run(&bad, WORKER, false);
            assert!(err.stdout.is_empty());
            for word in [account.as_str(), tag.as_str(), digest, "demo-worker"] {
                assert!(!String::from_utf8_lossy(&err.stderr).contains(word));
            }
        }
    }
    for invalid in [
        json!(null),
        json!({}),
        json!([]),
        json!({"missing":digest}),
        json!({"demo-worker":digest.to_uppercase()}),
        json!({"demo-worker":"0".repeat(64)}),
        json!({"demo-worker":true}),
    ] {
        cfg["devkeyWorkerIdentities"] = invalid;
        p.configure(&cfg);
        p.refuses(&["target", "dev", "cloudflare", "demo-worker"]);
    }
}

fn update_fixture() -> (Project, Project) {
    let (p, recovery) = refresh_project();
    let old = RC_PRIMARY
        .strip_prefix("LOCAL=CANARY\n")
        .unwrap()
        .replace("Demo Vault", "Previous Vault");
    fs::write(p.0.join(MERGE_FILE), old).unwrap();
    (p, recovery)
}

fn update_pin(project: &Project, dir: &str) -> String {
    let output = project.run(
        &["pull-update-plan", "dev", dir, "KEY_NAME", "--shipkey-list"],
        MERGE_LIST.as_bytes(),
        true,
    );
    let plan: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["phase"], "original");
    assert_eq!(plan["selectedPositions"], json!([2]));
    assert_eq!(plan["refreshPositions"], json!([2]));
    assert_eq!(plan["vaultNameCompared"], false);
    assert_eq!(plan["inventoryChecked"], true);
    assert_eq!(plan["changed"], false);
    assert_eq!(plan["target"], MERGE_FILE);
    assert_eq!(plan["secondary"], ".envrc");
    plan["sha256"].as_str().unwrap().to_owned()
}

// Simulate loss of the process immediately after one of the two swaps.
// Preserve the file identities, including those in the recovery directory.
fn swap_fixture(first: &std::path::Path, second: &std::path::Path) {
    let temp = second.with_extension("fixture");
    fs::rename(first, &temp).unwrap();
    fs::rename(second, first).unwrap();
    fs::rename(temp, second).unwrap();
}

#[test]
fn pull_update_resumes_or_reverses_a_verified_partial_pair() {
    use std::os::unix::fs::MetadataExt;
    let (p, r) = update_fixture();
    let dir = r.0.to_str().unwrap();
    let primary = p.0.join(MERGE_FILE);
    let rc = p.0.join(".envrc");
    let versions = || {
        [primary.as_path(), rc.as_path()]
            .map(|name| (fs::metadata(name).unwrap().ino(), fs::read(name).unwrap()))
    };
    let original = versions();
    let pin = update_pin(&p, dir);
    let status = [
        "pull-update-status",
        "dev",
        &pin,
        dir,
        "KEY_NAME",
        "--shipkey-list",
    ];
    let mut write = status;
    write[0] = "pull-update";
    let mut undo = status;
    undo[0] = "pull-update-undo";
    let update = || -> Value {
        serde_json::from_slice(&p.run(&write, MERGE_LIST.as_bytes(), true).stdout).unwrap()
    };
    assert_eq!(p.check(&status)["phase"], "original");
    p.refuses(&undo);
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    assert_eq!(update()["complete"], true);
    let updated = versions();
    assert_ne!(updated, original);
    assert_eq!(
        fs::read_to_string(&rc).unwrap(),
        RC_BEFORE.replace("Previous Vault", "Demo Vault")
    );
    assert_eq!(
        fs::read_to_string(&primary).unwrap(),
        RC_PRIMARY.strip_prefix("LOCAL=CANARY\n").unwrap()
    );
    assert_eq!(p.check(&status)["phase"], "updated");
    assert_eq!(update()["changed"], false);
    assert_eq!(versions(), updated);
    for resume in [true, false] {
        swap_fixture(&rc, &r.0.join("DevKey.envrc"));
        let partial = p.check(&status);
        assert_eq!(partial["phase"], "primaryUpdated");
        assert_eq!(partial["complete"], false);
        assert_eq!(versions(), [updated[0].clone(), original[1].clone()]);
        if resume {
            assert_eq!(update()["before"], "primaryUpdated");
            assert_eq!(versions(), updated);
        } else {
            assert_eq!(p.check(&undo)["restored"], true);
            assert_eq!(versions(), original);
        }
    }
    assert_eq!(p.check(&status)["phase"], "prepared");
    assert_eq!(p.check(&undo)["changed"], false);
    assert_eq!(update()["before"], "prepared");
    assert_eq!(p.check(&undo)["restored"], true);
    assert_eq!(versions(), original);
}

#[test]
fn pull_update_rejects_drift_and_never_touches_custom_files() {
    let (p, r) = update_fixture();
    let dir = r.0.to_str().unwrap();
    let pin = update_pin(&p, dir);
    let data = MERGE_LIST.as_bytes();
    let write = [
        "pull-update",
        "dev",
        &pin,
        dir,
        "KEY_NAME",
        "--shipkey-list",
    ];
    let primary = p.0.join(MERGE_FILE);
    let rc = p.0.join(".envrc");
    let before = fs::read(&primary).unwrap();
    for bad in [
        "echo CANARY\n",
        "export KEY_NAME=CANARY\n",
        &format!("{RC_BEFORE}touch CANARY\n"),
    ] {
        fs::write(&rc, bad).unwrap();
        p.run(&write, data, false);
        assert_eq!(fs::read_to_string(&rc).unwrap(), bad);
        assert_eq!(fs::read(&primary).unwrap(), before);
        assert!(!p.0.join("CANARY").exists());
    }
    fs::write(&rc, RC_BEFORE).unwrap();
    let other = Project::new();
    let mut wrong = write;
    wrong[3] = other.0.to_str().unwrap();
    p.run(&wrong, data, false);
    p.run(&write[..5], data, false);
    p.run(&write, b"Found 0 keys:\n", false);
    p.run(
        &[
            "pull-update",
            "dev",
            &pin,
            dir,
            "KEY_NAME",
            "KEY_NAME",
            "--shipkey-list",
        ],
        data,
        false,
    );
    let template = p.0.join(".env.example");
    fs::write(&template, "KEY_NAME=\n").unwrap();
    p.run(
        &[
            "pull-update",
            "dev",
            &pin,
            dir,
            "--template",
            ".env.example",
            "--shipkey-list",
        ],
        data,
        false,
    );
    let extra = p.0.join("alias");
    fs::hard_link(&primary, &extra).unwrap();
    p.run(&write, data, false);
    fs::remove_file(extra).unwrap();
    fs::rename(&rc, p.0.join("saved")).unwrap();
    symlink("saved", &rc).unwrap();
    p.run(&write, data, false);
    fs::remove_file(&rc).unwrap();
    fs::rename(p.0.join("saved"), &rc).unwrap();
    fs::write(r.0.join("DevKey.primary"), "CANARY").unwrap();
    p.run(&write, data, false);
    fs::remove_file(r.0.join("DevKey.primary")).unwrap();
    let extra = p.0.join("held");
    fs::rename(&primary, &extra).unwrap();
    fs::write(&primary, &before).unwrap();
    fs::set_permissions(&primary, fs::Permissions::from_mode(0o600)).unwrap();
    p.run(&write, data, false);
    assert_ne!(pin, update_pin(&p, dir));
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    assert_eq!(fs::read_to_string(rc).unwrap(), RC_BEFORE);
    assert_eq!(fs::read(primary).unwrap(), before);
}

#[test]
fn pull_update_refuses_unsealed_recovery_replacement_and_reverse_order() {
    let (p, r) = update_fixture();
    let dir = r.0.to_str().unwrap();
    let pin = update_pin(&p, dir);
    let write = [
        "pull-update",
        "dev",
        &pin,
        dir,
        "KEY_NAME",
        "--shipkey-list",
    ];
    p.run(&write, MERGE_LIST.as_bytes(), true);
    let primary = p.0.join(MERGE_FILE);
    let rc = p.0.join(".envrc");
    let check = || {
        let original = [fs::read(&primary).unwrap(), fs::read(&rc).unwrap()];
        for action in ["pull-update", "pull-update-status", "pull-update-undo"] {
            let mut action_args = write;
            action_args[0] = action;
            assert!(
                p.run(&action_args, MERGE_LIST.as_bytes(), false)
                    .stdout
                    .is_empty()
            );
        }
        assert_eq!(
            original,
            [fs::read(&primary).unwrap(), fs::read(&rc).unwrap()]
        );
    };
    let swap = r.0.join("DevKey.primary");
    swap_fixture(&primary, &swap);
    check();
    swap_fixture(&primary, &swap);
    let receipt = r.0.join("DevKey.check");
    let saved = fs::read(&receipt).unwrap();
    fs::write(&receipt, [0; 32]).unwrap();
    check();
    fs::write(&receipt, saved).unwrap();
    let script = fs::read(&rc).unwrap();
    fs::write(&rc, "echo CANARY\n").unwrap();
    check();
    fs::write(&rc, &script).unwrap();
    fs::rename(&rc, p.0.join("original")).unwrap();
    fs::write(&rc, &script).unwrap();
    fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
    check();
}

#[test]
fn pull_update_distinguishes_selected_from_changed_positions() {
    let (p, r) = update_fixture();
    let dir = r.0.to_str().unwrap();
    let old = json!({"project":"sample-app","vault":"Demo Vault","providers":{
        "Sample (Test) [API]":{"fields":["A_CANARY"]},"Previous":{"fields":["KEY_NAME"]}}});
    let path = p.0.join("shipkey.previous.json");
    fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let a = "op://Demo Vault/Sample Test API/sample-app-dev/A_CANARY";
    let b = "op://Demo Vault/Previous/sample-app-dev/KEY_NAME";
    let primary = format!("A_CANARY=\"{a}\"\nKEY_NAME=\"{b}\"\n");
    let script = format!(
        "# DevKey references only. Review before direnv allow.\nexport A_CANARY='{a}'\nexport KEY_NAME='{b}'\n"
    );
    fs::write(p.0.join(MERGE_FILE), &primary).unwrap();
    fs::write(p.0.join(".envrc"), &script).unwrap();
    let data = MERGE_LIST.as_bytes();
    let proposed = p.run(
        &[
            "pull-update-plan",
            "dev",
            dir,
            "KEY_NAME",
            "A_CANARY",
            "--shipkey-list",
        ],
        data,
        true,
    );
    let plan: Value = serde_json::from_slice(&proposed.stdout).unwrap();
    assert_eq!(plan["selectedPositions"], json!([1, 2]));
    assert_eq!(plan["refreshPositions"], json!([2]));
    let update = [
        "pull-update",
        "dev",
        plan["sha256"].as_str().unwrap(),
        dir,
        "A_CANARY",
        "KEY_NAME",
        "--shipkey-list",
    ];
    let mut drift = old.clone();
    drift["providers"]["Unselected"] = json!({"fields":["OTHER_CANARY"]});
    fs::write(&path, serde_json::to_vec(&drift).unwrap()).unwrap();
    p.run(&update, data, false);
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    p.run(&update, data, true);
    for (file, content) in [(MERGE_FILE, primary), (".envrc", script)] {
        assert_eq!(
            fs::read_to_string(p.0.join(file)).unwrap(),
            content.replace("/Previous/", "/Sample Test API/")
        );
    }
}

#[test]
fn pull_update_dev_vars_verifies_every_interruption_and_reverses_in_order() {
    use std::os::unix::fs::MetadataExt;
    let (p, r) = update_fixture();
    let dir = r.0.to_str().unwrap();
    let files = [MERGE_FILE, ".dev.vars", ".envrc"].map(|name| p.0.join(name));
    let backups = ["DevKey.primary", "DevKey.vars", "DevKey.envrc"].map(|name| r.0.join(name));
    fs::copy(&files[0], &files[1]).unwrap();
    let versions = || {
        files
            .each_ref()
            .map(|f| (fs::metadata(f).unwrap().ino(), fs::read(f).unwrap()))
    };
    let original = versions();
    let data = MERGE_LIST.as_bytes();
    let flags = [dir, "KEY_NAME", "--with-dev-vars", "--shipkey-list"];
    let plan: Value = serde_json::from_slice(
        &p.run(
            &[&["pull-update-plan", "dev"][..], &flags].concat(),
            data,
            true,
        )
        .stdout,
    )
    .unwrap();
    assert_eq!(plan["secondary"], ".dev.vars");
    assert_eq!(plan["tertiary"], ".envrc");
    let pin = plan["sha256"].as_str().unwrap();
    assert_ne!(update_pin(&p, dir), pin);
    let call = |action: &str, ok| {
        let args = [&[action, "dev", pin][..], &flags].concat();
        let reply = p.run(&args, if action == "pull-update" { data } else { b"" }, ok);
        if ok {
            serde_json::from_slice::<Value>(&reply.stdout).unwrap()
        } else {
            assert!(reply.stdout.is_empty());
            Value::Null
        }
    };
    assert_eq!(call("pull-update", true)["complete"], true);
    let replaced = versions();
    assert_eq!(replaced[0].1, replaced[1].1);
    assert_ne!(replaced[0].1, original[0].1);
    // A non-prefix mix and a swap of two byte-identical backups both fail.
    for (a, b) in [
        (&files[1], &backups[1]),
        (&backups[0], &backups[1]),
        (&files[0], &files[1]),
    ] {
        swap_fixture(a, b);
        let mixed = versions();
        for action in ["pull-update-status", "pull-update-undo", "pull-update"] {
            call(action, false);
            assert_eq!(versions(), mixed);
        }
        swap_fixture(a, b);
    }
    for (n, phase) in [
        (2, "devVarsUpdated"),
        (1, "primaryUpdated"),
        (0, "prepared"),
    ] {
        for resume in [true, false] {
            for i in (n..3).rev() {
                swap_fixture(&files[i], &backups[i]);
            }
            assert_eq!(call("pull-update-status", true)["phase"], phase);
            assert_eq!(versions()[..n], replaced[..n]);
            assert_eq!(versions()[n..], original[n..]);
            if !resume {
                assert_eq!(call("pull-update-undo", true)["restored"], true);
                assert_eq!(versions(), original);
            }
            assert_eq!(call("pull-update", true)["complete"], true);
            assert_eq!(versions(), replaced);
        }
    }
    assert_eq!(call("pull-update-undo", true)["restored"], true);
    assert_eq!(versions(), original);
}

#[test]
fn pull_update_dev_vars_requires_an_existing_exact_companion_and_explicit_scope() {
    let (p, r) = update_fixture();
    let dir = r.0.to_str().unwrap();
    let primary = p.0.join(MERGE_FILE);
    let vars = p.0.join(".dev.vars");
    let rc = p.0.join(".envrc");
    let data = MERGE_LIST.as_bytes();
    let contents = fs::read(&primary).unwrap();
    let plan = [
        "pull-update-plan",
        "dev",
        dir,
        "KEY_NAME",
        "--with-dev-vars",
        "--no-envrc",
        "--shipkey-list",
    ];
    let refuse = || {
        assert!(p.run(&plan, data, false).stdout.is_empty());
        assert_eq!(fs::read(&primary).unwrap(), contents);
        assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    };
    refuse();
    assert!(!vars.exists());
    std::os::unix::fs::symlink(&primary, &vars).unwrap();
    refuse();
    fs::remove_file(&vars).unwrap();
    fs::hard_link(&primary, &vars).unwrap();
    refuse();
    fs::remove_file(&vars).unwrap();
    fs::copy(&primary, &vars).unwrap();
    fs::set_permissions(&vars, fs::Permissions::from_mode(0o644)).unwrap();
    refuse();
    fs::set_permissions(&vars, fs::Permissions::from_mode(0o600)).unwrap();
    for bad in [
        "KEY_NAME=CANARY\n",
        "",
        "KEY_NAME=\"op://Previous Vault/Sample Test API/sample-app-prod/KEY_NAME\"\n",
    ] {
        fs::write(&vars, bad).unwrap();
        refuse();
        assert_eq!(fs::read(&vars).unwrap(), bad.as_bytes());
    }
    fs::write(&vars, &contents).unwrap();
    let full = [
        "pull-update-plan",
        "dev",
        dir,
        "KEY_NAME",
        "--with-dev-vars",
        "--shipkey-list",
    ];
    let full: Value = serde_json::from_slice(&p.run(&full, data, true).stdout).unwrap();
    let review: Value = serde_json::from_slice(&p.run(&plan, data, true).stdout).unwrap();
    let pin = review["sha256"].as_str().unwrap();
    assert_ne!(full["sha256"], pin);
    assert_eq!(review["secondary"], ".dev.vars");
    assert_eq!(review.get("tertiary"), Some(&Value::Null));
    for flags in [
        vec![],
        vec!["--with-dev-vars"],
        vec!["--no-envrc"],
        vec!["--with-dev-vars", "--with-dev-vars"],
        vec!["--no-envrc", "--with-dev-vars"],
    ] {
        let args = [
            &["pull-update", "dev", pin, dir, "KEY_NAME"][..],
            &flags,
            &["--shipkey-list"],
        ]
        .concat();
        assert!(p.run(&args, data, false).stdout.is_empty());
    }
    assert_eq!(fs::read_dir(&r.0).unwrap().count(), 0);
    fs::remove_file(&rc).unwrap();
    std::os::unix::fs::symlink("CANARY", &rc).unwrap();
    let mut update = [&["pull-update", "dev", pin][..], &plan[2..]].concat();
    p.run(&update, data, true);
    assert_eq!(fs::read(&primary).unwrap(), fs::read(&vars).unwrap());
    assert_ne!(fs::read(&primary).unwrap(), contents);
    update[0] = "pull-update-undo";
    assert_eq!(p.check(&update)["restored"], true);
    assert_eq!(fs::read(&vars).unwrap(), contents);
    assert_eq!(fs::read_link(&rc).unwrap(), PathBuf::from("CANARY"));
}
