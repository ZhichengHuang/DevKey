use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_gateway::{Error, Gateway, MAX_TOKEN, Pool};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
const NOW: u64 = 1_700_000_050_000;
fn policy(key: &str) -> Value {
    json!([{"key":key,"gidPrefix":"cg-","maxSeconds":900,"providers":["openai","example"],
        "environments":["demo"],"audience":"https://gateway.example","origin":"test"}])
}
fn bytes(value: Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}
fn claims() -> Value {
    json!({"v":1,"gid":"cg-fixture000123","env":"demo","exp":1700000900,"p":["openai","anthropic"],
        "aud":["https://gateway.example","another"],"iat":1700000000,"kid":"untrusted"})
}
fn fixture() -> (&'static str, &'static str) {
    include_str!("shipkey.fixture")
        .trim_end()
        .split_once('\n')
        .unwrap()
}
fn sign(key: &SigningKey, value: Value) -> String {
    let signed = format!("sk1.{}", B64.encode(bytes(value)));
    let sig = key.sign(signed.as_bytes());
    format!("{signed}.{}", B64.encode(sig.to_bytes()))
}
fn public(key: &SigningKey) -> String {
    B64.encode(key.verifying_key().to_bytes())
}
fn store() -> Vec<u8> {
    bytes(json!({"at":NOW,"revoked":[]}))
}
#[test]
fn shipkey_issuer_fixture_and_provider_intersection() {
    let (key, token) = fixture();
    let g = Gateway::from_policy(&bytes(policy(key))).unwrap();
    let call = |t: &str, e: &str, p: &str| g.authorize(t, e, p, Some(&store()), NOW);
    assert_eq!(call(token, "demo", "openai"), Ok(Pool::Test));
    for (env, p) in [
        ("other", "openai"),
        ("demo", "anthropic"),
        ("demo", "example"),
        ("demo", "OpenAI"),
    ] {
        assert_eq!(call(token, env, p), Err(Error::Denied));
    }
    let mut tampered = token.to_string();
    tampered.replace_range(7..8, if &token[7..8] == "a" { "b" } else { "a" });
    for bad in [
        &tampered[..],
        &format!("{token}."),
        &token[1..],
        "sk1..",
        "",
        &"X".repeat(MAX_TOKEN + 1),
    ] {
        assert_eq!(call(bad, "demo", "openai"), Err(Error::Denied));
    }
}
#[test]
fn rotation_uses_signing_key_rule_and_never_token_kid_or_origin() {
    let key = SigningKey::from_bytes(&[19; 32]);
    let (other, old) = fixture();
    let mut rules = policy(other);
    rules[0]["origin"] = json!("prod");
    rules
        .as_array_mut()
        .unwrap()
        .push(policy(&public(&key))[0].clone());
    let g = Gateway::from_policy(&bytes(rules)).unwrap();
    let call = |t: &str| g.authorize(t, "demo", "openai", Some(&store()), NOW);
    assert_eq!(call(old), Ok(Pool::Prod));
    assert_eq!(call(&sign(&key, claims())), Ok(Pool::Test));
    assert_eq!(
        call(&sign(&SigningKey::from_bytes(&[22; 32]), claims())),
        Err(Error::Denied)
    );
    for (field, value) in [
        ("origin", json!("prod")),
        ("env", json!("other")),
        ("aud", json!("other")),
        ("iat", json!(1_700_000_051)),
        ("iat", json!(1_699_999_999)),
        ("exp", json!(1_700_000_050)),
        ("exp", json!(u64::MAX)),
        ("gid", json!("pg-something")),
        ("v", json!(2)),
        ("p", json!(["example"])),
    ] {
        let mut c = claims();
        c[field] = value;
        assert_eq!(call(&sign(&key, c)), Err(Error::Denied), "{field}");
    }
}
#[test]
fn missing_future_malformed_or_stale_revocations_block_access() {
    let (key, t) = fixture();
    let g = Gateway::from_policy(&bytes(policy(key))).unwrap();
    let call = |s: Option<&[u8]>| g.authorize(t, "demo", "openai", s, NOW);
    assert_eq!(call(None), Err(Error::RevocationsUnavailable));
    for bad in [
        json!({}),
        json!({"at":NOW,"revoked":[42]}),
        json!({"at":NOW+1,"revoked":[]}),
        json!({"at":NOW-120001,"revoked":[]}),
        json!({"at":NOW,"revoked":[],"typo":[]}),
    ] {
        assert_eq!(call(Some(&bytes(bad))), Err(Error::RevocationsUnavailable));
    }
    for blocked in [
        json!({"at":NOW,"revoked":["cg-fixture000123"]}),
        json!({"at":NOW,"revoked":[],"environments":["demo"]}),
    ] {
        assert_eq!(call(Some(&bytes(blocked))), Err(Error::Denied));
    }
    assert_eq!(
        call(Some(&bytes(
            json!({"at":NOW-120000,"revoked":["cg-other"]})
        ))),
        Ok(Pool::Test)
    );
}
#[test]
fn rejects_weak_duplicate_or_misconfigured_trust() {
    let (key, _) = fixture();
    for (field, value) in [
        ("key", json!(B64.encode([0; 32]))),
        ("key", json!("invalid")),
        ("maxSecond", json!(90)),
        ("maxSeconds", json!(0)),
        ("origin", json!("unknown")),
        ("providers", json!([])),
        ("environments", json!(["*"])),
        ("audience", json!("")),
    ] {
        let mut p = policy(key);
        p[0][field] = value;
        assert!(matches!(
            Gateway::from_policy(&bytes(p)),
            Err(Error::Configuration)
        ));
    }
    let mut p = policy(key);
    let duplicate = p[0].clone();
    p.as_array_mut().unwrap().push(duplicate);
    assert!(Gateway::from_policy(&bytes(p)).is_err());
}
#[test]
fn cli_reads_secret_from_pipe_and_rechecks_store_on_each_invocation() {
    let tmp = tempfile::tempdir().unwrap();
    let key = SigningKey::from_bytes(&[33; 32]);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut c = claims();
    c["iat"] = json!(now);
    c["exp"] = json!(now + 300);
    let token = sign(&key, c);
    let path = tmp.path().join("store");
    fs::write(tmp.path().join("rules"), bytes(policy(&public(&key)))).unwrap();
    let check = || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_devkey-grant-check"))
            .current_dir(tmp.path())
            .args(["rules", "store", "demo", "openai"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{token}").unwrap();
        let out = child.wait_with_output().unwrap();
        if out.status.success() {
            assert_eq!(out.stdout, b"allowed test\n");
            assert!(out.stderr.is_empty());
        } else {
            assert!(out.stdout.is_empty());
            assert_eq!(out.stderr, b"denied\n");
        }
        out.status.success()
    };
    assert!(!check());
    fs::write(&path, bytes(json!({"at":now*1000,"revoked":[]}))).unwrap();
    assert!(check());
    fs::write(
        path,
        bytes(json!({"at":now*1000,"revoked":["cg-fixture000123"]})),
    )
    .unwrap();
    assert!(!check());
}

#[test]
fn live_revocations_require_explicit_positive_confirmation() {
    let (key, t) = fixture();
    let g = Gateway::from_policy(&bytes(policy(key))).unwrap();
    let verify = |v| {
        g.authorize_live(t, "demo", "openai", NOW, |gid| {
            assert_eq!(gid, "cg-fixture000123");
            v
        })
    };
    assert_eq!(verify(None), Err(Error::RevocationsUnavailable));
    assert_eq!(verify(Some(false)), Err(Error::Denied));
    assert_eq!(verify(Some(true)), Ok(Pool::Test));
    assert!(
        g.authorize_live(t, "demo", "other", NOW, |_| panic!(
            "invalid grant reached store"
        ))
        .is_err()
    );
}

#[test]
fn online_cli_never_sends_bearer_or_reuses_a_receipt() {
    use devkey_gateway::status::{Challenge, PATH, token_hash};
    use std::{
        io::{BufRead, BufReader, Read},
        net::TcpListener,
        time::Duration,
    };
    let tmp = tempfile::tempdir().unwrap();
    let k = SigningKey::from_bytes(&[55; 32]);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut c = claims();
    c["iat"] = json!(now);
    c["exp"] = json!(now + 300);
    let token = sign(&k, c);
    fs::write(tmp.path().join("rules"), bytes(policy(&public(&k)))).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    listener.set_nonblocking(true).unwrap();
    let mut old = String::new();
    let mut seen = std::collections::HashSet::new();
    for outcome in [
        "valid",
        "replay",
        "denied",
        "redirect",
        "oversize",
        "malformed",
        "unavailable",
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_devkey-grant-check"))
            .current_dir(tmp.path())
            .args(["--online", "rules", &addr, "demo", "openai"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "{token}").unwrap();
        let (mut conn, _) = (0..500)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                listener.accept().ok()
            })
            .expect("online check never connected");
        conn.set_nonblocking(false).unwrap();
        conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reader = BufReader::new(&conn);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut headers).unwrap() > 0 && headers.len() < 8192);
        }
        assert!(headers.starts_with(&format!("POST {PATH} HTTP/1.1\r\n")));
        assert!(!headers.contains(&token));
        let len = headers
            .to_lowercase()
            .lines()
            .find_map(|l| {
                l.strip_prefix("content-length: ")
                    .map(|s| s.parse::<usize>().unwrap())
            })
            .unwrap();
        assert!(len <= 1024);
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        let q: Challenge = serde_json::from_slice(&body).unwrap();
        assert!(seen.insert(body));
        let proof = q.answer(&k, |hash| {
            assert_eq!(*hash, token_hash(&token));
            outcome != "denied"
        });
        let good = serde_json::to_string(&proof).unwrap();
        let (code, data) = match outcome {
            "valid" => {
                old = good.clone();
                ("200 OK", good)
            }
            "replay" => ("200 OK", old.clone()),
            "denied" => ("200 OK", good),
            "oversize" => ("200 OK", good + &" ".repeat(513)),
            "malformed" => ("200 OK", "{}".into()),
            "redirect" => ("307 Temporary Redirect\r\nLocation: /untrusted", good),
            _ => ("503 Unavailable", good),
        };
        write!(conn,"HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
        drop(conn);
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), outcome == "valid", "{outcome}");
        if out.status.success() {
            assert_eq!(out.stdout, b"allowed test\n");
            assert!(out.stderr.is_empty());
        } else {
            assert_eq!(out.stderr, b"denied\n");
            assert!(out.stdout.is_empty());
        }
        assert!(listener.accept().is_err());
    }
}

mod requests {
    use super::*;
    use devkey_gateway::{Request, RequestGateway};

    fn request_policy() -> (Value, SigningKey, SigningKey) {
        let trusted = SigningKey::from_bytes(&[91; 32]);
        let limited = SigningKey::from_bytes(&[92; 32]);
        let mut issuer = policy(&public(&trusted))[0].clone();
        issuer["providers"] = json!(["openai", "openai-media"]);
        let value = json!({"issuers":[issuer,policy(&public(&limited))[0]],"routes":[{
            "provider":"openai",
            "allow":[{"methods":["POST","GET"],"path":"/v1/"}],
            "deny":[{"origins":["test"],"unless":"openai-media","path":"/v1/images"},
                    {"path":"/v1/images/admin"}]
        }]});
        (value, trusted, limited)
    }

    fn request() -> Request<'static> {
        Request {
            environment: "demo",
            provider: "openai",
            method: "POST",
            path: "/v1/images/generations",
        }
    }

    #[test]
    fn route_exceptions_require_the_matching_issuer_and_never_override_revocation() {
        let (policy, trusted, limited) = request_policy();
        let g = RequestGateway::from_policy(&bytes(policy.clone())).unwrap();
        assert!(Gateway::from_policy(&bytes(policy)).is_err());
        let req = request();
        let mut grant = claims();
        grant["p"] = json!(["openai", "openai-media"]);
        let token = sign(&trusted, grant.clone());
        assert_eq!(
            g.authorize(&token, req, Some(&store()), NOW),
            Ok(Pool::Test)
        );
        for denied in [sign(&limited, grant.clone()), sign(&trusted, claims())] {
            assert_eq!(
                g.authorize_live(&denied, req, NOW, |_| panic!("no store read")),
                Err(Error::Denied)
            );
        }
        grant["p"] = json!(["openai-media"]);
        assert_eq!(
            g.authorize(&sign(&trusted, grant), req, Some(&store()), NOW),
            Err(Error::Denied)
        );
        for other in [
            Request {
                path: "/v1/IMAGES/admin",
                ..req
            },
            Request {
                provider: "openai-media",
                ..req
            },
            Request {
                method: "DELETE",
                ..req
            },
            Request {
                environment: "prod",
                ..req
            },
        ] {
            assert_eq!(
                g.authorize(&token, other, Some(&store()), NOW),
                Err(Error::Denied)
            );
        }
        let revoked = bytes(json!({"at":NOW,"revoked":["cg-fixture000123"]}));
        assert_eq!(
            g.authorize(&token, req, Some(&revoked), NOW),
            Err(Error::Denied)
        );
        assert_eq!(
            g.authorize(&token, req, None, NOW),
            Err(Error::RevocationsUnavailable)
        );
        assert_eq!(
            g.authorize_live(&token, req, NOW, |_| None),
            Err(Error::RevocationsUnavailable)
        );
        assert_eq!(
            g.authorize_live(&token, req, NOW, |_| Some(false)),
            Err(Error::Denied)
        );
        assert_eq!(
            g.authorize_live(&token, req, NOW, |id| Some(id == "cg-fixture000123")),
            Ok(Pool::Test)
        );
    }

    #[test]
    fn malformed_configuration_and_ambiguous_request_paths_are_refused() {
        let (policy, key, _) = request_policy();
        for (field, value) in [
            ("path", json!("//host")),
            ("path", json!("/v1/../x")),
            ("methods", Value::Null),
            ("methods", json!([])),
            ("methods", json!(["PUT", "TRACE"])),
            ("origins", json!([])),
            ("origins", json!(["unknown"])),
            ("origins", Value::Null),
            ("unless", Value::Null),
            ("unless", json!("openai")),
            ("unless", json!("unknown-scope")),
            ("typo", json!(1)),
        ] {
            let mut invalid = policy.clone();
            invalid["routes"][0]["deny"][0][field] = value;
            assert!(
                RequestGateway::from_policy(&bytes(invalid)).is_err(),
                "{field}"
            );
        }
        for routes in [json!([]), json!([policy["routes"][0], policy["routes"][0]])] {
            let mut bad = policy.clone();
            bad["routes"] = routes;
            assert!(RequestGateway::from_policy(&bytes(bad)).is_err());
        }
        let g = RequestGateway::from_policy(&bytes(policy)).unwrap();
        let token = sign(&key, claims());
        for path in [
            "/v1/%69mages",
            "/v1//images",
            "/v1/models#frag",
            "/v1/models?k=x",
            "/v1/./images",
            "/v1/models;param",
            "/v1/..",
            "/v1/\\images",
            "/v1/images",
            "/v1/ImAgEsOther",
            "/V1/models",
        ] {
            assert_eq!(
                g.authorize(&token, Request { path, ..request() }, Some(&store()), NOW),
                Err(Error::Denied),
                "{path}"
            );
        }
    }
    fn exercise_cli(binary: &std::path::Path) {
        let (policy, key, _) = request_policy();
        let home = tempfile::tempdir().unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        fs::write(home.path().join("rules"), bytes(policy)).unwrap();
        let store = home.path().join("store");
        fs::write(&store, bytes(json!({"at":now,"revoked":[]}))).unwrap();
        let mut grant = claims();
        grant["iat"] = json!(now / 1000);
        grant["exp"] = json!(now / 1000 + 90);
        let normal = sign(&key, grant.clone());
        grant["p"] = json!(["openai", "openai-media"]);
        let scoped = sign(&key, grant);
        let run = |token: &str, path: Option<&str>, ok: bool| {
            let mut cmd = Command::new(binary);
            if path.is_some() {
                cmd.arg("--request");
            }
            cmd.args(["rules", "store", "demo", "openai"]);
            if let Some(p) = path {
                cmd.args(["POST", p]);
            }
            let mut child = cmd
                .current_dir(home.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(token.as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert_eq!(output.status.success(), ok);
            if ok {
                assert_eq!(output.stdout, b"allowed test\n");
                assert!(output.stderr.is_empty());
            } else {
                assert_eq!(output.stderr, b"denied\n");
                assert!(output.stdout.is_empty());
            }
        };
        let media = Some("/v1/images/generations");
        run(&normal, media, false);
        run(&scoped, media, true);
        run(&scoped, Some("/v1/images/admin"), false);
        run(&scoped, None, false);
        fs::write(
            store,
            bytes(json!({"at":now,"revoked":["cg-fixture000123"]})),
        )
        .unwrap();
        run(&scoped, media, false);
    }

    #[test]
    fn request_cli_checks_scope_and_revocations() {
        exercise_cli(std::path::Path::new(env!(
            "CARGO_BIN_EXE_devkey-grant-check"
        )));
    }

    #[test]
    #[ignore = "requires the trusted, verified CLI artifact from this build"]
    fn archived_request_checker() {
        let path = std::path::PathBuf::from(std::env::var_os("DEVKEY_ARCHIVED_CHECKER").unwrap());
        assert!(path.is_absolute() && path.is_file() && !path.is_symlink());
        exercise_cli(&path);
    }
}
