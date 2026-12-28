//! Only synthetic, isolated inputs. No actual developer environment is read.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt, symlink},
        net::UnixListener,
    },
    path::PathBuf,
    process::{Command, Output},
};

fn helper() -> std::ffi::OsString {
    std::env::var_os("DEVKEY_TEST_HELPER").unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into())
}

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        let path = PathBuf::from("/tmp").join(devkey::random());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(helper())
            .env_clear()
            .current_dir(&self.0)
            .arg("scan")
            .args(args)
            .output()
            .unwrap()
    }
    fn fail(&self, args: &[&str]) {
        let out = self.run(args);
        assert!(!out.status.success() && out.stdout.is_empty());
        let message = String::from_utf8(out.stderr).unwrap();
        assert!(
            !message.contains("CANARY")
                && !message.contains(".env.")
                && !message.contains("panicked")
        );
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn compares_by_name_but_never_prints_names_values_or_paths() {
    let dir = Project::new();
    let a = ".env.example";
    let b = ".dev.vars.CANARY";
    fs::write(dir.0.join(a), "# demo\nOPENAI_CANARY=\nMISSING_CANARY=\n").unwrap();
    let input = "\u{feff}export OPENAI_CANARY='op://CANARY/a/b' # test\r\nOTHER_CANARY=\"first\r\nOPENAI_CANARY=hidden\r\nlast\" # no\r\nOTHER_CANARY=  # empty\r\n";
    fs::write(dir.0.join(b), input).unwrap();
    fs::set_permissions(dir.0.join(a), fs::Permissions::from_mode(0o640)).unwrap();
    fs::set_permissions(dir.0.join(b), fs::Permissions::from_mode(0o600)).unwrap();
    let report = dir.run(&["--compare", a, b]);
    assert!(report.status.success() && report.stderr.is_empty());
    let expected = json!({
        "files":[
            {"index":1,"template":true,"groupOrOtherReadBit":true,"rows":[
                {"line":2,"kind":"empty","provider":"OpenAI"},
                {"line":3,"kind":"empty","provider":"General"}]},
            {"index":2,"template":false,"groupOrOtherReadBit":false,"rows":[
                {"line":1,"kind":"referenceLike","provider":"OpenAI"},
                {"line":2,"kind":"literal","provider":"General"},
                {"line":5,"kind":"empty","provider":"General","duplicateOf":2}]}],
        "difference":{"missingTemplateLines":[3],"extraLocalLines":[2]},
        "literalCount":1,"duplicateCount":1,"checkPassed":false
    });
    assert_eq!(
        serde_json::from_slice::<Value>(&report.stdout).unwrap(),
        expected
    );
    let check = dir.run(&["--check", "--compare", a, b]);
    assert!(!check.status.success());
    assert_eq!(check.stdout, report.stdout);
    assert!(!String::from_utf8(check.stderr).unwrap().contains("CANARY"));
    assert_eq!(fs::read(dir.0.join(b)).unwrap(), input.as_bytes());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
    fs::write(
        dir.0.join(b),
        "MISSING_CANARY=op://demo/a/b\nOPENAI_CANARY=op://demo/other/key",
    )
    .unwrap();
    let clean = dir.run(&["--check", "--compare", a, b]);
    assert!(clean.status.success() && clean.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&clean.stdout).unwrap()["checkPassed"],
        true
    );
    dir.fail(&["--compare", b, a]);
    dir.fail(&[a, a]);
}

#[test]
fn inventory_matches_shipkey_5f0f7d6_synthetic_fixtures() {
    // Each expected row was produced by upstream parseDotenv and guessProvider
    // for this synthetic input. Exercise all 50 provider names and General.
    let expected = include_str!("fixtures/provider-hints.tsv");
    let samples = [
        "",
        "  # sample",
        "\"test\"",
        "op://demo/service/field",
        "'op://demo/item/section/field'",
        "local-value # note",
        "\"line 1\nDATA=inner\nline 3\"",
        "\"test\\\"#ok\" # sample",
        "'a\nb'",
    ];
    let mut lines = Vec::new();
    let mut responses = Vec::new();
    for (index, line) in expected.lines().enumerate() {
        let mut tuple = line.split('\t');
        let name = tuple.next().unwrap();
        responses.push((tuple.next().unwrap(), tuple.next().unwrap()));
        lines.push(format!(
            "{}{name}={}",
            if index % 2 == 1 { "export " } else { "" },
            samples[index % samples.len()]
        ));
    }
    let dir = Project::new();
    fs::write(dir.0.join(".env"), lines.join("\n").replace('\n', "\r\n")).unwrap();
    let out = dir.run(&[".env"]);
    assert!(out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = parsed["files"][0]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 139);
    assert_eq!(responses.len(), rows.len());
    assert_eq!(
        responses
            .iter()
            .map(|x| x.0)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        51
    );
    for (row, (provider, kind)) in rows.iter().zip(responses) {
        assert_eq!(row["provider"], provider);
        assert_eq!(row["kind"], kind);
    }
}

#[test]
fn errors_are_bounded_redacted_and_all_or_nothing() {
    let d = Project::new();
    let file = d.0.join(".env.CANARY");
    fs::write(d.0.join(".env"), "FIRST_CANARY=literal").unwrap();
    for bad in [
        b"export X=\"CANARY\nY=hidden".as_slice(),
        b"CANARY\0=1",
        b"no-key CANARY=1",
        b"1BAD=CANARY",
        b"X='CANARY' tail",
        b"X=CANARY\xff",
        b"CANARY=foo\\\nOTHER=1",
        b"CANARY=hello\rY=x",
    ] {
        fs::write(&file, bad).unwrap();
        d.fail(&[".env", ".env.CANARY"]);
    }
    for text in [
        "X=1\n".repeat(1025),
        "X".repeat(128 * 1024 + 1),
        format!("{}=CANARY", "X".repeat(257)),
    ] {
        fs::write(&file, text).unwrap();
        d.fail(&[".env.CANARY"]);
    }
    for text in [
        "# comment",
        "X=\nX=",
        "X=op://a/b",
        "X=op://a/b/c?CANARY",
        "X=op://a/b/c#CANARY",
        "X=op://a/b/c/..",
        "X=op://a//c",
        "X=op://a/b/c/d/e",
        "X=op://a /b/c",
        "X='op://a/b/c/d unexpected'",
        "X='op://a/ b/c/d'",
        "X=\x24{CANARY}",
        "X=\x24(touch CANARY)",
    ] {
        fs::write(&file, text).unwrap();
        let out = d.run(&["--check", ".env.CANARY"]);
        assert!(!out.status.success() && !String::from_utf8_lossy(&out.stdout).contains("CANARY"));
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["checkPassed"],
            false
        );
    }
    assert!(!d.0.join("CANARY").exists());
}

#[test]
fn refuses_links_non_regular_files_and_implicit_or_outside_inputs() {
    let d = Project::new();
    let path = d.0.join(".env");
    fs::write(&path, "NAME=CANARY").unwrap();
    symlink(&path, d.0.join(".env.link")).unwrap();
    fs::create_dir(d.0.join(".env.dir")).unwrap();
    let _listener = UnixListener::bind(d.0.join(".env.socket")).unwrap();
    for name in [
        "../.env",
        "./.env",
        "nested/.env",
        "config",
        "--system",
        ".env.link",
        ".env.dir",
        ".env.socket",
        ".dev.vars.missing",
    ] {
        d.fail(&[name]);
    }
    d.fail(&[]);
    d.fail(&[path.to_str().unwrap()]);
    fs::hard_link(&path, d.0.join(".dev.vars")).unwrap();
    d.fail(&[".dev.vars"]);
    d.fail(&[".env"]);
}

#[test]
fn project_combines_workflows_wrangler_and_dependencies_without_disclosing_inputs() {
    let p = Project::new();
    fs::create_dir_all(p.0.join(".github/workflows")).unwrap();
    fs::create_dir_all(p.0.join("CANARY/node_modules/pkg")).unwrap();
    fs::write(p.0.join("CANARY/node_modules/pkg/.env"), "INVALID").unwrap();
    fs::write(
        p.0.join("CANARY/.env.example"),
        "AWS_CANARY=\nSTRIPE_CANARY=op://CANARY/x/y\n",
    )
    .unwrap();
    fs::write(p.0.join("CANARY/package.json"),r#"{"devDependencies":{"stripe":"CANARY","@aws-sdk/client-s3":"CANARY","@supabase/supabase-js":"CANARY"},"scripts":{"test":"exit 1"}}"#).unwrap();
    fs::write(
        p.0.join("wrangler.toml"),
        "name='CANARY'\n[[env.dev.d1_databases]]\nbinding='CANARY'\n",
    )
    .unwrap();
    fs::write(
        p.0.join("CANARY/wrangler.jsonc"),
        r#"{
        // "ai": {}
        "routes": ["https://CANARY/*", /* CANARY */ ],
        "kv_namespaces": [{"binding":"CANARY\"//",}],
    }"#,
    )
    .unwrap();
    fs::write(
        p.0.join(".github/workflows/CANARY.yml"),
        r#"
on: push
jobs:
  test:
    env:
      ONE: ${{ secrets.CLOUDFLARE_CANARY || secrets['cloudflare_canary'] }}
      TWO: ${{ secrets.github_token }}
      # ${{ secrets.SUPABASE_CANARY }}
    steps:
      - uses: cloudflare/wrangler-action@v3
        with:
          command: |
            pages deploy CANARY
            r2 bucket list
      - uses: other/action@v1
        with:
          command: deploy
"#,
    )
    .unwrap();
    let out = p.run(&["--check", "--project"]);
    assert!(out.status.success(), "{out:?}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("CANARY") && out.stderr.is_empty());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["envFiles"][0]["template"], true);
    assert_eq!(report["workflowReferences"], json!({"Cloudflare":2}));
    assert_eq!(report["providers"], json!(["AWS", "Cloudflare", "Stripe"]));
    assert_eq!(report["wranglerFiles"], 2);
    assert_eq!(report["packageFiles"], 1);
    assert_eq!(report["workflowFiles"], 1);
    let hints = report["hints"].as_array().unwrap();
    assert_eq!(hints.len(), 9, "{hints:?}");
    for (permission, source) in [
        ("S3", "package.json"),
        ("Secret key (full API access)", "package.json"),
        ("Workers Scripts: Edit", "wrangler.toml"),
        ("D1: Edit", "wrangler.toml"),
        ("Workers Scripts: Edit", "wrangler.jsonc"),
        ("Workers KV Storage: Edit", "wrangler.jsonc"),
        ("Zone > Workers Routes: Edit", "wrangler.jsonc"),
        ("Cloudflare Pages: Edit", "workflow"),
        ("R2 Storage: Edit", "workflow"),
    ] {
        assert!(
            hints
                .iter()
                .any(|v| v["source"] == source && v["permission"] == permission)
        );
    }
}

#[test]
fn project_flags_unresolved_and_duplicate_inputs_without_reading_outside_project() {
    let p = Project::new();
    let outside = Project::new();
    fs::write(outside.0.join(".env"), "AWS_CANARY=CANARY").unwrap();
    symlink(&outside.0, p.0.join("other")).unwrap();
    fs::write(p.0.join(".env"), "CANARY=\nCANARY=CANARY\n").unwrap();
    p.fail(&["--project"]);
    fs::write(p.0.join("Cargo.toml"), "").unwrap();
    fs::create_dir_all(p.0.join(".github/workflows")).unwrap();
    fs::write(p.0.join(".github/workflows/test.yaml"),"jobs:\n  test:\n    secrets: inherit\n    if: secrets.OPENAI_CANARY != ''\n    env:\n      A: ${{ secrets[matrix.key] }}\n      B: ${{ 'secrets.STRIPE_CANARY' }}").unwrap();
    let out = p.run(&["--check", "--project"]);
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("CANARY"));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["providers"], json!(["General", "OpenAI"]));
    assert_eq!(v["workflowReferences"], json!({"OpenAI":1}));
    assert_eq!(v["unresolvedWorkflowReferences"], 2);
    assert_eq!(v["duplicateCount"], 1);
    assert_eq!(v["literalCount"], 1);
    assert_eq!(v["checkPassed"], false);
    assert_eq!(p.run(&["--project"]).stdout, out.stdout);
    symlink(outside.0.join(".env"), p.0.join(".env.link")).unwrap();
    p.fail(&["--project"]);
    p.fail(&["--project", "CANARY"]);
}

#[test]
fn project_invalid_configuration_and_links_fail_without_partial_report() {
    let p = Project::new();
    fs::create_dir_all(p.0.join(".github/workflows")).unwrap();
    fs::write(p.0.join("Cargo.toml"), "").unwrap();
    fs::write(p.0.join(".env"), "A=CANARY").unwrap();
    for (name, text) in [
        ("package.json", "{\"CANARY\":"),
        ("wrangler.toml", "[CANARY"),
        ("wrangler.jsonc", "{} /*CANARY"),
        ("wrangler.jsonc", "{,}"),
        ("wrangler.json", "{\"CANARY\":1,}"),
        (".github/workflows/CANARY.yml", "x: [CANARY"),
        (".github/workflows/CANARY.yml", "a: &x [CANARY]\nb: *x"),
    ] {
        let file = p.0.join(name);
        fs::write(&file, text).unwrap();
        p.fail(&["--project"]);
        fs::remove_file(&file).unwrap();
        symlink("../CANARY", &file).unwrap();
        p.fail(&["--project"]);
        fs::remove_file(file).unwrap();
    }
    for i in 0..128 {
        fs::write(p.0.join(format!(".env.{i}")), "A=").unwrap();
    }
    p.fail(&["--project"]);
}

#[test]
fn draft_preserves_existing_placements_and_never_publishes_env_values() {
    let p = Project::new();
    let config = json!({"project":"demo","vault":"private","backend":"bitwarden",
        "rotation":{"CUSTOM":{"rotator":"custom"}},"extra":{"nested":["a:b",{"x":true}]},
        "providers":{"Custom":{"fields":["OPENAI_CANARY"],"guide":"keep"},
                     "AWS":{"fields":["AWS_OLD"],"permissions":[{"permission":"manual","source":"prior"}]}},
        "targets":{"github":{"a/b":["AWS_OLD"]},"cloudflare":{"demo":{"renamed":"ref"}}}});
    let original = serde_json::to_vec(&config).unwrap();
    fs::write(p.0.join("shipkey.json"), &original).unwrap();
    fs::write(
        p.0.join("package.json"),
        r#"{"dependencies":{"@aws-sdk/client-s3":"1"}}"#,
    )
    .unwrap();
    fs::write(
        p.0.join(".env"),
        "OPENAI_CANARY=secret-value\nAWS_NEW=op://private/a/b\nAWS_OLD=\n",
    )
    .unwrap();
    fs::create_dir_all(p.0.join(".github/workflows")).unwrap();
    fs::write(
        p.0.join(".github/workflows/build.yml"),
        "env:\n  A: ${{ secrets.STRIPE_CANARY }}",
    )
    .unwrap();
    let draft = p.0.join("shipkey.draft.json");
    p.fail(&["--project", "--draft", "wrong"]);
    assert!(!draft.exists());
    let args = ["--project", "--draft", "demo"];
    let out = p.run(&args);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        json!({"draftCreated":true,"activeConfigChanged":false})
    );
    let mut expected = config;
    expected["providers"]["AWS"]["fields"] = json!(["AWS_OLD", "AWS_NEW"]);
    expected["providers"]["Stripe"] = json!({"fields":["STRIPE_CANARY"]});
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&draft).unwrap()).unwrap(),
        expected
    );
    assert_eq!(
        fs::metadata(&draft).unwrap().permissions().mode() & 0o777,
        0o600
    );
    p.fail(&args);
    assert_eq!(fs::read(p.0.join("shipkey.json")).unwrap(), original);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&draft).unwrap()).unwrap(),
        expected
    );
}

#[test]
fn draft_requires_unambiguous_config_and_separate_opt_in() {
    let p = Project::new();
    fs::write(p.0.join("wrangler.json"), r#"{"name":"demo","ai":{}}"#).unwrap();
    fs::write(p.0.join(".dev.vars"), "CLOUDFLARE_CANARY=secret-value\n").unwrap();
    let args = ["--project", "--draft", "demo"];
    let active = p.0.join("shipkey.json");
    let draft = p.0.join("shipkey.draft.json");
    for invalid in [
        r#"{"project":"demo","vault":"v","x":{"CANARY":true,"CANARY":2}}"#,
        r#"{"project":"demo","vault":"v","targets":{"github":{"CANARY":42}}}"#,
        r#"{"project":"demo","vault":"v","providers":{"x":{"fields":"CANARY"}}}"#,
        "null",
        "{",
    ] {
        fs::write(&active, invalid).unwrap();
        p.fail(&args);
        assert_eq!(fs::read_to_string(&active).unwrap(), invalid);
        assert!(!draft.exists());
    }
    fs::remove_file(&active).unwrap();
    symlink("CANARY", &active).unwrap();
    p.fail(&args);
    fs::remove_file(&active).unwrap();
    symlink("CANARY", &draft).unwrap();
    p.fail(&args);
    fs::remove_file(&draft).unwrap();
    p.fail(&["--check", "--project", "--draft", "demo"]);
    p.fail(&["--project", "--draft", "../CANARY"]);
    assert!(p.run(&["--project"]).status.success());
    assert!(!draft.exists());
    let out = p.run(&args);
    assert!(out.status.success(), "{out:?}");
    let config: Value = serde_json::from_slice(&fs::read(&draft).unwrap()).unwrap();
    assert_eq!(config["project"], "demo");
    assert_eq!(config["vault"], "shipkey");
    assert_eq!(
        config["providers"]["Cloudflare"]["fields"],
        json!(["CLOUDFLARE_CANARY"])
    );
    assert_eq!(
        config["providers"]["Cloudflare"]["permissions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(!active.exists());
}

#[test]
fn git_exposure_matches_real_tracked_ignored_and_visible_files_without_paths() {
    let dir = Project::new();
    let cmd = |program: &str| {
        let mut c = Command::new(program);
        c.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &dir.0)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&dir.0);
        c
    };
    assert!(cmd("git").args(["init", "-q"]).status().unwrap().success());
    let run = |args: &[&str]| {
        cmd("bash")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/check-git.sh"))
            .arg(helper())
            .args(args)
            .output()
            .unwrap()
    };
    fs::write(dir.0.join(".env"), "CANARY_NAME=CANARY_VALUE").unwrap();
    assert!(
        cmd("git")
            .args(["add", "--", ".env"])
            .status()
            .unwrap()
            .success()
    );
    fs::write(dir.0.join(".gitignore"), ".env\n.dev.vars\n").unwrap();
    fs::write(dir.0.join(".dev.vars"), "KEY=CANARY_VALUE").unwrap();
    fs::write(dir.0.join(".env.example"), "KEY=CANARY_VALUE").unwrap();
    let nested = dir.0.join("CANARY path\nfolder");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join(".env"), "KEY=CANARY_VALUE").unwrap();
    fs::write(nested.join(".env.CANARY"), "KEY=CANARY_VALUE").unwrap();
    fs::write(nested.join(".dev.vars.prod"), "KEY=op://CANARY/app/KEY").unwrap();
    let result = run(&[]);
    assert!(result.status.success() && result.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&result.stdout).contains("CANARY"));
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["git"],
        json!({
            "sourceVerified":false,"unmatchedPaths":0,"exposedFiles":2,
            "files":[
                {"fileIndex":1,"state":"ignored","exposedLiteral":false},
                {"fileIndex":2,"state":"tracked","exposedLiteral":true},
                {"fileIndex":3,"state":"not_ignored","exposedLiteral":false},
                {"fileIndex":4,"state":"not_ignored","exposedLiteral":false},
                {"fileIndex":5,"state":"ignored","exposedLiteral":false},
                {"fileIndex":6,"state":"not_ignored","exposedLiteral":true}
            ]
        })
    );
    let strict = run(&["--check"]);
    assert!(!strict.status.success() && strict.stdout == result.stdout);
    assert_eq!(
        fs::read(dir.0.join(".env")).unwrap(),
        b"CANARY_NAME=CANARY_VALUE"
    );
    assert!(!dir.0.join("shipkey.draft.json").exists());
}

#[test]
fn git_inventory_rejects_truncation_ambiguity_and_unreported_files() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = Project::new();
    fs::write(dir.0.join("Cargo.toml"), "").unwrap();
    fs::write(dir.0.join(".env"), "KEY=op://CANARY/app/KEY").unwrap();
    let run = |input: &[u8]| {
        let mut child = Command::new(helper())
            .env_clear()
            .current_dir(&dir.0)
            .args(["scan", "--check", "--project", "--git"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    };
    for raw in [
        b"".as_slice(),
        b"\0\0\0",
        b".env\0\0\0",
        b".env\0\0\0\0\0",
        b".env\0\0.env\0\0\0",
        b".env\0../.env\0\0\0\0",
        b".env\0CANARY\0\0\0\0",
        b".env\0\0\0\xff/.env\0\0",
    ] {
        let failed = run(raw);
        assert!(!failed.status.success() && failed.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&failed.stderr).contains("CANARY"));
    }
    let clean = run(b"\0\0.env\0\0");
    assert!(clean.status.success());
    let extra = run(b"CANARY/.env\0\0\0.env\0\0");
    assert!(!extra.status.success());
    let report: Value = serde_json::from_slice(&extra.stdout).unwrap();
    assert_eq!(report["git"]["unmatchedPaths"], 1);
    assert!(!String::from_utf8_lossy(&extra.stdout).contains("CANARY"));
    dir.fail(&["--project", "--git", "--draft", "demo"]);
}

#[test]
fn scanner_accepts_spaced_vault_and_item_titles_from_private_selection() {
    let dir = Project::new();
    fs::write(
        dir.0.join(".env"),
        r#"KEY="op://Demo Vault/Custom Team Demo API/example-devkey-dev/KEY""#,
    )
    .unwrap();
    let out = dir.run(&["--check", ".env"]);
    assert!(out.status.success() && out.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Demo"));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["files"][0]["rows"][0]["kind"], "referenceLike");
}

fn target_project() -> Project {
    let p = Project::new();
    fs::create_dir_all(p.0.join(".github/workflows")).unwrap();
    fs::write(
        p.0.join(".github/workflows/build.yml"),
        r#"env:
  token: ${{ secrets.GITHUB_TOKEN }}
  infra: ${{ secrets.DEPLOY_CANARY }}
  other: ${{ secrets['BUILD_CANARY'] || secrets.DEPLOY_CANARY }}
"#,
    )
    .unwrap();
    fs::write(
        p.0.join("wrangler.jsonc"),
        r#"{
        // A nested environment must not override the root.
        "name":"demo", "env":{"prod":{"name":"another"}},
    }"#,
    )
    .unwrap();
    fs::write(p.0.join(".dev.vars"), "SECRET_CANARY=literal-canary\n").unwrap();
    fs::write(p.0.join(".dev.vars.prod"), "PROD_CANARY=\n").unwrap();
    fs::write(p.0.join(".dev.vars.example"), "TEMPLATE_CANARY=\n").unwrap();
    fs::create_dir(p.0.join("child")).unwrap();
    fs::write(p.0.join("child/.dev.vars"), "OTHER_CANARY=\n").unwrap();
    fs::write(p.0.join("child/wrangler.toml"), "name = 'another'").unwrap();
    p
}

const TARGETS: &[&str] = &[
    "--project",
    "--draft",
    "demo",
    "--github",
    "user/repository",
    "--worker",
    "demo",
];

#[test]
fn git_draft_targets_keep_workflow_and_worker_sources_separate_and_feed_vault_review() {
    let p = target_project();
    let draft = p.0.join("shipkey.draft.json");
    let output = p.run(TARGETS);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({
            "draftCreated":true, "activeConfigChanged":false, "targetReview":{
                "github":{"detected":2,"added":2,"unmapped":0,"aliasMapPreserved":false},
                "cloudflare":{"detected":1,"added":1,"unmapped":0,"aliasMapPreserved":false}
            }
        })
    );
    let data = fs::read_to_string(&draft).unwrap();
    assert!(!data.contains("literal-canary") && !data.contains("GITHUB_TOKEN"));
    assert_eq!(
        serde_json::from_str::<Value>(&data).unwrap()["targets"],
        json!({
            "github":{"user/repository":["BUILD_CANARY","DEPLOY_CANARY"]},
            "cloudflare":{"demo":["SECRET_CANARY"]}
        })
    );
    assert_eq!(
        fs::metadata(&draft).unwrap().permissions().mode() & 0o777,
        0o600
    );
    p.fail(TARGETS);
    assert_eq!(fs::read_to_string(&draft).unwrap(), data);
    assert!(!p.0.join("shipkey.json").exists());
    fs::rename(draft, p.0.join("shipkey.json")).unwrap();
    for (kind, dest, count) in [("github", "user/repository", 2), ("cloudflare", "demo", 1)] {
        let result = Command::new(helper())
            .env_clear()
            .current_dir(&p.0)
            .args(["vault", "target", "dev", kind, dest])
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        let review: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(review["requiredNames"], count);
        assert_eq!(review["changed"], false);
    }
}

#[test]
fn git_draft_targets_reject_ambiguous_mappings_and_wrong_environments() {
    let p = target_project();
    let draft = p.0.join("shipkey.draft.json");
    for repo in ["User/repository", "user/repository"] {
        let config = json!({"project":"demo","vault":"test","targets":{"github":{(repo):["deploy_canary"]}}});
        fs::write(p.0.join("shipkey.json"), config.to_string()).unwrap();
        p.fail(TARGETS);
    }
    fs::remove_file(p.0.join("shipkey.json")).unwrap();
    for args in [
        &["--worker", "another"][..],
        &["--github", "user/repo.git"],
        &["--github", "CANARY/a/b"],
        &["--worker", "demo", "--worker", "demo"],
        &["--github", "user/repo", "--github", "user/other"],
    ] {
        p.fail(&[&["--project", "--draft", "demo"][..], args].concat());
    }
    fs::write(p.0.join(".env"), "deploy_canary=\n").unwrap();
    p.fail(TARGETS);
    fs::remove_file(p.0.join(".env")).unwrap();
    let wrangler = p.0.join("wrangler.toml");
    fs::write(&wrangler, "name='demo'").unwrap();
    p.fail(TARGETS);
    fs::remove_file(wrangler).unwrap();
    for text in [
        r#"{"name":"another","na\u006de":"demo"}"#,
        r#"{"env":{"prod":{"name":"demo"}}}"#,
        r#"{"name":"demo","pages_build_output_dir":"out"}"#,
        r#"{"name":"demo","vars":{"SECRET_CANARY":"ordinary"}}"#,
    ] {
        fs::write(p.0.join("wrangler.jsonc"), text).unwrap();
        p.fail(TARGETS);
    }
    fs::remove_file(p.0.join("wrangler.jsonc")).unwrap();
    p.fail(TARGETS);
    fs::write(p.0.join("wrangler.json"), r#"{"name":"demo"}"#).unwrap();
    fs::remove_file(p.0.join(".dev.vars")).unwrap();
    p.fail(TARGETS);
    assert!(!draft.exists());
}

#[test]
fn git_draft_origin_is_bounded_credential_free_and_never_disclosed() {
    use std::io::Write;
    use std::process::Stdio;
    let p = target_project();
    let draft = p.0.join("shipkey.draft.json");
    let run = |raw: &str, source: bool| {
        let mut child = Command::new(helper())
            .env_clear()
            .current_dir(&p.0)
            .args(["scan", "--project", "--draft", "demo", "--github-origin"])
            .args(if source {
                &["--github-source", "dev"][..]
            } else {
                &[]
            })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(raw.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(!String::from_utf8_lossy(&out.stderr).contains("CANARY"));
        assert!(!String::from_utf8_lossy(&out.stdout).contains("CANARY"));
        out
    };
    for url in [
        "https://CANARY@github.com/owner/repo",
        "https://github.com.evil.invalid/owner/repo",
        "https://github.com/user/repo?CANARY",
        "git@github.com:owner/repo\nhttps://github.com/user/project",
        "ssh://git@github.com/owner/repo/other",
        "git@github.com:owner/repo.git.git",
        "https://github.com/../CANARY",
        &"a".repeat(514),
    ] {
        let out = run(url, false);
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(!draft.exists());
    }
    for url in [
        "git@github.com:owner/CANARY.git\n",
        "ssh://git@github.com/owner/CANARY.git/\r\n",
        "https://github.com/owner/CANARY",
    ] {
        let source = url.starts_with("ssh://");
        assert!(run(url, source).status.success());
        let config: Value = serde_json::from_slice(&fs::read(&draft).unwrap()).unwrap();
        assert_eq!(
            config["targets"],
            json!({"github":{"owner/CANARY":["BUILD_CANARY","DEPLOY_CANARY"]}})
        );
        assert_eq!(
            config["devkeyGitHubSources"]["owner/CANARY"].as_str(),
            source.then_some("dev")
        );
        fs::remove_file(&draft).unwrap();
    }
}

#[test]
fn git_draft_named_workers_match_exact_files_and_keep_manual_aliases() {
    let p = target_project();
    let current = json!({"project":"demo","vault":"private",
        "providers":{"Manual":{"fields":["ORIGINAL"]}},
        "targets":{"cloudflare":{"app-live":{"TOKEN":"ORIGINAL"},"demo-staging":["STAGE_KEY"]}}});
    let active = p.0.join("shipkey.json");
    fs::write(&active, current.to_string()).unwrap();
    fs::write(
        p.0.join("wrangler.jsonc"),
        r#"{
        "name":"demo","vars":{"TOKEN":"not inherited"},
        "env":{"production":{"name":"app-live", "secrets":{"required":["TOKEN","LIVE_KEY"]}},
            "development":{}, "staging":{}}
    }"#,
    )
    .unwrap();
    for (file, content) in [
        ("production", "LIVE_KEY=private-value\nTOKEN=\n"),
        ("staging", "STAGE_KEY=\nTOKEN=\n"),
        ("development", "TOKEN=\n"),
        ("production.local", "EXCLUDED=\n"),
    ] {
        fs::write(p.0.join(format!(".dev.vars.{file}")), content).unwrap();
    }
    let reply = p.run(&[
        "--project",
        "--draft",
        "demo",
        "--github",
        "user/project",
        "--worker",
        "demo",
        "--worker-env",
        "staging",
        "demo-staging",
        "--worker-env",
        "production",
        "app-live",
        "--worker-env",
        "development",
        "demo-development",
    ]);
    assert!(
        reply.status.success() && reply.stderr.is_empty(),
        "{reply:?}"
    );
    let report: Value = serde_json::from_slice(&reply.stdout).unwrap();
    assert_eq!(
        report["targetReview"]["workerEnvironments"],
        json!([
        {"added":1,"detected":2,"aliasMapPreserved":false,"unmapped":0},
        {"added":0,"detected":2,"aliasMapPreserved":true,"unmapped":1},
        {"added":1,"detected":1,"aliasMapPreserved":false,"unmapped":0}])
    );
    for word in [
        "private-value",
        "app-live",
        "production",
        "CANARY",
        "TOKEN",
        "STAGE_KEY",
    ] {
        assert!(!report.to_string().contains(word));
    }
    let draft = fs::read_to_string(p.0.join("shipkey.draft.json")).unwrap();
    assert!(!draft.contains("private-value"));
    let config: Value = serde_json::from_str(&draft).unwrap();
    assert_eq!(
        config["devkeyWorkerEnvironments"],
        json!({
        "app-live":"prod","demo-development":"dev","demo-staging":"staging"})
    );
    assert_eq!(
        config["targets"]["cloudflare"],
        json!({
        "demo":["SECRET_CANARY"],"app-live":{"TOKEN":"ORIGINAL"},
        "demo-staging":["STAGE_KEY","TOKEN"],"demo-development":["TOKEN"]})
    );
    assert_eq!(
        config["targets"]["github"]["user/project"],
        json!(["BUILD_CANARY", "DEPLOY_CANARY"])
    );
    assert_eq!(fs::read_to_string(active).unwrap(), current.to_string());
}

#[test]
fn git_draft_named_workers_never_fall_back_or_publish_a_partial_match() {
    let p = target_project();
    let draft = p.0.join("shipkey.draft.json");
    let wrangler = p.0.join("wrangler.jsonc");
    let args = [
        "--project",
        "--draft",
        "demo",
        "--worker-env",
        "prod",
        "demo-prod",
        "--worker-env",
        "stage",
        "stage-app",
    ];
    let ok = r#"{"name":"demo","env":{"prod":{},"stage":{"name":"stage-app"}}}"#;
    fs::write(&wrangler, ok).unwrap();
    for source in [
        "child/.dev.vars.stage",
        ".dev.vars.stage.example",
        ".dev.vars.stage.local",
        ".env.stage",
    ] {
        fs::write(p.0.join(source), "TOKEN=\n").unwrap();
    }
    p.fail(&args);
    assert!(!draft.exists());
    fs::write(p.0.join(".dev.vars.stage"), "TOKEN=\n").unwrap();
    for text in [
        r#"{"name":"demo","env":{"prod":{}}}"#,
        r#"{"name":"demo","env":{"prod":{},"stage":{"name":"changed"}}}"#,
        r#"{"name":"demo","env":{"prod":{},"stage":{"name":"stage-app","vars":{"TOKEN":"plain"}}}}"#,
        r#"{"name":"demo","env":{"prod":{},"stage":{"name":"stage-app","secrets":{"required":["OTHER"]}}}}"#,
        r#"{"name":"demo","env":{"prod":{},"stage":{"name":"stage-app"},"other":{"name":"demo-prod"}}}"#,
        r#"{"name":"demo","env":{"prod":{},"stage":{"name":"stage-app"},"other":{"name":"demo"}}}"#,
        r#"{"name":"demo","legacy_env":false,"env":{"prod":{},"stage":{"name":"stage-app"}}}"#,
        r#"{"name":"demo","env":{"prod":{},"stage":{"name":"other","name":"stage-app"}}}"#,
    ] {
        fs::write(&wrangler, text).unwrap();
        p.fail(&args);
        assert!(!draft.exists());
    }
    fs::write(&wrangler, ok).unwrap();
    for (env, worker) in [
        ("prod", "other"),
        ("production", "other"),
        ("example", "other"),
        ("other", "demo-prod"),
        ("../outside", "other"),
    ] {
        p.fail(&[&args[..], &["--worker-env", env, worker]].concat());
    }
    for (names, pin) in [(json!(["TOKEN"]), "dev"), (json!(["OTHER"]), "stage")] {
        let config = json!({"project":"demo","vault":"test",
            "targets":{"cloudflare":{"stage-app":names}},
            "devkeyWorkerEnvironments":{"stage-app":pin}});
        fs::write(p.0.join("shipkey.json"), config.to_string()).unwrap();
        p.fail(&args);
        assert!(!draft.exists());
    }
    fs::remove_file(p.0.join("shipkey.json")).unwrap();
    assert!(p.run(&args).status.success());
}

const PIN_GITHUB: &[&str] = &[
    "--project",
    "--draft",
    "demo",
    "--github",
    "user/repository",
    "--github-source",
    "dev",
];

#[test]
fn git_draft_github_source_keeps_environment_jobs_out_of_repository_mappings() {
    let p = target_project();
    fs::write(
        p.0.join(".github/workflows/publish.yml"),
        r#"jobs:
  deploy:
    environment:
      name: ${{ inputs.stage }}
    steps:
      - if: secrets['DEPLOY_CANARY'] != ''
        run: echo ${{ secrets.LIVE_CANARY }}
  second:
    Environment: staging
    env:
      token: ${{ secrets.LIVE_CANARY }}
  local:
    env:
      environment: demo
      token: ${{ secrets.CI_CANARY }}
"#,
    )
    .unwrap();
    let draft = p.0.join("shipkey.draft.json");
    for args in [PIN_GITHUB, &PIN_GITHUB[..5]] {
        let out = p.run(args);
        assert!(out.status.success(), "{out:?}");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("CANARY"));
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let review = &report["targetReview"]["github"];
        assert_eq!(review["environmentReferencesExcluded"], 2);
        assert_eq!(review["detected"], 2);
        let config: Value = serde_json::from_slice(&fs::read(&draft).unwrap()).unwrap();
        assert_eq!(
            config["targets"]["github"]["user/repository"],
            json!(["BUILD_CANARY", "CI_CANARY"])
        );
        assert!(config["providers"].to_string().contains("LIVE_CANARY"));
        if args == PIN_GITHUB {
            assert_eq!(review["environmentBound"], true);
            assert_eq!(
                config["devkeyGitHubSources"],
                json!({"user/repository":"dev"})
            );
        } else {
            assert!(config.get("devkeyGitHubSources").is_none());
        }
        fs::remove_file(&draft).unwrap();
    }
    let active = p.0.join("shipkey.json");
    for older in [
        json!(["DEPLOY_CANARY"]),
        json!({"live_canary":"KEY_NAME"}),
        json!({"BUILD_CANARY":"LIVE_CANARY"}),
        json!({"BUILD_CANARY":"op://test/example/demo-dev/LIVE_CANARY"}),
    ] {
        fs::write(
            &active,
            json!({"project":"demo","vault":"test","targets":{"github":{"user/repository":older}}})
                .to_string(),
        )
        .unwrap();
        p.fail(&PIN_GITHUB[..5]);
        p.fail(PIN_GITHUB);
    }
    fs::remove_file(active).unwrap();
    fs::remove_file(p.0.join(".github/workflows/build.yml")).unwrap();
    fs::write(
        p.0.join(".github/workflows/publish.yml"),
        "jobs:\n  publish:\n    environment: live\n    run: echo ${{ secrets.LIVE_CANARY }}\n",
    )
    .unwrap();
    p.fail(PIN_GITHUB);
    assert!(!draft.exists());
}

#[test]
fn git_draft_github_source_refuses_retargeting_and_unreviewed_names() {
    let p = target_project();
    let active = p.0.join("shipkey.json");
    let draft = p.0.join("shipkey.draft.json");
    for tail in [
        &["--github-source", "dev"][..],
        &["--github", "user/repository", "--github-source"],
        &[
            "--github",
            "user/repository",
            "--github-source",
            "dev",
            "--github-source",
            "prod",
        ],
    ] {
        p.fail(&[&PIN_GITHUB[..3], tail].concat());
    }
    for env in ["production", "local", "../dev", "DEV", ""] {
        p.fail(&[&PIN_GITHUB[..6], &[env]].concat());
    }
    let mut config = json!({"project":"demo","vault":"test","targets":{"github":{"user/repository":["OLD_CANARY"]}}});
    fs::write(&active, config.to_string()).unwrap();
    p.fail(PIN_GITHUB);
    config["targets"]["github"]["user/repository"] = json!({"BUILD_CANARY":"KEY_NAME"});
    config["devkeyGitHubSources"] = json!({"user/repository":"dev"});
    fs::write(&active, config.to_string()).unwrap();
    p.fail(&PIN_GITHUB[..5]);
    p.fail(&[&PIN_GITHUB[..6], &["prod"]].concat());
    assert!(!draft.exists());
    let result = p.run(&[PIN_GITHUB, &["--worker", "demo"]].concat());
    assert!(result.status.success(), "{result:?}");
    let generated: Value = serde_json::from_slice(&fs::read(draft).unwrap()).unwrap();
    assert_eq!(generated["targets"]["github"], config["targets"]["github"]);
    assert_eq!(
        generated["devkeyGitHubSources"],
        config["devkeyGitHubSources"]
    );
    assert_eq!(fs::read_to_string(active).unwrap(), config.to_string());
}

const NESTED_ARGS: &[&str] = &[
    "--project",
    "--draft",
    "demo",
    "--worker-env-at",
    "child",
    "production",
    "child-production",
];

#[test]
fn git_draft_worker_subprojects_need_their_own_config_and_exact_file() {
    let p = target_project();
    let config = p.0.join("child/wrangler.toml");
    let correct = "name='child'\n[env.production]\n";
    fs::write(&config, correct).unwrap();
    let draft = p.0.join("shipkey.draft.json");
    let vars = p.0.join("child/.dev.vars.production");
    for decoy in [
        ".dev.vars.production",
        "child/.dev.vars.prod",
        "child/.dev.vars.production.local",
        "child/.dev.vars.production.example",
        "child/.env.production",
    ] {
        fs::write(p.0.join(decoy), "DECOY_CANARY=\n").unwrap();
    }
    p.fail(NESTED_ARGS);
    fs::write(&vars, "ONLY_CANARY=private-value\n").unwrap();
    for text in [
        "name='child'",
        "name='other'\n[env.production]",
        "name='child'\n[env.production.vars]\nONLY_CANARY='no'",
        "name='child'\n[env.production.secrets]\nrequired=['UNRELATED']",
    ] {
        fs::write(&config, text).unwrap();
        p.fail(NESTED_ARGS);
    }
    fs::write(&config, correct).unwrap();
    let extra = p.0.join("child/wrangler.json");
    fs::write(&extra, r#"{"name":"child","env":{"production":{}}}"#).unwrap();
    p.fail(NESTED_ARGS);
    fs::remove_file(&config).unwrap();
    fs::write(
        &extra,
        r#"{"name":"other","name":"child","env":{"production":{}}}"#,
    )
    .unwrap();
    p.fail(NESTED_ARGS);
    fs::write(&extra, r#"{"name":"child","env":{"production":{}}}"#).unwrap();
    symlink("child", p.0.join("alias")).unwrap();
    for invalid in [
        "",
        ".",
        "..",
        "./child",
        "child/.",
        "/child",
        "child/",
        "dir/../child",
        "nested//child",
        ".hidden",
        "node_modules",
        "alias",
        "CHILD",
        "child\\other",
        "CANARY",
    ] {
        let mut args = NESTED_ARGS.to_vec();
        args[4] = invalid;
        p.fail(&args);
    }
    assert!(!draft.exists());
    let output = p.run(NESTED_ARGS);
    assert!(output.status.success(), "{output:?}");
    let data = fs::read_to_string(&draft).unwrap();
    let value: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(
        value["targets"]["cloudflare"],
        json!({"child-production":["ONLY_CANARY"]})
    );
    for private in ["child", "production", "CANARY", "private-value"] {
        assert!(!String::from_utf8_lossy(&output.stdout).contains(private));
    }
    assert!(!data.contains("private-value"));
}

#[test]
fn git_draft_worker_subprojects_reject_ambiguous_services_and_shared_sources() {
    let p = target_project();
    let config = p.0.join("child/wrangler.toml");
    let correct = "name='child'\n[env.production]\n";
    fs::write(&config, correct).unwrap();
    let vars = p.0.join("child/.dev.vars.production");
    fs::write(&vars, "PROD_CANARY=\n").unwrap();
    let args = [NESTED_ARGS, &["--worker-env", "prod", "another"]].concat();
    // prod and production select the same vault environment.
    p.fail(&args);
    fs::write(&vars, "CHILD_CANARY=\n").unwrap();
    fs::write(&config, format!("{correct}[env.preview]\nname='another'")).unwrap();
    p.fail(&args);
    fs::write(&config, correct).unwrap();
    for suffix in [
        &["--worker-env", "prod", "child-production"][..],
        &["--worker-env-at", "child", "prod", "child-prod"],
        &["--worker-env-at", "missing", "prod", "missing-prod"],
    ] {
        p.fail(&[NESTED_ARGS, suffix].concat())
    }
    let active = p.0.join("shipkey.json");
    let mut old = json!({"project":"demo","vault":"demo","providers":{"Service":{"fields":["FIRST","SECOND"]}},
        "targets":{"cloudflare":{"another":{"PROD_CANARY":"FIRST"},"child-production":{"CHILD_CANARY":"op://demo/Service/demo-prod/FIRST"}}}});
    fs::write(&active, old.to_string()).unwrap();
    p.fail(&args);
    let draft = p.0.join("shipkey.draft.json");
    assert!(!draft.exists());
    old["targets"]["cloudflare"]["child-production"]["CHILD_CANARY"] = json!("SECOND");
    fs::write(&active, old.to_string()).unwrap();
    let output = p.run(&args);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(active).unwrap(), old.to_string());
    let data: Value = serde_json::from_slice(&fs::read(&draft).unwrap()).unwrap();
    assert_eq!(data["targets"], old["targets"]);
    assert_eq!(
        data["devkeyWorkerEnvironments"],
        json!({"child-production":"prod","another":"prod"})
    );
}

#[test]
fn git_draft_worker_identity_uses_effective_account_and_never_retargets() {
    let p = target_project();
    let account = "a".repeat(32);
    let tag = "b".repeat(32);
    let other = "c".repeat(32);
    let pin = "df03719faf34507bd466029bc8f7702dbfa920c8a0eb1c527e0304e85f80473d";
    let cfg = p.0.join("child/wrangler.toml");
    let draft = p.0.join("shipkey.draft.json");
    let active = p.0.join("shipkey.json");
    fs::write(
        p.0.join("child/.dev.vars.prod"),
        "ONLY_CANARY=private-value\n",
    )
    .unwrap();
    let base = &[
        "--project",
        "--draft",
        "demo",
        "--worker-env-at",
        "child",
        "prod",
        "demo-worker",
    ][..];
    let selected = [base, &["--worker-pin", account.as_str(), &tag]].concat();
    let write = |root: &str, section: &str| {
        fs::write(
            &cfg,
            format!("name='app'\n{root}\n[env.prod]\nname='demo-worker'\n{section}"),
        )
        .unwrap()
    };
    let wrong = format!("account_id='{other}'");
    let correct = format!("account_id='{account}'");
    for (top, env) in [
        (wrong.as_str(), ""),
        (correct.as_str(), wrong.as_str()),
        ("", "account_id=''"),
        ("", "account_id=1"),
    ] {
        write(top, env);
        p.fail(&selected);
    }
    write(&correct, "");
    for (a, t) in [
        ("invalid", tag.clone()),
        (&account, account.clone()),
        (&account, "0".repeat(32)),
        (&account, "A".repeat(32)),
    ] {
        p.fail(&[base, &["--worker-pin", a, &t]].concat());
    }
    p.fail(&[&selected[..], &["--worker-pin", &account, &tag]].concat());
    p.fail(&[
        "--project",
        "--draft",
        "demo",
        "--worker-pin",
        &account,
        &tag,
    ]);
    assert!(!draft.exists());
    let result = p.run(&selected);
    assert!(result.status.success(), "{result:?}");
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        report["targetReview"]["workerEnvironments"][0]["workerIdentityBound"],
        true
    );
    let data = fs::read_to_string(&draft).unwrap();
    let config: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(config["devkeyWorkerIdentities"], json!({"demo-worker":pin}));
    for word in [account.as_str(), tag.as_str(), "private-value"] {
        assert!(!data.contains(word) && !report.to_string().contains(word));
    }
    assert!(!report.to_string().contains(pin));
    fs::rename(&draft, &active).unwrap();
    write(&wrong, &correct);
    p.fail(base);
    p.fail(&[base, &["--worker-pin", &account, &other]].concat());
    assert!(!draft.exists());
    assert!(p.run(&selected).status.success());
    assert_eq!(fs::read_to_string(&draft).unwrap(), data);
    assert_eq!(fs::read_to_string(&active).unwrap(), data);
}
