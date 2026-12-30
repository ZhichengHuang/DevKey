use super::*;
use tokio::io::duplex;

const LOCK: Sample = Some((918273, true));

fn status() -> Value {
    json!({"name":"get_desktop_status","arguments":{}})
}
fn wait() -> Value {
    json!({"name":"wait_for_lock_clear","arguments":{"seconds":10}})
}

#[test]
fn calls_bind_the_original_console_and_never_accept_commands() {
    let mut o = Observer::default();
    let call = |o: &mut Observer, p: Value, sample: Sample| {
        o.call(&json!(1), &p, &mut || sample, &mut || Some(true))
    };
    for p in [
        wait(),
        json!({"name":"unlock"}),
        json!({"name":"get_desktop_status","arguments":{"command":"PRIVATE"}}),
    ] {
        let v = o
            .call(&json!(1), &p, &mut || panic!(), &mut || panic!())
            .unwrap();
        assert_eq!(v["isError"], true);
        assert!(!v.to_string().contains("PRIVATE"));
    }
    assert_eq!(
        call(&mut o, status(), None).unwrap()["structuredContent"]["screen"],
        "unknown"
    );
    assert_eq!(call(&mut o, wait(), LOCK).unwrap()["isError"], true);
    for changed in [None, Some((2, true)), Some((918273, false))] {
        let v = call(&mut o, status(), LOCK).unwrap();
        assert_eq!(v["structuredContent"]["screen"], "locked");
        assert!(!v.to_string().contains("918273"));
        assert_eq!(call(&mut o, wait(), changed).unwrap()["isError"], true);
        assert_eq!(call(&mut o, wait(), LOCK).unwrap(), failure(CHECK));
    }
    assert_eq!(
        call(&mut o, status(), Some((2, true))).unwrap(),
        failure(CHANGED)
    );
    call(&mut o, status(), LOCK);
    for bad in [
        json!({}),
        json!({"seconds":9}),
        json!({"seconds":301}),
        json!({"seconds":"30"}),
        json!({"seconds":30,"path":"PRIVATE"}),
    ] {
        let p = json!({"name":"wait_for_lock_clear","arguments":bad});
        assert_eq!(
            o.call(&json!(1), &p, &mut || panic!(), &mut || panic!())
                .unwrap()["isError"],
            true
        );
    }
    assert!(call(&mut o, wait(), LOCK).is_none());
    assert_eq!(
        o.waiting
            .as_mut()
            .unwrap()
            .sample(&mut || Some((2, false)), &mut None, &mut o.interval)
            .unwrap()["isError"],
        true
    );
}

fn request(id: i32, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

#[tokio::test]
async fn cancelled_wait_consumes_lock_and_does_not_reply_or_replay() {
    let mut msgs = vec![
        request(1, "initialize", json!({})),
        request(2, "tools/call", status()),
        request(3, "tools/call", wait()),
    ];
    let cancel =
        |id| json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}});
    msgs.extend([
        cancel(2),
        request(4, "tools/call", status()),
        cancel(3),
        request(5, "tools/call", wait()),
        request(6, "tools/call", status()),
        request(7, "tools/call", wait()),
    ]);
    let bytes = msgs.iter().map(|m| format!("{m}\n")).collect::<String>();
    let mut output = Vec::new();
    serve(
        bytes.as_bytes(),
        &mut output,
        Ok(501),
        Mode::Standard,
        || LOCK,
        || None,
    )
    .await
    .unwrap();
    let replies = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        replies
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2, 4, 5, 6]
    );
    assert_eq!(replies[2]["result"]["isError"], true);
    assert_eq!(replies[3]["result"], failure(CHECK));
    assert_eq!(replies[4]["result"]["isError"], false);
    let large = vec![b' '; LIMIT];
    assert!(
        serve(
            &large[..],
            &mut Vec::new(),
            Ok(501),
            Mode::Standard,
            || panic!(),
            || panic!()
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn stable_clear_preserves_partial_ping_and_never_resumes_input() {
    let (client, server) = duplex(8192);
    let (r, w) = tokio::io::split(server);
    let mut reads = 0;
    let observer = serve(
        BufReader::new(r),
        w,
        Ok(501),
        Mode::Standard,
        || {
            reads += 1;
            Some((918273, reads <= 3))
        },
        || None,
    );
    let host = async {
        let mut client = BufReader::new(client);
        for msg in [
            request(1, "initialize", json!({})),
            request(2, "tools/call", status()),
            request(3, "tools/call", wait()),
        ] {
            send(client.get_mut(), msg).await.unwrap();
        }
        let ping = request(4, "ping", json!({})).to_string();
        client
            .get_mut()
            .write_all(&ping.as_bytes()[..8])
            .await
            .unwrap();
        for id in 1..=4 {
            let mut buf = String::new();
            client.read_line(&mut buf).await.unwrap();
            let reply = serde_json::from_str::<Value>(&buf).unwrap();
            assert_eq!(reply["id"], id);
            if id == 3 {
                assert_eq!(
                    reply["result"]["structuredContent"],
                    json!({"screen":"lockSignalCleared","uiTested":false,"resumeAllowed":false})
                );
                client
                    .get_mut()
                    .write_all(format!("{}\n", &ping[8..]).as_bytes())
                    .await
                    .unwrap();
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(observer, host).0.unwrap()
    })
    .await
    .unwrap();
}

#[test]
fn signing_requires_opt_in_and_never_reads_the_default_or_an_argument() {
    use crate::keychain::Keychain;
    let name = "get_signing_keychain_status";
    assert!(!tools(Mode::Standard).to_string().contains(name));
    assert!(tools(Mode::Signing).to_string().contains(name));
    let call = |o: &mut Observer, args: Value| {
        let req = json!({"name":name,"arguments":args});
        o.call(&json!(1), &req, &mut || panic!(), &mut || panic!())
            .unwrap()
    };
    let mut o = Observer::default();
    assert_eq!(call(&mut o, json!({}))["isError"], true);
    o.mode = Mode::Signing;
    o.signing = Some(SigningProbe(Some(Keychain::default())));
    for invalid in [
        json!({"path":"PRIVATE"}),
        json!({"unlock":true}),
        json!([]),
        Value::Null,
    ] {
        let v = call(&mut o, invalid);
        assert_eq!(v["isError"], true);
        assert!(!v.to_string().contains("PRIVATE"));
    }
    assert_eq!(
        call(&mut o, json!({})),
        success(json!({"signingKeychain":"notSelected","signingTested":false}))
    );
    o.signing = Some(SigningProbe(None));
    assert_eq!(
        call(&mut o, json!({})),
        success(json!({"signingKeychain":"invalid","signingTested":false}))
    );
}

#[test]
fn signing_rejects_retargeted_parent_until_reconnect() {
    use crate::keychain::{Keychain, State};
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    let root = std::env::temp_dir().join(format!("devkey-probe-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    for name in ["original", "replacement"] {
        let parent = root.join(name);
        fs::create_dir(&parent).unwrap();
        let file = parent.join("empty");
        fs::write(&file, b"").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let alias = root.join("current");
    symlink(root.join("original"), &alias).unwrap();
    let selected = Keychain::resolve(None, Some(&alias.join("empty"))).unwrap();
    let mut probe = SigningProbe(Some(selected));
    let mut policy = SigningProbe(Some(
        Keychain::resolve(None, Some(&alias.join("empty"))).unwrap(),
    ));
    fs::remove_file(&alias).unwrap();
    symlink(root.join("replacement"), &alias).unwrap();
    assert_eq!(probe.read(), State::Invalid);
    assert_eq!(policy.policy()["signingKeychain"], "invalid");
    assert!(policy.0.is_none());
    fs::remove_file(&alias).unwrap();
    symlink(root.join("original"), &alias).unwrap();
    assert_eq!(probe.read(), State::Invalid);
    assert_eq!(policy.policy()["signingKeychain"], "invalid");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn screen_only_mode_rejects_both_keychain_tools_and_never_probes_them() {
    let mut observer = Observer {
        mode: Mode::Screen,
        // Reject even a mistakenly configured probe.
        signing: Some(SigningProbe(None)),
        ..Observer::default()
    };
    let names = tools(Mode::Screen);
    assert!(!names.to_string().contains("keychain"));
    assert_eq!(names["tools"].as_array().unwrap().len(), 2);
    assert_eq!(names["tools"][0]["name"], "get_screen_status");
    assert_eq!(names["tools"][1]["name"], "wait_for_lock_clear");
    for params in [
        status(),
        json!({"name":"get_signing_keychain_status","arguments":{}}),
        json!({"name":"get_screen_status","arguments":{"host":"PRIVATE"}}),
        json!({"name":"get_screen_status","arguments":{"command":"PRIVATE"}}),
        json!({"name":"get_screen_status","arguments":{"path":"PRIVATE"}}),
        json!({"name":"unlock"}),
        wait(),
    ] {
        let result = observer
            .call(&json!(1), &params, &mut || panic!(), &mut || panic!())
            .unwrap();
        assert_eq!(result["isError"], true);
        assert!(!result.to_string().contains("PRIVATE"));
    }
    let clear = Some((918273, false));
    for (before, after, label) in [
        (None, None, "unknown"),
        (LOCK, clear, "unknown"),
        (clear, clear, "noLockSignal"),
        (LOCK, LOCK, "locked"),
    ] {
        let mut data = [before, after].into_iter();
        let result = observer
            .call(
                &json!(2),
                &json!({"name":"get_screen_status"}),
                &mut || data.next().unwrap(),
                &mut || panic!(),
            )
            .unwrap();
        assert_eq!(
            result,
            success(json!({"screen":label,"uiTested":false,"resumeAllowed":false}))
        );
        assert!(!result.to_string().contains("918273"));
    }
    assert!(
        observer
            .call(&json!(3), &wait(), &mut || LOCK, &mut || panic!())
            .is_none()
    );
}

#[tokio::test]
async fn screen_only_session_loss_during_wait_requires_a_new_connection() {
    let read = json!({"name":"get_screen_status","arguments":{}});
    let messages = [
        request(1, "initialize", json!({})),
        request(2, "tools/call", read.clone()),
        request(3, "tools/call", wait()),
        request(4, "tools/call", read),
        request(5, "tools/call", wait()),
    ]
    .iter()
    .map(|m| format!("{m}\n"))
    .collect::<String>();
    for change in [None, Some((999, true))] {
        let mut out = Vec::new();
        let mut samples = [LOCK, LOCK, change].into_iter();
        serve(
            messages.as_bytes(),
            &mut out,
            Ok(501),
            Mode::Screen,
            || samples.next().expect("must stop after session loss"),
            || panic!(),
        )
        .await
        .unwrap();
        let raw = String::from_utf8(out).unwrap();
        assert!(!raw.contains("918273") && !raw.contains("keychain"));
        let replies = raw
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["result"].clone())
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[1]["structuredContent"]["screen"], "locked");
        assert_eq!(replies[2]["isError"], true);
        assert_eq!(replies[3]["structuredContent"]["screen"], "unknown");
        assert_eq!(replies[4]["isError"], true);
    }
}

#[test]
fn one_screen_cannot_start_a_wait_for_the_other_mac() {
    let create = || Observer {
        mode: Mode::Screen,
        ..Observer::default()
    };
    let (mut a, mut b) = (create(), create());
    let read = |o: &mut Observer, sample| {
        let request = json!({"name":"get_screen_status","arguments":{}});
        o.call(&json!(1), &request, &mut || sample, &mut || panic!())
            .unwrap()
    };
    assert_eq!(read(&mut a, LOCK)["structuredContent"]["screen"], "locked");
    let second = Some((81, false));
    assert_eq!(
        read(&mut b, second)["structuredContent"]["screen"],
        "noLockSignal"
    );
    assert_eq!(
        b.call(&json!(2), &wait(), &mut || panic!(), &mut || panic!())
            .unwrap()["isError"],
        true
    );
    assert!(
        a.call(&json!(2), &wait(), &mut || LOCK, &mut || panic!())
            .is_none()
    );
    let locked_b = Some((81, true));
    assert_eq!(
        read(&mut b, locked_b)["structuredContent"]["screen"],
        "locked"
    );
    assert!(
        b.call(&json!(3), &wait(), &mut || locked_b, &mut || panic!())
            .is_none()
    );
    assert!(a.waiting.is_some() && b.waiting.is_some());
}

#[tokio::test]
async fn idle_watch_detects_a_transient_lock_and_latches_session_loss() {
    use std::cell::Cell;
    use tokio::sync::mpsc;
    let clear = Some((918273, false));
    let (client, server) = duplex(8192);
    let (r, w) = tokio::io::split(server);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let sample = Cell::new(clear);
    let observer = serve(
        BufReader::new(r),
        w,
        Ok(501),
        Mode::Watch,
        || {
            let value = sample.get();
            tx.send(value).unwrap();
            value
        },
        || panic!("must not query any keychain"),
    );
    let host = async {
        let mut client = BufReader::new(client);
        let status = json!({"name":"get_screen_status","arguments":{}});
        let expected = [
            ("noLockSignal", "firstCheck", false),
            ("noLockSignal", "sampled", true),
            ("noLockSignal", "sampled", false),
            ("unknown", "interrupted", false),
            ("unknown", "interrupted", false),
        ];
        send(client.get_mut(), request(0, "initialize", json!({})))
            .await
            .unwrap();
        client.read_line(&mut String::new()).await.unwrap();
        assert!(rx.try_recv().is_err());
        for (i, (screen, interval, locked)) in expected.into_iter().enumerate() {
            let msg = request(i as i32 + 1, "tools/call", status.clone()).to_string();
            client
                .get_mut()
                .write_all(&msg.as_bytes()[..8])
                .await
                .unwrap();
            if i == 1 || i == 3 {
                // While a partial frame is buffered, wait for an actual idle
                // tick, then restore the original sample before requesting status.
                let next = if i == 1 { LOCK } else { Some((91, false)) };
                sample.set(next);
                while rx.recv().await.unwrap() != next {}
                sample.set(clear);
            }
            client
                .get_mut()
                .write_all(format!("{}\n", &msg[8..]).as_bytes())
                .await
                .unwrap();
            let mut line = String::new();
            client.read_line(&mut line).await.unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(
                reply["result"],
                success(json!({
                    "screen":screen,"interval":interval,"lockObserved":locked,
                    "uiTested":false,"resumeAllowed":false
                }))
            );
            assert!(!line.contains("918273"));
        }
    };
    tokio::time::timeout(Duration::from_secs(7), async {
        tokio::join!(observer, host).0.unwrap()
    })
    .await
    .unwrap();
}

#[test]
fn watch_cannot_reuse_a_previous_lock_or_see_the_other_console() {
    let mut a = Observer {
        mode: Mode::Watch,
        ..Observer::default()
    };
    let mut b = Observer {
        mode: Mode::Watch,
        ..Observer::default()
    };
    let clear = Some((918273, false));
    let status = json!({"name":"get_screen_status","arguments":{}});
    assert_eq!(tools(Mode::Watch)["tools"].as_array().unwrap().len(), 3);
    assert!(!tools(Mode::Watch).to_string().contains("keychain"));
    for params in [
        json!({"name":"get_desktop_status"}),
        json!({"name":"get_signing_keychain_status"}),
        json!({"name":"get_screen_status","arguments":{"host":"PRIVATE"}}),
    ] {
        assert_eq!(
            a.call(&json!(1), &params, &mut || panic!(), &mut || panic!())
                .unwrap()["isError"],
            true
        );
        assert!(a.interval.next().is_none());
    }
    let read = |o: &mut Observer, sample: Sample| {
        o.call(&json!(2), &status, &mut || sample, &mut || panic!())
            .unwrap()["structuredContent"]
            .clone()
    };
    assert_eq!(read(&mut a, LOCK)["screen"], "locked");
    assert_eq!(read(&mut b, clear)["interval"], "firstCheck");
    assert!(!a.interval.tick(&mut || clear));
    assert_eq!(
        a.call(&json!(3), &wait(), &mut || LOCK, &mut || panic!())
            .unwrap()["isError"],
        true
    );
    assert_eq!(read(&mut a, LOCK)["lockObserved"], true);
    assert_eq!(read(&mut b, clear)["lockObserved"], false);
    assert!(
        a.call(&json!(4), &wait(), &mut || LOCK, &mut || panic!())
            .is_none()
    );
    assert!(b.waiting.is_none());
}

#[test]
fn signing_wait_is_scoped_bounded_and_consumes_only_a_real_lock_check() {
    let name = "wait_for_signing_keychain";
    let invoke = |o: &mut Observer, args: Value| {
        o.call(
            &json!(1),
            &json!({"name":name,"arguments":args}),
            &mut || panic!(),
            &mut || panic!(),
        )
    };
    let good = json!({"seconds":10});
    for mode in [Mode::Standard, Mode::Screen, Mode::Watch] {
        assert!(!tools(mode).to_string().contains(name));
        let mut o = Observer {
            mode,
            locked: true,
            signing_locked: true,
            ..Default::default()
        };
        assert_eq!(invoke(&mut o, good.clone()).unwrap()["isError"], true);
    }
    assert!(tools(Mode::Signing).to_string().contains(name));
    let mut o = Observer {
        mode: Mode::Signing,
        signing: Some(SigningProbe(None)),
        locked: true,
        ..Default::default()
    };
    let missing = invoke(&mut o, good.clone()).unwrap();
    assert_eq!(missing["isError"], true);
    assert!(missing.to_string().contains("get_signing_keychain_status"));
    o.signing_locked = true;
    for args in [
        json!({}),
        json!({"seconds":9}),
        json!({"seconds":301}),
        json!({"seconds":"10"}),
        json!({"seconds":10,"path":"PRIVATE"}),
        json!({"seconds":10,"unlock":true}),
    ] {
        let r = invoke(&mut o, args).unwrap();
        assert_eq!(r["isError"], true);
        assert!(!r.to_string().contains("PRIVATE"));
        assert!(o.signing_locked);
    }
    // Simulate a file that has become invalid after the prior locked read.
    let failed = invoke(&mut o, good.clone()).unwrap();
    assert_ne!(failed, missing);
    assert_eq!(failed["isError"], true);
    assert!(!o.signing_locked && !o.locked && o.waiting.is_none());
    assert_eq!(invoke(&mut o, good).unwrap(), missing);
}

#[test]
fn policy_only_has_no_desktop_or_default_keychain_access() {
    let name = "get_signing_keychain_policy";
    let query = json!({"name": name, "arguments": {}});
    let call = |o: &mut Observer, p: &Value| {
        o.call(&json!(1), p, &mut || panic!("desktop"), &mut || {
            panic!("default keychain")
        })
        .unwrap()
    };
    for mode in [Mode::Standard, Mode::Signing, Mode::Watch, Mode::Screen] {
        let mut o = Observer {
            mode,
            ..Observer::default()
        };
        assert!(!tools(mode).to_string().contains(name));
        assert_eq!(call(&mut o, &query)["isError"], true);
    }
    let mut o = Observer {
        mode: Mode::Policy,
        signing: Some(SigningProbe(Some(crate::keychain::Keychain::default()))),
        ..Observer::default()
    };
    assert_eq!(tools(o.mode)["tools"].as_array().unwrap().len(), 1);
    for bad in [
        status(),
        wait(),
        json!({"name":"get_screen_status"}),
        json!({"name":"get_signing_keychain_status"}),
        json!({"name":"wait_for_signing_keychain","arguments":{"seconds":30}}),
        json!({"name":name,"arguments":{"path":"PRIVATE"}}),
        json!({"name":name,"arguments":{"lockOnSleep":false}}),
        json!({"name":name,"arguments":null}),
    ] {
        let reply = call(&mut o, &bad);
        assert_eq!(reply["isError"], true);
        assert!(!reply.to_string().contains("PRIVATE"));
    }
    let result = call(&mut o, &query);
    assert_eq!(
        result["structuredContent"]["signingKeychain"],
        "notSelected"
    );
    assert_eq!(result["structuredContent"]["policyChecked"], false);
    assert!(o.waiting.is_none() && o.session.is_none() && !o.signing_locked);
}

fn interruption() -> Value {
    json!({"name":"wait_for_screen_interruption","arguments":{"seconds":10}})
}

#[test]
fn interruption_is_per_connection_and_never_consumes_or_creates_unlock_waits() {
    let clear = Some((918273, false));
    let watch = || Observer {
        mode: Mode::Watch,
        ..Observer::default()
    };
    let status = json!({"name":"get_screen_status","arguments":{}});
    let no_read = |observer: &mut Observer, params: Value| {
        let v = observer
            .call(
                &json!(1),
                &params,
                &mut || panic!("unexpected sample"),
                &mut || panic!(),
            )
            .unwrap();
        assert_eq!(v["isError"], true);
        assert!(!v.to_string().contains("PRIVATE"));
    };
    for mode in [Mode::Standard, Mode::Signing, Mode::Screen, Mode::Policy] {
        assert!(
            !tools(mode)
                .to_string()
                .contains("wait_for_screen_interruption")
        );
        no_read(
            &mut Observer {
                mode,
                ..Observer::default()
            },
            interruption(),
        );
    }
    let (mut a, mut b) = (watch(), watch());
    no_read(&mut a, interruption());
    a.call(&json!(2), &status, &mut || clear, &mut || panic!())
        .unwrap();
    no_read(&mut b, interruption());
    b.call(&json!(3), &status, &mut || LOCK, &mut || panic!())
        .unwrap();
    no_read(&mut b, interruption());
    assert!(
        b.call(&json!(4), &wait(), &mut || LOCK, &mut || panic!())
            .is_none()
    );
    for args in [
        json!({}),
        json!({"seconds":9}),
        json!({"seconds":301}),
        json!({"seconds":"20"}),
        json!({"seconds":10,"host":"PRIVATE"}),
        json!({"seconds":10,"command":"PRIVATE"}),
    ] {
        no_read(
            &mut a,
            json!({"name":"wait_for_screen_interruption","arguments":args}),
        );
    }
    // A transient lock between the status and wait is already sufficient.
    a.interval.tick(&mut || LOCK);
    a.interval.tick(&mut || clear);
    let result = a
        .call(
            &json!(5),
            &interruption(),
            &mut || panic!(),
            &mut || panic!(),
        )
        .unwrap();
    assert_eq!(
        result,
        success(
            json!({"event":"lockObserved","lockObserved":true,"uiTested":false,"resumeAllowed":false})
        )
    );
    no_read(&mut a, interruption());
    no_read(&mut a, wait());
    let report = a
        .call(&json!(6), &status, &mut || clear, &mut || panic!())
        .unwrap();
    assert_eq!(report["structuredContent"]["lockObserved"], true);
    assert_eq!(report["structuredContent"]["screen"], "noLockSignal");
    assert!(b.waiting.is_some());
}

#[tokio::test]
async fn interruption_reports_lock_or_loss_before_next_status_without_rebinding() {
    let clear = Some((918273, false));
    for signal in [LOCK, None, Some((999, true))] {
        let (client, server) = duplex(8192);
        let (r, w) = tokio::io::split(server);
        let mut samples = [clear, clear, clear, signal].into_iter();
        let observer = serve(
            BufReader::new(r),
            w,
            Ok(501),
            Mode::Watch,
            || samples.next().unwrap_or(clear),
            || panic!(),
        );
        let host = async {
            let mut client = BufReader::new(client);
            let status = json!({"name":"get_screen_status","arguments":{}});
            for req in [
                request(1, "initialize", json!({})),
                request(2, "tools/call", status.clone()),
                request(3, "tools/call", interruption()),
                request(4, "ping", json!({})),
            ] {
                send(client.get_mut(), req).await.unwrap();
            }
            let mut messages = std::collections::BTreeMap::new();
            for _ in 0..4 {
                let mut line = String::new();
                client.read_line(&mut line).await.unwrap();
                assert!(!line.contains("918273") && !line.contains("999"));
                let reply: Value = serde_json::from_str(&line).unwrap();
                messages.insert(reply["id"].as_u64().unwrap(), reply["result"].clone());
            }
            assert_eq!(messages[&4], json!({}));
            let observed = signal == LOCK;
            assert_eq!(
                messages[&3],
                success(json!({
                    "event":if observed {"lockObserved"} else {"interrupted"},
                    "lockObserved":observed,"uiTested":false,"resumeAllowed":false
                }))
            );
            send(client.get_mut(), request(5, "tools/call", status))
                .await
                .unwrap();
            let mut line = String::new();
            client.read_line(&mut line).await.unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            let report = &reply["result"]["structuredContent"];
            assert_eq!(
                report["screen"],
                if observed { "noLockSignal" } else { "unknown" }
            );
            assert_eq!(report["lockObserved"], observed);
        };
        tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(observer, host).0.unwrap()
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn cancelled_interruption_needs_a_fresh_status_and_never_sends_a_late_reply() {
    let status = json!({"name":"get_screen_status","arguments":{}});
    let bytes = [
        request(1, "initialize", json!({})),
        request(2, "tools/call", status.clone()),
        request(3, "tools/call", interruption()),
        request(4, "tools/call", status.clone()),
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}),
        request(5, "tools/call", interruption()),
        request(6, "tools/call", status),
        request(7, "tools/call", interruption()),
    ]
    .iter()
    .map(|v| format!("{v}\n"))
    .collect::<String>();
    let mut out = Vec::new();
    serve(
        bytes.as_bytes(),
        &mut out,
        Ok(501),
        Mode::Watch,
        || Some((918273, false)),
        || panic!(),
    )
    .await
    .unwrap();
    let replies = std::str::from_utf8(&out)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        replies
            .iter()
            .map(|v| v["id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [1, 2, 4, 5, 6]
    );
    assert_eq!(replies[2]["result"]["isError"], true);
    assert_eq!(replies[3]["result"]["isError"], true);
    assert_eq!(
        replies[4]["result"]["structuredContent"]["interval"],
        "sampled"
    );
}

#[test]
fn file_watch_is_opt_in_scoped_and_spent_even_after_interruption() {
    let name = "watch_signing_keychain";
    let params = json!({"name":name,"arguments":{"seconds":10}});
    let call = |o: &mut Observer, args: &Value| {
        o.call(&json!(1), args, &mut || LOCK, &mut || panic!())
            .unwrap()
    };
    for mode in [
        Mode::Policy,
        Mode::Signing,
        Mode::Standard,
        Mode::Screen,
        Mode::Watch,
    ] {
        assert!(!tools(mode).to_string().contains(name));
        let mut o = Observer {
            mode,
            ..Observer::default()
        };
        assert_eq!(call(&mut o, &params)["isError"], true);
    }
    let mode = Mode::SigningWatch;
    let list = tools(mode);
    assert_eq!(list["tools"].as_array().unwrap().len(), 1);
    assert_eq!(list["tools"][0]["name"], name);
    let mut o = Observer {
        mode,
        signing: Some(SigningProbe(None)),
        ..Observer::default()
    };
    for args in [
        json!({"name":"get_desktop_status"}),
        json!({"name":"wait_for_lock_clear","arguments":{"seconds":10}}),
        json!({"name":"get_signing_keychain_status"}),
        json!({"name":name,"arguments":{"seconds":9}}),
        json!({"name":name,"arguments":{"seconds":301}}),
        json!({"name":name,"arguments":{"seconds":10,"path":"PRIVATE"}}),
    ] {
        let rejected = o
            .call(&json!(1), &args, &mut || panic!(), &mut || panic!())
            .unwrap();
        assert_eq!(rejected["isError"], true);
        assert!(!o.watch_used && !rejected.to_string().contains("PRIVATE"));
    }
    let result = call(&mut o, &params);
    assert_eq!(result["structuredContent"]["event"], "interrupted");
    assert_eq!(
        result["structuredContent"]["lastSample"]["signingKeychain"],
        "invalid"
    );
    assert!(o.watch_used && o.waiting.is_none());
    assert_eq!(call(&mut o, &params)["isError"], true);
}

#[test]
fn signing_review_requires_its_own_connection_and_never_reads_the_default_file() {
    let name = "wait_for_signing_review";
    let valid = json!({"name":name,"arguments":{"seconds":10}});
    for mode in [
        Mode::Standard,
        Mode::Screen,
        Mode::Watch,
        Mode::Signing,
        Mode::SigningWatch,
        Mode::Policy,
    ] {
        let mut observer = Observer {
            mode,
            ..Observer::default()
        };
        assert!(!tools(mode).to_string().contains(name));
        assert_eq!(
            observer
                .call(&json!(9), &valid, &mut || panic!(), &mut || panic!())
                .unwrap()["isError"],
            true
        );
    }
    let mode = Mode::SigningReview;
    let list = tools(mode);
    assert_eq!(list["tools"].as_array().unwrap().len(), 1);
    assert_eq!(list["tools"][0]["name"], name);
    let mut observer = Observer {
        mode,
        signing: Some(SigningProbe(None)),
        ..Observer::default()
    };
    for params in [
        json!({"name":"watch_signing_keychain","arguments":{"seconds":10}}),
        json!({"name":"get_desktop_status"}),
        json!({"name":name,"arguments":{"seconds":10,"path":"SECRET"}}),
        json!({"name":name,"arguments":{"seconds":9}}),
        json!({"name":name,"arguments":{"seconds":301}}),
    ] {
        let rejected = observer
            .call(&json!(9), &params, &mut || panic!(), &mut || panic!())
            .unwrap();
        assert_eq!(rejected["isError"], true);
        assert!(!observer.watch_used && !rejected.to_string().contains("SECRET"));
    }
    let row = observer
        .call(&json!(10), &valid, &mut || LOCK, &mut || panic!())
        .unwrap();
    assert_eq!(row["isError"], true);
    assert_eq!(row["structuredContent"]["event"], "interrupted");
    assert_eq!(row["structuredContent"]["resumeAllowed"], false);
    assert!(observer.watch_used && observer.waiting.is_none());
    assert_eq!(
        observer
            .call(&json!(11), &valid, &mut || panic!(), &mut || panic!())
            .unwrap()["isError"],
        true
    );
}

#[test]
fn default_file_modes_are_separate_one_shot_and_ignore_signing_requests() {
    for (mode, name, flag, command_name, purpose) in [
        (
            Mode::DefaultWatch,
            "watch_default_keychain",
            "--default-watch",
            "watch-default",
            Purpose::FirstLock,
        ),
        (
            Mode::DefaultReview,
            "wait_for_default_review",
            "--default-review",
            "wait-default-review",
            Purpose::Review,
        ),
    ] {
        assert_eq!(
            crate::command(&["mcp".into(), flag.into()]),
            Ok(crate::Command::Mcp(mode))
        );
        for limit in [10, 600] {
            assert_eq!(
                crate::command(&[command_name.into(), limit.to_string().into()]),
                Ok(crate::Command::WatchFile(
                    limit,
                    purpose,
                    Source::DefaultFile,
                    false
                ))
            );
        }
        assert_eq!(
            mode.file_observer(),
            Some((name, purpose, Source::DefaultFile))
        );
        let list = tools(mode);
        assert_eq!(list["tools"].as_array().unwrap().len(), 1);
        assert_eq!(list["tools"][0]["name"], name);
        let mut observer = Observer {
            mode,
            signing: Some(SigningProbe(None)),
            ..Observer::default()
        };
        for params in [
            json!({"name":"watch_signing_keychain","arguments":{"seconds":10}}),
            json!({"name":"wait_for_signing_review","arguments":{"seconds":10}}),
            json!({"name":"get_desktop_status"}),
            json!({"name":name,"arguments":{"seconds":10,"path":"SECRET"}}),
            json!({"name":name,"arguments":{"seconds":9}}),
            json!({"name":name,"arguments":{"seconds":301}}),
        ] {
            let rejected = observer
                .call(&json!(9), &params, &mut || panic!(), &mut || panic!())
                .unwrap();
            assert_eq!(rejected["isError"], true);
            assert!(!observer.watch_used && !rejected.to_string().contains("SECRET"));
        }
        let params = json!({"name":name,"arguments":{"seconds":10}});
        let row = observer
            .call(&json!(10), &params, &mut || LOCK, &mut || panic!())
            .unwrap();
        let report = &row["structuredContent"];
        assert_eq!(report["event"], "interrupted");
        assert_eq!(report["lastSample"]["defaultFileKeychain"], "unavailable");
        assert!(!report.to_string().contains("signingKeychain"));
        assert_eq!(report["resumeAllowed"], false);
        assert!(observer.watch_used && observer.waiting.is_none());
        assert_eq!(
            observer
                .call(&json!(11), &params, &mut || panic!(), &mut || panic!())
                .unwrap()["isError"],
            true
        );
        for mode in [
            Mode::Standard,
            Mode::SigningReview,
            Mode::SigningWatch,
            Mode::Screen,
            Mode::Watch,
            Mode::Policy,
            Mode::Signing,
        ] {
            assert!(!tools(mode).to_string().contains(name));
        }
    }
}

#[test]
fn cycle_only_exposes_one_source_and_consumes_a_failed_attempt() {
    for (mode, source, family, other) in [
        (
            Mode::DefaultCycle,
            Source::DefaultFile,
            "default",
            "signing",
        ),
        (Mode::SigningCycle, Source::Selected, "signing", "default"),
    ] {
        let name = format!("observe_{family}_lock_cycle");
        let list = tools(mode);
        assert_eq!(list["tools"].as_array().unwrap().len(), 1);
        assert_eq!(list["tools"][0]["name"], name);
        assert_eq!(
            mode.file_observer(),
            Some((name.as_str(), Purpose::Cycle, source))
        );
        assert_eq!(
            crate::command(&["mcp".into(), format!("--{family}-cycle").into()]),
            Ok(crate::Command::Mcp(mode))
        );
        for limit in [10, 600] {
            assert_eq!(
                crate::command(&[
                    format!("observe-{family}-cycle").into(),
                    limit.to_string().into()
                ]),
                Ok(crate::Command::WatchFile(
                    limit,
                    Purpose::Cycle,
                    source,
                    false
                ))
            );
        }
        let mut observer = Observer {
            mode,
            signing: Some(SigningProbe(None)),
            ..Observer::default()
        };
        for params in [
            json!({"name":format!("observe_{other}_lock_cycle"),"arguments":{"seconds":10}}),
            json!({"name":name,"arguments":{"seconds":10,"path":"PRIVATE"}}),
            json!({"name":name,"arguments":{"seconds":301}}),
        ] {
            let err = observer
                .call(&json!(1), &params, &mut || panic!(), &mut || panic!())
                .unwrap();
            assert_eq!(err["isError"], true);
            assert!(!observer.watch_used && !err.to_string().contains("PRIVATE"));
        }
        let valid = json!({"name":name,"arguments":{"seconds":10}});
        let row = observer
            .call(&json!(2), &valid, &mut || None, &mut || panic!())
            .unwrap();
        assert_eq!(row["isError"], true);
        assert_eq!(row["structuredContent"]["event"], "interrupted");
        assert_eq!(row["structuredContent"]["resumeAllowed"], false);
        assert!(observer.watch_used);
        assert_eq!(
            observer
                .call(&json!(3), &valid, &mut || panic!(), &mut || panic!())
                .unwrap()["isError"],
            true
        );
    }
}

#[test]
fn joint_recheck_is_opt_in_and_keeps_the_original_scope() {
    for (mode, cli) in [
        (Mode::DefaultCycle, "observe-default-cycle"),
        (Mode::SigningCycle, "observe-signing-cycle"),
        (Mode::DefaultReview, "wait-default-review"),
        (Mode::SigningReview, "wait-signing-review"),
    ] {
        let (name, purpose, source) = mode.file_observer().unwrap();
        let props = &tools(mode)["tools"][0]["inputSchema"]["properties"];
        assert_eq!(props["recheck"]["type"], "boolean");
        for n in [20, 300, 600] {
            assert_eq!(
                crate::command(&[cli.into(), n.to_string().into(), "--recheck".into()]),
                Ok(crate::Command::WatchFile(n, purpose, source, true))
            );
        }
        let mut observer = Observer {
            mode,
            signing: Some(SigningProbe(None)),
            ..Observer::default()
        };
        for args in [
            json!({"seconds":19,"recheck":true}),
            json!({"seconds":301,"recheck":true}),
            json!({"seconds":20,"recheck":1}),
            json!({"seconds":20,"recheck":true,"path":"PRIVATE"}),
        ] {
            let err = observer
                .call(
                    &json!(1),
                    &json!({"name":name,"arguments":args}),
                    &mut || panic!(),
                    &mut || panic!(),
                )
                .unwrap();
            assert_eq!(err["isError"], true);
            assert!(!observer.watch_used);
        }
        let params = json!({"name":name,"arguments":{"seconds":20,"recheck":true}});
        let err = observer
            .call(&json!(2), &params, &mut || None, &mut || panic!())
            .unwrap();
        assert!(observer.watch_used);
        assert_eq!(err["isError"], true);
        assert_eq!(err["structuredContent"]["recheckSeconds"], 15);
        assert!(err["structuredContent"]["recheckStartedMs"].is_null());
        assert_eq!(err["structuredContent"]["event"], "interrupted");
        assert_eq!(
            observer
                .call(&json!(3), &params, &mut || panic!(), &mut || panic!())
                .unwrap()["isError"],
            true
        );
    }
    let extra = json!({"arguments":{"seconds":20,"recheck":true}});
    assert_eq!(file_limit(&extra, Purpose::FirstLock), None);
    for cmd in [
        "watch-screen",
        "watch-signing",
        "watch-default",
        "wait-clear",
        "wait-signing",
        "observe-signing",
    ] {
        assert!(crate::command(&[cmd.into(), "20".into(), "--recheck".into()]).is_err());
    }
}
