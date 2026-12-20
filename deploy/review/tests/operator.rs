use devkey_protocol::deployment::{Decision, Receipt, Request, public_key};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use std::{
    fs,
    io::{Seek, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Barrier,
};
const SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";
mod common;
use common::package;
fn original() -> Vec<u8> {
    package(SHA, "original", false)
}
fn key() -> SigningKey {
    SigningKey::from_slice(&[6; 32]).unwrap()
}
fn call(dir: &Path, action: &str, args: &[&str], input: &str) -> Output {
    // Invalid arguments may be rejected before stdin is read. Prepare
    // the complete fixture first so early exit cannot race a pipe writer.
    let mut stdin = tempfile::tempfile().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    stdin.rewind().unwrap();
    Command::new(env!("CARGO_BIN_EXE_devkey-review"))
        .arg(action)
        .arg(dir)
        .args(args)
        .stdin(stdin)
        .output()
        .unwrap()
}
fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}
fn refused(out: Output) {
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .starts_with("Review failed.")
    );
}
struct Trial {
    _home: tempfile::TempDir,
    dir: PathBuf,
    zip: String,
    id: String,
    signature: String,
}
impl Trial {
    fn start() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().canonicalize().unwrap();
        let dir = root.join("private");
        let zip = root.join("example.zip").to_str().unwrap().to_owned();
        fs::write(&zip, original()).unwrap();
        let public = public_key(key().verifying_key().to_encoded_point(false).as_bytes()).unwrap();
        let params = ["owner/example", "example.test", "staging"];
        ok(call(&dir, "init", &params, &public));
        refused(call(&dir, "init", &params, &public));
        let ask = ok(call(&dir, "request", &[SHA, "52", "1", &zip], ""));
        let r = Request::parse(&ask).unwrap();
        let msg = r.message(Decision::Approve, r.created).unwrap();
        let sig: Signature = key().sign(msg.as_bytes());
        let signature = Receipt {
            id: r.id.clone(),
            decision: Decision::Approve,
            at: r.created,
            signature: sig.to_der().as_bytes().to_vec(),
        }
        .encode()
        .unwrap();
        Self {
            _home: home,
            dir,
            zip,
            id: r.id,
            signature,
        }
    }
    fn record(&self) -> Output {
        call(&self.dir, "record", &[], &self.signature)
    }
    fn export(&self) -> Output {
        call(
            &self.dir,
            "export",
            &[&self.id, SHA, "52", "1", &self.zip],
            "",
        )
    }
    fn status(&self) -> String {
        let view = ok(call(&self.dir, "status", &[&self.id], ""));
        assert!(!view.contains("dk-decision-1"));
        serde_json::from_str::<serde_json::Value>(&view).unwrap()["status"]
            .as_str()
            .unwrap()
            .to_owned()
    }
    fn out(&self) -> PathBuf {
        self.dir.join(format!("{}.zip", self.id))
    }
}
fn race(run: impl Fn() -> Output + Sync) {
    let b = Barrier::new(6);
    std::thread::scope(|s| {
        let workers = (0..6)
            .map(|_| {
                s.spawn(|| {
                    b.wait();
                    run()
                })
            })
            .collect::<Vec<_>>();
        let mut winners = 0;
        for w in workers {
            let out = w.join().unwrap();
            if out.status.success() {
                winners += 1;
                ok(out);
            } else {
                refused(out);
            }
        }
        assert_eq!(winners, 1);
    });
}

#[test]
fn concurrent_processes_accept_one_decision_and_publish_one_exact_copy() {
    let t = Trial::start();
    refused(t.export());
    race(|| t.record());
    assert_eq!(t.status(), "approved");
    race(|| t.export());
    assert_eq!(t.status(), "used");
    assert_eq!(fs::read(t.out()).unwrap(), original());
    assert_eq!(
        fs::metadata(t.out()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // An operator moving the copy away must not rearm the receipt.
    fs::rename(t.out(), t.dir.join("moved.zip")).unwrap();
    refused(t.export());
    refused(t.record());
}

#[test]
fn mismatched_file_run_and_attempt_leave_the_approval_unspent() {
    let t = Trial::start();
    ok(t.record());
    for args in [
        [&t.id as &str, SHA, "53", "1", &t.zip],
        [&t.id, SHA, "52", "2", &t.zip],
        [&t.id, &"ac".repeat(20), "52", "1", &t.zip],
        ["../output", SHA, "52", "1", &t.zip],
    ] {
        refused(call(&t.dir, "export", &args, ""));
    }
    fs::write(&t.zip, package(SHA, "switched", false)).unwrap();
    refused(t.export());
    assert!(!t.out().exists());
    assert_eq!(t.status(), "approved");
    ok(call(&t.dir, "cancel", &[&t.id], ""));
    fs::write(&t.zip, original()).unwrap();
    refused(t.export());
    assert_eq!(t.status(), "cancelled");
}

#[test]
fn failed_publication_cannot_rearm_or_overwrite() {
    let t = Trial::start();
    ok(t.record());
    fs::write(t.out(), "other").unwrap();
    refused(t.export());
    assert_eq!(t.status(), "approved");
    assert_eq!(fs::read(t.out()).unwrap(), b"other");
    fs::rename(t.out(), t.dir.join("other")).unwrap();
    // A missing symlink target passes try_exists, then exclusive publication
    // fails after persisting "used". Even a clean path cannot export twice.
    symlink("missing", t.out()).unwrap();
    refused(t.export());
    assert_eq!(t.status(), "used");
    assert_eq!(fs::read_link(t.out()).unwrap(), Path::new("missing"));
    fs::rename(t.out(), t.dir.join("link")).unwrap();
    refused(t.export());
    assert!(!t.dir.join("missing").exists());
}

#[test]
fn state_links_unsafe_modes_and_multiline_receipts_fail_closed() {
    let t = Trial::start();
    refused(call(
        &t.dir,
        "record",
        &[],
        &format!("{}\nsecret-canary", t.signature),
    ));
    assert_eq!(t.status(), "pending");
    let state = t.dir.join("state.json");
    fs::set_permissions(&state, fs::Permissions::from_mode(0o644)).unwrap();
    refused(t.record());
    fs::set_permissions(&state, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&state, t.dir.join("alias")).unwrap();
    refused(t.record());
    fs::rename(&state, t.dir.join("saved")).unwrap();
    symlink("saved", &state).unwrap();
    refused(t.record());
    assert!(!t.out().exists());
}

#[test]
fn request_refuses_wrong_revision_inventory_and_conflicting_headers() {
    let t = Trial::start();
    let sha = "de".repeat(20);
    let valid = package(&sha, "original", false);
    let mut header = valid.clone();
    header[30] = b'Z';
    let mut manifest = valid.clone();
    manifest[40] = if manifest[40] == b'0' { b'1' } else { b'0' };
    for data in [
        original(),
        package(&sha, "original", true),
        header,
        manifest,
        valid[..valid.len() - 1].to_vec(),
        b"PK-only".to_vec(),
    ] {
        fs::write(&t.zip, data).unwrap();
        refused(call(&t.dir, "request", &[&sha, "55", "1", &t.zip], ""));
    }
    fs::write(&t.zip, valid).unwrap();
    ok(call(&t.dir, "request", &[&sha, "55", "1", &t.zip], ""));
}

#[test]
fn open_recovers_the_original_request_but_never_the_signature() {
    let t = Trial::start();
    let list = || -> Vec<serde_json::Value> {
        let view = ok(call(&t.dir, "open", &[], ""));
        assert!(!view.contains("dk-decision-1"));
        serde_json::from_str(&view).unwrap()
    };
    let rows = list();
    assert_eq!(rows.len(), 1);
    let r = Request::parse(rows[0]["request"].as_str().unwrap()).unwrap();
    assert_eq!(r.id, t.id);
    ok(t.record());
    let rows = list();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["status"], "approved");
    assert!(rows[0].get("request").is_none());
    ok(t.export());
    assert!(list().is_empty());
}

// Only constrain the disposable child. Never cap the test runner or write
// into the operator's home. prlimit is provided by Linux util-linux.
#[cfg(target_os = "linux")]
#[test]
fn interrupted_writes_distinguish_unspent_state_from_spent_export() {
    for (limit, expected) in [(8, "approved"), (1024, "used")] {
        let t = Trial::start();
        ok(t.record());
        assert!(fs::metadata(t.dir.join("state.json")).unwrap().len() < 960);
        assert!(original().len() > 1024);
        let output = Command::new("prlimit")
            .arg(format!("--fsize={limit}:{limit}"))
            .args(["--", env!("CARGO_BIN_EXE_devkey-review"), "export"])
            .arg(&t.dir)
            .args([&t.id as &str, SHA, "52", "1", &t.zip])
            .output()
            .unwrap();
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(!t.out().exists());
        assert_eq!(t.status(), expected);
        if expected == "approved" {
            ok(t.export());
            assert_eq!(fs::read(t.out()).unwrap(), original());
        }
        refused(t.export());
        assert_eq!(t.status(), "used");
    }
}

#[test]
fn mode_and_repository_pin_are_fixed_without_contacting_github() {
    let t = Trial::start();
    let sibling = t.dir.with_file_name("github");
    let p = public_key(key().verifying_key().to_encoded_point(false).as_bytes()).unwrap();
    for bad in ["0", "007", "-1", "1234/other", ""] {
        refused(call(
            &sibling,
            "init-github",
            &["owner/example", bad, "example.test", "staging"],
            &p,
        ));
        assert!(!sibling.exists());
    }
    ok(call(
        &sibling,
        "init-github",
        &["owner/example", "41", "example.test", "staging"],
        &p,
    ));
    let state = sibling.join("state.json");
    let before = fs::read(&state).unwrap();
    for action in ["request-github", "check-github"] {
        refused(call(&t.dir, action, &["52", &t.zip], ""));
        refused(call(&sibling, action, &["52/extra", &t.zip], ""));
    }
    refused(call(&sibling, "request", &[SHA, "52", "1", &t.zip], ""));
    refused(call(
        &sibling,
        "export",
        &[&t.id, SHA, "52", "1", &t.zip],
        "",
    ));
    assert_eq!(fs::read(&state).unwrap(), before);
    assert_eq!(ok(call(&sibling, "open", &[], "")), "[]");
    assert_eq!(t.status(), "pending");
}

#[test]
fn oidc_gate_requires_a_separate_receiver_and_forbids_legacy_exports() {
    let t = Trial::start();
    let gate = t.dir.with_file_name("identity");
    let p = public_key(key().verifying_key().to_encoded_point(false).as_bytes()).unwrap();
    let init = |host: &str| {
        call(
            &gate,
            "init-oidc",
            &["owner/example", "41", "example.test", "staging", host],
            &p,
        )
    };
    for host in [
        "example.test",
        "bad/path",
        "https://example.test",
        "127.0.0.1",
        "localhost",
    ] {
        refused(init(host));
        assert!(!gate.exists());
    }
    ok(init("receiver.example.test"));
    let state = gate.join("state.json");
    let before = fs::read(&state).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&before).unwrap()["version"],
        3
    );
    refused(call(&gate, "export-github", &[&t.id, "52", &t.zip], ""));
    refused(call(&gate, "export", &[&t.id, SHA, "52", "1", &t.zip], ""));
    refused(call(&gate, "export-oidc", &[&t.id, "52", &t.zip], ""));
    assert_eq!(fs::read(&state).unwrap(), before);
    assert_eq!(ok(call(&gate, "open", &[], "")), "[]");
}

#[test]
fn offline_list_emits_only_pending_requests_and_no_partial_output() {
    use devkey_protocol::deployment::inbox;
    let t = Trial::start();
    let sibling = t.dir.with_file_name("second");
    let second = sibling.to_str().unwrap();
    let public = public_key(key().verifying_key().to_encoded_point(false).as_bytes()).unwrap();
    ok(call(
        &sibling,
        "init",
        &["owner/project", "second.test", "preview"],
        &public,
    ));
    let request = ok(call(&sibling, "request", &[SHA, "52", "1", &t.zip], ""));
    let other = Request::parse(&request).unwrap();
    let list = || call(&t.dir, "inbox", &[second], "");
    let text = ok(list());
    let rows = inbox::parse(&text, other.created).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0.id, t.id);
    assert_eq!(rows[1].0, other);
    assert!(!text.contains("dk-decision-1") && !text.contains(t.dir.to_str().unwrap()));
    assert_eq!(t.status(), "pending");
    refused(call(&t.dir, "inbox", &[second, second], ""));
    refused(call(&t.dir, "inbox", &["relative"], ""));
    let lock = fs::File::open(sibling.join("lock")).unwrap();
    lock.try_lock().unwrap();
    refused(list());
    drop(lock);
    ok(t.record());
    let remaining = ok(list());
    assert_eq!(
        inbox::parse(&remaining, other.created).unwrap(),
        vec![(other.clone(), None)]
    );
    assert!(!remaining.contains(&t.id));
    ok(call(&sibling, "cancel", &[&other.id], ""));
    refused(list());
    assert_eq!(t.status(), "approved");
}

#[test]
fn offline_list_rejects_conflicting_gate_identity() {
    let t = Trial::start();
    for different_key in [false, true] {
        let sibling = t.dir.with_file_name(if different_key {
            "wrong-key"
        } else {
            "same-site"
        });
        let host = if different_key {
            "other.test"
        } else {
            "example.test"
        };
        let signing = if different_key {
            SigningKey::from_slice(&[7; 32]).unwrap()
        } else {
            key()
        };
        let public =
            public_key(signing.verifying_key().to_encoded_point(false).as_bytes()).unwrap();
        ok(call(
            &sibling,
            "init",
            &["owner/project", host, "preview"],
            &public,
        ));
        refused(call(&t.dir, "inbox", &[sibling.to_str().unwrap()], ""));
    }
}
