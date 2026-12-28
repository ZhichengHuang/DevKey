use super::super::super::tests::SERIAL;
use super::super::tests::{Fake, ID, OLD, target};
use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
};

const ACCOUNT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TAG: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const TOKEN: &str = "fixture-only-no-cloud-access";
const DEPLOY: &str = "11111111-1111-4111-8111-111111111111";
const NEXT: &str = "22222222-2222-4222-8222-222222222222";
const V1: &str = "33333333-3333-4333-8333-333333333333";
const V2: &str = "44444444-4444-4444-8444-444444444444";
fn config() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]}},
    "targets":{"cloudflare":{"demo-worker":{"ALIAS":"KEY_NAME"}}}})
}
fn args(action: &str) -> [String; 10] {
    [
        action,
        "dev",
        "demo-worker",
        ACCOUNT,
        TAG,
        "ALIAS",
        "KEY_NAME",
        target().account,
        target().vault_id,
        ID,
    ]
    .map(str::to_owned)
}

#[derive(Default, Debug)]
struct Calls {
    reads: usize,
    writes: usize,
}
fn respond(mut stream: TcpStream, mode: &str, present: bool, calls: &mut Calls) {
    // Darwin can inherit O_NONBLOCK from the listening socket. read_line
    // needs blocking I/O with a bounded timeout on both platforms.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut input = BufReader::new(&stream);
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    let mut headers = String::new();
    loop {
        let mut row = String::new();
        assert!(input.read_line(&mut row).unwrap() > 0);
        if row == "\r\n" {
            break;
        }
        headers.push_str(&row.to_ascii_lowercase());
    }
    assert!(headers.contains(&format!("authorization: bearer {TOKEN}\r\n")));
    assert!(!headers.contains(&OLD.to_ascii_lowercase()) && !line.contains(TOKEN));
    let mut status = "200 OK";
    let mut extra = "";
    let mut success = true;
    let path = line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .strip_prefix(&format!("/client/v4/accounts/{ACCOUNT}/workers/"))
        .unwrap();
    let result = if line.starts_with("PUT ") {
        assert_eq!(path, "scripts/demo-worker/secrets");
        assert_eq!((calls.reads, calls.writes), (10, 0));
        assert!(headers.contains("content-type: application/json"));
        let n: usize = headers
            .lines()
            .find_map(|h| h.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        assert!(n < 2048);
        let mut data = vec![0; n];
        input.read_exact(&mut data).unwrap();
        assert!(
            draft::unique_json(&data).unwrap()
                == json!({"name":"ALIAS","type":"secret_text","text":OLD})
        );
        calls.writes += 1;
        match mode {
            "lost" => return,
            "denied" => status = "403 Forbidden",
            "put-redirect" => {
                status = "307 Temporary Redirect";
                extra = "Location: /unexpected\r\n";
            }
            "rejected" => success = false,
            _ => (),
        }
        json!({"name":if mode=="wrong-ack"{"WRONG"}else{"ALIAS"},"type":"secret_text"})
    } else {
        assert!(line.starts_with("GET "));
        let stage = calls.reads / 5;
        let after = stage == 2 && mode != "stale";
        let changed = after || (stage == 1 && mode == "drift");
        let version = if changed { V2 } else { V1 };
        let number = if changed {
            if mode == "jump" { 9 } else { 8 }
        } else {
            7
        };
        let binding = json!({"name":"ALIAS","type":"secret_text"});
        let mut secrets = vec![];
        if present || (after && mode != "lost-binding") {
            secrets.push(binding.clone());
        }
        if mode == "duplicate" {
            secrets.push(binding.clone());
        }
        let step = calls.reads % 5;
        calls.reads += 1;
        match step {
            0 => {
                assert_eq!(path, "services/demo-worker");
                match mode {
                    "missing" => status = "404 Not Found",
                    "redirect" => {
                        status = "302 Found";
                        extra = "Location: /unexpected\r\n";
                    }
                    "after-missing" if after => status = "404 Not Found",
                    _ => (),
                }
                json!({"id":if mode=="other"{"wrong"}else{"demo-worker"},
                    "default_environment":{"script":{"tag":if mode=="tag" || (mode=="retag"&&stage==1){ACCOUNT}else{TAG}}}})
            }
            1 => {
                assert_eq!(path, "scripts/demo-worker/deployments");
                let mut versions = vec![
                    json!({"version_id":version,"percentage":if mode=="partial"{99}else{100}}),
                ];
                if mode == "split" {
                    versions.push(json!({"version_id":V2,"percentage":0}));
                }
                let mut rows = vec![
                    json!({"id":if changed{NEXT}else{DEPLOY},"strategy":"percentage","versions":versions}),
                ];
                if changed && mode != "history" {
                    rows.push(json!({"id":DEPLOY}));
                }
                json!({"deployments":rows})
            }
            2 => {
                assert_eq!(path, "scripts/demo-worker/versions");
                json!({"items":[{"id":if mode=="draft"{V2}else{version},"number":number}]})
            }
            3 => {
                assert_eq!(path, format!("scripts/demo-worker/versions/{version}"));
                let mut bindings = secrets.clone();
                if mode == "collision" {
                    bindings.push(json!({"name":"ALIAS","type":"plain_text"}));
                }
                if mode == "case" {
                    bindings.push(json!({"name":"Alias","type":"kv_namespace"}));
                }
                if mode == "extra" && after {
                    bindings.push(json!({"name":"NEW","type":"d1"}));
                }
                if mode == "incomplete" {
                    bindings.push(json!({"name":"KEY","type":"secret_text"}));
                }
                json!({"id":version,"number":number,"resources":{"bindings":bindings}})
            }
            _ => {
                assert_eq!(path, "scripts/demo-worker/secrets");
                json!(secrets)
            }
        }
    };
    let mut reply = json!({"success":success,"errors":[],"result":result});
    if mode == "page" && path.ends_with("/secrets") {
        reply["result_info"] = json!({"page":1,"count":0,"total_count":200});
    }
    let body = if mode == "duplicate-json" {
        r#"{"success":true,"success":false}"#.to_owned()
    } else {
        reply.to_string()
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{extra}Content-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

fn attempt(action: &str, present: bool, mode: &'static str) -> (Result<Value>, Calls, usize) {
    let mut cfg = config();
    // Exercise the complete loopback transaction with and without a local pin.
    if present {
        cfg["devkeyWorkerIdentities"] = json!({"demo-worker":destination::worker_identity::digest("demo-worker",ACCOUNT,TAG).unwrap()});
    }
    let values = args(action);
    let req = Request::new(&cfg, &values).unwrap();
    let ((res, reads), calls) = with_server(&req, present, mode, |worker| {
        let op = Fake {
            mode: if matches!(mode, "user" | "version") {
                mode
            } else {
                ""
            },
            ..Default::default()
        };
        let mut prompts = 0;
        let mut checks = 0;
        let res = execute(
            worker,
            &op,
            batch::Tracking::Unrecorded,
            || {
                checks += 1;
                mode != "config" || checks < 5
            },
            |msg| {
                assert_ne!(action, "check");
                assert!(
                    !msg.contains(TOKEN)
                        && !msg.contains(OLD)
                        && msg.contains(ACCOUNT)
                        && msg.contains(TAG)
                        && msg.contains("demo-worker")
                        && msg.contains("ALIAS")
                );
                prompts += 1;
                let answer = match prompts {
                    1 if mode == "cancel-read" => String::new(),
                    1 => "REVIEW dddddd 7".into(),
                    2 if mode == "cancel-publish" => "CREATE demo-worker ALIAS".into(),
                    2 => {
                        assert!(msg.contains("immediately publish") && msg.contains(V1));
                        format!(
                            "PUBLISH {} demo-worker ALIAS bbbbbbbb",
                            action.to_ascii_uppercase()
                        )
                    }
                    _ => panic!("unexpected prompt"),
                };
                Ok(Zeroizing::new(answer.into_bytes()))
            },
        );
        assert_eq!(op.edits.get(), 0);
        (res, op.reads.get())
    });
    (res, calls, reads)
}

fn with_server<T>(
    req: &Request,
    present: bool,
    mode: &'static str,
    check: impl FnOnce(&Worker) -> T,
) -> (T, Calls) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut worker = Worker::new(req, Zeroizing::new(TOKEN.as_bytes().to_vec()));
    worker.server = Some(listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel::<()>();
    let server = thread::spawn(move || {
        let mut calls = Calls::default();
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Exercise Darwin-style inheritance even on Linux.
                    #[cfg(target_os = "linux")]
                    stream.set_nonblocking(true).unwrap();
                    respond(stream, mode, present, &mut calls)
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if !matches!(
                        rx.recv_timeout(Duration::from_millis(1)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
                Err(e) => panic!("{e}"),
            }
        }
        calls
    });
    let result = check(&worker);
    drop(tx);
    (result, server.join().unwrap())
}

#[test]
fn worker_sync_pins_mapping_and_cloud_identity() {
    let mut cfg = config();
    for (i, v) in [
        (0, "put"),
        (2, "demo-worker/other"),
        (3, "0"),
        (3, "00000000000000000000000000000000"),
        (4, ACCOUNT),
        (5, "alias"),
        (6, "ALIAS"),
        (7, "bad"),
        (8, "bad"),
        (9, "bad"),
    ] {
        let mut a = args("check");
        a[i] = v.to_owned();
        assert!(Request::new(&cfg, &a).is_err());
    }
    cfg["targets"]["cloudflare"]["demo-worker"]["ALIAS"] =
        json!("op://Demo Vault/Test Provider/demo-dev/KEY_NAME");
    assert!(Request::new(&cfg, &args("check")).is_ok());
    cfg["backend"] = json!("bitwarden");
    assert!(Request::new(&cfg, &args("check")).is_err());
}

#[test]
fn worker_sync_checks_then_publishes_only_one_reviewed_binding() {
    let _lease = SERIAL.lock().unwrap();
    for present in [true, false] {
        let (result, calls, reads) = attempt("check", present, "");
        let result = result.unwrap();
        assert_eq!(result["exists"], present);
        assert_eq!(result["valuesRead"], false);
        assert_eq!((calls.reads, calls.writes, reads), (5, 0, 0));
        let (result, calls, reads) =
            attempt(if present { "replace" } else { "create" }, present, "");
        let result = result.unwrap();
        assert_eq!((calls.reads, calls.writes, reads), (15, 1, 2));
        assert_eq!(result["metadataConfirmed"], true);
        assert_eq!(result["valuesVerified"], false);
        assert_eq!(result["previouslyPresent"], present);
        assert!(
            ![TOKEN, ACCOUNT, OLD, TAG, ID, "ALIAS", "demo-worker"]
                .iter()
                .any(|v| result.to_string().contains(v))
        );
    }
}

#[test]
fn worker_sync_refuses_missing_worker_split_draft_collisions_and_state_changes() {
    let _lease = SERIAL.lock().unwrap();
    for mode in [
        "missing",
        "redirect",
        "duplicate-json",
        "other",
        "tag",
        "split",
        "partial",
        "draft",
        "case",
        "collision",
        "incomplete",
        "page",
        "drift",
        "retag",
        "version",
        "user",
        "config",
        "cancel-read",
        "cancel-publish",
    ] {
        let (res, calls, reads) = attempt("create", false, mode);
        assert_eq!(res.unwrap_err().to_string(), BEFORE, "{mode}");
        assert_eq!(calls.writes, 0, "{mode}");
        if matches!(
            mode,
            "missing" | "redirect" | "duplicate-json" | "other" | "tag"
        ) {
            assert_eq!(calls.reads, 1);
        }
        assert_eq!(
            reads,
            match mode {
                "drift" | "retag" | "config" => 2,
                "user" | "version" | "cancel-publish" => 1,
                _ => 0,
            },
            "{mode}"
        );
    }
    for (action, present, mode) in [
        ("create", true, ""),
        ("replace", false, ""),
        ("replace", true, "duplicate"),
    ] {
        let (res, calls, reads) = attempt(action, present, mode);
        assert_eq!(res.unwrap_err().to_string(), BEFORE);
        assert_eq!((calls.writes, reads), (0, 0));
    }
}

#[test]
fn worker_sync_never_retries_uncertain_publication() {
    let _lease = SERIAL.lock().unwrap();
    for mode in [
        "lost",
        "denied",
        "put-redirect",
        "rejected",
        "wrong-ack",
        "after-missing",
        "stale",
        "history",
        "jump",
        "extra",
        "lost-binding",
    ] {
        let (res, calls, reads) = attempt("create", false, mode);
        assert_eq!(res.unwrap_err().to_string(), AFTER, "{mode}");
        assert_eq!((calls.writes, reads), (1, 2), "{mode}");
    }
}

#[test]
fn worker_sync_test_client_requires_an_explicit_loopback_server() {
    let cfg = config();
    let values = args("check");
    let req = Request::new(&cfg, &values).unwrap();
    let mut worker = Worker::new(&req, Zeroizing::new(TOKEN.as_bytes().to_vec()));
    for server in [None, Some("192.0.2.1:443".parse().unwrap())] {
        worker.server = server;
        assert_eq!(worker.call(Call::Service).unwrap_err().to_string(), BEFORE);
        assert_eq!(worker.call(Call::Put(OLD)).unwrap_err().to_string(), BEFORE);
    }
}

#[test]
fn sync_run_worker_metadata_review_detects_deployment_drift_and_refuses_retagging() {
    let _lease = SERIAL.lock().unwrap();
    let cfg = config();
    let values = args("replace");
    let req = Request::new(&cfg, &values).unwrap();
    for mode in ["stable", "drift", "retag"] {
        let ((first, next), calls) = with_server(&req, true, mode, |worker| {
            (batch::observe(worker).unwrap(), batch::observe(worker))
        });
        assert_eq!(calls.writes, 0);
        if mode == "retag" {
            assert!(next.is_none());
            assert_eq!(calls.reads, 6);
        } else {
            assert_eq!(first == next.unwrap(), mode == "stable");
            assert_eq!(calls.reads, 10);
        }
    }
}

#[test]
fn sync_run_worker_create_then_replace_preserves_preceding_binding() {
    use super::super::sync::Destination;
    let mut cfg = config();
    cfg["targets"]["cloudflare"]["demo-worker"]["OTHER"] = json!("KEY_NAME");
    let create = args("create");
    let mut replace = args("replace");
    replace[5] = "OTHER".into();
    let first = Request::new(&cfg, &create).unwrap();
    let second = Request::new(&cfg, &replace).unwrap();
    let a = Worker::new(&first, Zeroizing::new(TOKEN.as_bytes().to_vec()));
    let b = Worker::new(&second, Zeroizing::new(TOKEN.as_bytes().to_vec()));
    let start = State {
        deployment: DEPLOY.parse().unwrap(),
        previous: None,
        version: V1.parse().unwrap(),
        number: 3,
        bindings: BTreeMap::from([("OTHER".into(), "secret_text".into())]),
    };
    let mut next = State {
        deployment: NEXT.parse().unwrap(),
        previous: Some(start.deployment),
        version: V2.parse().unwrap(),
        number: 4,
        bindings: start.bindings.clone(),
    };
    next.bindings.insert("ALIAS".into(), "secret_text".into());
    assert!(!a.exists(&start) && b.exists(&start) && a.confirmed(&start, &next));
    assert_eq!(a.fingerprint(&next).unwrap(), b.fingerprint(&next).unwrap());
    let mut last = State {
        deployment: uuid::Uuid::new_v4(),
        previous: Some(next.deployment),
        version: uuid::Uuid::new_v4(),
        number: 5,
        bindings: next.bindings.clone(),
    };
    assert!(b.confirmed(&next, &last));
    assert_ne!(a.fingerprint(&next).unwrap(), a.fingerprint(&last).unwrap());
    last.previous = Some(start.deployment);
    assert!(!b.confirmed(&next, &last));
    last.previous = Some(next.deployment);
    last.bindings.remove("ALIAS");
    assert!(!b.confirmed(&next, &last));
}

#[test]
fn worker_sync_rejects_other_environments_before_accessing_any_client() {
    let mut cfg = config();
    cfg["devkeyWorkerEnvironments"] = json!({"demo-worker":"prod"});
    for action in ["check", "create", "replace"] {
        let mut a = args(action);
        assert!(Request::new(&cfg, &a).is_err());
        a[1] = "prod".into();
        assert!(Request::new(&cfg, &a).is_ok());
    }
}

#[test]
fn worker_sync_checks_pinned_account_and_tag_before_client_or_receipt() {
    let mut cfg = config();
    let id = destination::worker_identity::digest("demo-worker", ACCOUNT, TAG).unwrap();
    cfg["devkeyWorkerIdentities"] = json!({"demo-worker":id});
    for action in ["check", "create", "replace"] {
        let good = args(action);
        assert!(Request::new(&cfg, &good).is_ok());
        let recorded = |a: &[String]| {
            let mut input = vec!["--record".to_owned()];
            input.extend_from_slice(a);
            batch::Tracking::parse(&cfg, "cloudflare", &input).is_ok()
        };
        assert_eq!(recorded(&good), action != "check");
        for index in [3, 4] {
            let mut bad = good.clone();
            bad[index] = "c".repeat(32);
            let err = Request::new(&cfg, &bad).err().unwrap();
            assert_eq!(err.to_string(), BEFORE);
            assert!(!recorded(&bad));
        }
    }
    cfg["devkeyWorkerIdentities"]["demo-worker"] =
        json!(destination::worker_identity::digest("other", ACCOUNT, TAG).unwrap());
    assert!(Request::new(&cfg, &args("check")).is_err());
}
