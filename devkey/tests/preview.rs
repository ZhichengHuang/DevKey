//! Exercise the public CLI, Unix peer check, MCP transport and HTTP bridge in
//! separate processes. Test keys are ephemeral. No network setting is changed.
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey::{Scope, now, random};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    thread::sleep,
    time::Duration,
};
struct Home(PathBuf);
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Process(Child, BufReader<ChildStdout>);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Process {
    fn line(&mut self) -> String {
        let mut line = String::new();
        assert_ne!(self.1.read_line(&mut line).unwrap(), 0);
        line.trim().into()
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        writeln!(
            self.0.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        )
        .unwrap();
        let reply: Value = serde_json::from_str(&self.line()).unwrap();
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }
    fn tool(&mut self, name: &str, args: Value) -> Value {
        let result = self.rpc("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(result["isError"], false, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }
}
fn signed(key: &SigningKey, action: &str, id: &str, message: &str) -> Value {
    let sig: Signature = key.sign(message.as_bytes());
    json!({"action":action,"id":id,"signature":B64.encode(sig.to_der())})
}
fn raw_post(address: SocketAddr, body: &Value, expected: u16) -> Value {
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let text = body.to_string();
    write!(stream,"POST /devkey/v2 HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",text.len(),text).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(
        response.starts_with(&format!("HTTP/1.1 {expected} ")),
        "{response}"
    );
    if expected == 200 {
        serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
    } else {
        Value::Null
    }
}
fn wait_for(check: impl Fn() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        };
        sleep(Duration::from_millis(25));
    }
    panic!("preview timeout")
}
#[test]
fn codex_to_bridge_and_back() {
    // Unix domain sockets on macOS have a 104-byte path limit.
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let command = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_devkey"));
        c.env("DEVKEY_HOME", &home.0);
        c
    };
    let spawn = |args: &[&str]| {
        let mut child = command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Process(child, stdout)
    };
    let reader = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let approver = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let public = |k: &SigningKey| B64.encode(k.verifying_key().to_encoded_point(false).as_bytes());
    assert!(
        command()
            .args([
                "init",
                "Example",
                &format!("{}.{}", public(&reader), public(&approver))
            ])
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        home.0.join("network.json"),
        include_str!("../macos/network.example.json"),
    )
    .unwrap();
    let mut authority = spawn(&["serve"]);
    wait_for(|| home.0.join("control.sock").exists());
    let mut bridge = spawn(&["bridge", "0"]);
    let addr: SocketAddr = bridge.line().parse().unwrap();
    assert!(addr.ip().is_loopback());
    let pairing = String::from_utf8(command().arg("pairing").output().unwrap().stdout).unwrap();
    let (_, pin) = pairing.trim().split_once('.').unwrap();
    raw_post(
        addr,
        &json!({"id":"x","action":"inbox","signature":"raw"}),
        422,
    );
    let post = |address: SocketAddr, p: &Value, expected: u16| {
        let (body, pending) =
            devkey_protocol::wire::start(pin, &serde_json::to_vec(p).unwrap()).unwrap();
        let outer = raw_post(address, &serde_json::to_value(body).unwrap(), expected);
        if expected != 200 {
            return Value::Null;
        }
        assert!(outer.get("grants").is_none());
        let plain = pending
            .finish(&serde_json::from_value(outer).unwrap())
            .unwrap();
        serde_json::from_slice(&plain).unwrap()
    };
    let mut mcp = spawn(&["mcp"]);
    assert_eq!(
        mcp.rpc("initialize", json!({}))["serverInfo"]["name"],
        "devkey"
    );
    assert_eq!(
        mcp.tool("mac_list_operations", json!({}))["network"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let journal = home.0.join("pending-network.json");
    for (op, exit) in [
        ("network.dns", "finish"),
        ("network.socks", "revoke"),
        ("network.vpn", "disconnect"),
        ("network.dns", "terminate"),
    ] {
        let g = mcp.tool(
            "mac_request_network",
            json!({"operation":op,"reason":"本地联调"}),
        );
        let s: Scope = serde_json::from_value(g["scope"].clone()).unwrap();
        let nonce = format!("{}:{}", now(), random());
        let inbox = signed(
            &reader,
            "inbox",
            &nonce,
            &format!("devkey.inbox.v1\n{}\n{nonce}", s.mac),
        );
        assert_eq!(post(addr, &inbox, 200)["grants"][0]["scope"], g["scope"]);
        post(addr, &inbox, 403);
        post(
            addr,
            &signed(&reader, "once", &s.id, &s.message("once")),
            403,
        );
        let decision = signed(&approver, "once", &s.id, &s.message("once"));
        assert_eq!(post(addr, &decision, 200)["state"], "active");
        post(addr, &decision, 403);
        let result = mcp.tool("mac_perform", json!({"id":s.id,"callId":"first"}));
        assert_eq!(result["preview"], true);
        assert_eq!(result["state"], "applied");
        assert!(journal.exists());
        if exit == "disconnect" {
            drop(mcp);
            wait_for(|| !journal.exists());
            mcp = spawn(&["mcp"]);
            continue;
        }
        if exit == "terminate" {
            break;
        }
        if exit == "revoke" {
            assert_eq!(
                post(
                    addr,
                    &signed(&approver, "revoke", &s.id, &s.message("revoke")),
                    200
                )["state"],
                "revoked"
            );
            assert!(!journal.exists());
        }
        assert_eq!(mcp.tool("mac_finish", json!({}))["finished"], true);
        assert!(!journal.exists());
    }
    // Terminate only the test's own child while MCP is still connected.
    assert!(journal.exists());
    assert_eq!(
        unsafe { libc::kill(authority.0.id() as i32, libc::SIGTERM) },
        0
    );
    wait_for(|| !journal.exists());
    assert!(authority.0.wait().unwrap().success());
    drop(mcp);
    let audit = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
    assert_eq!(audit.matches("network_restored").count(), 4);
}
