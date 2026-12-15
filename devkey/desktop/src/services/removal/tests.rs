use super::*;
use serde_json::json;
use std::{
    os::unix::{
        fs::{DirBuilderExt, symlink},
        net::UnixListener,
    },
    process::{Child, Command, Stdio},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = PathBuf::from(format!("/tmp/dk-off-{}-{nonce}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
    fn socket(&self) -> PathBuf {
        self.0.join("control.sock")
    }
    fn journal(&self) -> PathBuf {
        self.0.join("pending-network.json")
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stopped(system: bool) -> Value {
    json!({"result":{"service":if system {"network-only"} else {"preview"},
        "stopped":true, "phoneRevoked":false,"revocationSaved":false,
        "pausedEnvironments":[],"grants":[],"pendingNetwork":null,"recoveryRequired":false}})
}

fn receive(peer: &mut BufReader<UnixStream>, kind: &str) {
    let mut line = String::new();
    peer.read_line(&mut line).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"kind":kind})
    );
}

fn server(lab: &Lab, system: bool, last: Option<Vec<u8>>) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(lab.socket()).unwrap();
    thread::spawn(move || {
        let mut peer = BufReader::new(listener.accept().unwrap().0);
        peer.get_ref()
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        receive(&mut peer, "stop");
        writeln!(peer.get_mut(), "{}", stopped(system)).unwrap();
        if let Some(bytes) = last {
            receive(&mut peer, "status");
            let _ = peer.get_mut().write_all(&bytes);
        }
    })
}

#[test]
fn removal_checks_original_session_and_requires_a_complete_fresh_receipt() {
    for system in [false, true] {
        let valid = stopped(system);
        let mut bad = vec![
            format!("{valid}").into_bytes(),
            format!("{}\n", stopped(!system)).into_bytes(),
            format!("{}\n", json!({"result":valid["result"],"error":"PRIVATE"})).into_bytes(),
            vec![b'x'; LIMIT as usize + 1],
            b"PRIVATE\n".to_vec(),
        ];
        for (field, value) in [
            ("stopped", json!(false)),
            ("grants", json!([{"state":"active"}])),
            ("recoveryRequired", json!(true)),
            ("pendingNetwork", json!({"target":"PRIVATE"})),
            ("phoneRevoked", json!(true)),
            (
                "pausedEnvironments",
                json!([{"environment":"PRIVATE","saved":false}]),
            ),
        ] {
            let mut changed = valid.clone();
            changed["result"][field] = value;
            bad.push(format!("{changed}\n").into_bytes());
        }
        for (ok, bytes) in [(true, format!("{valid}\n").into_bytes())]
            .into_iter()
            .chain(bad.into_iter().map(|v| (false, v)))
        {
            let lab = Lab::new();
            let child = server(&lab, system, Some(bytes));
            let finish = prepare(lab.0.clone(), system, State::Enabled).unwrap();
            let result = finish();
            child.join().unwrap();
            assert_eq!(result.is_ok(), ok);
            if let Err(reason) = result {
                assert!(!reason.contains("PRIVATE"));
            }
        }
    }
}

#[test]
fn removal_cannot_reconnect_or_ignore_late_recovery_records() {
    for mode in ["disconnect", "replace", "journal", "link", "early"] {
        let lab = Lab::new();
        let last = matches!(mode, "journal" | "link")
            .then(|| format!("{}\n", stopped(false)).into_bytes());
        let child = server(&lab, false, last);
        if mode == "early" {
            fs::write(lab.journal(), b"PRIVATE").unwrap();
            assert!(prepare(lab.0.clone(), false, State::Enabled).is_err());
            child.join().unwrap();
            assert_eq!(fs::read(lab.journal()).unwrap(), b"PRIVATE");
            continue;
        }
        let finish = prepare(lab.0.clone(), false, State::Enabled).unwrap();
        let mut replacement = None;
        match mode {
            "replace" => {
                fs::rename(lab.socket(), lab.0.join("old")).unwrap();
                replacement = Some(UnixListener::bind(lab.socket()).unwrap());
            }
            "journal" => fs::write(lab.journal(), b"PRIVATE").unwrap(),
            "link" => symlink("missing", lab.journal()).unwrap(),
            _ => (),
        }
        let reason = finish().unwrap_err();
        assert!(!reason.contains("PRIVATE"));
        child.join().unwrap();
        if let Some(other) = replacement {
            other.set_nonblocking(true).unwrap();
            assert_eq!(
                other.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
        if mode == "journal" {
            assert_eq!(fs::read(lab.journal()).unwrap(), b"PRIVATE");
        }
        if mode == "link" {
            assert!(lab.journal().is_symlink());
        }
    }
}

#[test]
fn pending_registration_requires_absence_before_and_after_bridge_removal() {
    let lab = Lab::new();
    let prepare_pending = || prepare(lab.0.clone(), true, State::Approval);
    assert!(prepare(lab.0.clone(), true, State::Enabled).is_err());
    let pending = prepare_pending().unwrap();
    pending().unwrap();
    let finish = prepare_pending().unwrap();
    let listener = UnixListener::bind(lab.socket()).unwrap();
    assert!(finish().is_err());
    drop(listener);
    assert!(prepare_pending().is_err());
    fs::remove_file(lab.socket()).unwrap();
    let finish = prepare_pending().unwrap();
    symlink("missing", lab.journal()).unwrap();
    assert!(finish().is_err());
    assert!(prepare_pending().is_err());
}

struct Preview(Child);
impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires the freshly built, unprivileged preview helper"]
fn removal_survives_real_preview_restart_without_stopping_the_new_process() {
    let lab = Lab::new();
    let helper = PathBuf::from(std::env::var_os("DEVKEY_TEST_REMOVAL_HELPER").unwrap());
    assert!(helper.is_absolute() && helper.is_file());
    let command = || {
        let mut cmd = Command::new(&helper);
        cmd.env_clear()
            .env("HOME", &lab.0)
            .env("DEVKEY_HOME", &lab.0)
            .current_dir(&lab.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        cmd
    };
    // Only public P-256 test points. No real phone or signing operation.
    let keys = concat!(
        "BJLZvx6CQxGfyDLE/lU2qqPcZDrakZB6iGuaTpk9eznnLLi2CJhtHSNT3NKGKuDKTlu/s9e4SemZvsEeEdTrbVU=.",
        "BK06GQDxPNvaD8hJ+5V6oV9ykGlxQoIwBBd4lxlALZFsO5tRERWjfTG/whOuNzcBgG7e4JD1ZDLKLuMW9ilzKdQ="
    );
    assert!(
        command()
            .args(["init", "LocalPreview", keys])
            .status()
            .unwrap()
            .success()
    );
    let status = || crate::request_at(&lab.0, json!({"kind":"status"}));
    let launch = || {
        let mut preview = Preview(command().arg("serve").spawn().unwrap());
        for _ in 0..250 {
            assert!(preview.0.try_wait().unwrap().is_none());
            if let Some(reply) = status() {
                assert_eq!(reply["stopped"], false);
                return preview;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("preview did not respond");
    };
    let first = launch();
    let check = || prepare(lab.0.clone(), false, State::Enabled).unwrap();
    let old = check();
    assert_eq!(status().unwrap()["stopped"], true);
    drop(first);
    let _next = launch();
    assert!(old().is_err());
    assert_eq!(status().unwrap()["stopped"], false);
    let fresh = check();
    fresh().unwrap();
    assert_eq!(status().unwrap()["stopped"], true);
}
