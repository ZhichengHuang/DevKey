//! Optional test with the installed Codex binary. No model turn or API key.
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
fn codex_discovers_devkey() {
    let home = PathBuf::from("/tmp").join(format!("dk-{}", devkey::random()));
    let codex = home.join("codex");
    let bin = env!("CARGO_BIN_EXE_devkey");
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
    let public = || {
        let sk = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        B64.encode(sk.verifying_key().to_encoded_point(false).as_bytes())
    };
    let keys = format!("{}.{}", public(), public());
    assert!(
        command(bin)
            .args(["init", "Codex", &keys])
            .status()
            .unwrap()
            .success()
    );
    session
        .children
        .push(command(bin).arg("serve").spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(8);
    while !home.join(".devkey/control.sock").exists() {
        assert!(Instant::now() < deadline, "DevKey startup failed");
        thread::sleep(Duration::from_millis(25));
    }
    let config = include_str!("../codex/config.example.toml").replace(
        "\"/absolute/path/to/DevKey/devkey/target/debug/devkey\"",
        &json!(bin).to_string(),
    );
    fs::write(codex.join("config.toml"), config).unwrap();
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
        "mac_status",
        "mac_perform",
        "mac_finish",
    ] {
        assert!(tools.contains_key(name), "missing {name}");
    }
}
