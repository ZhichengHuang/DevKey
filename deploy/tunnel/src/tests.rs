mod approval;
use super::*;
use serde_json::json;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn requires_successful_local_receipt_in_exact_mode() {
    for system in [true, false] {
        let mut valid = json!({"preview":!system,"route":"private","version":1,"status":"verified","lastInboxSeconds":null});
        let bytes = serde_json::to_vec(&valid).unwrap();
        assert!(receipt(&bytes, true, system).is_ok());
        assert!(receipt(&bytes, true, !system).is_err());
        assert!(receipt(&bytes, false, system).is_err());
        valid["lastInboxSeconds"] = json!(30);
        assert!(receipt(valid.to_string().as_bytes(), true, system).is_ok());
        for (key, value) in [
            ("version", json!(2)),
            ("route", json!("https")),
            ("route", json!("local")),
            ("status", json!("stopped")),
            ("status", json!("recoveryRequired")),
            ("status", json!("unverified")),
            ("extra", json!(42)),
        ] {
            let mut bad = valid.clone();
            bad[key] = value;
            assert_eq!(
                receipt(bad.to_string().as_bytes(), true, system),
                Err(BRIDGE)
            );
        }
    }
}

#[test]
fn fixed_connector_has_no_inherited_tunnel_or_proxy_options() {
    let b = Bridge {
        system: true,
        socket: Some("/private/.devkey-bridge/system.sock".into()),
        uuid: "u".into(),
        credentials: "/private/sample".into(),
        config: "/private/only this.yml".into(),
    };
    let cmd = connector(Path::new(CONNECTOR), Path::new("/private/home"), &b);
    let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
    assert_eq!(
        args,
        [
            "tunnel",
            "--no-autoupdate",
            "--metrics",
            "127.0.0.1:0",
            "--config",
            "/private/only this.yml"
        ]
    );
    assert_eq!(cmd.get_program(), CONNECTOR);
    assert_eq!(cmd.get_envs().count(), 2);
    assert_eq!(cmd.get_current_dir(), Some(Path::new("/")));
}

#[test]
fn private_reads_refuse_links_permissions_and_oversize() {
    let uid = user().unwrap();
    let root = env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("devkey-tunnel-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let file = root.join("id.json");
    fs::write(&file, b"abc").unwrap();
    let read = |p: &Path| private_file(p, uid, 3);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read(&file).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(read(&file).unwrap().as_slice(), b"abc");
    assert!(private_file(&file, uid, 2).is_err());
    assert!(private_file(&file, uid + 1, 3).is_err());
    let link = root.join("link");
    symlink(&file, &link).unwrap();
    assert!(read(&link).is_err());
    fs::hard_link(&file, root.join("copy")).unwrap();
    assert!(read(&file).is_err());
    fs::remove_dir_all(root).unwrap();
}

// Only run on an isolated runner with the preview port available. Tests never
// supply paths or environment to the installed connector.
#[test]
#[ignore = "requires an explicit development helper and the preview port"]
fn encrypted_preview_gate_follows_actual_service_and_bridge_state() {
    use std::{
        io::{BufRead, BufReader},
        process::Child,
        time::{Duration, Instant},
    };
    struct Fixture(PathBuf, Vec<Child>);
    impl Drop for Fixture {
        fn drop(&mut self) {
            for child in self.1.iter_mut().rev() {
                let _ = child.kill();
                let _ = child.wait();
            }
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    user().unwrap();
    let helper = PathBuf::from(env::var_os("DEVKEY_TUNNEL_TEST_HELPER").unwrap())
        .canonicalize()
        .unwrap();
    let home = PathBuf::from(format!("/tmp/dk-tunnel-{}", std::process::id()));
    fs::create_dir(&home).unwrap();
    let mut fixture = Fixture(home.clone(), Vec::new());
    fs::set_permissions(&home, fs::Permissions::from_mode(0o700)).unwrap();
    let phone = approval::Phone::new();
    let call = |args: &[&str]| command(&helper, &home).args(args).output().unwrap();
    assert!(
        call(&["init", "TunnelTest", &phone.public()])
            .status
            .success()
    );
    assert!(call(&["preview-network-examples"]).status.success());
    assert_eq!(local(&helper, &home, false), Err(BRIDGE));
    fixture.1.push(
        command(&helper, &home)
            .arg("serve")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(10);
    while !home.join(".devkey/control.sock").exists() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(25));
    }
    // Never probe an unrelated listener on the preview port.
    let reserve = std::net::TcpListener::bind(("127.0.0.1", 8791)).unwrap();
    drop(reserve);
    assert_eq!(local(&helper, &home, false), Err(BRIDGE));
    fixture.1.push(
        command(&helper, &home)
            .arg("bridge")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(fixture.1[1].stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "127.0.0.1:8791");
    let before = call(&["status"]);
    assert!(before.status.success());
    local(&helper, &home, false).unwrap();
    assert_eq!(before.stdout, call(&["status"]).stdout);
    let pair = call(&["pairing"]);
    assert!(pair.status.success());
    fixture.1.push(
        command(&helper, &home)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    phone.exercise(
        &home,
        std::str::from_utf8(&pair.stdout).unwrap(),
        &mut fixture.1[2],
    );
    local(&helper, &home, false).unwrap();
    assert!(call(&["stop"]).status.success());
    assert_eq!(local(&helper, &home, false), Err(BRIDGE));
}
