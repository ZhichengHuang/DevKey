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
impl Home {
    fn command(&self) -> Command {
        let mut c = Command::new(
            std::env::var_os("DEVKEY_TEST_HELPER")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_devkey").into()),
        );
        c.env("DEVKEY_HOME", &self.0);
        c
    }
    fn spawn(&self, args: &[&str]) -> Process {
        let mut child = self
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Process(child, stdout)
    }
}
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
    // Real hosts can close stdin without killing the helper. Keep the
    // process handle and stdout open so a forced kill cannot mask a leak.
    fn end_input(&mut self) {
        drop(self.0.stdin.take());
        wait_for(|| self.0.try_wait().unwrap().is_some_and(|s| s.success()));
        let mut tail = String::new();
        assert_eq!(self.1.read_line(&mut tail).unwrap(), 0);
    }

    fn watch_stopped(&mut self) {
        wait_for(|| self.0.try_wait().unwrap().is_some_and(|s| !s.success()));
        assert_eq!(self.1.read_line(&mut String::new()).unwrap(), 0);
    }

    fn cancel_wait(&mut self, params: &Value) {
        let stdin = self.0.stdin.as_mut().unwrap();
        let cancel = |id: Value| json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}});
        let wait = json!({"jsonrpc":"2.0","id":"42","method":"tools/call","params":params});
        let queued = json!({"jsonrpc":"2.0","id":43,"method":"ping"});
        let ping = json!({"jsonrpc":"2.0","id":44,"method":"ping"});
        // A numeric ID does not cancel the string ID. Cancel a queued
        // request and then the active wait, preserving the remaining ping.
        let started = std::time::Instant::now();
        for frame in [
            wait,
            cancel(json!(42)),
            queued,
            cancel(json!(43)),
            ping,
            cancel(json!("42")),
        ] {
            writeln!(stdin, "{frame}").unwrap();
        }
        let res: Value = serde_json::from_str(&self.line()).unwrap();
        assert_eq!(res, json!({"jsonrpc":"2.0","id":44,"result":{}}));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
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
fn wait_for(mut check: impl FnMut() -> bool) {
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
    let command = || home.command();
    let spawn = |args: &[&str]| home.spawn(args);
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
    // Set up the observer before any requests. After a restart it must
    // establish a fresh connection using the same reviewed binding.
    let startup = command().arg("codex-startup-config").output().unwrap();
    assert!(startup.status.success());
    let config = String::from_utf8(startup.stdout).unwrap();
    assert!(config.starts_with("[mcp_servers.devkey_startup]"));
    let args: Vec<String> = serde_json::from_str(
        config
            .lines()
            .find_map(|line| line.strip_prefix("args = "))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(args[0], "mcp-startup");
    assert_eq!(args.len(), 2);
    let startup_args = [args[0].as_str(), args[1].as_str()];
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
        5
    );
    let listed = mcp.rpc("tools/list", json!({}));
    let schema = |name: &str| {
        &listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap()["inputSchema"]
    };
    assert_eq!(schema("get_status")["maxProperties"], 1);
    assert_eq!(
        schema("get_status")["properties"]["reviewId"]["minLength"],
        36
    );
    assert_eq!(
        schema("get_status")["properties"]["finishId"]["minLength"],
        36
    );
    for name in [
        "mac_request",
        "mac_request_network",
        "provider_request_models",
        "request_capability",
    ] {
        let field = &schema(name)["properties"]["requestGuard"];
        assert_eq!(field["type"], "string");
        assert_eq!(field["minLength"], 36);
        assert_eq!(field["maxLength"], 36);
    }
    let recovery = &schema("get_status")["properties"]["recovery"];
    assert_eq!(recovery["additionalProperties"], false);
    assert_eq!(
        recovery["required"],
        json!(["id", "checkCode", "operation", "roundCheck"])
    );
    assert_eq!(
        recovery["properties"]["operation"]["enum"],
        json!([
            "network.dns",
            "network.http",
            "network.https",
            "network.socks",
            "network.vpn"
        ])
    );
    assert_eq!(recovery["properties"]["roundCheck"]["minLength"], 40);
    let step = &schema("get_status")["properties"]["step"];
    assert_eq!(step["additionalProperties"], false);
    assert_eq!(step["required"], json!(["id", "callId"]));
    let guard = &schema("mac_perform")["properties"]["expectedRemaining"];
    assert_eq!(guard["minimum"], 1);
    assert_eq!(guard["maximum"], 10);
    assert_eq!(guard["type"], "integer");
    assert_eq!(
        schema("mac_check_network")["required"],
        json!(["operation", "resource"])
    );
    let registered = mcp.tool("mac_list_operations", json!({}))["network"][0].clone();
    for name in [
        "get_deployment",
        "get_status",
        "list_capabilities",
        "mac_check_network",
    ] {
        let item = listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap();
        assert_eq!(
            item["annotations"],
            json!({"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false})
        );
        assert_eq!(item["inputSchema"]["additionalProperties"], false);
        let mut params = json!({"name":name});
        if name == "mac_check_network" {
            params["arguments"] =
                json!({"operation":registered["operation"],"resource":registered["resource"]});
        }
        let reply = mcp.rpc("tools/call", params);
        assert_eq!(reply["isError"], false);
        assert_eq!(reply["structuredContent"]["scope"], "macConnection");
        if name == "get_deployment" {
            assert_eq!(reply["structuredContent"]["bindingChecked"], false);
        }
        assert_eq!(
            serde_json::from_str::<Value>(reply["content"][0]["text"].as_str().unwrap()).unwrap(),
            reply["structuredContent"]
        );
        let rejected = mcp.rpc(
            "tools/call",
            json!({"name":name,"arguments":{"session":"other"}}),
        );
        assert_eq!(rejected["isError"], true);
        assert!(rejected.get("structuredContent").is_none());
    }
    let requested=mcp.rpc("tools/call",json!({"name":"request_capability","arguments":{"capability":"service.restart","why":"ticketed review"}}));
    let first = &requested["structuredContent"];
    assert_eq!(first["state"], "pending");
    let changed = mcp.rpc(
        "tools/call",
        json!({"name":"add_reason","arguments":{"ticket":first["ticket"],"why":"ticketed build"}}),
    );
    assert_eq!(changed["structuredContent"]["reasonRevision"], 1);
    let query = json!({"name":"wait_for_approval","arguments":{"ticket":changed["structuredContent"]["ticket"],"seconds":0}});
    assert_eq!(
        mcp.rpc("tools/call", query.clone())["structuredContent"],
        changed["structuredContent"]
    );
    let mut other = spawn(&["mcp"]);
    assert_eq!(other.rpc("tools/call", query)["isError"], true);
    mcp.tool("mac_finish", json!({}));
    let abandoned_ask = other.tool(
        "request_capability",
        json!({"capability":"service.restart","why":"cancel ticket wait"}),
    );
    let abandoned_scope: Scope =
        serde_json::from_value(other.tool("mac_current_task", json!({}))["grant"]["scope"].clone())
            .unwrap();
    let pending = json!({"name":"wait_for_approval","arguments":{"ticket":abandoned_ask["ticket"],"seconds":50}});
    writeln!(
        other.0.stdin.as_mut().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":pending})
    )
    .unwrap();
    sleep(Duration::from_millis(100));
    other.end_input();
    wait_for(|| {
        let out = command().arg("status").output().unwrap();
        out.status.success()
            && serde_json::from_slice::<Value>(&out.stdout).unwrap()["grants"] == json!([])
    });
    post(
        addr,
        &signed(
            &approver,
            "once",
            &abandoned_scope.id,
            &abandoned_scope.message("once"),
        ),
        403,
    );
    // Disconnect while the server is waiting. Another client cannot
    // observe the request, and the abandoned phone signature must fail.
    let mut abandoned = spawn(&["mcp"]);
    let old = abandoned.tool("mac_request", json!({"reason":"disconnect while waiting"}));
    let scope: Scope = serde_json::from_value(old["scope"].clone()).unwrap();
    let unrelated = mcp.tool("get_status", json!({}));
    assert_eq!(unrelated["waiting"], json!([]));
    assert!(unrelated["task"].is_null());
    assert!(!unrelated.to_string().contains(&scope.id));
    let wait = json!({"name":"mac_wait_for_approval","arguments":{"id":scope.id}});
    assert_eq!(mcp.rpc("tools/call", wait.clone())["isError"], true);
    writeln!(
        abandoned.0.stdin.as_mut().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":wait})
    )
    .unwrap();
    sleep(Duration::from_millis(100));
    abandoned.end_input();
    wait_for(|| {
        let out = command().arg("status").output().unwrap();
        out.status.success()
            && serde_json::from_slice::<Value>(&out.stdout).unwrap()["grants"] == json!([])
    });
    post(
        addr,
        &signed(&approver, "once", &scope.id, &scope.message("once")),
        403,
    );
    use devkey::round_guard::{self, Failure, Mode, Stop};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mode = Mode::Preview(&home.0);
    let journal = home.0.join("pending-network.json");
    let check = |state: &str| {
        let res = command().arg("check-network").output().unwrap();
        assert!(res.status.success());
        let summary: Value = serde_json::from_slice(&res.stdout).unwrap();
        assert_eq!(summary["preview"], true);
        let checks = summary["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 5);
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
        ("network.http", "disconnect"),
        ("network.https", "disconnect"),
        ("network.socks", "disconnect"),
        ("network.dns", "disconnect"),
        ("network.https", "crash"),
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
        let entry = post(addr, &inbox, 200)["grants"][0].clone();
        assert_eq!(entry["scope"], g["scope"]);
        assert_eq!(entry["networkReceipt"], true);
        assert_eq!(entry["networkBaseline"], true);
        post(addr, &inbox, 403);
        post(
            addr,
            &signed(&reader, "once", &s.id, &s.message("once")),
            403,
        );
        let decision = signed(&approver, "once", &s.id, &s.message("once"));
        let query = || {
            use devkey_protocol::receipt;
            let digest = receipt::digest(&serde_json::from_value(decision.clone()).unwrap());
            let id = format!("{}:{}:{digest}", now(), random());
            signed(&reader, receipt::QUERY, &id, &receipt::message(&s.mac, &id))
        };
        let progress = || {
            use devkey_protocol::receipt;
            let digest = receipt::digest(&serde_json::from_value(decision.clone()).unwrap());
            let id = format!("{}:{}:{digest}", now(), random());
            signed(
                &reader,
                receipt::NETWORK_QUERY,
                &id,
                &receipt::network_message(&s.mac, &id),
            )
        };
        assert_eq!(post(addr, &decision, 200)["state"], "active");
        post(addr, &decision, 403);
        let result = mcp.tool("mac_perform", json!({"id":s.id,"callId":"first"}));
        assert_eq!(result["preview"], true);
        assert_eq!(result["state"], "applied");
        assert!(journal.exists());
        check("busy");
        let task = mcp.tool("mac_current_task", json!({}));
        assert_eq!(task["grant"]["scope"], g["scope"]);
        assert_eq!(task["receipts"]["first"], result);
        assert_eq!(task["networkConfirmed"], true);
        let pin = task["roundCheck"].as_str().unwrap();
        let start_watch = || {
            let mut observer = spawn(&["watch-network-round", op, "15"]);
            writeln!(observer.0.stdin.as_mut().unwrap(), "{pin}").unwrap();
            let ready: Value = serde_json::from_str(&observer.line()).unwrap();
            let id = ready["watchId"].as_str().unwrap();
            assert!(round_guard::valid_round(op, &format!("nr1-{id}")));
            assert_ne!(format!("nr1-{id}"), pin);
            assert_eq!(
                ready,
                json!({"event":"ready","operation":op,"preview":true,
                                     "seconds":15,"watchId":id})
            );
            (observer, ready)
        };
        let (mut observer, mut event) = start_watch();
        let id = event["watchId"].as_str().unwrap();
        if exit == "finish" {
            // A different observer's completion must fail even with its
            // input held open. EOF without completion is also a failure.
            let (mut other, _) = start_watch();
            // The helper can exit at the first mismatched byte. writeln!
            // may split the ID and LF across writes and race a broken pipe.
            // Submit this short frame in one atomic pipe write (< PIPE_BUF).
            let stale = format!("done {id}\n");
            assert_eq!(
                other
                    .0
                    .stdin
                    .as_mut()
                    .unwrap()
                    .write(stale.as_bytes())
                    .unwrap(),
                stale.len()
            );
            other.watch_stopped();
            // Even a single wrong prefix byte must stop the observer
            // immediately, without waiting for the rest of a line or EOF.
            let (mut partial, _) = start_watch();
            partial.0.stdin.as_mut().unwrap().write_all(b"x").unwrap();
            partial.watch_stopped();
            let (mut incomplete, _) = start_watch();
            drop(incomplete.0.stdin.take());
            incomplete.watch_stopped();
        }
        writeln!(observer.0.stdin.as_mut().unwrap(), "done {id}").unwrap();
        drop(observer.0.stdin.take());
        event["event"] = json!("checked");
        assert_eq!(
            serde_json::from_str::<Value>(&observer.line()).unwrap(),
            event
        );
        observer.end_input();
        // Check the library against the real preview socket, with the
        // caller's original MCP still holding the applied setting.
        assert_eq!(
            runtime.block_on(round_guard::run(mode, op, pin, 5, || async {
                Ok::<_, ()>(42)
            })),
            Ok(42)
        );
        let output = command()
            .args(["check-network-round", op, pin, "5"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{op} {:?}", output.stderr);
        let mut report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(
            report
                .as_object_mut()
                .unwrap()
                .remove("secondsLeft")
                .unwrap()
                .as_u64()
                .unwrap()
                > 5
        );
        assert_eq!(
            report,
            json!({"operation":op,"networkConfirmed":true,"preview":true,"until":result["until"]})
        );
        assert!(journal.exists());
        let proof = query();
        let received = post(addr, &proof, 200);
        assert_eq!(received["state"], "applied");
        assert_eq!(received["id"], s.id);
        assert_eq!(received["action"], "once");
        assert!(received.get("receipts").is_none() && received.get("scope").is_none());
        post(addr, &proof, 403);
        let detail = progress();
        assert_eq!(
            post(addr, &detail, 200),
            json!({"decision":received,"preview":true,"progress":{"attempt":1,"recovery":"pending"}})
        );
        post(addr, &detail, 403);
        let local_check = |code: &str| {
            command()
                .args(["check-network-recovery", &s.id, code])
                .output()
                .unwrap()
        };
        if exit == "disconnect" {
            let mut observer = spawn(&startup_args);
            let active = observer.tool("get_startup_recovery", json!({}));
            assert_eq!(
                active,
                json!({"preview":true, "startupRecovery":null,"networkPending":true,
                "recoveryRequired":false,"stopped":false,"requestMatched":false,
                "currentSettingsChecked":false,"resumeAllowed":false})
            );
            observer.end_input();
            // Only the caller-held last-round values cross the disconnect.
            let profile = command().arg("codex-recovery-config").output().unwrap();
            assert!(profile.status.success());
            let config = String::from_utf8(profile.stdout).unwrap();
            assert!(config.starts_with("[mcp_servers.devkey_recovery]"));
            assert!(!config.contains(pin) && !config.contains(&s.id));
            let args: Vec<String> = serde_json::from_str(
                config
                    .lines()
                    .find_map(|l| l.strip_prefix("args = "))
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(args[0], "mcp-recovery");
            assert_eq!(args.len(), 2);
            let config_args = [args[0].as_str(), args[1].as_str()];
            let mut check = spawn(&config_args);
            let name = "check_network_recovery";
            let lookup =
                json!({"id":s.id, "operation":op, "checkCode":s.check_code(),"roundCheck":pin});
            let tools = check.rpc("tools/list", json!({}));
            assert_eq!(tools["tools"].as_array().unwrap().len(), 1);
            assert_eq!(tools["tools"][0]["name"], name);
            assert_eq!(tools["tools"][0]["annotations"]["readOnlyHint"], true);
            let live = check.tool(name, lookup.clone());
            assert_eq!(live["confirmed"], false);
            assert_eq!(live["readiness"], "busy");
            assert_eq!(live["progress"]["recovery"], "pending");
            assert_eq!(live["finishReceiptChecked"], false);
            if op == "network.vpn" {
                let mut observing = lookup.clone();
                observing["observe"] = json!(true);
                check.cancel_wait(&json!({"name":name,"arguments":observing}));
                assert_eq!(check.tool(name, lookup.clone()), live);
            }
            check.end_input();
            assert!(journal.exists());
            let current = local_check(&s.check_code());
            assert!(!current.status.success());
            let r: Value = serde_json::from_slice(&current.stdout).unwrap();
            assert_eq!(r["confirmed"], false);
            assert_eq!(r["progress"]["recovery"], "pending");
            assert_eq!(r["readiness"], "busy");
            let mut parallel = spawn(&["mcp"]);
            assert!(parallel.tool("mac_current_task", json!({}))["grant"].is_null());
            // Losing the original owner while an async test is waiting
            // must drop that test, even though this observer remains open.
            let (mut pending, _) = start_watch();
            let observe = |input: Value| {
                let mut child = command()
                    .args(["check-network-recovery", "--stdin", "--observe"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
                child
            };
            let watching = (op == "network.vpn").then(|| {
                let unbound = observe(json!([s.id, s.check_code()]))
                    .wait_with_output()
                    .unwrap();
                assert!(!unbound.status.success() && unbound.stdout.is_empty());
                observe(json!([s.id, s.check_code(), "--round", op, pin]))
            });
            let outcome = runtime.block_on(round_guard::run(mode, op, pin, 15, || async move {
                drop(mcp);
                std::future::pending::<Result<(), ()>>().await
            }));
            assert_eq!(outcome, Err(Failure::During(Stop::Unconfirmed)));
            pending.watch_stopped();
            wait_for(|| !journal.exists());
            assert_eq!(
                runtime.block_on(round_guard::run(
                    mode,
                    op,
                    pin,
                    5,
                    || -> std::future::Ready<Result<(), ()>> {
                        panic!("a restored round must not start another test")
                    }
                )),
                Err(Failure::Before(Stop::Unconfirmed))
            );
            assert_eq!(post(addr, &query(), 200)["state"], "finished");
            assert_eq!(
                post(addr, &progress(), 200)["progress"]["recovery"],
                "restored"
            );
            if op == "network.vpn" {
                use devkey_protocol::receipt;
                let digest = receipt::digest(&serde_json::from_value(decision.clone()).unwrap());
                let read = || {
                    let id = format!("{}:{}:{digest}", now(), random());
                    signed(
                        &reader,
                        receipt::BASELINE_QUERY,
                        &id,
                        &receipt::baseline_message(&s.mac, &id),
                    )
                };
                let before = fs::read(home.0.join("audit.jsonl")).unwrap();
                let request = read();
                let observation = post(addr, &request, 200);
                assert_eq!(
                    observation,
                    json!({"baseline":"ready","receipt":post(addr,&progress(),200)})
                );
                post(addr, &request, 403);
                assert_eq!(fs::read(home.0.join("audit.jsonl")).unwrap(), before);
            }
            let out = local_check(&s.check_code());
            assert!(out.status.success(), "{op}: {:?}", out.stderr);
            assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap(),
                json!({
                    "id":s.id,"operation":op,"preview":true,"state":"finished","confirmed":true,
                    "progress":{"attempt":1,"recovery":"restored"},"readiness":"ready",
                    "stopped":false,"recoveryRequired":false
                })
            );
            let bound = command()
                .args([
                    "check-network-recovery",
                    &s.id,
                    &s.check_code(),
                    "--round",
                    op,
                    pin,
                ])
                .output()
                .unwrap();
            assert!(bound.status.success());
            let bound_report: Value = serde_json::from_slice(&bound.stdout).unwrap();
            let mut expected: Value = serde_json::from_slice(&out.stdout).unwrap();
            expected["roundMatched"] = json!(true);
            assert_eq!(bound_report, expected);
            assert!(!bound_report.to_string().contains(pin));
            if let Some(watching) = watching {
                let output = watching.wait_with_output().unwrap();
                assert!(output.status.success(), "{:?}", output.stderr);
                assert!(output.stderr.is_empty());
                let report: Value = serde_json::from_slice(&output.stdout).unwrap();
                let samples = report["observation"]["samples"].as_u64().unwrap();
                assert!((3..=6).contains(&samples));
                let mut stable = expected.clone();
                stable["observation"] =
                    json!({"samples":samples,"confirmedSamples":3,"stable":true});
                stable["finishReceiptChecked"] = json!(false);
                stable["resumeAllowed"] = json!(false);
                assert_eq!(report, stable);
            }
            let mut wrong = s.check_code();
            wrong.replace_range(0..1, if wrong.starts_with('F') { "0" } else { "F" });
            // Re-open on a third control connection after the original MCP died.
            let mut check = spawn(&config_args);
            let before = fs::read(home.0.join("audit.jsonl")).unwrap();
            for (tool, query) in [
                ("mac_perform", json!({"id":s.id,"callId":"again"})),
                (
                    "mac_request_network",
                    json!({"operation":op,"reason":"never submit"}),
                ),
                ("mac_finish", json!({"id":s.id})),
                ("get_status", json!({})),
                (name, json!({"id":s.id,"checkCode":s.check_code()})),
                (
                    name,
                    json!({"id":s.id,"checkCode":wrong,"operation":op,"roundCheck":pin}),
                ),
                (
                    name,
                    json!({"id":s.id,"checkCode":s.check_code(),"operation":op,"roundCheck":format!("nr1-{}",random())}),
                ),
            ] {
                let r = check.rpc("tools/call", json!({"name":tool,"arguments":query}));
                assert_eq!(r["isError"], true);
                assert!(r.get("structuredContent").is_none());
                assert!(!r.to_string().contains(pin) && !r.to_string().contains(&s.id));
            }
            expected["finishReceiptChecked"] = json!(false);
            let success = check.rpc("tools/call", json!({"name":name,"arguments":lookup}));
            assert_eq!(success["structuredContent"], expected);
            assert!(
                !success.to_string().contains(pin)
                    && !success.to_string().contains(&s.check_code())
            );
            check.end_input();
            assert_eq!(before, fs::read(home.0.join("audit.jsonl")).unwrap());
            assert!(!journal.exists());
            let mismatch = local_check(&wrong);
            assert!(!mismatch.status.success() && mismatch.stdout.is_empty());
            mcp = spawn(&["mcp"]);
            assert!(mcp.tool("mac_current_task", json!({}))["grant"].is_null());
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
            assert!(state.get("startupRecovery").is_none());
            assert!(state.get("recoveryVerifyOnly").is_none());
            assert!(state.get("recoveryVerifyRecorded").is_none());
            // The preview driver forgets its simulated setting on restart.
            // A failed configuration load still recovers, but the next
            // successful launch has no new observation.
            let local = command().arg("status").output().unwrap();
            assert!(local.status.success());
            let local: Value = serde_json::from_slice(&local.stdout).unwrap();
            assert_eq!(local["recoveryVerifyOnly"], false);
            assert_eq!(local.get("recoveryVerifyRecorded"), Some(&Value::Null));
            let recovery = local.get("startupRecovery").unwrap();
            if exit == "crash" {
                let at = recovery["at"].as_u64().unwrap();
                assert!(at > 0 && at <= now());
                assert_eq!(
                    recovery,
                    &json!({"at":at, "preview":true, "operation":op,
                    "event":"network_baseline_confirmed","auditRecorded":true})
                );
            } else {
                assert!(recovery.is_null());
            }
            let mut observer = spawn(&startup_args);
            assert_eq!(
                observer.rpc("initialize", json!({}))["serverInfo"]["name"],
                "devkey-startup"
            );
            let name = "get_startup_recovery";
            let tools = observer.rpc("tools/list", json!({}));
            assert_eq!(tools["tools"].as_array().unwrap().len(), 1);
            assert_eq!(tools["tools"][0]["name"], name);
            for (tool, arguments) in [
                ("mac_perform", json!({})),
                ("check_network_recovery", json!({})),
                (name, json!({"id":s.id})),
                (name, Value::Null),
            ] {
                let rejected =
                    observer.rpc("tools/call", json!({"name":tool,"arguments":arguments}));
                assert_eq!(rejected["isError"], true);
                assert!(!rejected.to_string().contains(&s.id));
            }
            let result = observer.rpc("tools/call", json!({"name":name,"arguments":{}}));
            let expected = json!({"preview":true,"startupRecovery":recovery,"networkPending":false,
                "recoveryRequired":false,"stopped":false,"requestMatched":false,
                "currentSettingsChecked":false,"resumeAllowed":false});
            assert_eq!(
                result,
                json!({"isError":false,"structuredContent":expected,
                "content":[{"type":"text","text":expected.to_string()}]})
            );
            observer.end_input();
            // The connection binding was captured before the crash. Only
            // this service's own startup can supply a matching target.
            let mut baseline = spawn(&["mcp-baseline", startup_args[1]]);
            let fresh = baseline.tool("check_startup_baseline", json!({}));
            let mut expected = expected;
            let matched = exit == "crash";
            expected["targetMatched"] = json!(matched);
            expected["currentSettingsChecked"] = json!(matched);
            expected["readiness"] = json!(matched.then_some("ready"));
            assert_eq!(fresh, expected);
            baseline.end_input();
            post(addr, &decision, 403);
            post(addr, &query(), 403);
            post(addr, &progress(), 403);
            let lost = local_check(&s.check_code());
            assert!(!lost.status.success() && lost.stdout.is_empty());
            mcp = spawn(&["mcp"]);
            assert!(mcp.tool("mac_current_task", json!({}))["grant"].is_null());
            continue;
        }
        if exit == "terminate" {
            break;
        }
        if exit == "revoke" {
            let (mut pending, _) = start_watch();
            let outcome = runtime.block_on(round_guard::run(mode, op, pin, 15, || async {
                assert_eq!(
                    post(
                        addr,
                        &signed(&approver, "revoke", &s.id, &s.message("revoke")),
                        200
                    )["state"],
                    "revoked"
                );
                std::future::pending::<Result<(), ()>>().await
            }));
            assert_eq!(outcome, Err(Failure::During(Stop::Unconfirmed)));
            pending.watch_stopped();
            assert!(!journal.exists());
        }
        assert_eq!(mcp.tool("mac_finish", json!({}))["finished"], true);
        assert_eq!(
            post(addr, &progress(), 200)["progress"]["recovery"],
            "restored"
        );
        assert_eq!(
            post(addr, &query(), 200)["state"],
            if exit == "revoke" {
                "revoked"
            } else {
                "finished"
            }
        );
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
    assert_eq!(audit.matches("network_restored").count(), 8);
    assert_eq!(audit.matches("network_baseline_confirmed").count(), 4);
}

#[test]
fn retiring_a_phone_stops_active_work_and_survives_restart_and_config_rollback() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let command = |args: &[&str]| home.command().args(args).output().unwrap();
    let success = |args: &[&str]| {
        let res = command(args);
        assert!(
            res.status.success(),
            "{}",
            String::from_utf8_lossy(&res.stderr)
        );
        String::from_utf8(res.stdout).unwrap().trim().to_owned()
    };
    let status = || serde_json::from_str::<Value>(&success(&["status"])).unwrap();
    let serve = || {
        let server = home.spawn(&["serve"]);
        wait_for(|| command(&["status"]).status.success());
        server
    };
    let make = || SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let (old_read, old_sign, new_read, new_sign) = (make(), make(), make(), make());
    let public =
        |key: &SigningKey| B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
    let pair = |r: &SigningKey, a: &SigningKey| format!("{}.{}", public(r), public(a));
    let fingerprint = |r: &SigningKey, a: &SigningKey| {
        devkey_protocol::phone_keys(&public(r), &public(a))
            .unwrap()
            .1
    };
    let old = fingerprint(&old_read, &old_sign);
    let new = fingerprint(&new_read, &new_sign);
    assert_ne!(old, fingerprint(&old_sign, &old_read));
    let next = pair(&new_read, &new_sign);
    assert_eq!(success(&["phone-id", &next]), new);
    assert!(!command(&["phone-id", "bad"]).status.success());
    success(&["init", "Device", &pair(&old_read, &old_sign)]);
    let config = home.0.join("config.json");
    let original = fs::read(&config).unwrap();
    fs::write(
        home.0.join("network.json"),
        include_str!("../macos/network.example.json"),
    )
    .unwrap();
    assert!(!command(&["replace-phone", &old, &next]).status.success());
    let authority = serve();
    let mut bridge = home.spawn(&["bridge", "0"]);
    let addr = bridge.line().parse().unwrap();
    let pairing = success(&["pairing"]);
    let (mac, pin) = pairing.split_once('.').unwrap();
    let read = |reader: &SigningKey, mac: &str, expected| {
        let nonce = format!("{}:{}", now(), random());
        let packet = signed(
            reader,
            "inbox",
            &nonce,
            &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
        );
        support::encrypted(pin, addr, &packet, expected)
    };
    assert_eq!(status()["phoneId"], old);
    assert!(!command(&["revoke-phone", &new]).status.success());
    assert_eq!(read(&old_read, mac, 200)["phoneRevoked"], false);
    let mut mcp = home.spawn(&["mcp"]);
    let g = mcp.tool(
        "mac_request_network",
        json!({"operation":"network.dns","reason":"phone loss"}),
    );
    let s: Scope = serde_json::from_value(g["scope"].clone()).unwrap();
    let approval = signed(&old_sign, "once", &s.id, &s.message("once"));
    support::encrypted(pin, addr, &approval, 200);
    mcp.tool("mac_perform", json!({"id":s.id,"callId":"apply"}));
    let journal = home.0.join("pending-network.json");
    assert!(journal.exists());
    assert_eq!(
        mcp.rpc(
            "tools/call",
            json!({"name":"revoke-phone","arguments":{"phoneId":old}})
        )["isError"],
        true
    );
    assert!(!status()["stopped"].as_bool().unwrap());
    success(&["revoke-phone", &old]);
    success(&["revoke-phone", &old]);
    assert!(!journal.exists());
    assert_eq!(status()["grants"][0]["state"], "revoked");
    assert_eq!(status()["revocationSaved"], true);
    assert_eq!(
        mcp.rpc(
            "tools/call",
            json!({"name":"mac_request","arguments":{"reason":"new"}})
        )["isError"],
        true
    );
    assert!(!command(&["pairing"]).status.success());
    assert!(!command(&["replace-phone", &old, &next]).status.success());
    read(&old_read, mac, 403);
    support::encrypted(pin, addr, &approval, 403);
    drop(mcp);
    drop(authority);
    let registry = home.0.join("revoked-keys.json");
    assert_eq!(fs::metadata(&registry).unwrap().mode() & 0o777, 0o600);
    let saved = fs::read(&registry).unwrap();
    let ids: Vec<String> = serde_json::from_slice(&saved).unwrap();
    assert_eq!(ids.len(), 2);
    let mirror = home.0.join("revoked-keys.mirror.json");
    let floor = home.0.join("revocation-floor.json");
    assert_eq!(fs::read(&mirror).unwrap(), saved);
    assert_eq!(fs::read(&floor).unwrap(), b"2");
    // Upgrade from the single-file registry used by older installations.
    fs::remove_file(&mirror).unwrap();
    fs::remove_file(&floor).unwrap();
    let restarted = serve();
    assert_eq!(fs::read(&mirror).unwrap(), saved);
    assert_eq!(fs::read(&floor).unwrap(), b"2");
    assert_eq!(status()["stopped"], true);
    assert_eq!(status()["phoneRevoked"], true);
    read(&old_read, mac, 403);
    drop(restarted);
    for bad in [
        pair(&old_read, &new_sign),
        pair(&new_read, &old_sign),
        pair(&old_sign, &old_read),
        pair(&old_sign, &new_sign),
    ] {
        assert!(!command(&["replace-phone", &old, &bad]).status.success());
        assert_eq!(fs::read(&config).unwrap(), original);
    }
    fs::write(&journal, b"{}").unwrap();
    assert!(!command(&["replace-phone", &old, &next]).status.success());
    fs::remove_file(&journal).unwrap();
    assert_eq!(success(&["replace-phone", &old, &next]), new);
    let replacement = serve();
    let new_state = status();
    assert_eq!(new_state["phoneRevoked"], false);
    assert_eq!(new_state["phoneId"], new);
    assert_eq!(new_state["project"], "Device");
    let new_mac = new_state["mac"].as_str().unwrap();
    assert_ne!(mac, new_mac);
    read(&old_read, new_mac, 403);
    read(&new_read, new_mac, 200);
    let mut mcp = home.spawn(&["mcp"]);
    let request = mcp.tool("mac_request", json!({"reason":"after replacement"}));
    let scope: Scope = serde_json::from_value(request["scope"].clone()).unwrap();
    let decision = |k: &SigningKey| signed(k, "once", &scope.id, &scope.message("once"));
    support::encrypted(pin, addr, &decision(&old_sign), 403);
    support::encrypted(pin, addr, &decision(&new_sign), 200);
    assert_eq!(
        mcp.tool("mac_perform", json!({"id":scope.id,"callId":"first"}))["ok"],
        true
    );
    drop(mcp);
    drop(replacement);
    fs::write(&config, original).unwrap();
    fs::remove_file(&registry).unwrap();
    let rollback = serve();
    assert_eq!(fs::read(&registry).unwrap(), saved);
    assert_eq!(status()["phoneRevoked"], true);
    read(&old_read, mac, 403);
    drop(rollback);
    // A partially retired pair must stop the service without claiming that
    // both keys are saved. Explicit local revocation completes that record.
    let mut mixed: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    mixed["approver"] = json!(public(&new_sign));
    fs::write(&config, serde_json::to_vec(&mixed).unwrap()).unwrap();
    let mixed_id = fingerprint(&old_read, &new_sign);
    let partial = serve();
    assert_eq!(status()["phoneRevoked"], true);
    assert_eq!(status()["stopped"], true);
    assert_eq!(status()["revocationSaved"], false);
    read(&old_read, mac, 403);
    let unsaved = command(&["stop"]);
    assert_eq!(unsaved.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&unsaved.stdout).unwrap()["revocationSaved"],
        false
    );
    drop(partial);
    assert!(
        !command(&["replace-phone", &mixed_id, &pair(&make(), &make())])
            .status
            .success()
    );
    let partial = serve();
    success(&["revoke-phone", &mixed_id]);
    success(&["stop"]);
    assert_eq!(status()["revocationSaved"], true);
    assert_eq!(fs::read(&floor).unwrap(), b"3");
    assert_eq!(fs::read(&registry).unwrap(), fs::read(&mirror).unwrap());
    drop(partial);
    fs::write(&registry, b"[]").unwrap();
    assert!(!command(&["serve"]).status.success());
    fs::remove_file(&registry).unwrap();
    symlink(home.0.join("missing"), &registry).unwrap();
    assert!(!command(&["serve"]).status.success());
}

impl Process {
    fn grant(&mut self, req: Value) -> Value {
        writeln!(self.0.stdin.as_mut().unwrap(), "{req}").unwrap();
        serde_json::from_str(&self.line()).unwrap()
    }
}
#[test]
fn local_grant_pipe_and_encrypted_phone_approval() {
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let reader = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let approver = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let public = |k: &SigningKey| B64.encode(k.verifying_key().to_encoded_point(false).as_bytes());
    assert!(
        home.command()
            .args([
                "init",
                "GrantTest",
                &format!("{}.{}", public(&reader), public(&approver))
            ])
            .status()
            .unwrap()
            .success()
    );
    // The packaged-helper job must exercise the actual extracted bundle.
    if std::env::var_os("DEVKEY_TEST_HELPER")
        .is_some_and(|file| PathBuf::from(file).ends_with("DevKey.app/Contents/Helpers/devkey"))
    {
        let inspection = home.command().arg("check-install").output().unwrap();
        assert!(
            inspection.status.success(),
            "{}",
            String::from_utf8_lossy(&inspection.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&inspection.stdout).unwrap(),
            json!({"metadataOnly":true,"preview":true,"systemJobs":false,"networkPolicy":false,"recoveryRecord":false})
        );
        assert!(!home.0.join("control.sock").exists());
        println!("Verified read-only installation inspection with the archived Mac helper.");
    }
    fs::write(
        home.0.join("gateway.json"),
        include_str!("../macos/gateway.example.json"),
    )
    .unwrap();
    fs::write(
        home.0.join("model-catalog.json"),
        include_str!("../macos/model-catalog.example.json"),
    )
    .unwrap();
    let _daemon = home.spawn(&["serve"]);
    wait_for(|| home.0.join("control.sock").exists());
    let mut bridge = home.spawn(&["bridge", "0"]);
    let addr: SocketAddr = bridge.line().parse().unwrap();
    let pairing =
        String::from_utf8(home.command().arg("pairing").output().unwrap().stdout).unwrap();
    let (mac, pin) = pairing.trim().split_once('.').unwrap();
    let status = || {
        let out = home.command().arg("status").output().unwrap();
        assert!(out.status.success());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let mut client = home.spawn(&["grants"]);
    let mut unrelated = home.spawn(&["grants"]);
    let list = client.grant(json!({"action":"list"}));
    let issuer = &list["result"];
    assert_eq!(issuer["pool"], "test");
    let policy = json!([{"key":issuer["publicKey"],"gidPrefix":"cg-","maxSeconds":300,
        "providers":["openai","anthropic"],"environments":["demo"],"audience":issuer["audience"],"origin":"test"}]);
    let independent =
        devkey_gateway::Gateway::from_policy(&serde_json::to_vec(&policy).unwrap()).unwrap();
    let mut probe = home.spawn(&["grant-status", "0"]);
    let source: SocketAddr = probe.line().parse().unwrap();
    assert!(source.ip().is_loopback());
    raw_post(source, &json!({"kind":"stop"}), 404);
    let status_url = format!("http://{source}{}", devkey_gateway::status::PATH);
    for value in [
        json!({"kind":"stop"}),
        json!({"action":"collect"}),
        json!({"tokenHash":[0],"nonce":[0]}),
    ] {
        let response = ureq::post(&status_url)
            .header("content-type", "application/json")
            .send(value.to_string());
        assert!(matches!(response, Err(ureq::Error::StatusCode(400))));
    }
    assert_eq!(status()["stopped"], false);
    let request = json!({"action":"request","provider":"openai","reason":"Grant integration test"});
    let grant = client.grant(request.clone());
    let s: Scope = serde_json::from_value(grant["result"]["scope"].clone()).unwrap();
    let collect = json!({"action":"collect","id":s.id});
    assert!(client.grant(collect.clone())["error"].is_string());
    let nonce = format!("{}:{}", now(), random());
    let inbox = signed(
        &reader,
        "inbox",
        &nonce,
        &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
    );
    assert_eq!(
        support::encrypted(pin, addr, &inbox, 200)["grants"][0]["scope"],
        grant["result"]["scope"]
    );
    let approve = signed(&approver, "issue", &s.id, &s.message("issue"));
    support::encrypted(pin, addr, &approve, 200);
    support::encrypted(pin, addr, &approve, 403);
    assert!(unrelated.grant(collect.clone())["error"].is_string());
    let issued = client.grant(collect.clone());
    let token = issued["result"]["token"].as_str().unwrap();
    assert!(token.starts_with("sk1."));
    use devkey_gateway::{Error, Pool};
    let online = |socket: SocketAddr| {
        independent.authorize_online(token, "demo", "openai", &socket.to_string())
    };
    assert_eq!(online(source), Ok(Pool::Test));
    assert_eq!(online(addr), Err(Error::RevocationsUnavailable));
    assert_eq!(
        independent.authorize_online(token, "demo", "anthropic", &source.to_string()),
        Err(Error::Denied)
    );
    assert!(client.grant(collect)["error"].is_string());
    let check = json!({"action":"check","id":s.id,"token":token,"provider":"openai"});
    assert_eq!(client.grant(check.clone())["result"]["allowed"], true);
    assert!(unrelated.grant(check.clone())["error"].is_string());
    assert!(client.grant(json!({"action":"check","id":s.id,"token":token,"provider":"anthropic"}))["error"].is_string());
    assert!(!status().to_string().contains("sk1."));
    assert!(!client.grant(request.clone()).to_string().contains("sk1."));
    let mut mcp = home.spawn(&["mcp"]);
    assert_eq!(
        mcp.rpc(
            "tools/call",
            json!({"name":"collect","arguments":{"id":s.id}})
        )["isError"],
        true
    );
    support::encrypted(
        pin,
        addr,
        &signed(&approver, "revoke", &s.id, &s.message("revoke")),
        200,
    );
    assert!(client.grant(check)["error"].is_string());
    assert_eq!(online(source), Err(Error::Inactive));
    let audit = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
    assert!(
        audit.contains("gateway_issued")
            && !audit.contains("sk1.")
            && !audit.contains("Grant integration test")
    );
    drop(client);
    wait_for(|| status()["grants"].as_array().unwrap().is_empty());
    let mut diagnostic = home.spawn(&["grant-test", "openai", "Dry run"]);
    wait_for(|| !status()["grants"].as_array().unwrap().is_empty());
    let s: Scope = serde_json::from_value(status()["grants"][0]["scope"].clone()).unwrap();
    support::encrypted(
        pin,
        addr,
        &signed(&approver, "issue", &s.id, &s.message("issue")),
        200,
    );
    let report: Value = serde_json::from_str(&diagnostic.line()).unwrap();
    assert_eq!(report["allowed"], true);
    assert!(!report.to_string().contains("sk1."));
    wait_for(|| status()["grants"].as_array().unwrap().is_empty());

    let mut live = home.spawn(&[
        "grant-test",
        "openai",
        "Online test",
        &source.port().to_string(),
    ]);
    wait_for(|| !status()["grants"].as_array().unwrap().is_empty());
    let s: Scope = serde_json::from_value(status()["grants"][0]["scope"].clone()).unwrap();
    support::encrypted(
        pin,
        addr,
        &signed(&approver, "issue", &s.id, &s.message("issue")),
        200,
    );
    let report: Value = serde_json::from_str(&live.line()).unwrap();
    assert_eq!(
        report,
        json!({"allowed":true,"pool":"test","finished":true,"online":true,"retirementConfirmed":true})
    );
    drop(probe);
    assert_eq!(online(source), Err(Error::RevocationsUnavailable));
    wait_for(|| status()["grants"].as_array().unwrap().is_empty());

    let mut models = home.spawn(&["models", "anthropic", "Verify denial"]);
    wait_for(|| !status()["grants"].as_array().unwrap().is_empty());
    let scope: Scope = serde_json::from_value(status()["grants"][0]["scope"].clone()).unwrap();
    assert_eq!(scope.operation, "gateway.models");
    support::encrypted(
        pin,
        addr,
        &signed(&approver, "deny", &scope.id, &scope.message("deny")),
        200,
    );
    wait_for(|| models.0.try_wait().unwrap().is_some());
    assert!(!models.0.wait().unwrap().success());

    wait_for(|| status()["grants"].as_array().unwrap().is_empty());
    use std::io::Read;
    use std::os::unix::{fs::PermissionsExt, net::UnixStream};
    // Never use a real credential, even when testing the installed Mac app.
    let file = fs::File::create(home.0.join("descriptor")).unwrap();
    assert!(
        !home
            .command()
            .args(["models-http", "openai", "no file"])
            .stdout(file)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(fs::metadata(home.0.join("descriptor")).unwrap().len(), 0);
    for mode in ["bad-ticket", "caller-key", "disconnect", "deny"] {
        let mut consumer = home.spawn(&["models-http", "openai", "Local HTTP test"]);
        let start: Value = serde_json::from_str(&consumer.line()).unwrap();
        let path = PathBuf::from(start["socket"].as_str().unwrap());
        assert_eq!(path.parent(), Some(home.0.as_path()));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let ticket = start["ticket"].as_str().unwrap();
        let supplied = if mode == "bad-ticket" {
            "wrong"
        } else {
            ticket
        };
        let extra = if mode == "caller-key" {
            "Authorization: Bearer rejected\r\n"
        } else {
            ""
        };
        let mut http = UnixStream::connect(&path).unwrap();
        http.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(http,"GET /v1/models HTTP/1.1\r\nHost: localhost\r\nAccept: */*\r\nX-DevKey-Ticket: {supplied}\r\n{extra}\r\n").unwrap();
        wait_for(|| !path.exists());
        assert!(UnixStream::connect(&path).is_err());
        if matches!(mode, "disconnect" | "deny") {
            wait_for(|| !status()["grants"].as_array().unwrap().is_empty());
            let grant = status();
            assert!(!grant.to_string().contains(ticket));
            let scope: Scope = serde_json::from_value(grant["grants"][0]["scope"].clone()).unwrap();
            assert_eq!(scope.operation, "gateway.models");
            assert_eq!(
                scope.resource,
                devkey_protocol::catalog::Provider::Openai.resource("demo")
            );
            if mode == "disconnect" {
                drop(http);
                wait_for(|| status()["grants"].as_array().unwrap().is_empty());
                support::encrypted(
                    pin,
                    addr,
                    &signed(&approver, "models", &scope.id, &scope.message("models")),
                    403,
                );
            } else {
                support::encrypted(
                    pin,
                    addr,
                    &signed(&approver, "deny", &scope.id, &scope.message("deny")),
                    200,
                );
                let mut result = String::new();
                http.read_to_string(&mut result).unwrap();
                assert!(result.starts_with("HTTP/1.1 502 "));
                assert!(result.ends_with(r#"{"error":"catalog_unavailable"}"#));
                assert!(!result.contains(ticket));
            }
        } else {
            let mut result = String::new();
            http.read_to_string(&mut result).unwrap();
            assert!(result.starts_with("HTTP/1.1 400 "));
            assert!(!result.contains(ticket));
        }
        wait_for(|| consumer.0.try_wait().unwrap().is_some());
        assert!(!consumer.0.wait().unwrap().success());
        wait_for(|| status()["grants"].as_array().unwrap().is_empty());
        assert!(
            !fs::read_to_string(home.0.join("audit.jsonl"))
                .unwrap()
                .contains(ticket)
        );
    }
    assert!(
        !fs::read_to_string(home.0.join("audit.jsonl"))
            .unwrap()
            .contains("catalog_reserved")
    );
}

#[test]
fn offline_system_enrollment_rejects_an_unprivileged_cli() {
    assert_ne!(
        unsafe { libc::geteuid() },
        0,
        "run preview tests without root"
    );
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let result = home
        .command()
        .args(["--system", "replace-phone", "old", "new"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let err = String::from_utf8_lossy(&result.stderr);
    assert!(
        err.contains(if cfg!(target_os = "macos") {
            "root is required"
        } else {
            "system mode requires macOS"
        }),
        "{err}"
    );
    assert!(!home.0.exists());
}

#[test]
fn encrypted_environment_pause_survives_restart_and_never_restores_a_lease() {
    use devkey_gateway::{Error, Gateway, Pool};
    use devkey_protocol::PAUSE_ENVIRONMENT as PAUSE;
    use std::os::unix::fs::{MetadataExt, symlink};
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let reader = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let approver = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let public = |k: &SigningKey| B64.encode(k.verifying_key().to_encoded_point(false).as_bytes());
    let run = |args: &[&str]| home.command().args(args).output().unwrap();
    assert!(
        run(&[
            "init",
            "Environment",
            &format!("{}.{}", public(&reader), public(&approver))
        ])
        .status
        .success()
    );
    fs::write(
        home.0.join("gateway.json"),
        include_str!("../macos/gateway.example.json"),
    )
    .unwrap();
    fs::write(
        home.0.join("model-catalog.json"),
        include_str!("../macos/model-catalog.example.json"),
    )
    .unwrap();
    let serve = || {
        let server = home.spawn(&["serve"]);
        wait_for(|| run(&["status"]).status.success());
        server
    };
    let status = || serde_json::from_slice::<Value>(&run(&["status"]).stdout).unwrap();
    let server = serve();
    let mut bridge = home.spawn(&["bridge", "0"]);
    let addr = bridge.line().parse().unwrap();
    let mut probe = home.spawn(&["grant-status", "0"]);
    let source = probe.line();
    let pairing = String::from_utf8(run(&["pairing"]).stdout).unwrap();
    let (_, pin) = pairing.trim().split_once('.').unwrap();
    let mut agent = home.spawn(&["grants"]);
    let mut pending = home.spawn(&["grants"]);
    let issuer = agent.grant(json!({"action":"list"}))["result"].clone();
    let policy = json!([{"key":issuer["publicKey"],"gidPrefix":"cg-","maxSeconds":300,
        "providers":["openai"],"environments":["demo"],"audience":issuer["audience"],"origin":"test"}]);
    let gateway = Gateway::from_policy(&serde_json::to_vec(&policy).unwrap()).unwrap();
    let request = json!({"action":"request","provider":"openai","reason":"pause test"});
    let first = agent.grant(request.clone());
    let scope: Scope = serde_json::from_value(first["result"]["scope"].clone()).unwrap();
    let signed_action = |key, action: &str| signed(key, action, &scope.id, &scope.message(action));
    support::encrypted(pin, addr, &signed_action(&approver, "renewable"), 200);
    let issued = agent.grant(json!({"action":"collect","id":scope.id}));
    let token = issued["result"]["token"].as_str().unwrap();
    let live = || gateway.authorize_online(token, "demo", "openai", source.trim());
    assert_eq!(live(), Ok(Pool::Test));
    let second = pending.grant(request.clone());
    let waiting: Scope = serde_json::from_value(second["result"]["scope"].clone()).unwrap();
    assert!(!run(&[PAUSE, "other"]).status.success());
    support::encrypted(pin, addr, &signed_action(&reader, PAUSE), 403);
    support::encrypted(
        pin,
        addr,
        &signed_action(&approver, "resume-environment"),
        403,
    );
    assert_eq!(live(), Ok(Pool::Test));
    let main = home.0.join("paused-environments.json");
    let mirror = home.0.join("paused-environments.mirror.json");
    // A damaged file added after startup blocks a durable write, even though
    // memory is immediately locked down. A local retry must remain possible.
    symlink("absent", &mirror).unwrap();
    let packet = signed_action(&approver, PAUSE);
    let result = support::encrypted(pin, addr, &packet, 200);
    assert_eq!(
        result,
        json!({"state":"paused","environment":"demo","saved":false,"revoked":2,"id":scope.id})
    );
    assert_eq!(live(), Err(Error::Inactive));
    assert!(!run(&[PAUSE, "demo"]).status.success());
    fs::remove_file(&mirror).unwrap();
    assert!(run(&[PAUSE, "demo"]).status.success());
    assert_eq!(
        status()["pausedEnvironments"],
        json!([{"environment":"demo","saved":true}])
    );
    assert_eq!(status()["stopped"], false);
    support::encrypted(pin, addr, &packet, 403);
    support::encrypted(
        pin,
        addr,
        &signed(&approver, "issue", &waiting.id, &waiting.message("issue")),
        403,
    );
    assert!(agent.grant(request.clone())["error"].is_string());
    assert!(agent.grant(json!({"action":"check","id":scope.id,"provider":"openai","token":token}))["error"].is_string());
    let resume = ["resume-environment", "demo"];
    assert!(!run(&resume).status.success());
    assert_eq!(fs::read(&main).unwrap(), fs::read(&mirror).unwrap());
    assert_eq!(fs::metadata(&mirror).unwrap().mode() & 0o777, 0o600);
    drop(agent);
    drop(pending);
    drop(server);
    fs::remove_file(&main).unwrap();
    let restarted = serve();
    assert_eq!(fs::read(&main).unwrap(), fs::read(&mirror).unwrap());
    assert_eq!(status()["pausedEnvironments"][0]["saved"], true);
    let mut blocked = home.spawn(&["grants"]);
    assert_eq!(
        blocked.grant(json!({"action":"list"}))["result"]["paused"],
        true
    );
    assert!(blocked.grant(request.clone())["error"].is_string());
    drop(blocked);
    drop(restarted);
    assert!(!run(&["resume-environment", "typo"]).status.success());
    assert!(run(&resume).status.success());
    let resumed = serve();
    assert_eq!(status()["pausedEnvironments"], json!([]));
    let mut fresh = home.spawn(&["grants"]);
    let next = fresh.grant(request);
    assert_eq!(next["result"]["state"], "waiting");
    let next: Scope = serde_json::from_value(next["result"]["scope"].clone()).unwrap();
    assert_eq!(live(), Err(Error::RevocationsUnavailable)); // New issuer key.
    support::encrypted(pin, addr, &packet, 403);
    let saved = support::encrypted(
        pin,
        addr,
        &signed(&approver, PAUSE, &next.id, &next.message(PAUSE)),
        200,
    );
    assert_eq!(
        saved,
        json!({"state":"paused","environment":"demo","id":next.id,"revoked":1,"saved":true})
    );
    assert_eq!(fs::read(&main).unwrap(), fs::read(&mirror).unwrap());
    drop(fresh);
    drop(resumed);
    fs::write(&main, b"null").unwrap();
    assert!(!run(&["serve"]).status.success());
    let audit = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
    assert!(
        audit.contains("environment_pause_unsaved")
            && audit.contains("environment_paused")
            && !audit.contains(token)
    );
}

#[test]
fn pause_retry_after_stop_persists_without_reopening_the_service() {
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let public = || {
        let key = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        B64.encode(key.verifying_key().to_encoded_point(false).as_bytes())
    };
    let run = |args: &[&str]| home.command().args(args).output().unwrap();
    assert!(
        run(&["init", "Maintenance", &format!("{}.{}", public(), public())])
            .status
            .success()
    );
    fs::write(
        home.0.join("model-catalog.json"),
        include_str!("../macos/model-catalog.example.json"),
    )
    .unwrap();
    let _server = home.spawn(&["serve"]);
    wait_for(|| run(&["status"]).status.success());
    let stop = |ok: bool| {
        let output = run(&["stop"]);
        assert_eq!(output.status.success(), ok);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    // Prevent writes only inside this temporary service's policy directory.
    let path = home.0.join("paused-environments.json");
    fs::create_dir(&path).unwrap();
    let pause = ["pause-environment", "demo"];
    assert!(!run(&pause).status.success());
    let blocked = stop(false);
    assert_eq!(blocked["stopped"], true);
    assert_eq!(
        blocked["pausedEnvironments"],
        json!([{"environment":"demo","saved":false}])
    );
    fs::remove_dir(&path).unwrap();
    assert!(run(&pause).status.success());
    let after = serde_json::from_slice::<Value>(&run(&["status"]).stdout).unwrap();
    assert_eq!(after["stopped"], true);
    assert_eq!(
        after["pausedEnvironments"],
        json!([{"environment":"demo","saved":true}])
    );
    assert_eq!(after, stop(true));
    let contents = fs::read(path).unwrap();
    assert_eq!(contents, br#"["demo"]"#);
    assert_eq!(
        contents,
        fs::read(home.0.join("paused-environments.mirror.json")).unwrap()
    );
}

#[test]
fn network_examples_require_an_idle_initialized_preview_and_never_replace_files() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let run = |args: &[&str]| home.command().args(args).output().unwrap().status.success();
    let create = || run(&["preview-network-examples"]);
    let policy = home.0.join("network.json");
    let pending = home.0.join("pending-network.json");
    let public = || {
        B64.encode(
            SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng)
                .verifying_key()
                .to_encoded_point(false)
                .as_bytes(),
        )
    };
    assert!(!create());
    assert!(run(&[
        "init",
        "Examples",
        &format!("{}.{}", public(), public())
    ]));
    let original_config = fs::read(home.0.join("config.json")).unwrap();
    assert!(!run(&["--system", "preview-network-examples"]));
    assert!(!run(&["preview-network-examples", "other"]));
    assert!(!policy.exists());
    fs::write(&pending, b"{}").unwrap();
    fs::set_permissions(&pending, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!create());
    assert!(!policy.exists());
    assert_eq!(fs::read(&pending).unwrap(), b"{}");
    fs::remove_file(&pending).unwrap();
    let other = home.0.join("missing");
    symlink(&other, &policy).unwrap();
    assert!(!create());
    assert!(policy.is_symlink());
    assert!(!other.exists());
    fs::remove_file(&policy).unwrap();
    let authority = home.spawn(&["serve"]);
    wait_for(|| home.0.join("control.sock").exists());
    assert!(!create());
    assert!(!policy.exists());
    drop(authority);
    assert!(create());
    assert_eq!(
        fs::metadata(&policy).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        fs::read(&policy).unwrap(),
        include_bytes!("../macos/network.example.json")
    );
    fs::write(&policy, b"[]").unwrap();
    assert!(!create());
    assert_eq!(fs::read(&policy).unwrap(), b"[]");
    assert_eq!(
        fs::read(home.0.join("config.json")).unwrap(),
        original_config
    );
}

#[test]
fn alert_sender_only_gets_a_generic_hint_over_local_socket_after_signed_opt_in() {
    use devkey_protocol::alerts::{ACTION, Offer};
    use std::os::unix::net::UnixStream;
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let make_key = || SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let reader = make_key();
    let approver = make_key();
    let public = |k: &SigningKey| B64.encode(k.verifying_key().to_encoded_point(false).as_bytes());
    let pair = format!("{}.{}", public(&reader), public(&approver));
    assert!(
        home.command()
            .args(["init", "Alerts", &pair])
            .status()
            .unwrap()
            .success()
    );
    let _server = home.spawn(&["serve"]);
    let sock = home.0.join("control.sock");
    wait_for(|| sock.exists());
    let mut bridge = home.spawn(&["bridge", "0"]);
    let addr = bridge.line().parse().unwrap();
    let pairing =
        String::from_utf8(home.command().arg("pairing").output().unwrap().stdout).unwrap();
    let (mac, pin) = pairing.trim().split_once('.').unwrap();
    let post = |body: &Value, code| support::encrypted(pin, addr, body, code);
    let sender =
        json!({"instance":random(),"topic":"org.example.phone","environment":"development"});
    let pull = |kind: &str| {
        let mut stream = UnixStream::connect(&sock).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        writeln!(stream, "{}", json!({"kind":kind,"sender":sender})).unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply.get("result").is_some());
        reply["result"].clone()
    };
    let mut mcp = home.spawn(&["mcp"]);
    mcp.rpc("initialize", json!({}));
    let scope = mcp.tool("mac_request", json!({"reason":"hidden developer reason"}));
    assert!(pull("reminder").is_null());
    let inbox = || {
        let nonce = format!("{}:{}", now(), random());
        post(
            &signed(
                &reader,
                "inbox",
                &nonce,
                &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
            ),
            200,
        )
    };
    let token = "ab1212cd".repeat(8);
    let update = |value: &str| {
        let a: Offer = serde_json::from_value(inbox()["alerts"].clone()).unwrap();
        let id = format!("{}:{value}", now());
        signed(&approver, ACTION, &id, &a.message(mac, &id).unwrap())
    };
    let enable = update(&token);
    post(&enable, 200);
    post(&enable, 403);
    assert_eq!(
        pull("reminder"),
        json!({"token":token,"until":scope["scope"]["deadline"]})
    );
    assert_eq!(
        pull("reminder-desktop"),
        json!({"enrolled":true,"delivery":null})
    );
    assert!(!inbox().to_string().contains(&token));
    let task = mcp.tool("mac_current_task", json!({}));
    assert_eq!(task["grant"]["state"], "waiting");
    assert!(!task.to_string().contains(&token));
    assert_eq!(post(&update("off"), 200)["until"], 0);
    assert_eq!(inbox()["alerts"]["until"], 0);
    assert_eq!(
        pull("reminder-desktop"),
        json!({"enrolled":false,"delivery":null})
    );
    let log = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
    assert!(log.contains("alerts_on") && log.contains("alerts_off"));
    assert!(!log.contains(&token) && !log.contains("hidden developer reason"));
}

// Use the real helper, but never let it reach the Keychain. A closed UI
// pipe must interrupt even a socket request that has not received a reply.
#[test]
fn desktop_sender_requires_parent_and_exits_on_disconnect_before_keychain() {
    use std::{io::Read, os::unix::net::UnixListener};
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    fs::create_dir(&home.0).unwrap();
    let socket = UnixListener::bind(home.0.join("control.sock")).unwrap();
    socket.set_nonblocking(true).unwrap();
    let args = [
        "notify-attached",
        "development",
        "TEAM000001",
        "KEY0000001",
        "org.example.phone",
    ];
    let closed = home
        .command()
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!closed.status.success());
    assert!(closed.stdout.is_empty());
    assert!(socket.accept().is_err());
    for give_reply in [false, true] {
        let mut child = home.spawn(&args);
        child.0.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
        let mut client = None;
        wait_for(|| {
            client = socket.accept().ok();
            client.is_some()
        });
        let (mut stream, _) = client.unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = String::new();
        BufReader::new(&stream).read_line(&mut request).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&request).unwrap(),
            json!({"kind":"status"})
        );
        if give_reply {
            let reply = json!({"result":{"service":"network-only","phoneRevoked":false,"recoveryRequired":false,"stopped":false,"private":"must never echo"}});
            writeln!(stream, "{reply}").unwrap();
        } else {
            drop(child.0.stdin.take());
        }
        wait_for(|| child.0.try_wait().unwrap().is_some());
        let mut events = Vec::new();
        child.1.read_to_end(&mut events).unwrap();
        assert_eq!(events, if give_reply { vec![4] } else { vec![] });
    }
}

#[test]
fn grant_mcp_cannot_switch_protocols_or_keep_an_abandoned_request() {
    use std::os::unix::net::UnixStream;
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let key = || {
        let key = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        B64.encode(key.verifying_key().to_encoded_point(false).as_bytes())
    };
    assert!(
        home.command()
            .args(["init", "Check", &format!("{}.{}", key(), key())])
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        home.0.join("gateway.json"),
        include_str!("../macos/gateway.example.json"),
    )
    .unwrap();
    let _daemon = home.spawn(&["serve"]);
    let path = home.0.join("control.sock");
    wait_for(|| path.exists());
    let empty = || {
        let out = home.command().arg("status").output().unwrap();
        out.status.success()
            && serde_json::from_slice::<Value>(&out.stdout).unwrap()["grants"] == json!([])
    };
    let request = json!({"why":"test grant cancellation"});
    let tool = |name: &str, args: Value| json!({"kind":"grant-tool","resource":"verify|demo|openai|gateway.example.com|once","name":name,"args":args});
    for kind in ["gateway", "tool"] {
        let mut stream = BufReader::new(UnixStream::connect(&path).unwrap());
        stream
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        writeln!(stream.get_mut(), "{}", tool("get_status", json!({}))).unwrap();
        let mut discovery = String::new();
        stream.read_line(&mut discovery).unwrap();
        let mut ask = request.clone();
        ask["requestGuard"] =
            serde_json::from_str::<Value>(&discovery).unwrap()["result"]["requestGuard"].clone();
        writeln!(stream.get_mut(), "{}", tool("request_grant", ask)).unwrap();
        let mut line = String::new();
        stream.read_line(&mut line).unwrap();
        let pending = serde_json::from_str::<Value>(&line).unwrap()["result"].clone();
        assert_eq!(pending["state"], "pending");
        writeln!(
            stream.get_mut(),
            "{}",
            json!({"kind":kind,"name":"mac_current_task","args":{"action":"list"}})
        )
        .unwrap();
        line.clear();
        assert_eq!(stream.read_line(&mut line).unwrap(), 0);
        wait_for(empty);
    }
    let mut stream = BufReader::new(UnixStream::connect(&path).unwrap());
    let one = tool("get_status", json!({}));
    let mut multi = one.clone();
    multi["resource"] = json!([
        one["resource"],
        "verify|demo|anthropic|gateway.example.com|once"
    ]);
    writeln!(stream.get_mut(), "{multi}").unwrap();
    let mut line = String::new();
    stream.read_line(&mut line).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["result"]["profileRequired"],
        true
    );
    // Even after discovery alone, the connection cannot be rebound.
    writeln!(stream.get_mut(), "{one}").unwrap();
    assert_eq!(stream.read_line(&mut String::new()).unwrap(), 0);

    for bad in [
        "",
        "openai",
        "openai,",
        "openai,openai",
        "openai,Other",
        "openai,*",
        "openai, anthropic",
    ] {
        assert!(
            !home
                .command()
                .args([
                    "grant-mcp",
                    "demo",
                    "--profiles",
                    bad,
                    "gateway.example.com"
                ])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let mut profiles = home.spawn(&[
        "grant-mcp",
        "demo",
        "--profiles",
        "openai,anthropic",
        "gateway.example.com",
    ]);
    let tools = profiles.rpc("tools/list", json!({}));
    let schema = &tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "request_grant")
        .unwrap()["inputSchema"];
    assert_eq!(
        schema["required"],
        json!(["why", "profile", "requestGuard"])
    );
    assert_eq!(
        schema["properties"]["profile"]["enum"],
        json!(["openai", "anthropic"])
    );
    profiles.end_input();
    let cmd = ["grant-mcp", "demo", "openai", "gateway.example.com"];
    let mut mcp = home.spawn(&cmd);
    let mut request = request;
    request["requestGuard"] = mcp.tool("get_status", json!({}))["requestGuard"].clone();
    let pending = mcp.tool("request_grant", request.clone());
    let mut other = home.spawn(&cmd);
    let idle = other.tool("get_status", json!({}));
    assert_eq!(
        other.rpc(
            "tools/call",
            json!({"name":"request_grant","arguments":request})
        )["isError"],
        true
    );
    assert_eq!(other.tool("get_status", json!({})), idle);
    let params =
        json!({"name":"wait_for_approval","arguments":{"ticket":pending["ticket"],"seconds":50}});
    assert_eq!(other.rpc("tools/call", params.clone())["isError"], true);
    for name in [
        "mac_perform",
        "provider_read_models",
        "collect",
        "renew",
        "grant-status",
        "resume-environment",
    ] {
        assert_eq!(
            mcp.rpc("tools/call", json!({"name":name,"arguments":{}}))["isError"],
            true
        );
    }
    writeln!(
        mcp.0.stdin.as_mut().unwrap(),
        "{}",
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":params})
    )
    .unwrap();
    sleep(Duration::from_millis(100));
    mcp.end_input();
    wait_for(empty);
    let log = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
    assert_eq!(log.matches("finished").count(), 3);
    assert!(!log.contains("gateway_issued"));
}

#[test]
fn model_key_rejects_automation_without_opening_a_store() {
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    for verb in ["add", "replace", "remove"] {
        let output = home
            .command()
            .args(["model-key", verb, "demo", "openai"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("local macOS terminal"));
        assert!(!home.0.exists());
    }
}

#[test]
fn wait_cancel_preserves_mac_and_grant_tasks_but_eof_ends_them() {
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let key = || {
        let sk = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        B64.encode(sk.verifying_key().to_encoded_point(false).as_bytes())
    };
    assert!(
        home.command()
            .args(["init", "Check", &format!("{}.{}", key(), key())])
            .status()
            .unwrap()
            .success()
    );
    fs::write(
        home.0.join("gateway.json"),
        include_str!("../macos/gateway.example.json"),
    )
    .unwrap();
    let _daemon = home.spawn(&["serve"]);
    wait_for(|| home.0.join("control.sock").exists());
    let mut mcp = home.spawn(&["mcp"]);
    let ticket = mcp.tool(
        "request_capability",
        json!({"capability":"service.restart","why":"integration check"}),
    );
    let before = mcp.tool("mac_current_task", json!({}))["grant"].clone();
    assert_eq!(before["state"], "waiting");
    let mut gateway = home.spawn(&["grant-mcp", "demo", "openai", "gateway.example.com"]);
    let idle = gateway.tool("get_status", json!({}));
    let other = gateway.tool(
        "request_grant",
        json!({"why":"integration check","requestGuard":idle["requestGuard"]}),
    );
    let initial = fs::read(home.0.join("audit.jsonl")).unwrap();
    let grant_wait =
        json!({"name":"wait_for_approval","arguments":{"ticket":other["ticket"],"seconds":50}});
    let by_id =
        json!({"name":"mac_wait_for_approval","arguments":{"id":ticket["requestId"],"seconds":50}});
    let by_ticket =
        json!({"name":"wait_for_approval","arguments":{"ticket":ticket["ticket"],"seconds":50}});
    for params in [&by_id, &by_ticket] {
        mcp.cancel_wait(params);
        assert_eq!(mcp.tool("mac_current_task", json!({}))["grant"], before);
        assert_eq!(
            mcp.tool(
                "wait_for_approval",
                json!({"ticket":ticket["ticket"],"seconds":0})
            ),
            ticket
        );
    }
    gateway.cancel_wait(&grant_wait);
    assert_eq!(gateway.tool("get_status", json!({}))["grant"], other);
    assert_eq!(fs::read(home.0.join("audit.jsonl")).unwrap(), initial);
    for (process, params) in [(&mut mcp, by_id), (&mut gateway, grant_wait)] {
        let stdin = process.0.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":params})
        )
        .unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":3,"method":"ping"})).unwrap();
        process.end_input();
    }
    wait_for(|| {
        let output = home.command().arg("status").output().unwrap();
        output.status.success()
            && serde_json::from_slice::<Value>(&output.stdout).unwrap()["grants"] == json!([])
    });
    let audit = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
    assert_eq!(audit.matches("finished").count(), 2);
    assert!(!audit.contains("reserved") && !audit.contains("gateway_issued"));
}

#[test]
fn bound_codex_profile_rejects_drift_before_any_request() {
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let point = || {
        B64.encode(
            SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng)
                .verifying_key()
                .to_encoded_point(false)
                .as_bytes(),
        )
    };
    let pair = format!("{}.{}", point(), point());
    assert!(
        home.command()
            .args(["init", "BoundLab", &pair])
            .output()
            .unwrap()
            .status
            .success()
    );
    let serve = || {
        let process = home.spawn(&["serve"]);
        wait_for(|| {
            home.command()
                .arg("status")
                .output()
                .is_ok_and(|r| r.status.success())
        });
        process
    };
    let pin = || {
        let out = home.command().arg("codex-config").output().unwrap();
        assert!(out.status.success());
        let config = String::from_utf8(out.stdout).unwrap();
        assert!(!config.contains(&pair) && !config.contains("BoundLab"));
        let line = config
            .lines()
            .find_map(|l| l.strip_prefix("args = "))
            .unwrap();
        let args: Vec<String> = serde_json::from_str(line).unwrap();
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "mcp-bound");
        assert_eq!(args[1].len(), 64);
        args[1].clone()
    };
    let rejected = |args: &[&str]| {
        let mut child = home
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = writeln!(
            child.stdin.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"mac_request","arguments":{"reason":"must not run"}}})
        );
        let out = child.wait_with_output().unwrap();
        assert!(!out.status.success() && out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains(args[1]));
    };
    let server = serve();
    let mut original = pin();
    let mut peer = home.spawn(&["mcp-bound", &original]);
    let response = peer.rpc("tools/call", json!({"name":"get_deployment"}));
    assert_eq!(response["structuredContent"]["bindingChecked"], true);
    assert_eq!(response["structuredContent"]["name"], "BoundLab");
    assert!(!response.to_string().contains(&original));
    assert_eq!(
        serde_json::from_str::<Value>(response["content"][0]["text"].as_str().unwrap()).unwrap(),
        response["structuredContent"]
    );
    peer.end_input();
    rejected(&["mcp", &original]);
    rejected(&["mcp-bound", &original, "ignored"]);
    rejected(&["mcp-bound", &"0".repeat(64)]);
    rejected(&["mcp-recovery", &"0".repeat(64)]);
    rejected(&["mcp-recovery", &original, "ignored"]);
    rejected(&["mcp-startup", &"0".repeat(64)]);
    rejected(&["mcp-baseline", &"0".repeat(64)]);
    rejected(&["mcp-startup", &original, "ignored"]);
    rejected(&["mcp-baseline", &original, "ignored"]);
    drop(server);
    let server = serve();
    assert_eq!(pin(), original);
    drop(server);
    let mut config: Value =
        serde_json::from_slice(&fs::read(home.0.join("config.json")).unwrap()).unwrap();
    for field in ["project", "approver", "bridge", "network", "catalog"] {
        match field {
            "project" | "approver" => {
                config[field] = if field == "project" {
                    json!("Other")
                } else {
                    json!(point())
                };
                fs::write(home.0.join("config.json"), config.to_string()).unwrap();
            }
            "bridge" => fs::remove_file(home.0.join("bridge.key")).unwrap(),
            "network" => fs::write(
                home.0.join("network.json"),
                include_bytes!("../macos/network.example.json"),
            )
            .unwrap(),
            "catalog" => fs::write(
                home.0.join("model-catalog.json"),
                include_bytes!("../macos/model-catalog.example.json"),
            )
            .unwrap(),
            _ => unreachable!(),
        }
        let server = serve();
        let next = pin();
        assert_ne!(next, original);
        rejected(&["mcp-bound", &original]);
        rejected(&["mcp-recovery", &original]);
        rejected(&["mcp-startup", &original]);
        rejected(&["mcp-baseline", &original]);
        original = next.clone();
        let mut bound = home.spawn(&["mcp-bound", &next]);
        assert_eq!(
            bound.tool("get_deployment", json!({}))["bindingChecked"],
            true
        );
        bound.end_input();
        assert!(
            !fs::read_to_string(home.0.join("audit.jsonl"))
                .unwrap()
                .contains("requested")
        );
        drop(server);
    }
}

#[test]
fn cli_stop_requires_a_clear_journal_even_after_a_clean_response() {
    use std::os::unix::fs::symlink;
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let public = || {
        let key = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        B64.encode(key.verifying_key().to_encoded_point(false).as_bytes())
    };
    let run = |args: &[&str]| home.command().args(args).output().unwrap();
    assert!(
        run(&["init", "StopTest", &format!("{}.{}", public(), public())])
            .status
            .success()
    );
    let _server = home.spawn(&["serve"]);
    wait_for(|| run(&["status"]).status.success());
    assert!(!run(&["stop", "unexpected"]).status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&run(&["status"]).stdout).unwrap()["stopped"],
        false
    );
    let journal = home.0.join("pending-network.json");
    symlink(home.0.join("missing"), &journal).unwrap();
    let failed = run(&["stop"]);
    assert_eq!(failed.status.code(), Some(1));
    let state: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(state["stopped"], true);
    assert_eq!(state["recoveryRequired"], false);
    assert!(journal.is_symlink());
    fs::remove_file(journal).unwrap();
    assert!(run(&["stop"]).status.success());
}

#[test]
fn refresh_code_matches_sealed_inbox_only_after_reader_verification() {
    use std::os::unix::net::UnixStream;
    lock_fixture(|home, mac, reader, approver, post, inbox, sock| {
        let send = |v: Value| {
            let mut peer = BufReader::new(UnixStream::connect(sock).unwrap());
            writeln!(peer.get_mut(), "{v}").unwrap();
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        let read = || send(json!({"kind":"refresh-check"}))["result"].clone();
        let initial = read();
        assert_eq!(initial["remainingMillis"], 0);
        assert_eq!(initial["preview"], true);
        assert_eq!(
            initial["pairing"],
            String::from_utf8(home.command().arg("pairing").output().unwrap().stdout)
                .unwrap()
                .trim()
        );
        let request = |key| {
            let nonce = format!("{}:{}", now(), random());
            signed(
                key,
                "inbox",
                &nonce,
                &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
            )
        };
        post(&request(approver), 403);
        assert_eq!(read(), initial);
        let valid = request(reader);
        let sealed = post(&valid, 200);
        let code = &sealed["refreshCode"];
        assert!(devkey_protocol::pairing::valid_refresh_code(
            code.as_str().unwrap()
        ));
        assert_eq!(&read()["refreshCode"], code);
        post(&valid, 403);
        assert!(
            send(json!({"kind":"refresh-check","preview":false}))
                .get("error")
                .is_some()
        );
        for kind in ["status", "bridge-check"] {
            let state = send(json!({"kind":kind}));
            assert!(state["result"].is_object() && state["result"].get("refreshCode").is_none());
        }
        assert_eq!(&read()["refreshCode"], code);
        let next = inbox();
        assert_ne!(&next["refreshCode"], code);
        assert_eq!(next["refreshCode"], read()["refreshCode"]);
        assert_eq!(next["grants"], json!([]));
    });
}

#[test]
fn lock_hint_only_reaches_signed_inbox_while_local_publisher_is_connected() {
    lock_fixture(|_home, mac, _reader, approver, post, inbox, sock| {
        use std::os::unix::net::UnixStream;
        let state = inbox();
        assert!(state.get("screenLockHint").is_none());
        assert!(state.get("screenLockContinuity").is_none());
        let mut peer = BufReader::new(UnixStream::connect(sock).unwrap());
        let mut send = |v: Value| {
            writeln!(peer.get_mut(), "{v}").unwrap();
            let mut line = String::new();
            peer.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        let hint = json!({"kind":"lock-hint","locked":true});
        assert!(send(hint.clone()).get("error").is_some());
        let begin =
            json!({"kind":"begin-lock-hint","service":"preview","phoneId":state["phoneId"]});
        assert_eq!(send(begin)["result"]["accepted"], true);
        assert!(inbox().get("screenLockHint").is_none());
        assert_eq!(send(hint)["result"]["accepted"], true);
        let signed_read = inbox();
        assert_eq!(signed_read["screenLockHint"], "locked");
        assert_eq!(signed_read["grants"], state["grants"]);
        let local = send(json!({"kind":"status"}));
        assert!(local["result"].get("screenLockHint").is_none());
        assert!(local["result"].get("screenLockContinuity").is_none());
        let nonce = format!("{}:{}", now(), random());
        post(
            &signed(
                approver,
                "inbox",
                &nonce,
                &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
            ),
            403,
        );
        assert_eq!(
            send(json!({"kind":"lock-hint","locked":false}))["result"]["accepted"],
            true
        );
        let absent = inbox();
        assert_eq!(absent["screenLockHint"], "absent");
        assert_eq!(absent.to_string().len(), signed_read.to_string().len());
        let field = "screenLockContinuity";
        assert!(absent[field].is_object());
        assert_eq!(absent[field], signed_read[field]);
        // The phone never fetched the intervening locked sample.
        for locked in [true, true, false] {
            assert_eq!(
                send(json!({"kind":"lock-hint","locked":locked}))["result"]["accepted"],
                true
            );
        }
        let later = inbox();
        assert_eq!(later["screenLockHint"], "absent");
        assert_eq!(later[field]["window"], absent[field]["window"]);
        assert_ne!(later[field]["episode"], absent[field]["episode"]);
        assert_eq!(later.to_string().len(), absent.to_string().len());
        assert_eq!(later["grants"], state["grants"]);
        drop(peer);
        wait_for(|| inbox().get("screenLockHint").is_none());
        assert!(inbox().get(field).is_none());
    });
}

fn lock_fixture(
    test: impl FnOnce(
        &Home,
        &str,
        &SigningKey,
        &SigningKey,
        &dyn Fn(&Value, u16) -> Value,
        &dyn Fn() -> Value,
        &std::path::Path,
    ),
) {
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let make_key = || SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let reader = make_key();
    let approver = make_key();
    let public = |k: &SigningKey| B64.encode(k.verifying_key().to_encoded_point(false).as_bytes());
    let pair = format!("{}.{}", public(&reader), public(&approver));
    assert!(
        home.command()
            .args(["init", "LockHint", &pair])
            .status()
            .unwrap()
            .success()
    );
    let _server = home.spawn(&["serve"]);
    let sock = home.0.join("control.sock");
    wait_for(|| sock.exists());
    let mut bridge = home.spawn(&["bridge", "0"]);
    let addr = bridge.line().parse().unwrap();
    let pairing =
        String::from_utf8(home.command().arg("pairing").output().unwrap().stdout).unwrap();
    let (mac, pin) = pairing.trim().split_once('.').unwrap();
    let post = |body: &Value, code| support::encrypted(pin, addr, body, code);
    let inbox = || {
        let nonce = format!("{}:{}", now(), random());
        post(
            &signed(
                &reader,
                "inbox",
                &nonce,
                &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
            ),
            200,
        )
    };

    test(&home, mac, &reader, &approver, &post, &inbox, &sock);
}

fn lock_peer(sock: &std::path::Path) -> impl FnMut(Value) -> Value + use<> {
    use std::os::unix::net::UnixStream;
    let mut peer = BufReader::new(UnixStream::connect(sock).unwrap());
    move |v: Value| {
        writeln!(peer.get_mut(), "{v}").unwrap();
        let mut line = String::new();
        peer.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply.get("result").is_some());
        reply["result"].clone()
    }
}

#[test]
fn build_alert_delivery_contains_no_file_fields_and_requires_a_screen_lock() {
    use devkey_protocol::alerts::{ACTION, LOCK_ACTION, Offer};
    lock_fixture(|home, mac, reader, approver, post, inbox, sock| {
        let mut sender = lock_peer(sock);
        let peer =
            json!({"instance":random(),"topic":"org.example.test","environment":"development"});
        let mut poll =
            || sender(json!({"kind":"reminder-desktop","noticeVersion":1,"sender":peer}));
        assert_eq!(poll()["enrolled"], false);
        let offer: Offer = serde_json::from_value(inbox()["alerts"].clone()).unwrap();
        let token = "fe".repeat(32);
        let id = format!("{}:{token}", now());
        post(
            &signed(approver, ACTION, &id, &offer.message(mac, &id).unwrap()),
            200,
        );
        let state = inbox();
        let mut share = lock_peer(sock);
        assert_eq!(
            share(
                json!({"kind":"begin-lock-hint-alert","phoneId":state["phoneId"],
            "service":"preview","selectedFile":true,"screenOnlyAlert":true})
            ),
            json!({"accepted":true,"selectedFile":true,"screenOnlyAlert":true})
        );
        let mut sample = |screen, file| {
            assert_eq!(
                share(json!({"kind":"lock-hint","locked":screen,"selectedFileLocked":file})),
                json!({"accepted":true})
            );
        };
        sample(false, false);
        let first = inbox();
        let offer: Offer = serde_json::from_value(first["alerts"].clone()).unwrap();
        let id = format!(
            "{}:{}",
            now(),
            first["lockAlertChallenge"].as_str().unwrap()
        );
        let message = offer.lock_message(mac, &id).unwrap();
        post(&signed(reader, LOCK_ACTION, &id, &message), 403);
        let arm = signed(approver, LOCK_ACTION, &id, &message);
        assert_eq!(post(&arm, 200)["armed"], true);
        sample(false, true);
        sleep(Duration::from_millis(2050));
        sample(false, true);
        assert!(poll()["delivery"].is_null());
        let file_only = inbox();
        assert_eq!(file_only["screenLockHint"], "absent");
        assert_eq!(file_only["selectedFileLock"], "L");
        assert_eq!(file_only["lockAlertArmed"], true);
        sample(true, true);
        assert!(poll()["delivery"].is_null());
        sleep(Duration::from_millis(2050));
        sample(true, false);
        let notice = poll();
        assert!(notice["delivery"]["until"].as_u64().is_some());
        assert_eq!(
            notice,
            json!({"enrolled":true,"delivery":{
            "token":token,"notice":true,"until":notice["delivery"]["until"]}})
        );
        post(&arm, 403);
        let after = inbox();
        assert_eq!(after["selectedFileLock"], "U");
        assert_eq!(after["screenLockHint"], "locked");
        assert_eq!(after["grants"], state["grants"]);
        assert!(after.get("lockAlertArmed").is_none() && after.get("lockAlertChallenge").is_none());
        assert!(poll()["delivery"].is_null());
        let audit = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
        for private in [
            &token[..],
            "screenOnlyAlert",
            "selectedFile",
            "fileLockEpisode",
            "lock-hint",
        ] {
            assert!(!audit.contains(private));
        }
    });
}

#[test]
fn lock_notice_requires_both_opt_ins_and_is_spent_before_delivery() {
    use devkey_protocol::alerts::{ACTION, LOCK_ACTION, Offer};
    lock_fixture(|home, mac, reader, approver, post, inbox, sock| {
        let session = || lock_peer(sock);
        let mut poll = session();
        let sender =
            json!({"instance":random(),"topic":"org.example.test","environment":"development"});
        let mut legacy = session();
        let mut old_sender = || legacy(json!({"kind":"reminder-desktop","sender":sender}));
        let mut next =
            || poll(json!({"kind":"reminder-desktop","noticeVersion":1,"sender":sender}));
        assert_eq!(old_sender()["enrolled"], false);
        let token = "fb".repeat(32);
        let register = |token: &str| {
            let offer: Offer = serde_json::from_value(inbox()["alerts"].clone()).unwrap();
            let id = format!("{}:{token}", now());
            post(
                &signed(approver, ACTION, &id, &offer.message(mac, &id).unwrap()),
                200,
            );
        };
        register(&token);
        let state = inbox();
        assert!(state.get("lockAlertChallenge").is_none());
        let sample = |locked| json!({"kind":"lock-hint","locked":locked});
        let share = |kind: &str, hour: bool| {
            let mut send = session();
            let mut request = json!({"kind":kind,"service":"preview","phoneId":state["phoneId"]});
            let mut expected = json!({"accepted":true});
            if hour {
                request["durationSeconds"] = json!(3600);
                expected["durationSeconds"] = json!(3600);
            }
            assert_eq!(send(request), expected);
            assert_eq!(send(sample(false)), json!({"accepted":true}));
            assert!(inbox().get("durationSeconds").is_none());
            send
        };
        let quiet = share("begin-lock-hint", true);
        assert!(inbox().get("lockAlertChallenge").is_none());
        drop(quiet);
        wait_for(|| inbox().get("screenLockHint").is_none());
        let mut send = share("begin-lock-hint-alert", false);
        assert!(inbox().get("lockAlertChallenge").is_none());
        assert_eq!(next()["enrolled"], true);
        let ask = |key: &SigningKey, at: u64| {
            let view = inbox();
            let offer: Offer = serde_json::from_value(view["alerts"].clone()).unwrap();
            let session = view["lockAlertChallenge"].as_str().unwrap();
            let id = format!("{at}:{session}");
            signed(
                key,
                LOCK_ACTION,
                &id,
                &offer.lock_message(mac, &id).unwrap(),
            )
        };
        post(&ask(reader, now()), 403);
        post(&ask(approver, now() - 35), 403);
        let stale = ask(approver, now());
        assert_eq!(old_sender()["enrolled"], true);
        post(&stale, 403);
        assert_eq!(next()["enrolled"], true);
        drop(send);
        wait_for(|| inbox().get("screenLockHint").is_none());
        send = share("begin-lock-hint-alert", true);
        post(&stale, 403);
        let current = ask(approver, now());
        send(sample(true));
        post(&current, 403);
        send(sample(false));
        assert_eq!(post(&current, 200)["armed"], true);
        post(&current, 403);
        assert_eq!(inbox()["lockAlertArmed"], true);
        send(sample(true));
        assert!(next()["delivery"].is_null());
        send(sample(false));
        assert!(next()["delivery"].is_null());
        send(sample(true));
        sleep(Duration::from_millis(2050));
        send(sample(true));
        let notice = next();
        assert_eq!(notice["delivery"]["token"], token);
        assert_eq!(notice["delivery"]["notice"], true);
        assert_eq!(notice["delivery"].as_object().unwrap().len(), 3);
        assert!(next()["delivery"].is_null());
        assert!(inbox().get("lockAlertArmed").is_none());
        assert!(inbox().get("lockAlertChallenge").is_none());
        assert_eq!(inbox()["grants"], state["grants"]);
        post(&current, 403);
        drop(send);
        wait_for(|| inbox().get("screenLockHint").is_none());
        let _fresh = share("begin-lock-hint-alert", false);
        let prior = ask(approver, now());
        register("off");
        post(&prior, 403);
        register(&token);
        post(&prior, 403);
        assert!(inbox().get("lockAlertArmed").is_none());
        let log = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
        assert!(!log.contains(&token) && !log.contains("lock-alert"));
    });
}

#[test]
fn stop_maintenance_verifies_revoked_pair_and_detects_consistent_history_rollback() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let home = Home(PathBuf::from("/tmp").join(format!("dk-{}", random())));
    let run = |args: &[&str]| home.command().args(args).output().unwrap();
    let refused = |args: &[&str]| {
        let result = run(args);
        assert!(!result.status.success() && result.stdout.is_empty());
        let error = String::from_utf8_lossy(&result.stderr);
        for text in ["PRIVATE_CANARY", "DemoLab", home.0.to_str().unwrap()] {
            assert!(!error.contains(text));
        }
    };
    let success = |args: &[&str]| {
        let out = run(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let request = ["maintenance-pin"];
    refused(&request);
    refused(&["--system", "maintenance-pin"]);
    refused(&["--system", "maintenance-check", &"a".repeat(64)]);
    assert!(!home.0.exists());
    let public = || {
        let key = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        B64.encode(key.verifying_key().to_encoded_point(false).as_bytes())
    };
    assert!(
        run(&["init", "DemoLab", &format!("{}.{}", public(), public())])
            .status
            .success()
    );
    refused(&request);
    for name in ["server.lock", "bridge.key"] {
        assert!(!home.0.join(name).exists());
    }
    fs::write(
        home.0.join("model-catalog.json"),
        include_bytes!("../macos/model-catalog.example.json"),
    )
    .unwrap();
    fs::write(
        home.0.join("network.json"),
        include_bytes!("../macos/network.example.json"),
    )
    .unwrap();
    let serve = || {
        let server = home.spawn(&["serve"]);
        wait_for(|| run(&["status"]).status.success());
        server
    };
    let shutdown = |mut server: Process| {
        assert!(run(&["stop"]).status.success());
        refused(&request);
        assert_eq!(
            unsafe { libc::kill(server.0.id() as i32, libc::SIGTERM) },
            0
        );
        assert!(server.0.wait().unwrap().success());
    };
    let server = serve();
    refused(&request);
    shutdown(server);
    let before = success(&request);
    let old = before["maintenanceSha256"].as_str().unwrap();
    assert_eq!(old.len(), 64);
    assert_eq!(
        before,
        json!({"readOnly":true,"preview":true,"maintenanceSha256":old})
    );
    let server = serve();
    let status = success(&["status"]);
    let phone = status["phoneId"].as_str().unwrap();
    assert!(run(&["pause-environment", "demo"]).status.success());
    assert!(run(&["revoke-phone", phone]).status.success());
    shutdown(server);
    refused(&["maintenance-check", old]);
    let snapshot = || {
        fs::read_dir(&home.0)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let meta = entry.metadata().unwrap();
                (
                    entry.file_name(),
                    (
                        meta.ino(),
                        meta.mtime(),
                        meta.mtime_nsec(),
                        fs::read(entry.path()).unwrap(),
                    ),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let original = snapshot();
    let after = success(&request);
    let pin = after["maintenanceSha256"].as_str().unwrap();
    let check = ["maintenance-check", pin];
    assert_eq!(
        success(&check),
        json!({"readOnly":true,"preview":true,"matched":true})
    );
    assert_eq!(snapshot(), original);
    for args in [
        &["maintenance-pin", "extra"][..],
        &["maintenance-check"],
        &["maintenance-check", "PRIVATE_CANARY"],
        &["maintenance-check", pin, "extra"],
    ] {
        refused(args);
    }
    // Restore both copies and the floor to a coherent, but obsolete state.
    for group in [
        &[
            "revoked-keys.json",
            "revoked-keys.mirror.json",
            "revocation-floor.json",
        ][..],
        &[
            "paused-environments.json",
            "paused-environments.mirror.json",
        ],
    ] {
        let backup = |n: &str| home.0.join(format!("saved-{n}"));
        for name in group {
            fs::rename(home.0.join(name), backup(name)).unwrap();
            refused(&check);
            assert!(!home.0.join(name).exists());
        }
        assert_ne!(success(&request), after);
        for name in group {
            fs::rename(backup(name), home.0.join(name)).unwrap();
        }
        success(&check);
    }
    // No repair, key regeneration, journal deletion or stale socket cleanup.
    for name in [
        "bridge.key",
        "server.lock",
        "model-catalog.json",
        "network.json",
        "config.json",
    ] {
        let path = home.0.join(name);
        let old = home.0.join("old");
        fs::rename(&path, &old).unwrap();
        refused(&check);
        assert!(!path.exists());
        symlink(&old, &path).unwrap();
        refused(&request);
        assert!(path.is_symlink());
        fs::remove_file(&path).unwrap();
        fs::rename(old, path).unwrap();
    }
    for name in ["pending-network.json", "control.sock"] {
        let path = home.0.join(name);
        symlink("missing", &path).unwrap();
        refused(&request);
        refused(&check);
        assert!(path.is_symlink());
        fs::remove_file(path).unwrap();
    }
    for (name, replacement) in [
        ("network.json", b"[]".as_slice()),
        ("bridge.key", &[37u8; 32]),
        ("model-catalog.json", b"PRIVATE_CANARY"),
    ] {
        let path = home.0.join(name);
        let data = fs::read(&path).unwrap();
        fs::write(&path, replacement).unwrap();
        refused(&check);
        fs::write(&path, data).unwrap();
    }
    let gateway = home.0.join("gateway.json");
    fs::write(&gateway, include_bytes!("../macos/gateway.example.json")).unwrap();
    assert_ne!(success(&request), after);
    refused(&check);
    fs::remove_file(gateway).unwrap();
    success(&check);
    let server = serve();
    let state = success(&["status"]);
    assert_eq!(state["phoneRevoked"], true);
    assert_eq!(
        state["pausedEnvironments"],
        json!([{"environment":"demo","saved":true}])
    );
    shutdown(server);
    success(&check);
}

#[test]
fn build_hint_pairs_equal_length_states_only_in_authenticated_inbox() {
    for (tag, field, key, other) in [
        (
            "defaultFile",
            "defaultFileLocked",
            "defaultFileLock",
            "selectedFileLock",
        ),
        (
            "selectedFile",
            "selectedFileLocked",
            "selectedFileLock",
            "defaultFileLock",
        ),
    ] {
        lock_fixture(|home, _, _, _, _, inbox, sock| {
            let state = inbox();
            let mut peer = BufReader::new(std::os::unix::net::UnixStream::connect(sock).unwrap());
            let mut send = |v: Value| {
                writeln!(peer.get_mut(), "{v}").unwrap();
                let mut line = String::new();
                peer.read_line(&mut line).unwrap();
                serde_json::from_str::<Value>(&line).unwrap()
            };
            assert_eq!(
                send(
                    json!({"kind":"begin-lock-hint","phoneId":state["phoneId"],"service":"preview",(tag):true})
                )["result"],
                json!({"accepted":true,(tag):true})
            );
            assert!(inbox().get(key).is_none());
            let mut previous: Option<String> = None;
            let mut lengths = std::collections::BTreeSet::new();
            for screen in [false, true] {
                for file in [true, false] {
                    assert_eq!(
                        send(json!({"kind":"lock-hint","locked":screen,(field):file}))["result"],
                        json!({"accepted":true})
                    );
                    let view = inbox();
                    let marker = view["fileLockEpisode"].as_str().unwrap();
                    if let Some(last) = &previous {
                        assert_eq!(marker != last, file);
                    }
                    previous = Some(marker.to_string());
                    assert!(view.get(other).is_none());
                    assert_eq!(view[key], if file { "L" } else { "U" });
                    assert_eq!(
                        view["screenLockHint"],
                        if screen { "locked" } else { "absent" }
                    );
                    assert!(view.get("lockAlertChallenge").is_none());
                    assert_eq!(view["grants"], state["grants"]);
                    lengths.insert(view.to_string().len());
                    let public = send(json!({"kind":"status"}));
                    assert!(public["result"].is_object());
                    assert!(!public.to_string().contains(tag));
                    assert!(!public.to_string().contains(marker));
                }
            }
            assert_eq!(lengths.len(), 1);
            drop(peer);
            wait_for(|| inbox().get(key).is_none());
            assert!(inbox().get("screenLockHint").is_none());
            assert!(inbox().get("fileLockEpisode").is_none());
            let audit = fs::read_to_string(home.0.join("audit.jsonl")).unwrap_or_default();
            assert!(!audit.contains(&previous.unwrap()));
            assert!(!audit.contains(tag) && !audit.contains("lock-hint"));
        });
    }
}

#[test]
fn file_only_notice_binds_source_signature_and_spends_without_file_metadata() {
    use devkey_protocol::alerts::{ACTION, Offer, Trigger};
    for (source, field, trigger, other) in [
        (
            "selectedFile",
            "selectedFileLocked",
            Trigger::SelectedFile,
            Trigger::DefaultFile,
        ),
        (
            "defaultFile",
            "defaultFileLocked",
            Trigger::DefaultFile,
            Trigger::SelectedFile,
        ),
    ] {
        lock_fixture(|home, mac, reader, approver, post, inbox, sock| {
            let mut sender = lock_peer(sock);
            let peer =
                json!({"instance":random(),"topic":"org.example.test","environment":"development"});
            let mut poll =
                || sender(json!({"kind":"reminder-desktop","noticeVersion":1,"sender":peer}));
            assert_eq!(poll()["enrolled"], false);
            let offer: Offer = serde_json::from_value(inbox()["alerts"].clone()).unwrap();
            let token = "fe".repeat(32);
            let id = format!("{}:{token}", now());
            post(
                &signed(approver, ACTION, &id, &offer.message(mac, &id).unwrap()),
                200,
            );
            let state = inbox();
            let mut share = lock_peer(sock);
            assert_eq!(
                share(
                    json!({"kind":"begin-file-lock-alert","phoneId":state["phoneId"],
                    "service":"preview",(source):true,"fileOnlyAlert":true})
                ),
                json!({"accepted":true,(source):true,"fileOnlyAlert":true})
            );
            let mut sample = |screen, file| {
                assert_eq!(
                    share(json!({"kind":"lock-hint","locked":screen,(field):file})),
                    json!({"accepted":true})
                );
            };
            sample(false, false);
            let first = inbox();
            assert!(first.get("lockAlertChallenge").is_none());
            let offer: Offer = serde_json::from_value(first["alerts"].clone()).unwrap();
            let id = format!(
                "{}:{}",
                now(),
                first["fileAlertChallenge"].as_str().unwrap()
            );
            let msg = offer.reminder_message(trigger, mac, &id).unwrap();
            for wrong in [Trigger::Screen, other] {
                let wrong_msg = offer.reminder_message(wrong, mac, &id).unwrap();
                post(&signed(approver, wrong.action(), &id, &wrong_msg), 403);
                post(&signed(approver, trigger.action(), &id, &wrong_msg), 403);
            }
            post(&signed(reader, trigger.action(), &id, &msg), 403);
            let arm = signed(approver, trigger.action(), &id, &msg);
            sample(false, true);
            post(&arm, 403);
            sample(false, false);
            assert_eq!(post(&arm, 200)["armed"], true);
            sample(true, false);
            sleep(Duration::from_millis(2100));
            sample(true, false);
            assert!(poll()["delivery"].is_null());
            let mid = inbox();
            assert_eq!(mid["fileAlertArmed"], true);
            assert!(mid.get("lockAlertArmed").is_none());
            sample(false, true);
            assert!(poll()["delivery"].is_null());
            sleep(Duration::from_millis(2100));
            sample(false, true);
            let notice = poll();
            assert!(notice["delivery"]["until"].as_u64().is_some());
            assert_eq!(
                notice,
                json!({"enrolled":true,"delivery":{
                "token":token,"notice":true,"until":notice["delivery"]["until"]}})
            );
            post(&arm, 403);
            let after = inbox();
            assert_eq!(after["screenLockHint"], "absent");
            assert_eq!(after["grants"], state["grants"]);
            assert!(
                after.get("fileAlertArmed").is_none() && after.get("fileAlertChallenge").is_none()
            );
            assert!(poll()["delivery"].is_null());
            let audit = fs::read_to_string(home.0.join("audit.jsonl")).unwrap();
            for secret in [
                &token[..],
                source,
                field,
                "fileOnlyAlert",
                "fileLockEpisode",
                trigger.action(),
                &id,
            ] {
                assert!(!audit.contains(secret));
            }
        });
    }
}
