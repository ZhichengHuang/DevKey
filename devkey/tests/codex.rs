//! Optional test with the installed Codex binary. No model turn or API key.
mod support;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use p256::ecdsa::SigningKey;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use support::{encrypted, signed};

struct Session {
    home: PathBuf,
    children: Vec<Child>,
}
impl Drop for Session {
    fn drop(&mut self) {
        for mut p in self.children.drain(..).rev() {
            let _ = p.kill();
            let _ = p.wait();
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}
#[test]
#[ignore = "requires Codex CLI with the app-server stdio transport"]
fn codex_discovers_and_calls_devkey() {
    let home = PathBuf::from("/tmp").join(format!("dk-{}", devkey::random()));
    let codex = home.join("codex");
    let bundled = env::var("DEVKEY_TEST_HELPER").ok();
    let bin = bundled.as_deref().unwrap_or(env!("CARGO_BIN_EXE_devkey"));
    fs::create_dir(&home).unwrap();
    let mut session = Session {
        home: home.clone(),
        children: vec![],
    };
    fs::create_dir(&codex).unwrap();
    let command = |name: &str| {
        let mut cmd = Command::new(name);
        cmd.current_dir(&home)
            .env_clear()
            .env("HOME", &home)
            .env("CODEX_HOME", &codex)
            .env("PATH", env::var_os("PATH").unwrap())
            .env("NO_COLOR", "1");
        cmd
    };
    let reader = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let approver = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let public =
        |sk: &SigningKey| B64.encode(sk.verifying_key().to_encoded_point(false).as_bytes());
    let keys = format!("{}.{}", public(&reader), public(&approver));
    assert!(
        command(bin)
            .args(["init", "Codex", &keys])
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        home.join(".devkey/network.json"),
        include_str!("../macos/network.example.json"),
    )
    .unwrap();
    fs::write(
        home.join(".devkey/model-catalog.json"),
        include_str!("../macos/model-catalog.example.json"),
    )
    .unwrap();
    session
        .children
        .push(command(bin).arg("serve").spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(8);
    while !home.join(".devkey/control.sock").exists() {
        assert!(Instant::now() < deadline, "DevKey startup failed");
        thread::sleep(Duration::from_millis(25));
    }
    let bridge = command(bin)
        .args(["bridge", "0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    session.children.push(bridge);
    let mut address = String::new();
    BufReader::new(session.children.last_mut().unwrap().stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim().parse().unwrap();
    let pairing = command(bin).arg("pairing").output().unwrap();
    assert!(pairing.status.success());
    let pairing = String::from_utf8(pairing.stdout).unwrap();
    let (mac, pin) = pairing.trim().split_once('.').unwrap();
    let post = |p: &Value| encrypted(pin, address, p, 200);
    let config = include_str!("../codex/config.example.toml").replace(
        "\"/absolute/path/to/DevKey/devkey/target/debug/devkey\"",
        &json!(bin).to_string(),
    );
    // Keep any app-server model discovery or connection warmup on loopback.
    let offline = r#"model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false
"#;
    fs::write(codex.join("config.toml"), format!("{offline}\n{config}")).unwrap();
    let inventory = command("codex")
        .args(["mcp", "list", "--json"])
        .output()
        .unwrap();
    assert!(inventory.status.success(), "codex mcp list failed");
    let servers: Vec<Value> = serde_json::from_slice(&inventory.stdout).unwrap();
    assert!(
        servers
            .iter()
            .any(|s| s["name"] == "devkey" && s["enabled"] == true)
    );
    let mut app = command("codex")
        .args(["app-server", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = app.stdin.take().unwrap();
    let output = app.stdout.take().unwrap();
    session.children.push(app);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Ok(packet) = serde_json::from_str::<Value>(&line)
                && tx.send(packet).is_err()
            {
                break;
            }
        }
    });
    let read = |id: i32| {
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            let packet = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("Codex response");
            if packet["id"] == id && packet.get("method").is_none() {
                assert!(packet.get("error").is_none(), "{}", packet["error"]);
                return packet["result"].clone();
            }
        }
    };
    writeln!(input,"{}",json!({"method":"initialize","id":1,"params":{"clientInfo":{"name":"devkey_test","version":"0.1.0"},"capabilities":{"experimentalApi":true}}})).unwrap();
    read(1);
    writeln!(input, "{}", json!({"method":"initialized","params":{}})).unwrap();
    writeln!(input,"{}",json!({"method":"mcpServerStatus/list","id":2,"params":{"serverName":"devkey","detail":"toolsAndAuthOnly"}})).unwrap();
    let response = read(2);
    let server = response["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "devkey")
        .expect("DevKey registration");
    assert!(server["toolsError"].is_null(), "{}", server["toolsError"]);
    let tools = server["tools"].as_object().unwrap();
    println!(
        "Tools reported by Codex: {:?}",
        tools.keys().collect::<Vec<_>>()
    );
    for name in [
        "mac_list_operations",
        "mac_request",
        "mac_request_network",
        "provider_request_models",
        "provider_read_models",
        "mac_status",
        "mac_perform",
        "mac_finish",
    ] {
        assert!(tools.contains_key(name), "missing {name}");
    }

    let mut rpc = |id: i32, method: &str, params: Value| {
        writeln!(
            input,
            "{}",
            json!({"method":method,"id":id,"params":params})
        )
        .unwrap();
        read(id)
    };
    let start = rpc(
        3,
        "thread/start",
        json!({"ephemeral":true,"cwd":home,"sandbox":"read-only","approvalPolicy":"never"}),
    );
    let thread_id = start["thread"]["id"].as_str().unwrap();
    let mut tool = |id: i32, name: &str, args: Value, ok: bool| {
        let r = rpc(
            id,
            "mcpServer/tool/call",
            json!({"threadId":thread_id,"server":"devkey","tool":name,"arguments":args}),
        );
        assert_eq!(r["isError"].as_bool().unwrap_or(false), !ok, "{r}");
        if ok {
            serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
        } else {
            Value::Null
        }
    };
    let ops = tool(4, "mac_list_operations", json!({}), true);
    assert_eq!(ops["preview"], true);
    let g = tool(
        5,
        "mac_request_network",
        json!({"operation":"network.socks","reason":"Codex integration test"}),
        true,
    );
    assert_eq!(g["state"], "waiting");
    let args = json!({"id":g["scope"]["id"],"callId":"before"});
    tool(6, "mac_perform", args, false);

    let journal = home.join(".devkey/pending-network.json");
    assert!(!journal.exists());
    let scope: devkey::Scope = serde_json::from_value(g["scope"].clone()).unwrap();
    assert_eq!(scope.mac, mac);
    assert_eq!(scope.operation, "network.socks");
    assert!(scope.resource.starts_with("preview|"));
    let nonce = format!("{}:{}", devkey::now(), devkey::random());
    let inbox = post(&signed(
        &reader,
        "inbox",
        &nonce,
        &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
    ));
    assert_eq!(inbox["grants"][0]["scope"], g["scope"]);
    let decide = |a: &str| post(&signed(&approver, a, &scope.id, &scope.message(a)));
    assert_eq!(decide("once")["state"], "active");
    let status = json!({"id":scope.id});
    assert_eq!(
        tool(7, "mac_status", status.clone(), true)["state"],
        "active"
    );
    let call = json!({"id":scope.id,"callId":"step1"});
    let first = tool(8, "mac_perform", call.clone(), true);
    assert_eq!(first["state"], "applied");
    assert_eq!(first["preview"], true);
    assert_eq!(first["ok"], true);
    assert!(journal.exists());
    assert_eq!(tool(9, "mac_perform", call, true), first);
    tool(
        10,
        "mac_perform",
        json!({"id":scope.id,"callId":"step2"}),
        false,
    );
    assert_eq!(decide("revoke")["state"], "revoked");
    assert!(!journal.exists());
    assert_eq!(tool(11, "mac_status", status, true)["state"], "revoked");
    tool(
        12,
        "mac_perform",
        json!({"id":scope.id,"callId":"step3"}),
        false,
    );
    assert_eq!(tool(13, "mac_finish", json!({}), true)["finished"], true);
    assert_eq!(ops["externalModelCatalogs"][0]["external"], true);
    tool(
        14,
        "provider_request_models",
        json!({"provider":"openai","url":"https://other.example","reason":"bad"}),
        false,
    );
    let catalog = tool(
        15,
        "provider_request_models",
        json!({"provider":"openai","reason":"local rejection test"}),
        true,
    );
    let pending: devkey::Scope = serde_json::from_value(catalog["scope"].clone()).unwrap();
    assert_eq!(pending.operation, "gateway.models");
    let args = json!({"id":pending.id});
    tool(16, "provider_read_models", args.clone(), false);
    let denial = post(&signed(
        &approver,
        "deny",
        &pending.id,
        &pending.message("deny"),
    ));
    assert_eq!(denial["state"], "denied");
    tool(17, "provider_read_models", args, false);
    tool(18, "mac_finish", json!({}), true);
    let audit = fs::read_to_string(home.join(".devkey/audit.jsonl")).unwrap();
    assert_eq!(audit.matches("network_restored").count(), 1);
    assert_eq!(audit.matches("reserved").count(), 1);
    println!("Codex SOCKS preview: denied before approval, applied once, restored on revocation");
}
