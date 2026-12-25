mod approval;
use super::verify::{Route, read_private, receipt};
use super::*;
use serde_json::json;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn requires_successful_local_receipt_in_exact_mode() {
    for system in [true, false] {
        let mut valid = json!({"preview":!system,"route":"private","version":1,"status":"verified","lastInboxSeconds":null});
        let bytes = serde_json::to_vec(&valid).unwrap();
        assert!(receipt(&bytes, true, system, Route::Private).is_ok());
        assert!(receipt(&bytes, true, !system, Route::Private).is_err());
        assert!(receipt(&bytes, false, system, Route::Private).is_err());
        valid["lastInboxSeconds"] = json!(30);
        assert!(receipt(valid.to_string().as_bytes(), true, system, Route::Private).is_ok());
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
                receipt(bad.to_string().as_bytes(), true, system, Route::Private),
                Err(BRIDGE)
            );
        }
    }
}

#[test]
fn fixed_connector_has_no_inherited_tunnel_or_proxy_options() {
    let b = Bridge {
        host: "test.example.org".into(),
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
    let read = |p: &Path| PrivateFile::Credential.read(p, uid, 3);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read(&file).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
    assert_eq!(read(&file).unwrap().as_slice(), b"abc");
    assert!(PrivateFile::Agent.read(&file, uid, 3).is_err());
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(read(&file).unwrap().as_slice(), b"abc");
    assert!(PrivateFile::Credential.read(&file, uid, 2).is_err());
    assert!(PrivateFile::Credential.read(&file, uid + 1, 3).is_err());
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
    assert_eq!(read_private(&helper, &home, false), Err(BRIDGE));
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
    assert_eq!(read_private(&helper, &home, false), Err(BRIDGE));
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
    assert_eq!(read_private(&helper, &home, false).unwrap(), None);
    assert_eq!(before.stdout, call(&["status"]).stdout);
    let pair = call(&["pairing"]);
    assert!(pair.status.success());
    let code = std::str::from_utf8(&pair.stdout).unwrap();
    assert_eq!(read_private(&helper, &home, false).unwrap(), None);
    phone.refresh(&home, code);
    assert!(read_private(&helper, &home, false).unwrap().is_some());
    // Run the actual observation loop with an old signed read already present.
    // Submit a second signed read only after the loop has started.
    let plan = Bridge {
        host: "test.example.org".into(),
        system: false,
        socket: Some(home.join(".devkey-bridge/preview.sock")),
        uuid: "unused".into(),
        credentials: home.join("unused"),
        config: home.join("unused"),
    };
    let hint = pair::read(&helper, &home, &plan).unwrap();
    assert_eq!(hint.code(), code.trim());
    assert_eq!(hint.host(), plan.host);
    assert!(!hint.system());
    let probe = verify::Probe::new(&helper, &home, &plan);
    std::thread::scope(|scope| {
        let observe = scope.spawn(|| probe.wait_inbox());
        std::thread::sleep(Duration::from_millis(2600));
        assert!(!observe.is_finished());
        phone.refresh(&home, code);
        observe.join().unwrap().unwrap();
    });
    assert_eq!(before.stdout, call(&["status"]).stdout);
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
    read_private(&helper, &home, false).unwrap();
    assert!(call(&["stop"]).status.success());
    assert_eq!(read_private(&helper, &home, false), Err(BRIDGE));
}

#[test]
fn planned_online_checks_stop_on_plan_changes_and_do_not_forward_credentials() {
    use std::cell::Cell;
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = env::temp_dir().join(format!("devkey-diagnostic-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let _temp = Temp(root.clone());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let helper = root.join("Fixture Helper");
    fs::write(&helper, r#"#!/bin/sh
set -eu
test "$PWD" = /
test "$PATH" = /usr/bin:/bin
preview=true
if test "$1" = --system; then preview=false; shift; fi
test "$1" = bridge-check
case "$2" in
  --private) test "$#" = 2; route=private ;;
  --https) test "$#" = 3; test "$3" = phone-test.example.org; route=https ;;
  *) exit 1 ;;
esac
echo "$route" >> "$HOME/events"
if test -e "$HOME/fail-$route"; then echo 'private diagnostic detail' >&2; exit 1; fi
printf '{"version":1,"preview":%s,"route":"%s","status":"verified","lastInboxSeconds":0}\n' "$preview" "$route"
"#).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let events = root.join("events");
    for system in [true, false] {
        let bridge = Bridge {
            host: "phone-test.example.org".into(),
            system,
            credentials: root.join("private-credential"),
            config: root.join("private-config"),
            socket: Some(root.join("private-socket")),
            uuid: "private-id".into(),
        };
        let probe = verify::Probe::new(&helper, &root, &bridge);
        for (fail_at, expected) in [
            (1, "private\n"),
            (2, "private\nhttps\n"),
            (3, "private\nhttps\nprivate\n"),
        ] {
            fs::write(&events, "").unwrap();
            let stage = Cell::new(0);
            let result = probe.online(false, || {
                stage.set(stage.get() + 1);
                if stage.get() == fail_at {
                    Err("changed")
                } else {
                    Ok(())
                }
            });
            assert_eq!(result, Err("changed"));
            assert_eq!(fs::read_to_string(&events).unwrap(), expected);
        }
        for (route, expected) in [("private", "private\n"), ("https", "private\nhttps\n")] {
            fs::write(&events, "").unwrap();
            let blocked = root.join(format!("fail-{route}"));
            fs::write(&blocked, "").unwrap();
            let err = probe.online(true, || Ok(())).unwrap_err();
            assert!(!err.contains("private diagnostic detail"));
            assert_eq!(fs::read_to_string(&events).unwrap(), expected);
            fs::remove_file(blocked).unwrap();
        }
        for inbox in [false, true] {
            fs::write(&events, "").unwrap();
            let result = probe.online(inbox, || Ok(())).unwrap();
            assert_eq!(
                result,
                json!({"version":1,"preview":!system,"private":true,"https":true,
                "freshSignedInbox":inbox.then_some(true)})
            );
            assert_eq!(
                fs::read_to_string(&events).unwrap(),
                "private\nhttps\nprivate\n"
            );
        }
    }
}
