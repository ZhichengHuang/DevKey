//! Optional test with the installed Codex binary. No model turn or API key.
#[path = "support/client.rs"]
mod client;
#[path = "support/network_probe.rs"]
mod network_probe;
#[cfg(target_os = "macos")]
#[path = "../examples/support/preview.rs"]
mod preview;
mod support;
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use p256::ecdsa::SigningKey;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    process::Stdio,
    thread,
    time::{Duration, Instant},
};
use support::{encrypted, signed};
#[test]
#[ignore = "requires Codex CLI with the app-server stdio transport"]
fn codex_discovers_and_calls_devkey() {
    let bundled = env::var("DEVKEY_TEST_HELPER").ok();
    let bin = bundled.as_deref().unwrap_or(env!("CARGO_BIN_EXE_devkey"));

    #[cfg(target_os = "macos")]
    if let Some(path) = &bundled {
        let helper = std::path::Path::new(path).canonicalize().unwrap();
        let app = helper.ancestors().nth(3).unwrap();
        assert_eq!(preview::helper(app).unwrap(), helper);
        println!("Paired preview guard accepted the archived app and helper.");
    }

    // Separate process and profile, no socket and no outbound query. Both
    // errors are local validation failures, regardless of network access.
    let deploy = include_str!("../codex/deploy.example.toml").replace(
        r#""/absolute/path/to/DevKey/devkey/target/debug/devkey""#,
        &json!(bin).to_string(),
    );
    client::run_server(
        &mut client::Session::new(),
        &deploy,
        "devkey_deploy",
        |tool| {
            tool(
                4,
                "check_deploy",
                json!({"link":"https://other.example.org/issuer/deploy#ca-0123456789abcdef01234567"}),
                false,
            );
            tool(
                5,
                "check_deploy",
                json!({"link":"ca-0123456789abcdef01234567/approve"}),
                false,
            );
        },
    );
    // Independent profile. An old issuer link or an action suffix must
    // fail locally even when the expected Hayabuild approval page is set.
    let hayabuild = include_str!("../codex/deploy-hayabuild.example.toml").replace(
        r#""/absolute/path/to/DevKey/devkey/target/debug/devkey""#,
        &json!(bin).to_string(),
    );
    client::run_server(
        &mut client::Session::new(),
        &hayabuild,
        "devkey_deploy",
        |tool| {
            for (i, link) in [
                "https://issuer.example.org/issuer/deploy#ca-0123456789abcdef01234567",
                "https://review.example.org/team/release#ca-0123456789abcdef01234567/approve",
            ]
            .into_iter()
            .enumerate()
            {
                tool(i as i32 + 4, "check_deploy", json!({"link":link}), false);
            }
        },
    );
    println!(
        "Codex deploy: GitHub and Hayabuild profiles expose only check_deploy and reject mismatched pages."
    );
    let inspect = hayabuild.replace(
        r#""https://review.example.org/team/release","#,
        r#""https://review.example.org/team/release", "--show-target","#,
    );
    client::run_server(
        &mut client::Session::new(),
        &inspect,
        "devkey_deploy",
        |tool| {
            let view = tool(4, "get_deployment", json!({}), true);
            assert_eq!(view["scope"], "externalDeployLookup");
            assert_eq!(view["localOnly"], true);
            assert_eq!(view["remoteChecked"], false);
            assert_eq!(view["issuer"], "https://issuer.example.org/issuer");
            assert_eq!(
                view["deployApprovalPage"],
                "https://review.example.org/team/release"
            );
            assert_eq!(view["repository"], "forgejo:owner/project");
            assert_eq!(
                view["repoUrl"],
                "https://git.example.org/team/owner/project"
            );
            assert_eq!(view["workflow"], "hayabuild.json#deploy");
            tool(
                5,
                "get_deployment",
                json!({"link":"ca-0123456789abcdef01234567"}),
                false,
            );
        },
    );
    println!(
        "Codex deploy: opt-in local inspection matched the pinned Hayabuild repository, issuer and separate CI page."
    );
    let mut session = client::Session::new();
    let home = session.home.clone();
    // The running helper and the temporary Codex profile must have distinct homes.
    let service = home.join("paired preview");
    let command = |name: &str| {
        let mut cmd = client::command(&home, name);
        cmd.env("DEVKEY_HOME", &service);
        cmd
    };
    let reader = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let approver = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let public =
        |sk: &SigningKey| B64.encode(sk.verifying_key().to_encoded_point(false).as_bytes());
    let keys = format!("{}.{}", public(&reader), public(&approver));
    review_system_candidate(bin, &session.home, &keys);
    check_startup_baseline(bin, &keys);
    assert!(
        command(bin)
            .args(["init", "Codex", &keys])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        command(bin)
            .arg("preview-network-examples")
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        fs::read(service.join("network.json")).unwrap(),
        include_bytes!("../macos/network.example.json")
    );
    fs::write(
        service.join("gateway.json"),
        include_str!("../macos/gateway.example.json"),
    )
    .unwrap();
    fs::write(
        service.join("model-catalog.json"),
        include_str!("../macos/model-catalog.example.json"),
    )
    .unwrap();
    session
        .children
        .push(command(bin).arg("serve").spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(8);
    while !service.join("control.sock").exists() {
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
    let address: std::net::SocketAddr = address.trim().parse().unwrap();
    let pairing = command(bin).arg("pairing").output().unwrap();
    assert!(pairing.status.success());
    let pairing = String::from_utf8(pairing.stdout).unwrap();
    let (mac, pin) = pairing.trim().split_once('.').unwrap();
    let post = |p: &Value| encrypted(pin, address, p, 200);
    let check_bridge = |port: u16, status: &str, read: bool| {
        let result = command(bin)
            .args(["bridge-check", "--local-port", &port.to_string()])
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .output()
            .unwrap();
        assert_eq!(result.status.success(), status == "verified", "{result:?}");
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let age = &report["lastInboxSeconds"];
        assert!(if read {
            age.as_u64().is_some_and(|v| v <= 300)
        } else {
            age.is_null()
        });
        assert_eq!(
            report,
            json!({"version":1,"preview":true,"route":"local","status":status,"lastInboxSeconds":age})
        );
    };
    check_bridge(address.port(), "verified", false);
    let wrong = signed(
        &approver,
        "inbox",
        &format!("{}:{}", devkey::now(), devkey::random()),
        "forged",
    );
    encrypted(pin, address, &wrong, 403);
    check_bridge(address.port(), "verified", false);
    let fake = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = fake.local_addr().unwrap().port();
    let worker = thread::spawn(move || {
        let (mut conn, _) = fake.accept().unwrap();
        let mut headers = BufReader::new(&conn);
        let mut length = 0;
        for line in (&mut headers).lines() {
            let line = line.unwrap().to_ascii_lowercase();
            if line.is_empty() {
                break;
            }
            if let Some(size) = line.strip_prefix("content-length: ") {
                length = size.parse::<usize>().unwrap();
            }
        }
        assert!((1..=4096).contains(&length));
        let mut bytes = vec![0; length];
        std::io::Read::read_exact(&mut headers, &mut bytes).unwrap();
        let challenge: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(challenge.as_object().unwrap().len(), 1);
        assert!(challenge["noise"].is_string());
        // A 200 echo with valid headers and a syntactically valid packet must fail.
        write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n").unwrap();
        conn.write_all(&bytes).unwrap();
    });
    check_bridge(port, "unverified", false);
    worker.join().unwrap();
    // Even with the actual public key, an outsider cannot arm a check.
    let (packet, _) = devkey_protocol::wire::start(
        pin,
        format!("devkey.bridge.check.v1\n{}", devkey::random()).as_bytes(),
    )
    .unwrap();
    support::raw_post(address, &serde_json::to_value(packet).unwrap(), 403);

    let profile = include_str!("../codex/grant.example.toml").replace(
        r#""/absolute/path/to/DevKey/devkey/target/debug/devkey""#,
        &json!(bin).to_string(),
    );
    let profile = format!("{profile}\nenv = {{ DEVKEY_HOME = {} }}\n", json!(service));
    client::run_server(
        &mut client::Session::new(),
        &profile,
        "devkey_grants",
        |tool| {
            let info = tool(4, "get_deployment", json!({}), true);
            assert_eq!(info["env"], "demo");
            assert_eq!(info["profile"], "openai");
            assert_eq!(info["returnsCredentials"], false);
            assert!(info.get("requestGuard").is_none());
            let idle = tool(30, "get_status", json!({}), true);
            let guard = idle["requestGuard"].as_str().unwrap();
            assert_eq!(guard.len(), 36);
            tool(31, "request_grant", json!({"why":"missing guard"}), false);
            let mut request = json!({"why":"preview verification","env":"demo","profile":"openai","requestGuard":guard});
            tool(
                5,
                "request_grant",
                json!({"why":"mismatch","profile":"anthropic","requestGuard":guard}),
                false,
            );
            let pending = tool(6, "request_grant", request.clone(), true);
            assert_eq!(pending["state"], "pending");
            let observe = json!({"ticket":pending["ticket"],"seconds":0});
            assert_eq!(tool(7, "wait_for_approval", observe.clone(), true), pending);
            tool(
                8,
                "verify_grant",
                json!({"ticket":pending["ticket"]}),
                false,
            );
            let revised = tool(
                9,
                "add_reason",
                json!({"ticket":pending["ticket"],"why":"check the isolated test pool"}),
                true,
            );
            assert_ne!(pending["ticket"], revised["ticket"]);
            tool(10, "wait_for_approval", observe, false);
            let nonce = format!("{}:{}", devkey::now(), devkey::random());
            let inbox = post(&signed(
                &reader,
                "inbox",
                &nonce,
                &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
            ));
            check_bridge(address.port(), "verified", true);
            assert!(!inbox.to_string().contains("dk1-"));
            let s: devkey::Scope =
                serde_json::from_value(inbox["grants"][0]["scope"].clone()).unwrap();
            assert_eq!(s.id, revised["requestId"]);
            assert_eq!(s.check_code(), revised["checkCode"]);
            assert_eq!(s.resource, "verify|demo|openai|gateway.example.com|once");
            assert_eq!(
                post(&signed(
                    &approver,
                    "verify-grant",
                    &s.id,
                    &s.message("verify-grant")
                ))["state"],
                "active"
            );
            let ticket = json!({"ticket":revised["ticket"]});
            let approved = tool(11, "wait_for_approval", ticket.clone(), true);
            assert_eq!(approved["state"], "approved");
            let verified = tool(12, "verify_grant", ticket.clone(), true);
            assert_eq!(verified["verifiedAndRetired"], true);
            assert_eq!(verified["state"], "verified");
            assert_eq!(tool(13, "verify_grant", ticket.clone(), true), verified);
            assert_eq!(tool(14, "request_grant", request.clone(), true), verified);
            assert_eq!(tool(15, "get_status", json!({}), true)["grant"], verified);
            assert_eq!(
                tool(16, "finish_grant", ticket.clone(), true)["finished"],
                true
            );
            tool(17, "wait_for_approval", ticket, false);
            let idle = tool(18, "get_status", json!({}), true);
            assert!(idle["grant"].is_null());
            assert_ne!(idle["requestGuard"], guard);
            let audit = fs::read(service.join("audit.jsonl")).unwrap();
            tool(19, "request_grant", request.clone(), false);
            assert_eq!(tool(20, "get_status", json!({}), true), idle);
            assert_eq!(fs::read(service.join("audit.jsonl")).unwrap(), audit);
            request["requestGuard"] = idle["requestGuard"].clone();
            let next = tool(21, "request_grant", request, true);
            assert_ne!(next["requestId"], pending["requestId"]);
            assert_eq!(
                tool(22, "finish_grant", json!({"ticket":next["ticket"]}), true)["finished"],
                true
            );
            println!(
                "Codex grant guard: stale submission rejected after finish, explicit fresh request accepted."
            );
            let events = fs::read_to_string(service.join("audit.jsonl")).unwrap();
            assert_eq!(events.matches("gateway_issued").count(), 1);
            assert_eq!(events.matches("gateway_verified_retired").count(), 1);
            assert!(
                !events.contains(guard)
                    && !events.contains("dk1-")
                    && !events.contains("sk1.")
                    && !events.contains("gateway_renewed")
            );
            println!(
                "Codex request_grant: isolated decision, one local verification, retirement and retry recovery passed"
            );
        },
    );
    let multi = include_str!("../codex/grant-profiles.example.toml").replace(
        r#""/absolute/path/to/DevKey/devkey/target/debug/devkey""#,
        &json!(bin).to_string(),
    );
    let multi = format!("{multi}\nenv = {{ DEVKEY_HOME = {} }}\n", json!(service));
    client::run_server(
        &mut client::Session::new(),
        &multi,
        "devkey_grants",
        |tool| {
            let info = tool(4, "get_deployment", json!({}), true);
            assert_eq!(info["app"], true);
            assert_eq!(info["newEnvironments"], "localPairingRequired");
            assert_eq!(info["remoteChecked"], false);
            assert_eq!(info["profiles"], json!(["openai", "anthropic"]));
            assert_eq!(info["profileRequired"], true);
            let guard = tool(30, "get_status", json!({}), true)["requestGuard"].clone();
            tool(
                5,
                "request_grant",
                json!({"why":"missing choice","requestGuard":guard}),
                false,
            );
            tool(
                6,
                "request_grant",
                json!({"why":"outside list","profile":"other","requestGuard":guard}),
                false,
            );
            let why = "verify the selected test service";
            let request = json!({"why":why,"profile":"anthropic","requestGuard":guard,
                "title":"Private issuer verification","spend":{"limitUsd":1.25,"estimateUsd":0.09,"services":["demo"]}});
            let pending = tool(7, "request_grant", request.clone(), true);
            assert_eq!(pending["profile"], "anthropic");
            assert_eq!(pending["title"], request["title"]);
            assert_eq!(pending["spend"], request["spend"]);
            let mut changed = request.clone();
            changed["spend"]["limitUsd"] = json!(2);
            tool(31, "request_grant", changed, false);
            assert_eq!(tool(32, "get_status", json!({}), true)["grant"], pending);
            tool(
                8,
                "request_grant",
                json!({"why":why,"profile":"openai","requestGuard":guard}),
                false,
            );
            let query = json!({"reviewId":pending["requestId"]});
            let first = tool(9, "get_status", query.clone(), true);
            assert!(!first.to_string().contains("ticket"));
            let updated = tool(
                10,
                "add_reason",
                json!({"ticket":pending["ticket"],"why":"check the second test profile"}),
                true,
            );
            let lookup = tool(11, "get_status", query.clone(), true);
            assert_ne!(first["review"]["url"], lookup["review"]["url"]);
            assert_eq!(updated["title"], pending["title"]);
            assert_eq!(updated["spend"], pending["spend"]);
            for private in [
                "Private issuer verification",
                "limitUsd",
                "estimateUsd",
                "dk1-",
            ] {
                assert!(!lookup.to_string().contains(private));
            }
            let nonce = format!("{}:{}", devkey::now(), devkey::random());
            let inbox = post(&signed(
                &reader,
                "inbox",
                &nonce,
                &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
            ));
            let scope: devkey::Scope =
                serde_json::from_value(inbox["grants"][0]["scope"].clone()).unwrap();
            assert_eq!(scope.id, updated["requestId"]);
            assert_eq!(
                inbox["grants"][0]["scope"]["details"],
                json!({"title":request["title"],"spend":request["spend"]})
            );
            assert_eq!(
                scope.resource,
                "verify|demo|anthropic|gateway.example.com|once"
            );
            assert_eq!(
                lookup["review"]["url"],
                devkey_protocol::pairing::ReviewLink::new(&scope, true).url()
            );
            assert_eq!(lookup["review"]["checkCode"], scope.check_code());
            assert_eq!(
                post(&signed(
                    &approver,
                    "verify-grant",
                    &scope.id,
                    &scope.message("verify-grant")
                ))["state"],
                "active"
            );
            tool(12, "get_status", query, false);
            let ticket = json!({"ticket":updated["ticket"]});
            assert_eq!(
                tool(13, "wait_for_approval", ticket.clone(), true)["state"],
                "approved"
            );
            let verified = tool(14, "verify_grant", ticket.clone(), true);
            assert_eq!(verified["profile"], "anthropic");
            assert_eq!(verified["spend"], request["spend"]);
            assert_eq!(verified["title"], request["title"]);
            assert_eq!(verified["verifiedAndRetired"], true);
            assert_eq!(tool(15, "finish_grant", ticket, true)["finished"], true);
            let log = fs::read_to_string(service.join("audit.jsonl")).unwrap();
            assert!(!log.contains("Private issuer verification") && !log.contains("limitUsd"));
            assert_eq!(log.matches("gateway_issued").count(), 2);
            assert_eq!(log.matches("gateway_verified_retired").count(), 2);
            assert!(
                !log.contains("devkey-pair:") && !log.contains("dk1-") && !log.contains("sk1.")
            );
            println!(
                "Codex grant declaration: matched signed scope and receipts, private link and audit excluded the declaration."
            );
            println!(
                "Codex grant profiles: selected second profile, matched revised iPhone link and retired one test token."
            );
        },
    );
    client::run(&mut session, bin, &service, |tool| {
        let get = command("codex")
            .args(["mcp", "get", "devkey", "--json"])
            .output()
            .unwrap();
        assert!(get.status.success());
        let check_entry = |entry: &[u8]| {
            let mut p = command(bin)
                .arg("codex-check")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            p.stdin.take().unwrap().write_all(entry).unwrap();
            p.wait_with_output().unwrap()
        };
        let report = |stopped: bool| {
            let result = check_entry(&get.stdout);
            assert_eq!(
                result.status.success(),
                !stopped,
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&result.stdout).unwrap(),
                json!({
                    "profileMatched":true,"preview":true,"stopped":stopped,
                    "phoneRevoked":false,"recoveryRequired":false
                })
            );
        };
        report(false);
        let user_profile = home.join("codex/config.toml");
        let original = fs::read_to_string(&user_profile).unwrap();
        let doctor = |expected: &str, alternate: Option<&std::path::Path>| {
            let mut cmd = command(bin);
            if let Some(dir) = alternate {
                cmd.env("CODEX_HOME", dir);
            }
            let output = cmd.arg("codex-doctor").output().unwrap();
            assert_eq!(output.status.success(), expected == "matched");
            assert_eq!(
                serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                json!({"version":1,"source":"userToml","preview":true,"status":expected})
            );
            assert!(!String::from_utf8_lossy(&output.stderr).contains("PRIVATE_CANARY"));
            assert_eq!(fs::read_to_string(&user_profile).unwrap(), original);
        };
        doctor("matched", None);
        let alternate = home.join("alternate");
        fs::create_dir(&alternate).unwrap();
        doctor("missing", Some(&alternate));
        let profile_pin =
            serde_json::from_slice::<Value>(&get.stdout).unwrap()["transport"]["args"][1]
                .as_str()
                .unwrap()
                .to_owned();
        let path = alternate.join("config.toml");
        for (text, expected) in [
            (
                original.replace(&profile_pin, &"f".repeat(64)),
                "bindingChanged",
            ),
            (
                format!("{original}disabled_tools = ['PRIVATE_CANARY']"),
                "optionsMismatch",
            ),
            (format!("{original}enabled = false"), "disabled"),
            (format!("{original}broken = PRIVATE_CANARY"), "invalidToml"),
            (original.replace("mcp-bound", "mcp"), "unbound"),
            (
                original.replace("command = ", r##"command = "/PRIVATE_CANARY" #"##),
                "helperMismatch",
            ),
        ] {
            fs::write(&path, &text).unwrap();
            doctor(expected, Some(&alternate));
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
        let mut changed: Value = serde_json::from_slice(&get.stdout).unwrap();
        changed["transport"]["args"][1] = json!("f".repeat(64));
        let failed = check_entry(changed.to_string().as_bytes());
        assert!(!failed.status.success() && failed.stdout.is_empty());
        assert!(String::from_utf8_lossy(&failed.stderr).contains("binding differs"));
        changed["transport"]["env"]["private-sentinel"] = json!("private-sentinel");
        let failed = check_entry(changed.to_string().as_bytes());
        assert!(!failed.status.success() && failed.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&failed.stderr).contains("private-sentinel"));
        let deployment = tool(51000, "get_deployment", json!({}), true);
        assert_eq!(deployment["name"], "Codex");
        assert_eq!(deployment["bindingChecked"], true);
        assert!(deployment.get("binding").is_none());
        println!("Codex binding: generated preview profile and checked service before discovery.");
        assert_eq!(deployment["preview"], true);
        assert_eq!(deployment["approvalMethod"], "pairedIPhone");
        assert_eq!(deployment["stopped"], false);
        assert_eq!(deployment["renewsWithoutOwner"], false);
        let list = tool(51001, "list_capabilities", json!({}), true);
        let caps = list["capabilities"].as_array().unwrap();
        assert_eq!(caps.len(), 8);
        assert_eq!(caps.iter().filter(|v| v["tier"] == "green").count(), 6);
        assert_eq!(caps.iter().filter(|v| v["tier"] == "yellow").count(), 2);
        assert!(tool(51002, "get_status", json!({}), true)["task"].is_null());
        tool(51003, "get_status", json!({"env":"other"}), false);
        let ops = tool(4, "mac_list_operations", json!({}), true);
        assert_eq!(ops["preview"], true);
        let policy = &ops["approvalPolicy"];
        assert_eq!(policy["decisionSeconds"], 120);
        let rules = &policy["operations"];
        for c in caps {
            assert_eq!(c["policy"], rules[c["operation"].as_str().unwrap()]);
        }
        assert_eq!(
            rules["service.restart"]["options"][1],
            json!({"action":"session","maxUses":10,"validSeconds":1800})
        );
        for op in [
            "network.socks",
            "network.http",
            "network.https",
            "network.vpn",
            "network.dns",
        ] {
            assert_eq!(
                rules[op],
                json!({
                    "effect":"simulation","restoreAfterSeconds":300,"restoreTool":"mac_restore_network","roundsShareDeadline":true,
                    "options":[{"action":"once","maxUses":1,"validSeconds":60},{"action":"network-rounds","maxUses":3,"validSeconds":300}]
                })
            );
        }
        let dns = caps
            .iter()
            .find(|c| c["operation"] == "network.dns")
            .unwrap();
        let check = json!({"operation":"network.dns","resource":dns["resource"]});
        let audit = service.join("audit.jsonl");
        let before = fs::read(&audit).unwrap();
        let (project, target) = client::preview_ready(tool);
        assert_eq!(project, "Codex");
        assert!(target.starts_with("preview|"));
        assert_eq!(fs::read(&audit).unwrap(), before);
        println!("Codex paired preflight: bound simulated SOCKS ready without changing the audit.");
        tool(
            56000,
            "mac_check_network",
            json!({"operation":"network.dns","resource":"wrong"}),
            false,
        );
        let ready = tool(56001, "mac_check_network", check.clone(), true);
        assert_eq!(
            ready,
            json!({"project":"Codex","preview":true,"scope":"macConnection",
            "operation":"network.dns","resource":dns["resource"],"readiness":"ready"})
        );
        assert!(tool(56002, "mac_current_task", json!({}), true)["grant"].is_null());
        assert_eq!(fs::read(&audit).unwrap(), before);
        let g = tool(
            5,
            "mac_request_network",
            json!({"operation":"network.socks","reason":"Codex integration test"}),
            true,
        );
        assert_eq!(g["state"], "waiting");
        assert_eq!(
            tool(56003, "mac_check_network", check, true)["readiness"],
            "current_task"
        );
        println!(
            "Codex network preflight: wrong target rejected, clean baseline without a request, current task preserved."
        );
        let pending = tool(51004, "get_status", json!({}), true);
        assert_eq!(pending["waiting"][0]["id"], g["scope"]["id"]);
        assert_eq!(pending["liveGrants"], 0);
        assert!(!pending.to_string().contains("Codex integration test"));
        let args = json!({"id":g["scope"]["id"],"callId":"before"});
        tool(6, "mac_perform", args, false);

        let journal = service.join("pending-network.json");
        assert!(!journal.exists());
        let scope: devkey::Scope = serde_json::from_value(g["scope"].clone()).unwrap();
        assert_eq!(scope.mac, mac);
        assert_eq!(scope.operation, "network.socks");
        assert!(scope.resource.starts_with("preview|"));
        assert_eq!(g["reasonRevision"], 0);
        let change = json!({"id":scope.id,"expectedRevision":0,"reason":"Check local proxy during a preview build"});
        let old_code = scope.check_code();
        let stale = signed(&approver, "once", &scope.id, &scope.message("once"));
        let g = tool(50013, "mac_update_reason", change.clone(), true);
        assert_eq!(g["state"], "waiting");
        assert_eq!(g["scope"]["deadline"], scope.deadline);
        assert_eq!(g["scope"]["id"], scope.id);
        assert_eq!(g["reasonRevision"], 1);
        assert_ne!(g["checkCode"], old_code);
        assert_eq!(tool(50014, "mac_update_reason", change, true), g);
        encrypted(pin, address, &stale, 403);
        assert_eq!(
            tool(
                50015,
                "mac_wait_for_approval",
                json!({"id":scope.id,"seconds":0}),
                true
            ),
            g
        );
        let scope: devkey::Scope = serde_json::from_value(g["scope"].clone()).unwrap();
        let nonce = format!("{}:{}", devkey::now(), devkey::random());
        let inbox = post(&signed(
            &reader,
            "inbox",
            &nonce,
            &format!("devkey.inbox.v1\n{mac}\n{nonce}"),
        ));
        assert_eq!(inbox["grants"][0]["scope"], g["scope"]);
        assert_eq!(g["checkCode"], scope.check_code());
        assert_eq!(inbox["grants"][0]["checkCode"], g["checkCode"]);
        tool(50010, "mac_status", json!({"id":scope.check_code()}), false);
        tool(
            50011,
            "mac_perform",
            json!({"id":scope.check_code(),"callId":"bad"}),
            false,
        );
        let decide = |a: &str| post(&signed(&approver, a, &scope.id, &scope.message(a)));
        let status = json!({"id":scope.id});
        tool(
            50001,
            "mac_wait_for_approval",
            json!({"id":scope.id, "command":"bad"}),
            false,
        );
        tool(
            50002,
            "mac_wait_for_approval",
            json!({"id": devkey::random()}),
            false,
        );
        // Exercise the full window through the actual installed Codex
        // transport. A tool timeout must not truncate a valid pending wait.
        let started = Instant::now();
        let still_pending = tool(
            50016,
            "mac_wait_for_approval",
            json!({"id":scope.id,"seconds":50}),
            true,
        );
        assert!(started.elapsed() >= Duration::from_secs(50));
        assert_eq!(still_pending, g);
        assert!(!journal.exists());
        println!(
            "Codex full wait: 50 seconds elapsed, same pending request and unchanged deadline verified."
        );
        // A phone can decide while the next tool call is outstanding.
        let observed = thread::scope(|threads| {
            threads.spawn(|| {
                thread::sleep(Duration::from_millis(250));
                assert_eq!(decide("once")["state"], "active");
            });
            tool(
                50003,
                "mac_wait_for_approval",
                json!({"id":scope.id,"seconds":50}),
                true,
            )
        });
        assert_eq!(observed["state"], "active");
        assert_eq!(observed["scope"], g["scope"]);
        assert_eq!(observed["checkCode"], g["checkCode"]);
        tool(
            50012,
            "mac_perform",
            json!({"id":scope.check_code(),"callId":"short"}),
            false,
        );
        assert_eq!(observed["remaining"], 1);
        let live = tool(51005, "get_status", json!({}), true);
        assert_eq!(live["task"]["temporaryUses"], 1);
        assert_eq!(live["liveGrants"], 1);
        assert_eq!(live["waiting"], json!([]));
        assert!(!journal.exists());
        assert_eq!(
            tool(7, "mac_status", status.clone(), true)["state"],
            "active"
        );
        let call = json!({"id":scope.id,"callId":"step1"});
        let first = tool(8, "mac_perform", call.clone(), true);
        assert_eq!(first["state"], "applied");
        let applied = tool(51006, "get_status", json!({}), true);
        assert_eq!(applied["liveGrants"], 0);
        assert_eq!(applied["task"]["state"], "applied");
        assert_eq!(applied["task"]["temporaryUses"], 0);
        assert!(applied["task"]["secondsLeft"].as_u64().unwrap() > 0);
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
        let ended = tool(51007, "get_status", json!({}), true);
        assert_eq!(ended["task"]["state"], "revoked");
        assert_eq!(ended["liveGrants"], 0);
        println!(
            "Codex discovery: matched eight targets and verified waiting, active, applied and revoked."
        );
        let revoked = tool(11, "mac_status", status.clone(), true);
        assert_eq!(revoked["state"], "revoked");
        assert_eq!(
            tool(50004, "mac_wait_for_approval", status.clone(), true),
            revoked
        );
        assert_eq!(
            tool(
                50005,
                "mac_request_network",
                json!({"operation":"network.socks","reason":"Codex integration test"}),
                true
            ),
            revoked
        );
        assert!(!journal.exists());
        tool(
            12,
            "mac_perform",
            json!({"id":scope.id,"callId":"step3"}),
            false,
        );
        assert_eq!(tool(13, "mac_finish", json!({}), true)["finished"], true);
        tool(50006, "mac_wait_for_approval", status, false);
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
        assert_eq!(catalog["checkCode"], pending.check_code());
        let args = json!({"id":pending.id});
        tool(16, "provider_read_models", args.clone(), false);
        let denial = post(&signed(
            &approver,
            "deny",
            &pending.id,
            &pending.message("deny"),
        ));
        assert_eq!(denial["state"], "denied");
        assert_eq!(
            tool(50007, "mac_wait_for_approval", args.clone(), true)["state"],
            "denied"
        );
        tool(17, "provider_read_models", args, false);
        tool(18, "mac_finish", json!({}), true);
        assert!(tool(19, "mac_current_task", json!({}), true)["grant"].is_null());
        let audit = fs::read_to_string(service.join("audit.jsonl")).unwrap();
        assert_eq!(audit.matches("network_restored").count(), 1);
        assert_eq!(audit.matches("reserved").count(), 1);
        println!(
            "Codex SOCKS preview: read-only wait, applied once, restored on revocation, late retry deduplicated"
        );

        let guard = tool(57100, "get_status", json!({}), true)["requestGuard"].clone();
        assert_eq!(guard.as_str().unwrap().len(), 36);
        let start =
            json!({"operation":"network.https","reason":"three proxy cycles","requestGuard":guard});
        let repeated = tool(54000, "mac_request_network", start.clone(), true);
        tool(57101, "mac_request_network", start.clone(), false);
        assert!(!repeated.to_string().contains(guard.as_str().unwrap()));
        let target: devkey::Scope = serde_json::from_value(repeated["scope"].clone()).unwrap();
        assert_eq!(repeated["networkRounds"], true);
        let lookup = json!({"reviewId":target.id});
        let link = tool(57120, "get_status", lookup.clone(), true);
        assert_eq!(
            link["review"]["url"],
            devkey_protocol::pairing::ReviewLink::new(&target, true).url()
        );
        assert_eq!(link["review"]["checkCode"], target.check_code());
        assert!(!link.to_string().contains("three proxy cycles"));
        let action = "network-rounds";
        assert_eq!(
            post(&signed(
                &approver,
                action,
                &target.id,
                &target.message(action)
            ))["state"],
            "active"
        );
        tool(57121, "get_status", lookup, false);
        println!("Verified pending-only iPhone lookup and refusal after approval.");
        let until = tool(54001, "mac_status", json!({"id":target.id}), true)["until"].clone();
        let check_batch = |pin: &str, should_pass: bool| {
            let output = command(bin)
                .args(["check-network-round", "network.https", pin, "10"])
                .output()
                .unwrap();
            assert_eq!(output.status.success(), should_pass);
            assert!(!String::from_utf8_lossy(&output.stderr).contains(pin));
            if should_pass {
                let report: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(report["preview"], true);
                assert_eq!(report["until"], until);
                assert_eq!(report["networkConfirmed"], true);
                assert!(!report.to_string().contains(pin));
            } else {
                assert!(output.stdout.is_empty());
            }
        };
        let check_ended_round = |op: &str, pin: &str, expected: Option<bool>| {
            let output = command(bin)
                .args([
                    "check-network-recovery",
                    &target.id,
                    &target.check_code(),
                    "--round",
                    op,
                    pin,
                ])
                .output()
                .unwrap();
            let mut child = command(bin)
                .args(["check-network-recovery", "--stdin"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            serde_json::to_writer(
                child.stdin.take().unwrap(),
                &json!([target.id, target.check_code(), "--round", op, pin]),
            )
            .unwrap();
            let piped = child.wait_with_output().unwrap();
            assert_eq!(piped.status, output.status);
            assert!(piped.stdout == output.stdout && piped.stderr == output.stderr);
            assert_eq!(output.status.success(), expected == Some(true));
            for stream in [&output.stdout, &output.stderr] {
                let text = String::from_utf8_lossy(stream);
                assert!(!text.contains(pin) && !text.contains(&target.check_code()));
            }
            if let Some(confirmed) = expected {
                let report: Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(report["operation"], op);
                assert_eq!(report["preview"], true);
                assert_eq!(report["roundMatched"], true);
                assert_eq!(report["confirmed"], confirmed);
            } else {
                assert!(output.stdout.is_empty());
            }
        };
        let mut pins: Vec<String> = Vec::new();
        for i in 0..3 {
            let n = 54100 + i * 10;
            let args = json!({"id":target.id,"callId":format!("cycle{i}")});
            let saved = tool(n + 6, "get_status", json!({"step":args}), true);
            let step = &saved["step"];
            assert_eq!(step["expectedRemaining"], 3 - i);
            assert_eq!(step["guardRequired"], i > 0);
            assert!(step["receipt"].is_null());
            let mut checked = args.clone();
            checked["expectedRemaining"] = step["expectedRemaining"].clone();
            let run = tool(n, "mac_perform", checked.clone(), true);
            assert_eq!(run["until"], until);
            assert_eq!(run["remaining"], 2 - i);
            assert!(journal.exists());
            if i > 0 {
                tool(
                    n + 1,
                    "mac_restore_network",
                    json!({"id":target.id,"callId":"cycle0"}),
                    false,
                );
            }
            let live = tool(n + 2, "mac_current_task", json!({}), true);
            assert_eq!(live["appliedCallId"], args["callId"]);
            assert_eq!(live["networkConfirmed"], true);
            assert!(live.get("lastRoundRestore").is_none());
            let pin = live["roundCheck"].as_str().unwrap();
            if let Some(old) = pins.last() {
                check_batch(old, false);
            }
            check_batch(pin, true);
            check_batch(pin, true);
            pins.push(pin.to_owned());
            check_ended_round("network.https", pin, Some(false));
            // Deliberately discard the restore reply. Recover using only a
            // read on the same Codex MCP connection, never another restore.
            drop(tool(n + 3, "mac_restore_network", args.clone(), true));
            check_batch(pin, false);
            let recovered = tool(n + 4, "mac_current_task", json!({}), true);
            assert!(recovered.get("roundCheck").is_none());
            let state = if i < 2 { "active" } else { "spent" };
            let call = args["callId"].as_str().unwrap();
            assert_eq!(
                recovered["lastRoundRestore"],
                json!({
                    "id":target.id, "callId":call, "preview":true, "restored":true,
                    "confirmedBeforeRestore":true,"auditRecorded":true,
                    "remaining":2-i,"until":until,"state":state
                })
            );
            assert_eq!(recovered["receipts"][call], run);
            assert_eq!(recovered["grant"]["scope"], json!(target));
            assert_eq!(recovered["grant"]["state"], state);
            assert_eq!(recovered["grant"]["remaining"], 2 - i);
            assert_eq!(recovered["grant"]["until"], until);
            assert_eq!(recovered["baselineConfirmed"], i < 2);
            assert_eq!(recovered["networkConfirmed"], false);
            assert!(recovered["appliedCallId"].is_null());
            assert!(!journal.exists());
            let observed = tool(n + 7, "get_status", json!({"step":args}), true);
            assert_eq!(observed["step"]["receipt"], run);
            assert!(observed["step"]["expectedRemaining"].is_null());
            assert_eq!(tool(n + 5, "mac_perform", checked, true), run);
            tool(
                n + 8,
                "mac_perform",
                json!({"id":target.id,"callId":"delayed","expectedRemaining":3-i}),
                false,
            );
            tool(
                n + 9,
                "mac_perform",
                json!({"id":target.id,"callId":"unguarded"}),
                false,
            );
            assert!(!journal.exists());
        }
        tool(
            54200,
            "mac_perform",
            json!({"id":target.id,"callId":"fourth"}),
            false,
        );
        let previous = json!({"id":target.id});
        let query = json!({"finishId":target.id});
        let recovery_query = |pin: &str| json!({"recovery":{"id":target.id,"checkCode":target.check_code(),"operation":target.operation,"roundCheck":pin}});
        tool(57200, "get_status", recovery_query(&pins[2]), false);
        tool(57102, "get_status", query.clone(), false);
        let done = tool(54201, "mac_finish", previous.clone(), true);
        assert_eq!(
            done,
            json!({"finished":true,"id":target.id,"preview":true,
            "stateBeforeFinish":"spent","restoredOnFinish":false,"auditRecorded":true,"appliedCallId":null})
        );
        assert_eq!(
            tool(57103, "get_status", query.clone(), true)["finishReceipt"],
            done
        );
        tool(57104, "mac_request_network", start, false);
        assert!(tool(57105, "mac_current_task", json!({}), true)["grant"].is_null());
        assert_eq!(tool(54202, "mac_finish", previous.clone(), true), done);
        for (i, pin) in pins.iter().enumerate() {
            let seen = tool(57201 + i as i32, "get_status", recovery_query(pin), i == 2);
            if i == 2 {
                assert_eq!(seen["finishReceipt"], done);
                assert_eq!(
                    seen["networkRecovery"],
                    json!({
                        "id":target.id,"operation":"network.https","preview":true,
                        "state":"spent","progress":{"attempt":3,"recovery":"restored"},
                        "readiness":"ready","roundMatched":true,"confirmed":true
                    })
                );
            }
            check_ended_round("network.https", pin, (i == 2).then_some(true));
            check_ended_round("network.http", pin, None);
        }
        let profile = command(bin).arg("codex-recovery-config").output().unwrap();
        assert!(profile.status.success());
        let config = String::from_utf8(profile.stdout).unwrap();
        let audit_before = fs::read(service.join("audit.jsonl")).unwrap();
        client::run_server(
            &mut client::Session::new(),
            &config,
            "devkey_recovery",
            |check| {
                for (i, pin) in pins.iter().enumerate() {
                    let mut lookup = recovery_query(pin)["recovery"].clone();
                    let mut report = check(
                        4 + i as i32,
                        "check_network_recovery",
                        lookup.clone(),
                        i == 2,
                    );
                    lookup["observe"] = json!(true);
                    let stable = check(7 + i as i32, "check_network_recovery", lookup, i == 2);
                    if i == 2 {
                        assert_eq!(
                            report,
                            json!({
                                "id":target.id,"operation":"network.https","preview":true,"state":"spent",
                                "progress":{"attempt":3,"recovery":"restored"},"readiness":"ready",
                                "stopped":false,"recoveryRequired":false,"roundMatched":true,
                                "confirmed":true,"finishReceiptChecked":false
                            })
                        );
                        report["observation"] =
                            json!({"samples":3,"confirmedSamples":3,"stable":true});
                        report["resumeAllowed"] = json!(false);
                        assert_eq!(stable, report);
                        println!("Codex recovery verified three matching restored preview samples");
                    }
                }
            },
        );
        let startup = command(bin).arg("codex-startup-config").output().unwrap();
        assert!(startup.status.success());
        client::run_server(
            &mut client::Session::new(),
            &String::from_utf8(startup.stdout).unwrap(),
            "devkey_startup",
            |check| {
                let report = check(4, "get_startup_recovery", json!({}), true);
                assert_eq!(
                    report,
                    json!({"preview":true,"startupRecovery":null,"networkPending":false,
                    "stopped":false,"recoveryRequired":false,"requestMatched":false,
                    "currentSettingsChecked":false,"resumeAllowed":false})
                );
            },
        );
        assert_eq!(fs::read(service.join("audit.jsonl")).unwrap(), audit_before);
        println!("Codex startup profile read no event and granted no permission to resume.");
        println!(
            "Codex recovery-only profile: independent binding, final round and unchanged audit verified."
        );
        println!("Codex round recovery: only the last HTTPS round matched after finish.");
        println!(
            "Codex network rounds: three HTTPS cycles, fixed expiry and stale cleanup rejection passed"
        );
        let after = fs::read_to_string(service.join("audit.jsonl")).unwrap();
        let delta = after.strip_prefix(&audit).unwrap();
        assert_eq!(delta.matches("network_restored").count(), 3);
        let events = delta
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["id"] == target.id)
            .map(|event| event["event"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            events,
            [
                "requested",
                "network-rounds",
                "reserved",
                "completed",
                "round_restored",
                "reserved",
                "completed",
                "round_restored",
                "reserved",
                "completed",
                "round_restored",
                "finished"
            ]
        );

        println!(
            "Codex round readback: three discarded HTTPS restore replies recovered with no duplicate changes."
        );

        // The ticket never leaves this MCP connection. Exercise a fresh
        // network grant with the same manager, bridge and actual Codex CLI.
        let ask = json!({"capability":"network.https","why":"verify preview routing",
            "title":"Preview routing","spend":{"limitUsd":2.75,"estimateUsd":0.25,"services":["demo"]}});
        tool(
            52000,
            "request_capability",
            json!({"capability":"network.https","why":"x","port":8888}),
            false,
        );
        let next = tool(57106, "get_status", json!({}), true)["requestGuard"].clone();
        assert_ne!(next, guard);
        let mut guarded = ask.clone();
        guarded["requestGuard"] = next.clone();
        let ticketed = tool(52001, "request_capability", guarded.clone(), true);
        tool(57107, "get_status", query, false);
        assert_eq!(ticketed["state"], "pending");
        assert_eq!(ticketed["capability"], "network.https");
        assert_eq!(ticketed["title"], ask["title"]);
        assert_eq!(ticketed["spend"], ask["spend"]);
        assert_eq!(tool(52002, "request_capability", ask, true), ticketed);
        let task = tool(52003, "mac_current_task", json!({}), true);
        let original: devkey::Scope =
            serde_json::from_value(task["grant"]["scope"].clone()).unwrap();
        assert_eq!(ticketed["requestId"], original.id);
        assert_eq!(ticketed["checkCode"], original.check_code());
        assert!(
            !task
                .to_string()
                .contains(ticketed["ticket"].as_str().unwrap())
        );
        let prior = json!({"ticket":ticketed["ticket"],"seconds":0});
        assert_eq!(
            tool(52004, "wait_for_approval", prior.clone(), true),
            ticketed
        );
        let change = json!({"ticket":ticketed["ticket"],"why":"verify the HTTPS preview only"});
        let updated = tool(52005, "add_reason", change.clone(), true);
        assert_eq!(tool(52006, "add_reason", change, true), updated);
        assert_eq!(updated["title"], ticketed["title"]);
        assert_eq!(updated["spend"], ticketed["spend"]);
        assert_ne!(updated["ticket"], ticketed["ticket"]);
        assert_ne!(updated["checkCode"], ticketed["checkCode"]);
        assert_eq!(updated["decisionDeadline"], ticketed["decisionDeadline"]);
        tool(52007, "wait_for_approval", prior, false);
        encrypted(
            pin,
            address,
            &signed(&approver, "once", &original.id, &original.message("once")),
            403,
        );
        let current = tool(52008, "mac_current_task", json!({}), true);
        let grant: devkey::Scope =
            serde_json::from_value(current["grant"]["scope"].clone()).unwrap();
        assert_eq!(grant.id, original.id);
        assert_eq!(grant.check_code(), updated["checkCode"]);
        let approved = thread::scope(|threads| {
            threads.spawn(|| {
                thread::sleep(Duration::from_millis(250));
                assert_eq!(
                    post(&signed(
                        &approver,
                        "once",
                        &grant.id,
                        &grant.message("once")
                    ))["state"],
                    "active"
                );
            });
            tool(
                52009,
                "wait_for_approval",
                json!({"ticket":updated["ticket"],"seconds":15}),
                true,
            )
        });
        assert_eq!(approved["state"], "approved");
        assert_eq!(approved["remaining"], 1);
        assert!(!journal.exists());
        tool(
            52010,
            "mac_perform",
            json!({"id":updated["ticket"],"callId":"invalid"}),
            false,
        );
        assert!(!journal.exists());
        let receipt = tool(
            52011,
            "mac_perform",
            json!({"id":grant.id,"callId":"https"}),
            true,
        );
        assert_eq!(receipt["ok"], true);
        assert_eq!(receipt["state"], "applied");
        let check = json!({"ticket":updated["ticket"],"seconds":0});
        let used = tool(52012, "wait_for_approval", check.clone(), true);
        assert_eq!(used["state"], "lapsed");
        assert_eq!(used["taskState"], "applied");
        assert_eq!(used["remaining"], 0);
        assert!(journal.exists());
        // Simulate delayed delivery of an old finish while HTTPS is on.
        tool(54203, "mac_finish", previous, false);
        assert!(journal.exists());
        let live = tool(54204, "mac_current_task", json!({}), true);
        assert_eq!(live["grant"]["scope"]["id"], grant.id);
        assert_eq!(live["networkConfirmed"], true);
        println!("Verified network round checks across batches, rotations and restores.");
        let close = json!({"id":grant.id});
        let lookup = json!({"finishId":grant.id});
        let final_recovery = json!({"recovery":{"id":grant.id,"checkCode":live["grant"]["checkCode"],"operation":"network.https","roundCheck":live["roundCheck"]}});
        tool(57207, "get_status", recovery_query(&pins[2]), false);
        tool(57208, "get_status", final_recovery.clone(), false);
        tool(57108, "get_status", lookup.clone(), false);
        assert!(journal.exists());
        let finished = tool(52013, "mac_finish", close.clone(), true);
        assert_eq!(
            finished,
            json!({"finished":true,"id":grant.id,"preview":true,
            "stateBeforeFinish":"applied","restoredOnFinish":true,"auditRecorded":true,"appliedCallId":"https"})
        );
        let finish_audit = fs::read(service.join("audit.jsonl")).unwrap();
        assert_eq!(
            tool(57109, "get_status", lookup, true)["finishReceipt"],
            finished
        );
        let verified = tool(57209, "get_status", final_recovery, true);
        assert_eq!(verified["finishReceipt"], finished);
        assert_eq!(verified["networkRecovery"]["confirmed"], true);
        assert_eq!(verified["networkRecovery"]["state"], "finished");
        assert_eq!(verified["networkRecovery"]["progress"]["attempt"], 1);
        tool(57110, "request_capability", guarded, false);
        assert!(tool(57111, "get_status", json!({}), true)["task"].is_null());
        assert_eq!(fs::read(service.join("audit.jsonl")).unwrap(), finish_audit);
        assert_eq!(tool(54205, "mac_finish", close, true), finished);
        println!(
            "Codex request guard: delayed HTTPS and ticket proposals refused after finish, read-only receipts matched."
        );
        println!(
            "Codex guarded finish: stale id refused during HTTPS, restoration and receipt replay verified."
        );
        assert!(!journal.exists());
        tool(52014, "wait_for_approval", check, false);
        let log = fs::read_to_string(service.join("audit.jsonl")).unwrap();
        assert!(!log.contains(guard.as_str().unwrap()) && !log.contains(next.as_str().unwrap()));
        for result in [&updated, &ticketed] {
            assert!(!log.contains(result["ticket"].as_str().unwrap()));
        }
        println!(
            "Codex tickets: HTTPS request, reason revision, approval, single use and recovery verified."
        );

        let vpn = tool(
            55000,
            "mac_request_network",
            json!({"operation":"network.vpn","reason":"local cancel"}),
            true,
        );
        let vpn: devkey::Scope = serde_json::from_value(vpn["scope"].clone()).unwrap();
        let revoke = |code: &str| {
            command(bin)
                .args(["revoke-task", &vpn.id, code])
                .output()
                .unwrap()
        };
        assert!(!revoke("stale").status.success());
        let action = "network-rounds";
        let approval = signed(&approver, action, &vpn.id, &vpn.message(action));
        assert_eq!(post(&approval)["state"], "active");
        let call = json!({"id":vpn.id,"callId":"first"});
        assert_eq!(tool(55001, "mac_perform", call, true)["state"], "applied");
        assert!(journal.exists());
        for replayed in [false, true] {
            let out = revoke(&vpn.check_code());
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let result: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(
                result,
                json!({"id":vpn.id,"checkCode":vpn.check_code(),"preview":true,"state":"revoked","stateBeforeRevoke":"applied","recoveryRequired":false,"restoredOnRevoke":true,"replayed":replayed,"auditRecorded":true})
            );
        }
        assert!(!journal.exists());
        let status = tool(55002, "mac_status", json!({"id":vpn.id}), true);
        assert_eq!(status["state"], "revoked");
        assert_eq!(status["revokedByPhone"], false);
        tool(
            55003,
            "mac_perform",
            json!({"id":vpn.id,"callId":"blocked"}),
            false,
        );
        let digest = devkey_protocol::receipt::digest(&serde_json::from_value(approval).unwrap());
        let readback = || {
            use devkey_protocol::receipt;
            let nonce = format!("{}:{}:{digest}", devkey::now(), devkey::random());
            let proof = post(&signed(
                &reader,
                receipt::NETWORK_QUERY,
                &nonce,
                &receipt::network_message(&vpn.mac, &nonce),
            ));
            assert_eq!(proof["decision"]["state"], "revoked");
            assert_eq!(
                proof["progress"],
                json!({"attempt":1,"recovery":"restored"})
            );
        };
        readback();
        assert_eq!(
            tool(55004, "mac_finish", json!({"id":vpn.id}), true)["restoredOnFinish"],
            false
        );
        readback();
        let recovery = |id: &str, code: &str, success: bool| {
            let out = command(bin)
                .args(["check-network-recovery", id, code])
                .output()
                .unwrap();
            assert_eq!(out.status.success(), success, "{:?}", out.stderr);
            let r: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(r["id"], id);
            assert_eq!(r["confirmed"], success);
            assert_eq!(r["readiness"], "ready");
            assert_eq!(r["preview"], true);
            r
        };
        let vpn_report = recovery(&vpn.id, &vpn.check_code(), true);
        assert_eq!(vpn_report["state"], "revoked");
        assert_eq!(
            vpn_report["progress"],
            json!({"attempt":1,"recovery":"restored"})
        );
        assert!(!revoke(&vpn.check_code()).status.success());
        let audit = fs::read_to_string(service.join("audit.jsonl")).unwrap();
        assert_eq!(audit.matches("local_revoke").count(), 1);
        println!(
            "Codex local revoke: VPN restored, later round refused and encrypted phone readback verified."
        );

        for locked in [false, true] {
            let mut sampled = Vec::new();
            let pending = std::cell::Cell::new(None::<Value>);
            let mut sample = |step| {
                sampled.push(step);
                if step == Checkpoint::Waiting {
                    assert_eq!(post(&pending.take().unwrap())["state"], "denied");
                }
                true
            };
            let monitor = locked.then_some(&mut sample as &mut dyn FnMut(Checkpoint) -> bool);
            let scope = client::deny_probe(tool, &service, monitor, |scope| {
                let message = signed(&approver, "deny", &scope.id, &scope.message("deny"));
                if locked {
                    pending.set(Some(message));
                } else {
                    assert_eq!(post(&message)["state"], "denied");
                }
            });
            client::check_denial(&mut command(bin), &scope);
            if locked {
                assert_eq!(
                    sampled,
                    [
                        Checkpoint::Start,
                        Checkpoint::Waiting,
                        Checkpoint::Denied,
                        Checkpoint::Finished
                    ]
                );
            } else {
                assert!(sampled.is_empty());
            }
        }
        println!("Codex paired denial: two signed refusals and zero SOCKS attempts verified.");

        client::probe(tool, &service, false, None, |scope, action| {
            let message = signed(&approver, action, &scope.id, &scope.message(action));
            let response = post(&message);
            assert_eq!(
                response["state"],
                if action == "once" {
                    "active"
                } else {
                    "revoked"
                }
            );
        });
        // The actual macOS sensor is reserved for the operator-assisted
        // test. Here the lock checkpoints and phone are both synthetic.
        use client::Checkpoint;
        let mut sampled = Vec::new();
        let mut actions = Vec::new();
        let (locked, locked_pin) = client::probe(
            tool,
            &service,
            false,
            Some(&mut |step| {
                sampled.push(step);
                true
            }),
            |scope, action| {
                actions.push(action.to_owned());
                if action != "lock" {
                    let response = post(&signed(
                        &approver,
                        action,
                        &scope.id,
                        &scope.message(action),
                    ));
                    assert_eq!(
                        response["state"],
                        if action == "once" {
                            "active"
                        } else {
                            "revoked"
                        }
                    );
                }
            },
        );
        assert_eq!(
            sampled,
            [
                Checkpoint::Start,
                Checkpoint::Waiting,
                Checkpoint::Approved,
                Checkpoint::Performing,
                Checkpoint::Applied,
                Checkpoint::Revoked,
                Checkpoint::Finished
            ]
        );
        assert_eq!(actions, ["lock", "once", "revoke"]);
        client::check_locked_round(&mut command(bin), &locked, &locked_pin);
        println!(
            "Codex lock rehearsal: seven simulated checkpoints, phone revocation and local SOCKS recovery verified."
        );
        use network_probe::{End, Plan, Step};
        let profiles: Vec<devkey_protocol::Network> =
            serde_json::from_str(include_str!("../macos/network.example.json")).unwrap();
        let uid = unsafe { libc::geteuid() };
        let mut seq = 2000;
        for target in &profiles {
            for end in [
                End::Deny,
                End::Finish,
                End::Revoke,
                End::Rounds,
                End::BetweenRevoke,
            ] {
                let mut steps = Vec::new();
                let mut binding = None;
                let evidence = Plan {
                    preview: true,
                    mac,
                    uid,
                    project: "Codex",
                    target,
                    end,
                }
                .exercise(
                    tool,
                    seq,
                    |step, _| {
                        steps.push(step);
                        if matches!(step, Step::Applied | Step::RoundApplied(_)) {
                            let stored: devkey_protocol::Network =
                                serde_json::from_slice(&fs::read(&journal)?)?;
                            assert_eq!(stored, *target);
                        } else {
                            assert!(!journal.try_exists()?);
                        }
                        Ok(())
                    },
                    |scope, action| {
                        binding = Some((scope.id.clone(), scope.check_code()));
                        post(&signed(
                            &approver,
                            action,
                            &scope.id,
                            &scope.message(action),
                        ));
                    },
                )
                .unwrap();
                if end == End::Rounds {
                    assert_eq!(
                        steps,
                        [
                            Step::Baseline,
                            Step::Approved,
                            Step::RoundApplied(1),
                            Step::RoundRestored(1),
                            Step::RoundApplied(2),
                            Step::RoundRestored(2),
                            Step::RoundApplied(3),
                            Step::Restored
                        ]
                    );
                } else if end == End::BetweenRevoke {
                    assert_eq!(
                        steps,
                        [
                            Step::Baseline,
                            Step::Approved,
                            Step::RoundApplied(1),
                            Step::RoundRestored(1),
                            Step::Restored
                        ]
                    );
                } else if end == End::Deny {
                    assert_eq!(steps, [Step::Baseline, Step::Restored]);
                } else {
                    assert_eq!(
                        steps,
                        [
                            Step::Baseline,
                            Step::Approved,
                            Step::Applied,
                            Step::Restored
                        ]
                    );
                }
                evidence.verify_connection(tool, seq + 900).unwrap();
                let summary = evidence.verify(|| command(bin)).unwrap();
                let attempts = match end {
                    End::Deny => 0,
                    End::Rounds => 3,
                    _ => 1,
                };
                assert_eq!(
                    summary,
                    json!({
                        "attempts":attempts,"confirmed":attempts>0,"roundMatched":attempts>0,
                        "staleRoundsRejected":if attempts==3 {2} else {0}
                    })
                );
                let (id, code) = binding.unwrap();
                let report = recovery(&id, &code, end != End::Deny);
                assert_eq!(report["operation"], target.operation());
                assert_eq!(
                    report["state"],
                    match end {
                        End::Deny => "denied",
                        End::Rounds | End::Finish => "finished",
                        End::Revoke | End::BetweenRevoke => "revoked",
                    }
                );
                assert_eq!(
                    report["progress"],
                    match end {
                        End::Deny => json!({"attempt":0,"recovery":"noRecord"}),
                        End::Rounds => json!({"attempt":3,"recovery":"restored"}),
                        _ => json!({"attempt":1,"recovery":"restored"}),
                    }
                );
                println!("Codex preview {} {end:?} passed", target.operation());
                seq += 1000;
            }
        }

        println!(
            "Codex acceptance: 20 final rounds, 10 stale round refusals and 5 denials verified."
        );
        println!(
            "Codex finished recovery: 20 final rounds, 10 stale refusals and 5 denial receipts on the original connection."
        );
        println!("Codex recovery: local readback verified after 25 simulated network tasks.");

        // Simulate losing local request state between two build steps.
        // Only a fresh callId should consume another restart.
        let approval = tool(
            seq,
            "mac_request",
            json!({"reason":"two preview builds"}),
            true,
        );
        let task = tool(seq + 1, "mac_current_task", json!({}), true);
        assert_eq!(task["grant"], approval);
        let scope: devkey::Scope = serde_json::from_value(task["grant"]["scope"].clone()).unwrap();
        let session_decision = signed(&approver, "session", &scope.id, &scope.message("session"));
        assert_eq!(post(&session_decision)["state"], "active");
        let restart_read = |packet: &Value, count: u8, state: &str| {
            use devkey_protocol::receipt;
            let digest = receipt::digest(&serde_json::from_value(packet.clone()).unwrap());
            let id = format!("{}:{}:{digest}", devkey::now(), devkey::random());
            let result = post(&signed(
                &reader,
                receipt::RESTART_QUERY,
                &id,
                &receipt::restart_message(&scope.mac, &id),
            ));
            assert_eq!(result["decision"]["digest"], digest);
            assert_eq!(result["decision"]["id"], scope.id);
            assert_eq!(result["decision"]["state"], state);
            assert_eq!(result["preview"], true);
            assert_eq!(
                result["progress"],
                json!({"attempts":count,"succeeded":count,"auditMissing":false})
            );
        };
        restart_read(&session_decision, 0, "active");
        let step = |call: &str| json!({"step":{"id":scope.id,"callId":call}});
        let initial = tool(seq + 52, "get_status", step("build1"), true)["step"].clone();
        assert_eq!(initial["expectedRemaining"], 10);
        let first = json!({"id":scope.id,"callId":"build1","expectedRemaining":initial["expectedRemaining"]});
        let receipt = tool(seq + 2, "mac_perform", first.clone(), true);
        assert_eq!(receipt["remaining"], 9);
        let recovered = tool(seq + 3, "mac_current_task", json!({}), true);
        assert_eq!(recovered["receipts"]["build1"], receipt);
        assert_eq!(recovered["grant"]["remaining"], 9);
        assert_eq!(recovered["grant"]["checkCode"], scope.check_code());
        assert_eq!(tool(seq + 4, "mac_perform", first, true), receipt);
        assert_eq!(
            tool(seq + 53, "get_status", step("build1"), true)["step"].clone()["receipt"],
            receipt
        );
        tool(
            seq + 54,
            "mac_perform",
            json!({"id":scope.id,"callId":"late","expectedRemaining":10}),
            false,
        );
        tool(
            seq + 55,
            "mac_perform",
            json!({"id":scope.id,"callId":"build2"}),
            false,
        );
        restart_read(&session_decision, 1, "active");
        let later = tool(seq + 56, "get_status", step("build2"), true)["step"].clone();
        assert_eq!(later["guardRequired"], true);
        assert_eq!(later["expectedRemaining"], 9);
        let next = tool(
            seq + 5,
            "mac_perform",
            json!({"id":recovered["grant"]["scope"]["id"],"callId":"build2","expectedRemaining":later["expectedRemaining"]}),
            true,
        );
        assert_eq!(next["remaining"], 8);
        assert_eq!(next["until"], receipt["until"]);
        restart_read(&session_decision, 2, "active");
        let revoked = signed(&approver, "revoke", &scope.id, &scope.message("revoke"));
        assert_eq!(post(&revoked)["state"], "revoked");
        let closed = tool(seq + 6, "mac_current_task", json!({}), true);
        assert_eq!(closed["grant"]["state"], "revoked");
        assert_eq!(closed["secondsLeft"], 0);
        let retry = tool(
            seq + 50,
            "mac_request",
            json!({"reason":"two preview builds"}),
            true,
        );
        assert_eq!(retry, closed["grant"]);
        assert_eq!(tool(seq + 51, "mac_current_task", json!({}), true), closed);
        assert_eq!(closed["receipts"]["build2"], next);
        tool(
            seq + 7,
            "mac_perform",
            json!({"id":scope.id,"callId":"build3"}),
            false,
        );
        tool(seq + 8, "mac_finish", json!({}), true);
        let empty = tool(seq + 9, "mac_current_task", json!({}), true);
        assert!(empty["grant"].is_null());
        assert_eq!(empty["receipts"], json!({}));
        restart_read(&session_decision, 2, "revoked");
        restart_read(&revoked, 2, "revoked");
        println!(
            "Codex restart receipts: 0, 1 and 2 simulated steps verified, replay excluded, approval and revocation matched after finish."
        );
        let events = fs::read_to_string(service.join("audit.jsonl")).unwrap();
        let scoped = events
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["id"] == scope.id)
            .map(|event| event["event"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(
            scoped,
            [
                "requested",
                "session",
                "reserved",
                "completed",
                "reserved",
                "completed",
                "revoke",
                "finished"
            ]
        );
        println!(
            "Codex guarded steps: two restarts and three HTTPS cycles, stale counts and guard downgrade refused, receipts verified."
        );
        println!(
            "Codex preview: one session approval, two restarts, recovered receipt, replay and revocation verified"
        );
        assert!(command(bin).arg("stop").output().unwrap().status.success());
        report(true);
        doctor("stopped", None);
        check_bridge(address.port(), "stopped", false);
        println!(
            "Phone bridge check: encrypted loopback verified, forged inbox and echo refused, signed read observed, stop detected."
        );
        println!(
            "Codex doctor: user TOML matched, six profile errors and missing profile refused, stop detected, files unchanged."
        );
        println!(
            "Codex profile check: real CLI entry matched, stale binding and extra environment refused, stop reported."
        );
    });
}

// The same packaged helper and synthetic phone keys as the Codex exercise.
// Only generate candidate bytes, never register or launch a system service.
fn review_system_candidate(bin: &str, home: &std::path::Path, keys: &str) {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = home.join("candidate");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let config = if cfg!(target_os = "macos") {
        let init = client::command(home, bin)
            .args(["--system", "init", "Codex", keys])
            .output()
            .unwrap();
        assert!(init.status.success());
        init.stdout
    } else {
        let (reader, approver) = keys.split_once('.').unwrap();
        serde_json::to_vec(
            &json!({"uid":unsafe{libc::geteuid()},"project":"Codex","service":"network-only",
            "mac":devkey::random(),"reader":reader,"approver":approver}),
        )
        .unwrap()
    };
    let network = include_str!("../macos/network.example.json")
        .replace("00000000-0000-4000-8000-000000000001", &devkey::random());
    for (name, data) in [
        ("config.json", config.as_slice()),
        ("network.json", network.as_bytes()),
    ] {
        let path = dir.join(name);
        fs::write(&path, data).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let review = client::command(home, bin)
        .current_dir(&dir)
        .arg("review-policy")
        .output()
        .unwrap();
    assert!(review.status.success());
    let report: Value = serde_json::from_slice(&review.stdout).unwrap();
    let id = client::command(home, bin)
        .args(["phone-id", keys])
        .output()
        .unwrap();
    assert!(id.status.success());
    assert_eq!(
        report["phoneId"],
        String::from_utf8(id.stdout).unwrap().trim()
    );
    assert_eq!(report["capabilities"].as_array().unwrap().len(), 5);
    assert_eq!(
        report["capabilities"][3]["resource"],
        "system|Wi-Fi|127.0.0.1:8080|300s"
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    println!(
        "Codex policy review: five offline system candidates and paired phone fingerprint verified."
    );
}

// A separate daemon with a pending VPN journal, never the user's settings.
fn check_startup_baseline(bin: &str, keys: &str) {
    use std::os::unix::fs::OpenOptionsExt;
    let mut session = client::Session::new();
    let home = session.home.clone();
    let service = home.join("baseline");
    let command = || {
        let mut cmd = client::command(&home, bin);
        cmd.env("DEVKEY_HOME", &service);
        cmd
    };
    assert!(
        command()
            .args(["init", "Baseline", keys])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        command()
            .arg("preview-network-examples")
            .status()
            .unwrap()
            .success()
    );
    let targets: Vec<Value> =
        serde_json::from_slice(&fs::read(service.join("network.json")).unwrap()).unwrap();
    let vpn = targets.iter().find(|t| t["kind"] == "vpn").unwrap();
    let pending = service.join("pending-network.json");
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&pending)
        .unwrap();
    serde_json::to_writer(file, vpn).unwrap();
    session
        .children
        .push(command().arg("serve").spawn().unwrap());
    let until = Instant::now() + Duration::from_secs(8);
    while !service.join("control.sock").exists() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(25));
    }
    let profile = command().arg("codex-baseline-config").output().unwrap();
    assert!(profile.status.success());
    let audit = fs::read(service.join("audit.jsonl")).unwrap();
    client::run_server(
        &mut session,
        &String::from_utf8(profile.stdout).unwrap(),
        "devkey_baseline",
        |tool| {
            let result = tool(4, "check_startup_baseline", json!({}), true);
            let at = result["startupRecovery"]["at"].as_u64().unwrap();
            assert!(at > 0 && at <= devkey::now());
            assert_eq!(
                result,
                json!({"preview":true,"stopped":false,"networkPending":false,
            "recoveryRequired":false,"startupRecovery":{"event":"network_baseline_confirmed",
                "operation":"network.vpn","at":at,"auditRecorded":true,"preview":true},
            "currentSettingsChecked":true,"targetMatched":true,"readiness":"ready",
            "resumeAllowed":false,"requestMatched":false})
            );
        },
    );
    assert!(!pending.exists());
    assert_eq!(fs::read(service.join("audit.jsonl")).unwrap(), audit);
    println!(
        "Codex startup baseline: exact simulated VPN rechecked without a task or audit change."
    );
}
