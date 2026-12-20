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
            .sample(&mut || Some((2, false)))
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
        false,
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
            false,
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
        false,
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
    assert!(!tools(false).to_string().contains(name));
    assert!(tools(true).to_string().contains(name));
    let call = |o: &mut Observer, args: Value| {
        let req = json!({"name":name,"arguments":args});
        o.call(&json!(1), &req, &mut || panic!(), &mut || panic!())
            .unwrap()
    };
    let mut o = Observer::default();
    assert_eq!(call(&mut o, json!({}))["isError"], true);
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
    fs::remove_file(&alias).unwrap();
    symlink(root.join("replacement"), &alias).unwrap();
    assert_eq!(probe.read(), State::Invalid);
    fs::remove_file(&alias).unwrap();
    symlink(root.join("original"), &alias).unwrap();
    assert_eq!(probe.read(), State::Invalid);
    fs::remove_dir_all(root).unwrap();
}
