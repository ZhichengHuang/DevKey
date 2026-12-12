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

struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        let path = PathBuf::from("/tmp").join(devkey::random());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_devkey"))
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
