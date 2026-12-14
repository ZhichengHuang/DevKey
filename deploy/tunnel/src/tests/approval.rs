//! A test-only phone using fresh signing keys and the same Noise envelopes
//! as the iPhone. Talk to the real preview authority and MCP process.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey_protocol::{Scope, receipt, wire};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    process::Child,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(super) struct Phone {
    reader: SigningKey,
    approver: SigningKey,
}

fn signed(key: &SigningKey, action: &str, id: &str, text: &str) -> Value {
    let sig: Signature = key.sign(text.as_bytes());
    json!({"action":action,"id":id,"signature":B64.encode(sig.to_der())})
}

fn nonce() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    format!("{now}:{}", uuid::Uuid::new_v4())
}

fn post(origin: &Path, pin: &str, data: &Value, status: u16) -> Value {
    let (packet, pending) = wire::start(pin, &serde_json::to_vec(data).unwrap()).unwrap();
    let bytes = serde_json::to_vec(&packet).unwrap();
    let mut stream = UnixStream::connect(origin).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    write!(stream,"POST /devkey/v2 HTTP/1.1\r\nHost: mac.example.org\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",bytes.len()).unwrap();
    stream.write_all(&bytes).unwrap();
    let mut raw = String::new();
    stream.take(128 * 1024).read_to_string(&mut raw).unwrap();
    assert!(raw.starts_with(&format!("HTTP/1.1 {status} ")));
    if status != 200 {
        return Value::Null;
    }
    let (headers, body) = raw.split_once("\r\n\r\n").unwrap();
    assert!(
        headers
            .to_ascii_lowercase()
            .contains("cache-control: no-store")
    );
    let envelope = serde_json::from_str(body).unwrap();
    serde_json::from_slice(&pending.finish(&envelope).unwrap()).unwrap()
}

impl Phone {
    pub(super) fn new() -> Self {
        let mut rng = p256::elliptic_curve::rand_core::OsRng;
        Self {
            reader: SigningKey::random(&mut rng),
            approver: SigningKey::random(&mut rng),
        }
    }
    pub(super) fn public(&self) -> String {
        let public =
            |key: &SigningKey| B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        format!("{}.{}", public(&self.reader), public(&self.approver))
    }
    pub(super) fn refresh(&self, home: &Path, pair: &str) {
        let (mac, pin) = pair.trim().split_once('.').unwrap();
        let id = nonce();
        let inbox = signed(
            &self.reader,
            "inbox",
            &id,
            &format!("devkey.inbox.v1\n{mac}\n{id}"),
        );
        let socket = home.join(".devkey-bridge/preview.sock");
        let response = post(&socket, pin, &inbox, 200);
        assert_eq!(response["grants"], json!([]));
    }
    pub(super) fn exercise(&self, home: &Path, pair: &str, mcp: &mut Child) {
        let (mac, pin) = pair.trim().split_once('.').unwrap();
        let socket = home.join(".devkey-bridge/preview.sock");
        let journal = home.join(".devkey/pending-network.json");
        let mut out = BufReader::new(mcp.stdout.take().unwrap());
        let mut stdin = mcp.stdin.take().unwrap();
        let mut seq = 0;
        let mut tool = |name: &str, args: Value| {
            seq += 1;
            writeln!(stdin,"{}",json!({"jsonrpc":"2.0","id":seq,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap();
            let mut reply = String::new();
            assert!(out.read_line(&mut reply).unwrap() > 0);
            let response: Value = serde_json::from_str(&reply).unwrap();
            assert_eq!(response["id"], seq);
            assert_eq!(response["result"]["isError"], false);
            serde_json::from_str::<Value>(
                response["result"]["content"][0]["text"].as_str().unwrap(),
            )
            .unwrap()
        };
        let send = |value: &Value, status| post(&socket, pin, value, status);
        for op in [
            "network.dns",
            "network.http",
            "network.https",
            "network.socks",
            "network.vpn",
        ] {
            let grant = tool(
                "mac_request_network",
                json!({"operation":op,"reason":"private bridge test"}),
            );
            let scope: Scope = serde_json::from_value(grant["scope"].clone()).unwrap();
            assert_eq!(scope.mac, mac);
            let id = nonce();
            let inbox = signed(
                &self.reader,
                "inbox",
                &id,
                &format!("devkey.inbox.v1\n{mac}\n{id}"),
            );
            assert_eq!(send(&inbox, 200)["grants"][0]["scope"], grant["scope"]);
            send(&inbox, 403);
            send(
                &signed(&self.reader, "once", &scope.id, &scope.message("once")),
                403,
            );
            let decision = signed(&self.approver, "once", &scope.id, &scope.message("once"));
            assert_eq!(send(&decision, 200)["state"], "active");
            send(&decision, 403);
            let applied = tool("mac_perform", json!({"id":scope.id,"callId":"one"}));
            assert_eq!(applied["preview"], true);
            assert_eq!(applied["state"], "applied");
            assert!(journal.is_file());
            let revoke = signed(
                &self.approver,
                "revoke",
                &scope.id,
                &scope.message("revoke"),
            );
            assert_eq!(send(&revoke, 200)["state"], "revoked");
            assert!(!journal.exists());
            let digest = receipt::digest(&serde_json::from_value(decision).unwrap());
            let lookup = format!("{}:{digest}", nonce());
            let proof = signed(
                &self.reader,
                receipt::NETWORK_QUERY,
                &lookup,
                &receipt::network_message(mac, &lookup),
            );
            let reply = send(&proof, 200);
            assert_eq!(reply["preview"], true);
            assert_eq!(reply["progress"]["recovery"], "restored");
            assert_eq!(reply["decision"]["id"], scope.id);
            send(&proof, 403);
            assert_eq!(tool("mac_finish", json!({}))["finished"], true);
        }
    }
}
