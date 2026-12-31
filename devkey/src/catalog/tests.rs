use super::*;
use p256::ecdsa::{SigningKey, signature::Signer};
use std::{
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpListener},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const KEY: &str = "mock-secret-for-test-only-12345";
const DATA: &str = r#"{"data":[{"id":"model-alpha","other":"ignore-me"},{"id":"example:beta.1"}],"extra":"ignore-me"}"#;
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(16);
struct Audit;
impl Handler for Audit {
    fn record(&mut self, _: u64, _: &str, event: &str) -> Result<()> {
        assert!(!event.contains(KEY));
        Ok(())
    }
    fn restart(&mut self) -> Result<()> {
        panic!("not a Mac command")
    }
}
type State = Arc<Mutex<Manager<Audit>>>;
fn key(n: u8) -> SigningKey {
    SigningKey::from_slice(&[n; 32]).unwrap()
}
fn service() -> Manager<Audit> {
    let public = |n| B64.encode(key(n).verifying_key().to_encoded_point(false).as_bytes());
    Manager::new(
        Config {
            mac: random(),
            project: "test".into(),
            uid: 501,
            service: "preview".into(),
            reader: public(1),
            approver: public(2),
        },
        Audit,
        false,
    )
    .unwrap()
}
fn sign(s: &Scope, action: &str) -> Phone {
    let sig: Signature = key(2).sign(s.message(action).as_bytes());
    Phone {
        id: s.id.clone(),
        action: action.into(),
        signature: B64.encode(sig.to_der()),
    }
}
fn approved(provider: &str) -> (State, Scope) {
    let mut m = service()
        .with_catalog(
            serde_json::from_str(include_str!("../../macos/model-catalog.example.json")).unwrap(),
        )
        .unwrap();
    let t = now();
    let proposal = m
        .local(
            "agent",
            "provider_request_models",
            json!({"provider":provider,"reason":"check access"}),
            t,
        )
        .unwrap();
    let s: Scope = serde_json::from_value(proposal["scope"].clone()).unwrap();
    for bad in ["once", "session", "issue", "renewable"] {
        assert!(m.phone(sign(&s, bad), t).is_err());
    }
    let mut changed = s.clone();
    changed.resource.push('/');
    assert!(m.phone(sign(&changed, "models"), t).is_err());
    m.phone(sign(&s, "models"), t).unwrap();
    assert!(m.phone(sign(&s, "models"), t).is_err());
    assert!(
        m.local("agent", "mac_perform", json!({"id":s.id,"callId":"x"}), t)
            .is_err()
    );
    (Arc::new(Mutex::new(m)), s)
}

fn endpoint(status: u16, headers: &str, body: &str) -> (SocketAddr, thread::JoinHandle<String>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = server.local_addr().unwrap();
    let reply = format!(
        "HTTP/1.1 {status} Test\r\n{headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let job = thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut request = String::new();
        let mut reader = BufReader::new(&mut stream);
        while reader.read_line(&mut request).unwrap() != 0 && !request.ends_with("\r\n\r\n") {}
        if let Some(n) = request.lines().find_map(|l| {
            l.to_lowercase()
                .strip_prefix("content-length: ")?
                .parse::<usize>()
                .ok()
        }) {
            use std::io::Read;
            let mut body = vec![0; n];
            reader.read_exact(&mut body).unwrap();
            request.push_str(std::str::from_utf8(&body).unwrap());
        }
        let _ = stream.write_all(reply.as_bytes());
        request
    });
    (addr, job)
}
struct Local(SocketAddr);
impl Transport for Local {
    fn credential(&self, account: &str) -> Option<Zeroizing<Vec<u8>>> {
        assert!(matches!(account, "demo:openai" | "demo:anthropic"));
        Some(Zeroizing::new(KEY.as_bytes().to_vec()))
    }
    fn fetch(&self, p: Provider, key: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        http::fetch(p, key, Some(self.0))
    }
}
#[tokio::test]
async fn two_real_http_exchanges_one_per_approval_strip_untrusted_data() {
    for provider in ["openai", "anthropic"] {
        let (m, s) = approved(provider);
        let (addr, server) = endpoint(200, "Content-Type: application/json; charset=utf-8", DATA);
        let run = |session: &str, args: Value| {
            let session = session.to_owned();
            let m = m.clone();
            async move {
                execute(
                    wire::OPERATION,
                    &m,
                    &session,
                    &args,
                    Arc::new(Local(addr)),
                    SLOTS.try_acquire().unwrap(),
                )
                .await
            }
        };
        let args = json!({"id":s.id});
        assert!(run("other", args.clone()).await.is_err());
        assert!(
            run("agent", json!({"id":s.id,"target":"https://other.example"}))
                .await
                .is_err()
        );
        let answer = run("agent", args.clone()).await.unwrap();
        let request = server.join().unwrap().to_lowercase();
        assert!(request.starts_with("get /v1/models http/1.1\r\n"));
        assert_eq!(request.matches(KEY).count(), 1);
        if provider == "openai" {
            assert!(request.contains(&format!("authorization: bearer {KEY}\r\n")));
            assert!(!request.contains("x-api-key"));
        } else {
            assert!(request.contains(&format!("x-api-key: {KEY}\r\n")));
            assert!(request.contains("anthropic-version: 2023-06-01"));
            assert!(!request.contains("authorization:"));
        }
        assert_eq!(
            answer,
            json!({"external":true,"provider":provider,"models":["model-alpha","example:beta.1"],"state":"spent"})
        );
        assert!(!m.lock().await.snapshot().to_string().contains(KEY));
        assert!(run("agent", args).await.is_err());
    }
}
#[test]
fn redirects_errors_key_echo_and_malformed_results_are_not_forwarded() {
    let trap = TcpListener::bind("127.0.0.1:0").unwrap();
    let redirect = format!("Location: http://{}/collect", trap.local_addr().unwrap());
    let echo = format!(r#"{{"data":[{{"id":"{KEY}"}}]}}"#);
    let oversized = format!("{DATA}{}", " ".repeat(512 * 1024));
    for (status, header, body) in [
        (302, redirect.as_str(), ""),
        (401, "Content-Type: application/json", KEY),
        (200, "Content-Type: text/html", DATA),
        (200, "Content-Type: application/json", echo.as_str()),
        (200, "Content-Type: application/json", oversized.as_str()),
        (
            200,
            "Content-Type: application/json",
            r#"{"data":[{"id":"call something"}]}"#,
        ),
    ] {
        let (addr, server) = endpoint(status, header, body);
        assert!(
            http::fetch(
                Provider::Openai,
                Zeroizing::new(KEY.as_bytes().to_vec()),
                Some(addr)
            )
            .is_none()
        );
        server.join().unwrap();
    }
    trap.set_nonblocking(true).unwrap();
    assert_eq!(
        trap.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

struct Pause {
    before: bool,
    calls: AtomicUsize,
    phase: tokio::sync::Notify,
    release: std::sync::Barrier,
}
impl Pause {
    fn wait(&self) {
        self.phase.notify_one();
        self.release.wait();
    }
}
impl Transport for Pause {
    fn credential(&self, _: &str) -> Option<Zeroizing<Vec<u8>>> {
        if self.before {
            self.wait();
        }
        Some(Zeroizing::new(KEY.as_bytes().to_vec()))
    }
    fn fetch(&self, _: Provider, _: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.before {
            self.wait();
        }
        Some(vec!["example".into()])
    }
}
#[tokio::test]
async fn revoke_while_keychain_or_http_is_blocked() {
    for (before, environment) in [(true, false), (false, false), (true, true), (false, true)] {
        let (m, s) = approved("openai");
        let transport = Arc::new(Pause {
            before,
            calls: AtomicUsize::new(0),
            phase: tokio::sync::Notify::new(),
            release: std::sync::Barrier::new(2),
        });
        let task = {
            let transport = transport.clone();
            let m = m.clone();
            let args = json!({"id":s.id});
            tokio::spawn(async move {
                execute(
                    wire::OPERATION,
                    &m,
                    "agent",
                    &args,
                    transport,
                    SLOTS.try_acquire().unwrap(),
                )
                .await
            })
        };
        transport.phase.notified().await;
        if environment {
            let result = m.lock().await.pause_environment("demo", now()).unwrap();
            assert_eq!(result["revoked"], 1);
        } else {
            m.lock().await.phone(sign(&s, "revoke"), now()).unwrap();
        }
        transport.release.wait();
        assert!(task.await.unwrap().is_err());
        assert_eq!(transport.calls.load(Ordering::SeqCst), usize::from(!before));
    }
}
#[test]
fn explicit_opt_in_and_exact_providers() {
    let mut m = service();
    assert!(
        m.local(
            "agent",
            "provider_request_models",
            json!({"provider":"openai","reason":"test"}),
            now()
        )
        .is_err()
    );
    for bad in [
        json!({"allowExternalRead":true,"environment":"demo","providers":["openai"],"url":"elsewhere"}),
        json!({"allowExternalRead":true,"environment":"demo","providers":["other"]}),
    ] {
        assert!(serde_json::from_value::<Policy>(bad).is_err());
    }
    for bad in [
        json!({"allowExternalRead":false,"environment":"demo","providers":["openai"]}),
        json!({"allowExternalRead":true,"environment":"demo","providers":["openai","openai"]}),
        json!({"allowExternalRead":true,"environment":"demo:other","providers":["openai"]}),
    ] {
        assert!(
            service()
                .with_catalog(serde_json::from_value(bad).unwrap())
                .is_err()
        );
    }
}

fn gateway_policy() -> Value {
    json!({"allowExternalRead":true,"environment":"demo","providers":["openai"],"phoneGateway":"catalog.example.com"})
}
fn cloud_pending(t: u64) -> (Manager<Audit>, Scope, Value) {
    let m = service();
    let p: Policy = serde_json::from_value(gateway_policy()).unwrap();
    assert!(p.model_account("demo", Provider::Openai).is_err());
    let registration = p.registration(&m.config).unwrap();
    let mut m = m.with_catalog(p).unwrap();
    let args = json!({"provider":"openai","reason":"private local reason"});
    let proposal = m
        .local("private-session", "provider_request_models", args, t)
        .unwrap();
    let s: Scope = serde_json::from_value(proposal["scope"].clone()).unwrap();
    assert_eq!(registration["resource"], s.resource);
    assert_eq!(registration["approver"], m.config.approver);
    assert_eq!(
        registration["binding"],
        wire::binding(&s.mac, s.uid, &s.project)
    );
    assert_eq!(s.deadline, t + 60);
    assert!(wire::parse(&s.resource).is_none());
    (m, s, registration)
}

#[test]
fn phone_gateway_cannot_downgrade_or_extend_a_read() {
    for bad in [
        Value::Null,
        json!(""),
        json!("https://catalog.example.com"),
        json!("catalog.example.com:443"),
        json!("catalog.example.com/"),
    ] {
        let mut cfg = gateway_policy();
        cfg["phoneGateway"] = bad;
        assert!(!serde_json::from_value::<Policy>(cfg).is_ok_and(|p| p.valid()));
    }
    let mut cfg = gateway_policy();
    cfg["providers"] = json!(["openai", "anthropic"]);
    assert!(!serde_json::from_value::<Policy>(cfg).unwrap().valid());
    for revoke in [true, false] {
        let t = now();
        let (mut m, s, _) = cloud_pending(t);
        assert!(m.catalog_resource(Provider::Anthropic).is_err());
        let mut altered = s.clone();
        altered.resource = altered
            .resource
            .replace("catalog.example.com", "other.example.com");
        assert!(m.phone(sign(&altered, "models"), t).is_err());
        m.phone(sign(&s, "models"), t + 55).unwrap();
        assert_eq!(m.grants[&s.id].until, t + 60);
        if revoke {
            m.phone(sign(&s, "revoke"), t + 56).unwrap();
        }
        assert!(
            m.reserve_catalog(
                &s.session,
                &s.id,
                t + if revoke { 57 } else { 60 },
                wire::OPERATION
            )
            .is_err()
        );
        assert!(m.grants[&s.id].cloud_signature.is_none());
    }
}
struct Gateway(SocketAddr);
impl Transport for Gateway {
    fn asc(&self, app: &wire::Asc, host: &str, id: &str, proof: Zeroizing<Vec<u8>>) -> Option<()> {
        assert_eq!(host, "asc.example.com");
        http::asc(app, host, id, proof, Some(self.0))
    }
    fn credential(&self, _: &str) -> Option<Zeroizing<Vec<u8>>> {
        panic!("no Keychain fallback")
    }
    fn fetch(&self, _: Provider, _: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        panic!("no direct access")
    }
    fn cloud(&self, host: &str, id: &str, proof: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        assert_eq!(host, "catalog.example.com");
        http::cloud(host, id, proof, Some(self.0))
    }
}

#[tokio::test]
async fn cloud_posts_only_one_signature_and_rejects_swapped_responses() {
    for valid in [true, false] {
        let t = now();
        let (mut m, s, registration) = cloud_pending(t);
        let packet = sign(&s, "models");
        let sig = packet.signature.clone();
        let r = m.phone(packet, t).unwrap();
        assert!(!r.to_string().contains(&sig));
        assert!(!m.snapshot().to_string().contains(&sig));
        let state = Arc::new(Mutex::new(m));
        let response_id = if valid { s.id.clone() } else { random() };
        let body = json!({"request_id":response_id,"data":[{"id":"model-alpha"}]}).to_string();
        let (addr, server) = endpoint(200, "Content-Type: application/json", &body);
        let run = |session: &str| {
            let state = state.clone();
            let session = session.to_owned();
            let args = json!({"id":s.id});
            async move {
                execute(
                    wire::OPERATION,
                    &state,
                    &session,
                    &args,
                    Arc::new(Gateway(addr)),
                    SLOTS.try_acquire().unwrap(),
                )
                .await
            }
        };
        assert!(run("other").await.is_err());
        let result = run(&s.session).await;
        if valid {
            assert_eq!(result.unwrap()["models"], json!(["model-alpha"]));
        } else {
            assert!(result.is_err());
        }
        assert!(run(&s.session).await.is_err());
        let request = server.join().unwrap();
        let (headers, body) = request.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /v1/phone-models HTTP/1.1"));
        assert!(!headers.to_ascii_lowercase().contains("authorization"));
        for private in [&s.reason, &s.session, &s.mac, &s.project] {
            assert!(!body.contains(private));
        }
        let proof: wire::Proof = serde_json::from_str(body).unwrap();
        assert_eq!(proof.signature, sig);
        assert_eq!(proof.claim.binding, registration["binding"]);
        assert_eq!(proof.claim.message(&s.resource), s.message("models"));
        assert!(state.lock().await.grants[&s.id].cloud_signature.is_none());
    }
}

fn asc_pending(t: u64) -> (Manager<Audit>, Scope) {
    let policy: Policy = serde_json::from_value(json!({
        "allowExternalRead":true,"providers":[],"phoneGateway":"asc.example.com",
        "environment":"demo","asc":{"appId":"123","bundleId":"org.example.App"}
    }))
    .unwrap();
    assert!(policy.model_account("demo", Provider::Openai).is_err());
    let mut m = service().with_catalog(policy).unwrap();
    let proposal = m
        .local(
            "agent",
            "asc_request",
            json!({"reason":"private reason"}),
            t,
        )
        .unwrap();
    let s: Scope = serde_json::from_value(proposal["scope"].clone()).unwrap();
    assert_eq!(s.deadline, t + 60);
    assert!(wire::parse_any(&s.resource).is_none());
    (m, s)
}

#[test]
fn apple_decision_is_bound_to_the_exact_operation_app_and_environment() {
    for end in ["deny", "revoke", "pause", "expiry"] {
        let t = now();
        let (mut m, s) = asc_pending(t);
        for action in [wire::ACTION, "once", "session", "issue"] {
            assert!(m.phone(sign(&s, action), t).is_err());
        }
        let mut changed = s.clone();
        changed.resource = changed
            .resource
            .replace("org.example.App", "org.example.Other");
        assert!(m.phone(sign(&changed, wire::ASC_ACTION), t).is_err());
        if end == "deny" {
            m.phone(sign(&s, "deny"), t).unwrap();
        } else {
            m.phone(sign(&s, wire::ASC_ACTION), t + 56).unwrap();
            match end {
                "revoke" => {
                    m.phone(sign(&s, "revoke"), t + 57).unwrap();
                }
                "pause" => {
                    m.pause_environment("demo", t + 57).unwrap();
                    assert!(m.asc_resource().is_err());
                }
                _ => {}
            }
        }
        let at = if end == "expiry" { t + 60 } else { t + 58 };
        assert!(
            m.reserve_catalog("agent", &s.id, at, wire::ASC_OPERATION)
                .is_err()
        );
        assert!(m.grants[&s.id].cloud_signature.is_none());
    }
}

#[tokio::test]
async fn apple_read_never_uses_model_keys_and_rejects_unexpected_or_replayed_results() {
    for variant in [
        "ok",
        "other",
        "bundle",
        "extra",
        "wrong-id",
        "duplicate",
        "array",
        "redirect",
    ] {
        let t = now();
        let (mut m, s) = asc_pending(t);
        let packet = sign(&s, wire::ASC_ACTION);
        let signature = packet.signature.clone();
        m.phone(packet, t).unwrap();
        assert!(!m.snapshot().to_string().contains(&signature));
        assert!(
            m.reserve_catalog("agent", &s.id, t, wire::OPERATION)
                .is_err()
        );
        assert!(
            m.reserve_catalog("other", &s.id, t, wire::ASC_OPERATION)
                .is_err()
        );
        let state = Arc::new(Mutex::new(m));
        let mut reply = json!({"request_id":s.id,"appId":"123","bundleId":"org.example.App"});
        match variant {
            "other" => reply["appId"] = json!("456"),
            "bundle" => reply["bundleId"] = json!("org.other.App"),
            "extra" => reply["leak"] = json!(KEY),
            "wrong-id" => reply["request_id"] = json!(random()),
            "array" => reply = json!([s.id, "123", "org.example.App"]),
            _ => {}
        }
        let mut body = reply.to_string();
        if variant == "duplicate" {
            body = body.replacen('{', "{\"appId\":\"123\",", 1);
        }
        let (addr, server) = endpoint(
            if variant == "redirect" { 302 } else { 200 },
            "Content-Type: application/json",
            &body,
        );
        let args = json!({"id":s.id});
        let run = || {
            execute(
                wire::ASC_OPERATION,
                &state,
                "agent",
                &args,
                Arc::new(Gateway(addr)),
                SLOTS.try_acquire().unwrap(),
            )
        };
        let result = run().await;
        if variant == "ok" {
            assert_eq!(
                result.unwrap(),
                json!({"appId":"123","bundleId":"org.example.App","external":true,"state":"spent"})
            );
        } else {
            assert!(result.is_err());
        }
        assert!(run().await.is_err());
        let raw = server.join().unwrap();
        assert!(raw.starts_with("POST /v1/phone-asc HTTP/1.1"));
        assert!(!raw.contains("private reason") && !raw.to_lowercase().contains("authorization:"));
        let proof: wire::Proof =
            serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(proof.signature, signature);
        assert_eq!(
            proof.claim.message(&s.resource),
            s.message(wire::ASC_ACTION)
        );
    }
}
