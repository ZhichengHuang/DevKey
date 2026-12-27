mod common;
use devkey_protocol::deployment::digest;
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::PathBuf,
    process::{Command, Output},
};

const REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ID: &str = "5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2";
const BRIDGE: &str = "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2";
const PREPARE: &str = "prepare-accounts";
const CHECK: &str = "check-accounts";

struct Trial {
    root: tempfile::TempDir,
    dest: PathBuf,
    zip: PathBuf,
    hash: String,
}

impl Trial {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("never-print-site");
        let zip = root.path().join("never-print-archive");
        let bytes = common::customized(
            REV,
            &[(
                "wrangler.example.toml",
                &devkey_site::packaged_worker_template().unwrap(),
            )],
            false,
        );
        fs::write(&zip, &bytes).unwrap();
        Self {
            root,
            dest,
            zip,
            hash: digest(&bytes),
        }
    }

    fn command(&self, action: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_devkey-review"));
        cmd.env_clear()
            .current_dir(self.root.path())
            .args([action, REV, &self.hash])
            .arg(&self.zip)
            .arg("example.org")
            .arg(&self.dest)
            .args([
                "--accounts",
                "never-print-worker",
                "never-print-db",
                ID,
                "29101",
                "--subdomain",
                "join",
                "--preview",
                "lab",
                BRIDGE,
                "/never-print-home/.cloudflared",
            ]);
        cmd
    }

    fn run(&self, action: &str, approved: bool) -> Value {
        let mut cmd = self.command(action);
        if approved {
            cmd.args(["--registration", "approved"]);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(out.stderr.is_empty());
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains("never-print") && !text.contains(ID) && !text.contains(BRIDGE));
        let report: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "format":"devkey.accounts.plan.v1","host":"join.example.org","revision":REV,
                "sha256":self.hash,"registration":if approved {"approved"}else{"closed"},
                "prepared":action==PREPARE,"packageFiles":12,
                "expectedMigration":"0004_catalog_grants.sql","cloudChanged":false,
                "deploymentAuthorized":false,"databaseChecked":false
            })
        );
        report
    }
}

fn refused(out: Output) {
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty());
    let msg = String::from_utf8(out.stderr).unwrap();
    assert!(msg.contains("Offline accounts verification failed"));
    assert!(!msg.contains("never-print") && !msg.contains(ID));
}

#[test]
fn offline_accounts_plan_verifies_both_modes_and_preserves_existing_files() {
    for approved in [false, true] {
        let t = Trial::new();
        t.run(PREPARE, approved);
        t.run(CHECK, approved);
        let root = t.dest.join("accounts");
        let cfg = root.join("wrangler.toml");
        let before = fs::metadata(&cfg).unwrap().ino();
        let config = fs::read_to_string(&cfg).unwrap();
        assert!(config.contains("https://join.example.org") && config.contains(ID));
        assert!(!config.contains("[build]"));
        assert_eq!(config.contains("REGISTRATION = \"approved\""), approved);
        assert!(t.dest.join("preview-lab/tunnel.yml").is_file());
        assert_eq!(
            fs::metadata(root.join("build")).unwrap().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(root.join("build/index.js")).unwrap().mode() & 0o777,
            0o600
        );
        let mut wrong = t.command(CHECK);
        if !approved {
            wrong.args(["--registration", "approved"]);
        }
        refused(wrong.output().unwrap());
        refused(t.command(PREPARE).output().unwrap());
        assert_eq!(fs::metadata(&cfg).unwrap().ino(), before);
        t.run(CHECK, approved);
        fs::write(t.dest.join("preview-lab/tunnel.yml"), "never-print").unwrap();
        let mut changed = t.command(CHECK);
        if approved {
            changed.args(["--registration", "approved"]);
        }
        refused(changed.output().unwrap());
    }
}

#[test]
fn offline_accounts_plan_refuses_wrong_pins_drift_and_nonempty_or_empty_destinations() {
    let mut t = Trial::new();
    let original = fs::read(&t.zip).unwrap();
    t.hash = "0".repeat(64);
    refused(t.command(PREPARE).output().unwrap());
    assert!(!t.dest.exists());
    let template = devkey_site::packaged_worker_template().unwrap();
    for bytes in [
        common::package(REV, "never-print", true),
        common::package(REV, "never-print", false),
        common::customized(
            REV,
            &[
                ("wrangler.example.toml", &template),
                ("migrations/0004_catalog_grants.sql", "never-print"),
            ],
            false,
        ),
        common::customized(
            &"b".repeat(40),
            &[("wrangler.example.toml", &template)],
            false,
        ),
    ] {
        fs::write(&t.zip, &bytes).unwrap();
        t.hash = digest(&bytes);
        refused(t.command(PREPARE).output().unwrap());
        assert_eq!(fs::read_dir(t.root.path()).unwrap().count(), 1);
    }
    fs::write(&t.zip, &original).unwrap();
    t.hash = digest(&original);
    refused(
        t.command(PREPARE)
            .args(["--registration", "open"])
            .output()
            .unwrap(),
    );
    assert!(!t.dest.exists());
    fs::create_dir(&t.dest).unwrap();
    refused(t.command(PREPARE).output().unwrap());
    assert_eq!(fs::read_dir(&t.dest).unwrap().count(), 0);
    assert_eq!(fs::read_dir(t.root.path()).unwrap().count(), 2);
}

#[test]
fn offline_accounts_plan_checks_all_files_and_excludes_scratch_overrides() {
    let t = Trial::new();
    t.run(PREPARE, false);
    let root = t.dest.join("accounts");
    for p in [
        "SHA256SUMS",
        "REVISION",
        "wrangler.toml",
        "build/index.js",
        "build/index_bg.wasm",
        "build/package.json",
        "migrations/0001_accounts.sql",
    ] {
        let path = root.join(p);
        let data = fs::read(&path).unwrap();
        let mut changed = data.clone();
        changed[0] ^= 1;
        fs::write(&path, &changed).unwrap();
        refused(t.command(CHECK).output().unwrap());
        assert_eq!(fs::read(&path).unwrap(), changed);
        fs::write(&path, data).unwrap();
    }
    fs::create_dir_all(root.join(".wrangler/cache")).unwrap();
    fs::create_dir_all(root.join(".wrangler/tmp")).unwrap();
    fs::write(root.join(".wrangler/cache/cf.json"), "never-print").unwrap();
    for dir in [".wrangler", ".wrangler/cache", ".wrangler/tmp"] {
        fs::set_permissions(root.join(dir), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::set_permissions(
        root.join(".wrangler/cache/cf.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    t.run(CHECK, false);
    fs::create_dir(root.join(".wrangler/state")).unwrap();
    refused(t.command(CHECK).output().unwrap());
    fs::remove_dir(root.join(".wrangler/state")).unwrap();
    for p in [
        "wrangler.json",
        ".env",
        ".dev.vars",
        "build/extra.js",
        "migrations/0005_unexpected.sql",
        ".wrangler/deploy",
        ".wrangler/tmp/file",
        ".wrangler/cache/script",
    ] {
        let path = root.join(p);
        fs::write(&path, "never-print").unwrap();
        refused(t.command(CHECK).output().unwrap());
        fs::remove_file(path).unwrap();
    }
    let js = root.join("build/index.js");
    fs::set_permissions(&js, fs::Permissions::from_mode(0o644)).unwrap();
    refused(t.command(CHECK).output().unwrap());
    fs::set_permissions(&js, fs::Permissions::from_mode(0o600)).unwrap();
    let copy = t.root.path().join("external");
    fs::hard_link(&js, &copy).unwrap();
    refused(t.command(CHECK).output().unwrap());
    fs::remove_file(&js).unwrap();
    symlink(&copy, &js).unwrap();
    refused(t.command(CHECK).output().unwrap());
}

#[test]
fn offline_accounts_plan_concurrent_publication_has_one_winner() {
    let t = Trial::new();
    let children: Vec<_> = (0..4)
        .map(|_| {
            t.command(PREPARE)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut won = 0;
    for child in children {
        let output = child.wait_with_output().unwrap();
        if output.status.success() {
            won += 1;
        } else {
            refused(output);
        }
    }
    assert_eq!(won, 1);
    assert_eq!(fs::read_dir(t.root.path()).unwrap().count(), 2);
    t.run(CHECK, false);
}

fn revision(t: &Trial, next: &str, bytes: &[u8], dest: &std::path::Path, mode: &str) -> Command {
    let archive = t.root.path().join("never-print-candidate.zip");
    fs::write(&archive, bytes).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_devkey-review"));
    cmd.env_clear()
        .current_dir(t.root.path())
        .args(["revise-accounts", REV, &t.hash])
        .arg(&t.zip)
        .args([next, &digest(bytes)])
        .arg(archive)
        .arg(dest)
        .args(["--next-registration", mode])
        .args(t.command(CHECK).get_args().skip(4));
    cmd
}

fn candidate(rev: &str, change: &str) -> Vec<u8> {
    common::customized(
        rev,
        &[
            (
                "wrangler.example.toml",
                &devkey_site::packaged_worker_template().unwrap(),
            ),
            (change, "never-print-updated"),
        ],
        false,
    )
}

#[test]
fn offline_accounts_revision_preserves_bindings_and_requires_explicit_policy() {
    for approved in [true, false] {
        let t = Trial::new();
        t.run(PREPARE, approved);
        let next = "b".repeat(40);
        let bytes = candidate(&next, "build/index.js");
        let dest = t.root.path().join("never-print-upgrade");
        let (current, mode) = if approved {
            ("approved", "closed")
        } else {
            ("closed", "approved")
        };
        let mut cmd = revision(&t, &next, &bytes, &dest, mode);
        if approved {
            refused(cmd.output().unwrap());
            cmd.args(["--registration", "approved"]);
        }
        let cfg = "accounts/wrangler.toml";
        let inode = fs::metadata(t.dest.join(cfg)).unwrap().ino();
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(out.stderr.is_empty());
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            report,
            serde_json::json!({
                "format":"devkey.accounts.revision.v1","revision":next,"sha256":digest(&bytes),
                "previousRevision":REV,"previousSha256":t.hash,"previousRegistration":current,
                "registration":mode,"changedFiles":["REVISION","build/index.js"],"workerChanged":true,
                "host":"join.example.org","cloudChanged":false,"databaseChecked":false,"deploymentAuthorized":false
            })
        );
        assert_eq!(
            fs::read_to_string(t.dest.join(cfg)).unwrap().replace(
                &format!("REGISTRATION = \"{current}\""),
                &format!("REGISTRATION = \"{mode}\"")
            ),
            fs::read_to_string(dest.join(cfg)).unwrap()
        );
        let tunnel = "preview-lab/tunnel.yml";
        assert_eq!(
            fs::read(t.dest.join(tunnel)).unwrap(),
            fs::read(dest.join(tunnel)).unwrap()
        );
        assert_eq!(fs::metadata(dest.join(cfg)).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            fs::read(dest.join("accounts/build/index.js")).unwrap(),
            b"never-print-updated"
        );
        refused(cmd.output().unwrap());
        assert_eq!(fs::metadata(t.dest.join(cfg)).unwrap().ino(), inode);
        t.run(CHECK, approved);
    }
}

#[test]
fn offline_accounts_revision_rejects_conflicts_nested_output_and_source_changes() {
    let t = Trial::new();
    t.run(PREPARE, false);
    let next = "b".repeat(40);
    let bytes = candidate(&next, "build/index.js");
    let dest = t.root.path().join("never-print-next");
    let alias = t.root.path().join("never-print-alias");
    symlink(&t.dest, &alias).unwrap();
    let empty = t.root.path().join("empty");
    fs::create_dir(&empty).unwrap();
    for mut cmd in [
        revision(&t, &next, &bytes, &dest, "open"),
        revision(&t, &next, &bytes, &t.dest.join("sub"), "closed"),
        revision(&t, &next, &bytes, &alias.join("sub"), "approved"),
        revision(&t, &next, &bytes, &empty, "closed"),
    ] {
        refused(cmd.output().unwrap());
    }
    assert!(!t.dest.join("sub").exists());
    assert_eq!(fs::read_dir(empty).unwrap().count(), 0);
    refused(
        revision(&t, REV, &candidate(REV, "build/index.js"), &dest, "closed")
            .output()
            .unwrap(),
    );
    refused(
        revision(
            &t,
            &next,
            &candidate(&next, "migrations/0001_accounts.sql"),
            &dest,
            "closed",
        )
        .output()
        .unwrap(),
    );
    let mut cmd = revision(&t, &next, &bytes, &dest, "closed");
    fs::write(
        t.root.path().join("never-print-candidate.zip"),
        b"never-print",
    )
    .unwrap();
    refused(cmd.output().unwrap());
    t.run(CHECK, false);
    fs::write(t.dest.join("accounts/build/index.js"), b"never-print").unwrap();
    refused(
        revision(&t, &next, &bytes, &dest, "approved")
            .output()
            .unwrap(),
    );
    assert!(!dest.exists());
}
