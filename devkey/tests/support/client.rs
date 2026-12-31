//! Exercise one explicitly selected MCP service through a temporary, offline Codex profile.
//! The paired-device test never creates a signing key or starts a server.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub struct Session {
    pub home: PathBuf,
    pub children: Vec<Child>,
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

impl Session {
    pub fn new() -> Self {
        let home = PathBuf::from("/tmp").join(format!("dk-{}", devkey::random()));
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let session = Self {
            home,
            children: vec![],
        };
        fs::create_dir(session.home.join("codex")).unwrap();
        session
    }
}
pub fn command(home: &Path, name: &str) -> Command {
    let codex = home.join("codex");
    let mut cmd = Command::new(name);
    cmd.current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("CODEX_HOME", &codex)
        .env("PATH", env::var_os("PATH").unwrap())
        .env("NO_COLOR", "1");
    cmd
}
pub type Tool<'a> = dyn FnMut(i32, &str, Value, bool) -> Value + 'a;
pub fn run(session: &mut Session, bin: &str, service: &Path, exercise: impl FnOnce(&mut Tool<'_>)) {
    assert!(Path::new(bin).is_absolute() && service.is_absolute());
    let output = command(&session.home, bin)
        .env("DEVKEY_HOME", service)
        .arg("codex-config")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cannot generate bound preview profile"
    );
    let config = String::from_utf8(output.stdout).unwrap();
    assert!(config.contains(r#"args = ["mcp-bound", ""#));
    assert!(!config.contains("--system"));
    assert!(config.contains(&format!("env = {{ DEVKEY_HOME = {} }}", json!(service))));
    run_profile(session, &config, exercise);
}

pub fn run_profile(session: &mut Session, config: &str, exercise: impl FnOnce(&mut Tool<'_>)) {
    run_server(session, config, "devkey", exercise)
}

pub fn run_server(
    session: &mut Session,
    config: &str,
    server_name: &str,
    exercise: impl FnOnce(&mut Tool<'_>),
) {
    let home = &session.home;
    let codex = home.join("codex");
    let command = |name: &str| command(home, name);
    // Keep any app-server model discovery or connection warmup on loopback.
    let offline = r#"model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false
"#;
    fs::write(codex.join("config.toml"), format!("{offline}\n{config}\n")).unwrap();
    let inventory = command("codex")
        .args(["mcp", "list", "--json"])
        .output()
        .unwrap();
    assert!(inventory.status.success(), "codex mcp list failed");
    let servers: Vec<Value> = serde_json::from_slice(&inventory.stdout).unwrap();
    assert!(
        servers
            .iter()
            .any(|s| s["name"] == server_name && s["enabled"] == true)
    );
    let mut app = command("codex")
        .args(["app-server", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(if cfg!(test) {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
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
        // Cover the full 50-second wait plus Codex transport overhead.
        let deadline = Instant::now() + Duration::from_secs(70);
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
    writeln!(input,"{}",json!({"method":"mcpServerStatus/list","id":2,"params":{"serverName":server_name,"detail":"toolsAndAuthOnly"}})).unwrap();
    let response = read(2);
    let server = response["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == server_name)
        .expect("DevKey registration");
    assert!(server["toolsError"].is_null(), "{}", server["toolsError"]);
    let tools = server["tools"].as_object().unwrap();
    #[cfg(test)]
    println!(
        "Tools reported by Codex: {:?}",
        tools.keys().collect::<Vec<_>>()
    );
    if server_name == "devkey_recovery" {
        assert_eq!(tools.len(), 1);
        let schema = &tools["check_network_recovery"]["inputSchema"];
        assert_eq!(schema["properties"]["observe"]["enum"], json!([true]));
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["required"],
            json!(["id", "checkCode", "operation", "roundCheck"])
        );
    } else if matches!(server_name, "devkey_startup" | "devkey_baseline") {
        assert_eq!(tools.len(), 1);
        let name = if server_name == "devkey_startup" {
            "get_startup_recovery"
        } else {
            "check_startup_baseline"
        };
        let schema = &tools[name]["inputSchema"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["properties"], json!({}));
    } else if server_name == "devkey_deploy" {
        let inspect = config.contains(r#""--show-target""#);
        assert_eq!(tools.len(), if inspect { 2 } else { 1 });
        assert_eq!(tools.contains_key("get_deployment"), inspect);
        assert!(tools.contains_key("check_deploy"));
    } else if server_name == "devkey_grants" {
        let expected = [
            "get_deployment",
            "get_status",
            "request_grant",
            "wait_for_approval",
            "add_reason",
            "verify_grant",
            "finish_grant",
        ];
        assert_eq!(tools.len(), expected.len());
        assert!(expected.iter().all(|key| tools.contains_key(*key)));
    } else {
        assert_eq!(
            tools["mac_finish"]["inputSchema"]["properties"]["id"]["type"],
            "string"
        );
        assert_eq!(
            tools["get_status"]["inputSchema"]["properties"]["recovery"]["required"],
            json!(["id", "checkCode", "operation", "roundCheck"]),
            "update both helper and service before starting a network test"
        );
        assert!(!tools.contains_key("request_grant"));
        assert!(!tools.contains_key("check_deploy"));
        for name in [
            "get_deployment",
            "list_capabilities",
            "request_capability",
            "add_reason",
            "wait_for_approval",
            "get_status",
            "mac_list_operations",
            "mac_request",
            "mac_check_network",
            "mac_request_network",
            "provider_request_models",
            "provider_read_models",
            "asc_request",
            "asc_check",
            "mac_status",
            "mac_wait_for_approval",
            "mac_update_reason",
            "mac_current_task",
            "mac_perform",
            "mac_restore_network",
            "mac_finish",
        ] {
            assert!(tools.contains_key(name), "missing {name}");
        }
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
            json!({"threadId":thread_id,"server":server_name,"tool":name,"arguments":args}),
        );
        assert_eq!(
            r["isError"].as_bool().unwrap_or(false),
            !ok,
            "unexpected result for {name}"
        );
        if server_name == "devkey_grants" {
            assert!(!r.to_string().contains("sk1.") && !r.to_string().contains("\"token\""));
        }
        if ok {
            serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
        } else {
            Value::Null
        }
    };

    exercise(&mut tool);
}

fn wait_state(
    tool: &mut Tool<'_>,
    scope: &devkey::Scope,
    start: i32,
    from: &str,
    to: &str,
    until: u64,
    phone_revoke: bool,
) {
    let id = &scope.id;
    for i in 0..310 {
        let name = if from == "waiting" {
            "mac_wait_for_approval"
        } else {
            "mac_status"
        };
        let result = tool(start + i, name, json!({"id":id}), true);
        assert!(result["scope"] == json!(scope), "request identity changed");
        if result["state"] == to {
            assert!(
                result["revokedByPhone"] == phone_revoke,
                "incorrect revocation source"
            );
            assert!(
                result["remaining"] == if to == "active" { 1 } else { 0 },
                "unexpected remaining uses"
            );
            return;
        }
        assert_eq!(result["state"], from, "unexpected approval state");
        assert!(devkey::now() < until, "approval or recovery timed out");
        thread::sleep(Duration::from_secs(1));
    }
    panic!("no state transition");
}

// Inspect only events appended during this run. An unrelated restoration,
// manual revocation or expiration must not count as a successful wake test.
pub fn check_events(events: &[Value], id: &str, wake: bool) -> bool {
    let mut wanted = vec![
        (id, "requested"),
        (id, "once"),
        (id, "reserved"),
        (id, "completed"),
    ];
    if !wake {
        wanted.push((id, "revoke"));
    }
    wanted.push(("-", "network_restored"));
    if wake {
        wanted.push(("-", "wake_revoked"));
    }
    wanted.push((id, "finished"));
    wanted.len() == events.len()
        && wanted
            .iter()
            .zip(events)
            .all(|((key, event), row)| row["id"] == *key && row["event"] == *event)
}

#[path = "checkpoint.rs"]
mod checkpoint;
pub use checkpoint::Checkpoint;

// Both the standalone read-only check and every operator-assisted round
// use this exact bound connection. This does not check phone reachability.
pub fn preview_ready(tool: &mut Tool<'_>) -> (String, String) {
    let deploy = tool(19, "get_deployment", json!({}), true);
    assert!(
        deploy["bindingChecked"] == true
            && deploy["preview"] == true
            && deploy["scope"] == "macConnection"
            && deploy["approvalMethod"] == "pairedIPhone"
            && deploy["app"] == true
            && deploy["phoneRevoked"] == false
            && deploy["stopped"] == false
            && deploy["recoveryRequired"] == false
    );
    let project = deploy["name"].as_str().filter(|s| !s.is_empty()).unwrap();
    let ops = tool(20, "mac_list_operations", json!({}), true);
    let policy = &ops["approvalPolicy"]["operations"]["network.socks"];
    assert!(
        ops["preview"] == true && ops["project"] == project && policy["effect"] == "simulation"
    );
    let mut targets = ops["network"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["operation"] == "network.socks");
    let target = targets
        .next()
        .expect("register a SOCKS preview target in network.json");
    let resource = target["resource"].as_str().unwrap();
    assert!(targets.next().is_none() && resource.starts_with("preview|"));
    let ready = tool(
        18,
        "mac_check_network",
        json!({"operation":"network.socks","resource":resource}),
        true,
    );
    assert_eq!(
        ready,
        json!({"project":project, "preview":true, "scope":"macConnection",
        "operation":"network.socks","resource":resource,"readiness":"ready"})
    );
    (project.to_owned(), resource.to_owned())
}

fn start_preview(tool: &mut Tool<'_>, service: &Path, reason: &str) -> (devkey::Scope, fs::File) {
    let (project, resource) = preview_ready(tool);
    let journal = service.join("pending-network.json");
    assert!(!journal.try_exists().unwrap(), "finish other tests first");
    let mut audit = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(service.join("audit.jsonl"))
        .unwrap();
    assert!(audit.metadata().unwrap().is_file());
    audit.seek(SeekFrom::End(0)).unwrap();
    let grant = tool(
        21,
        "mac_request_network",
        json!({"operation":"network.socks","reason":reason}),
        true,
    );
    assert!(
        grant["state"] == "waiting" && grant["remaining"] == 0 && grant["revokedByPhone"] == false
    );
    let scope: devkey::Scope = serde_json::from_value(grant["scope"].clone()).unwrap();
    assert_eq!(grant["checkCode"], scope.check_code());
    assert_eq!(scope.operation, "network.socks");
    assert_eq!(scope.resource, resource);
    assert_eq!(scope.reason, reason);
    assert_eq!(scope.project, project);
    let at = devkey::now();
    assert!(scope.deadline > at && scope.deadline - at <= 120);
    let id = &scope.id;
    assert!(!id.is_empty() && !scope.session.is_empty() && scope.uid == unsafe { libc::geteuid() });
    (scope, audit)
}

fn locked_pending(
    tool: &mut Tool<'_>,
    scope: &devkey::Scope,
    mut checkpoint: impl FnMut(Checkpoint),
) {
    let id = &scope.id;
    checkpoint(Checkpoint::Start);
    // The user has reviewed this ID on the Mac before locking. A phone
    // decision made before the locked waiting state invalidates the test.
    let pending = tool(22, "mac_status", json!({"id":id}), true);
    assert!(
        pending["scope"] == json!(scope)
            && pending["state"] == "waiting"
            && pending["remaining"] == 0
            && pending["revokedByPhone"] == false
            && devkey::now() < scope.deadline,
        "expected the same pending request after locking, do not decide early"
    );
    checkpoint(Checkpoint::Waiting);
}

fn events(mut audit: fs::File, service: &Path) -> Vec<Value> {
    use std::os::unix::fs::MetadataExt;
    let original = audit.metadata().unwrap();
    let current = service.join("audit.jsonl").symlink_metadata().unwrap();
    assert!(
        current.is_file() && (original.dev(), original.ino()) == (current.dev(), current.ino())
    );
    let mut bytes = Vec::new();
    (&mut audit).take(65537).read_to_end(&mut bytes).unwrap();
    assert!(bytes.len() <= 65536 && bytes.ends_with(b"\n"));
    BufReader::new(&bytes[..])
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).expect("invalid event"))
        .collect()
}

// Keep this path separate from positive authorization. Even an unexpected
// approval is only ever followed by scoped cleanup, never mac_perform.
pub fn deny_probe(
    tool: &mut Tool<'_>,
    service: &Path,
    mut lock: Option<&mut dyn FnMut(Checkpoint) -> bool>,
    prompt: impl FnOnce(&devkey::Scope),
) -> devkey::Scope {
    let reason = if lock.is_some() {
        "Codex 模拟 SOCKS 锁屏验收，仅拒绝，请勿批准"
    } else {
        "Codex 模拟 SOCKS 验收，仅拒绝，请勿批准"
    };
    let (scope, audit) = start_preview(tool, service, reason);
    let id = &scope.id;
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        prompt(&scope);
        if let Some(check) = lock.as_mut() {
            locked_pending(tool, &scope, |point| assert!(check(point)));
        }
        wait_state(tool, &scope, 30, "waiting", "denied", scope.deadline, false);
        if let Some(check) = lock.as_mut() {
            assert!(check(Checkpoint::Denied));
        }
    }));
    let done = tool(801, "mac_finish", json!({"id":id}), true);
    attempt.unwrap_or_else(|error| std::panic::resume_unwind(error));
    assert_eq!(
        done,
        json!({"finished":true,"preview":true,"id":id,"stateBeforeFinish":"denied",
        "auditRecorded":true,"restoredOnFinish":false,"appliedCallId":null})
    );
    let report = tool(803, "get_status", json!({"finishId":id}), true);
    assert!(
        report["finishReceipt"] == done
            && report.get("task") == Some(&Value::Null)
            && report["liveGrants"] == 0
            && report.get("networkRecovery").is_none()
    );
    assert!(!service.join("pending-network.json").try_exists().unwrap());
    let rows = events(audit, service);
    assert!(
        rows.len() == 3
            && rows
                .iter()
                .zip(["requested", "deny", "finished"])
                .all(|(row, action)| row["id"] == *id && row["event"] == action),
        "expected only the request, phone denial and finish"
    );
    if let Some(check) = lock {
        assert!(check(Checkpoint::Finished));
    }
    scope
}

pub fn check_denial(command: &mut Command, scope: &devkey::Scope) {
    let output = command
        .args(["check-network-recovery", &scope.id, &scope.check_code()])
        .output()
        .expect("cannot read local denial evidence");
    // The helper deliberately returns nonzero when no change was applied.
    // Only the exact negative result and matching zero-attempt record count.
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        output.stderr,
        b"Error: recovery not confirmed, inspect status and network settings\n"
    );
    let expected = json!({"id":scope.id,"preview":true,"operation":"network.socks","state":"denied",
        "progress":{"attempt":0,"recovery":"noRecord"},"readiness":"ready",
        "stopped":false,"recoveryRequired":false,"confirmed":false});
    assert_eq!(output.stdout, format!("{expected}\n").as_bytes());
}

pub fn probe(
    tool: &mut Tool<'_>,
    service: &Path,
    wake: bool,
    mut lock: Option<&mut dyn FnMut(Checkpoint) -> bool>,
    mut prompt: impl FnMut(&devkey::Scope, &str),
) -> (devkey::Scope, String) {
    let locked = lock.is_some();
    assert!(!locked || !wake);
    let mut checkpoint = |step| {
        assert!(
            lock.as_mut().is_none_or(|check| check(step)),
            "missing or interrupted lock evidence at {step:?}"
        );
    };
    let reason = if locked {
        "Codex 模拟 SOCKS 锁屏验收，执行后请在手机撤销"
    } else if wake {
        "Codex 模拟 SOCKS 测试，唤醒后恢复"
    } else {
        "Codex 模拟 SOCKS 测试，手机撤销后恢复"
    };
    let (scope, audit) = start_preview(tool, service, reason);
    let id = &scope.id;
    let journal = service.join("pending-network.json");
    let mut finished = false;
    let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if locked {
            prompt(&scope, "lock");
            locked_pending(tool, &scope, &mut checkpoint);
        }
        // A paired user could act before the prompt. Never dispatch a mutation
        // until the operator has had the opportunity to compare the scope.
        prompt(&scope, "once");
        wait_state(tool, &scope, 30, "waiting", "active", scope.deadline, false);
        checkpoint(Checkpoint::Approved);
        let query = json!({"step":{"id":id,"callId":"probe"}});
        let status = tool(399, "get_status", query.clone(), true);
        assert_eq!(
            status["step"],
            json!({"id":id,"callId":"probe","expectedRemaining":1,"receipt":null,"guardRequired":false})
        );
        checkpoint(Checkpoint::Performing);
        let receipt = tool(
            400,
            "mac_perform",
            json!({"id":id,"callId":"probe","expectedRemaining":1}),
            true,
        );
        assert_eq!(receipt["expectedRemaining"], 1);
        let recorded = tool(401, "get_status", query, true);
        assert_eq!(recorded["step"]["receipt"], receipt);
        assert_eq!(recorded["step"]["guardRequired"], true);
        assert_eq!(receipt["preview"], true);
        assert_eq!(receipt["ok"], true);
        assert_eq!(receipt["state"], "applied");
        assert_eq!(receipt["auditRecorded"], true);
        assert!(journal.try_exists().unwrap());
        let live = tool(402, "mac_current_task", json!({}), true);
        assert!(
            live["preview"] == true
                && live["grant"]["scope"] == json!(scope)
                && live["grant"]["state"] == "applied"
                && live["appliedCallId"] == "probe"
                && live["networkConfirmed"] == true,
            "cannot confirm the applied SOCKS round"
        );
        let pin = live["roundCheck"].as_str().expect("missing round check");
        let uuid = pin.strip_prefix("nr1-").expect("invalid round check");
        assert!(
            uuid::Uuid::parse_str(uuid)
                .is_ok_and(|v| v.get_version_num() == 4 && v.to_string() == uuid)
        );
        checkpoint(Checkpoint::Applied);
        prompt(&scope, if wake { "wake" } else { "revoke" });
        wait_state(
            tool,
            &scope,
            410,
            "applied",
            "revoked",
            receipt["until"].as_u64().unwrap(),
            !wake,
        );
        checkpoint(Checkpoint::Revoked);
        assert!(!journal.try_exists().unwrap(), "restoration incomplete");
        tool(
            800,
            "mac_perform",
            json!({"id":id,"callId":"after","expectedRemaining":1}),
            false,
        );
        let done = tool(801, "mac_finish", json!({"id":id}), true);
        assert_eq!(
            done,
            json!({"finished":true,"preview":true,"id":id,"stateBeforeFinish":"revoked",
        "auditRecorded":true,"restoredOnFinish":false,"appliedCallId":null})
        );
        finished = true;
        let report = tool(
            803,
            "get_status",
            json!({"recovery":{
                "id":id,"operation":scope.operation,"checkCode":scope.check_code(),"roundCheck":pin
            }}),
            true,
        );
        assert!(
            report["finishReceipt"] == done
                && report["networkRecovery"]
                    == json!({
                        "id":id,"preview":true,"operation":"network.socks","state":"revoked",
                        "progress":{"attempt":1,"recovery":"restored"},"readiness":"ready",
                        "roundMatched":true,"confirmed":true
                    }),
            "originating Codex connection did not confirm SOCKS recovery"
        );
        let events = events(audit, service);
        assert!(
            check_events(&events, id, wake),
            "incomplete or concurrent audit sequence"
        );
        checkpoint(Checkpoint::Finished);
        pin.to_owned()
    }));
    let pin = attempt.unwrap_or_else(|error| {
        if !finished {
            // No unscoped finish: a delayed failure cannot stop a newer task.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tool(802, "mac_finish", json!({"id":id}), true)
            }));
        }
        std::panic::resume_unwind(error);
    });
    println!("已核实本次模拟审批、单次执行、撤销、恢复、再次执行被拒和审计顺序。");
    (scope, pin)
}

pub fn check_locked_round(command: &mut Command, scope: &devkey::Scope, pin: &str) {
    let output = command
        .args([
            "check-network-recovery",
            &scope.id,
            &scope.check_code(),
            "--round",
            "network.socks",
            pin,
        ])
        .output()
        .expect("cannot read local recovery evidence");
    let report: Value = serde_json::from_slice(&output.stdout).expect("invalid recovery reply");
    assert!(
        output.status.success() && output.stderr.is_empty() && locked_recovery(&report, &scope.id),
        "local recovery not confirmed"
    );
}

pub fn locked_recovery(report: &Value, id: &str) -> bool {
    report
        == &json!({"id":id,"preview":true,"operation":"network.socks","state":"revoked",
        "progress":{"attempt":1,"recovery":"restored"},"readiness":"ready",
        "stopped":false,"recoveryRequired":false,"roundMatched":true,"confirmed":true})
}
