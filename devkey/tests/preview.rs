//! Exercise the public CLI, Unix peer check, MCP transport and HTTP bridge in
//! separate processes. Test keys are ephemeral. No network setting is changed.
mod support;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey::{Scope, now, random};
use p256::ecdsa::SigningKey;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::SocketAddr,
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    thread::sleep,
    time::Duration,
};
use support::{raw_post, signed};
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
    let post = |address, p: &Value, expected| support::encrypted(pin, address, p, expected);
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
    let check = |state: &str| {
        let res = command().arg("check-network").output().unwrap();
        assert!(res.status.success());
        let summary: Value = serde_json::from_slice(&res.stdout).unwrap();
        assert_eq!(summary["preview"], true);
        let checks = summary["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 3);
        assert!(checks.iter().all(|check| check["readiness"] == state));
    };
    check("ready");
    assert!(
        !command()
            .args(["check-network", "other"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!journal.exists());
    for (op, exit) in [
        ("network.dns", "finish"),
        ("network.socks", "revoke"),
        ("network.vpn", "disconnect"),
        ("network.socks", "crash"),
        ("network.dns", "broken_config"),
        ("network.vpn", "broken_policy"),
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
        check("busy");
        if exit == "disconnect" {
            drop(mcp);
            wait_for(|| !journal.exists());
            mcp = spawn(&["mcp"]);
            continue;
        }
        if matches!(exit, "crash" | "broken_config" | "broken_policy") {
            // A second process must not touch the journal while the first owns the lock.
            let competing = command().arg("serve").output().unwrap();
            assert!(!competing.status.success());
            assert!(
                String::from_utf8_lossy(&competing.stderr).contains("another server is running")
            );
            assert!(journal.exists());
            authority.0.kill().unwrap();
            assert!(!authority.0.wait().unwrap().success());
            drop(mcp);
            assert!(journal.exists());
            if exit != "crash" {
                let path = home.0.join(if exit == "broken_config" {
                    "config.json"
                } else {
                    "network.json"
                });
                let previous = fs::read(&path).unwrap();
                fs::write(&path, b"{").unwrap();
                let rejected = command().arg("serve").output().unwrap();
                assert!(!rejected.status.success());
                // Undo comes before rejecting the corrupt replacement configuration.
                assert!(!journal.exists());
                fs::write(&path, previous).unwrap();
            }
            authority = spawn(&["serve"]);
            // A socket left by SIGKILL is not proof of readiness.
            wait_for(|| {
                command()
                    .arg("status")
                    .output()
                    .is_ok_and(|out| out.status.success())
            });
            assert!(!journal.exists());
            let fresh = format!("{}:{}", now(), random());
            let read = signed(
                &reader,
                "inbox",
                &fresh,
                &format!("devkey.inbox.v1\n{}\n{fresh}", s.mac),
            );
            let state = post(addr, &read, 200);
            assert_eq!(state["grants"], json!([]));
            assert_eq!(state["recoveryRequired"], false);
            post(addr, &decision, 403);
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
    assert_eq!(audit.matches("network_restored").count(), 7);
}
