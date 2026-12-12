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
                execute(&m, "agent", &args, transport, SLOTS.try_acquire().unwrap()).await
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
