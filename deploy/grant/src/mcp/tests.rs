use super::*;

fn request(session: &mut Session<'_>) -> Value {
    let info = session.call(&json!({"name":"get_deployment"})).unwrap();
    let state = session.call(&json!({"name":"get_status"})).unwrap();
    assert_eq!(state["state"], "empty");
    assert!(state["requestGuard"].as_str().is_some_and(grants::id));
    json!({"name":"request_grant","arguments":{
        "requestGuard":state["requestGuard"],"environment":info["environment"],"provider":info["provider"]
    }})
}

// Entry from the isolated packaged Worker tests. All other network steps
// (including pickup) run separately, after dropping this MCP session.
pub(crate) fn fixture_request(dir: &Path, pin: &str, http: read::Transport, lost: bool) {
    assert!(http.loopback.is_some());
    let status = json!({"name":"get_status"});
    let mut session = Session::new(dir, pin, true, false, http);
    let params = request(&mut session);
    let rpc = json!({"jsonrpc":"2.0","method":"tools/call","id":22,"params":params});
    let mut phase = 2;
    let reply = session.handle(rpc.clone(), &mut phase).unwrap();
    assert_eq!(reply["result"]["isError"], lost);
    assert_eq!(
        session.handle(rpc, &mut phase).unwrap()["result"]["isError"],
        true
    );
    let state = session.call(&status).unwrap();
    assert_eq!(
        state["state"],
        if lost { "unconfirmed" } else { "submitted" }
    );
    assert!(state.get("requestGuard").is_none());
    let before = fs::read(dir.join("catalog-request.json")).unwrap();
    let overview = session
        .call(&json!({"name":"get_status","arguments":{"summaryOnly":true}}))
        .unwrap();
    assert_eq!(
        overview["catalog"],
        json!({"state":state["state"],"deadline":state["deadline"],"expired":false})
    );
    assert_eq!(overview["processBudget"]["submissionAttemptsRemaining"], 0);
    for field in ["grantId", "checkCode"] {
        assert!(
            !overview
                .to_string()
                .contains(state[field].as_str().unwrap())
        );
    }
    assert_eq!(before, fs::read(dir.join("catalog-request.json")).unwrap());
    let query = json!({"name":"get_status","arguments":{"reviewId":state["grantId"]}});
    if lost {
        assert!(session.call(&query).is_err());
    } else {
        let review = session.call(&query).unwrap();
        assert_eq!(review["review"]["id"], state["grantId"]);
        assert_eq!(review["review"]["checkCode"], state["checkCode"]);
        assert_eq!(review["review"]["deadline"], state["deadline"]);
        assert_eq!(review["remoteChecked"], false);
        assert_eq!(review["localOnly"], true);
        assert!(
            grants::link::CatalogLink::parse(review["review"]["url"].as_str().unwrap()).is_some()
        );
        assert_eq!(session.call(&query).unwrap(), review);
        assert_eq!(session.call(&status).unwrap(), state);
        assert_eq!(reply["result"]["structuredContent"], state);
    }
    let mut fresh = Session::new(dir, pin, true, false, http);
    assert_eq!(fresh.call(&status).unwrap(), state);
    let resume = json!({"name":"get_status","arguments":{"resumeId":state["grantId"]}});
    let local = json!({"localOnly":true,"requestMatched":true,"identityMatched":true,
        "state":state["state"],"canWait":true,"deadline":state["deadline"],
        "enrollmentChecked":false,"permissionChecked":false});
    assert_eq!(fresh.call(&resume).unwrap(), local);
    assert_eq!(
        Session::new(dir, pin, false, false, http)
            .call(&resume)
            .unwrap(),
        local
    );
    assert!(
        fresh.review.is_none() && fresh.guard.is_none() && !fresh.attempted && fresh.queries == 0
    );
    assert!(fresh.call(&query).is_err());
    assert!(fresh.call(&params).is_err());
}

struct Temp(std::path::PathBuf, String);
impl Temp {
    fn new() -> Self {
        let dir = env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("devkey-grant-test-{}", random().unwrap().as_str()));
        directory(&dir, true).unwrap();
        let p = Profile {
            site: "https://accounts.example.org".into(),
            owner: B64.encode([3; 32]),
            target: Target {
                gateway: "catalog.example.org".into(),
                environment: "demo".into(),
                provider: "openai".into(),
                issuer: "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo".into(),
            },
        };
        save(&dir.join("client.json"), &serde_json::to_vec(&p).unwrap()).unwrap();
        save(&dir.join("client.key"), &[9; 32]).unwrap();
        let key = SigningKey::from_slice(&[9; 32]).unwrap();
        let device = Enrollment::new(&p, &key).unwrap().device;
        let route = json!({"site":p.site,"target":p.target});
        Self(
            dir,
            cloud_setup::pin(route.to_string().as_bytes(), &p.owner, &device).unwrap(),
        )
    }
    fn session(&self, allow: bool) -> Session<'_> {
        Session::new(
            &self.0,
            &self.1,
            allow,
            false,
            read::Transport {
                loopback: Some("127.0.0.1:1".parse().unwrap()),
            },
        )
    }
    fn no_request(&self) {
        assert!(!self.0.join("catalog-request.json").exists());
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}

#[test]
fn pinned_session_stops_if_a_broken_record_appears_after_startup() {
    let f = Temp::new();
    let mut session = f.session(true);
    let args = request(&mut session);
    let path = f.0.join("catalog-request.json");
    save(&path, b"{}").unwrap();
    assert!(
        session
            .call(&json!({"name":"get_status","arguments":{"summaryOnly":true}}))
            .is_err()
    );
    for name in ["get_deployment", "list_capabilities", "get_status"] {
        assert!(session.call(&json!({"name":name})).is_err());
    }
    assert!(session.call(&args).is_err());
    assert!(session.attempted && session.guard.is_none());
    assert_eq!(fs::read(&path).unwrap(), b"{}");
}

#[test]
fn framing_and_initialization() {
    let f = Temp::new();
    for input in [
        r#"{"params":{"name":"a","n\u0061me":"b"}}"#.to_string() + "\n",
        "{}".into(),
        "bad\n".into(),
        " ".repeat(LIMIT) + "{}\n",
    ] {
        let mut out = vec![];
        assert!(f.session(true).serve(input.as_bytes(), &mut out).is_err());
        assert!(out.is_empty());
    }
    let mut phase = 0;
    let mut s = f.session(true);
    let mut msg = json!({"jsonrpc":"2.0","method":"initialize","id":1,"params":{}});
    assert!(
        s.handle(msg.clone(), &mut phase)
            .unwrap()
            .get("error")
            .is_some()
    );
    msg["params"]["protocolVersion"] = json!("2025-06-18");
    assert!(
        s.handle(msg.clone(), &mut phase)
            .unwrap()
            .get("result")
            .is_some()
    );
    assert!(s.handle(msg, &mut phase).unwrap().get("error").is_some());
    assert!(
        s.handle(
            json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":"request_grant"}}),
            &mut phase
        )
        .unwrap()
        .get("error")
        .is_some()
    );
    assert!(!s.attempted);
    f.no_request();
}

#[test]
fn default_denies_submissions_and_credential_pickup() {
    let f = Temp::new();
    let mut s = f.session(false);
    let req = request(&mut f.session(true));
    assert!(s.call(&req).is_err());
    assert!(
        s.call(&json!({"name":"get_status"}))
            .unwrap()
            .get("requestGuard")
            .is_none()
    );
    for name in [
        "read",
        "read-window",
        "wait",
        "collect",
        "request-text",
        "mac_perform",
        "approve",
        "probe",
    ] {
        assert!(f.session(true).call(&json!({"name":name})).is_err());
    }
    f.no_request();
}

#[test]
fn guard_is_short_lived_scoped_and_consumed_even_on_failure() {
    let f = Temp::new();
    for i in 0..8 {
        let mut s = f.session(true);
        let original = request(&mut s);
        let mut bad = original.clone();
        let g = s.guard.as_mut().unwrap();
        match i {
            0 => bad["arguments"]["provider"] = json!("gemini"),
            1 => bad["arguments"]["environment"] = json!("prod"),
            2 => bad["arguments"]["site"] = json!("https://other.example.org"),
            3 => {
                bad["arguments"]["requestGuard"] =
                    request(&mut f.session(true))["arguments"]["requestGuard"].clone()
            }
            4 => g.created -= Duration::from_secs(61),
            5 => g.wall_time -= Duration::from_secs(61),
            6 => g.prior["state"] = json!("different"),
            _ => bad["path"] = json!("/tmp"),
        }
        assert!(s.call(&bad).is_err());
        assert!(s.call(&original).is_err());
        assert!(
            s.call(&json!({"name":"get_status"}))
                .unwrap()
                .get("requestGuard")
                .is_none()
        );
        f.no_request();
    }
}

#[test]
fn verifies_pin_again_after_startup() {
    for key_changed in [true, false] {
        let f = Temp::new();
        let mut s = f.session(true);
        let params = request(&mut s);
        if key_changed {
            fs::write(f.0.join("client.key"), [8; 32]).unwrap();
        } else {
            let path = f.0.join("client.json");
            fs::write(
                &path,
                fs::read_to_string(&path).unwrap().replace("demo", "other"),
            )
            .unwrap();
        }
        assert!(s.call(&params).is_err());
        assert!(s.call(&json!({"name":"get_status"})).is_err());
        f.no_request();
    }
}

pub(crate) fn fixture_watch(
    dir: &Path,
    pin: &str,
    http: read::Transport,
    id: String,
    denied: bool,
) {
    assert!(http.loopback.is_some());
    // Even a fully opted-in new process can only observe the prior
    // connection's decision. It must not acquire its read permission.
    let mut session = Session::new(dir, pin, true, true, http)
        .enable_read()
        .unwrap();
    let params = json!({"name":"wait_for_approval","arguments":{"grantId":id}});
    let mut stale = params.clone();
    stale["arguments"]["grantId"] = json!(format!("cg-{}", B64.encode([1; 32])));
    assert!(session.call(&stale).is_err());
    assert!(
        Session::new(dir, pin, true, false, http)
            .call(&params)
            .is_err()
    );
    // Limit an explicit snapshot to one request, even when still pending.
    let once = json!({"name":"wait_for_approval","arguments":{"grantId":id,"maxChecks":1}});
    let pending = session.call(&once).unwrap();
    assert_eq!(pending["remoteState"], "pending");
    assert_eq!(pending["readPerformed"], false);
    assert!(pending.get("readGuard").is_none());
    assert_eq!(session.queries, 2);
    let state = session.call(&params).unwrap();
    assert_eq!(
        state["remoteState"],
        if denied { "denied" } else { "approved" }
    );
    assert_eq!(state["readPerformed"], false);
    assert!(state.get("readGuard").is_none());
    assert!(session.call(&json!({"name":"read_approved_models","arguments":{"grantId":id,"readGuard":random().unwrap().as_str()}})).is_err());
    assert_eq!(state["grantId"], id);
    assert_eq!(session.queries, 3);
    session.queries = 8;
    assert!(session.call(&params).is_err());
}

// The test harness writes its own lines before and after this stdio session.
// Never compile this adapter into the distributable client.
pub(crate) fn fixture_stdio(dir: &Path, pin: &str, http: read::Transport) {
    assert!(http.loopback.is_some());
    let keys = env::var("DEVKEY_GRANT_TEST_KEYS").unwrap_or_default();
    let mut session = Session::new(dir, pin, true, true, http)
        .enable_read()
        .unwrap();
    session.exchange = env::var("DEVKEY_GRANT_TEST_CASE").as_deref() == Ok("recover-mcp-oauth");
    session.require_wag =
        session.exchange || env::var("DEVKEY_GRANT_TEST_CASE").as_deref() == Ok("recover-mcp-wag");
    if !keys.is_empty() {
        let path = Path::new(&keys);
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("devkey-grant-test-keys-")
        );
        session.mount = Some(mount::Mount::new(dir, path).unwrap());
    }
    if env::var("DEVKEY_GRANT_TEST_CASE").as_deref() == Ok("recover-mcp-http") {
        session.model_read = false;
        session.require_wag = true;
        session.exchange = true;
        let bearer = remote::credential(io::stdin().lock()).unwrap();
        return remote::serve(session, 0, bearer).unwrap();
    }
    session
        .serve(io::stdin().lock(), io::stdout().lock())
        .unwrap();
}

#[test]
fn reading_requires_all_opt_ins_and_a_fresh_single_use_approval() {
    let f = Temp::new();
    let mut readonly = f.session(false);
    readonly.watch = true;
    assert!(readonly.enable_read().is_err());
    assert!(f.session(true).enable_read().is_err());
    for i in 0..6 {
        let mut s = f.session(true);
        s.watch = true;
        let mut s = s.enable_read().unwrap();
        let id = format!("cg-{}", B64.encode([1; 32]));
        let mut permit = Guard::new(json!(id)).unwrap();
        let mut args = json!({"grantId":id,"readGuard":permit.token});
        match i {
            0 => permit.created -= Duration::from_secs(31),
            1 => permit.wall_time -= Duration::from_secs(31),
            2 => args["readGuard"] = json!(random().unwrap().as_str()),
            3 => args["grantId"] = json!("other"),
            4 => args["target"] = json!("other"),
            _ => {}
        }
        let original = json!({"name":"read_approved_models","arguments":{"grantId":id,"readGuard":permit.token}});
        s.submitted = Some(id);
        s.approved = Some(permit);
        if i == 5 {
            assert!(
                s.call(&json!({"name":"wait_for_approval","arguments":{}}))
                    .is_err()
            );
        }
        assert_eq!(
            s.call(&json!({"name":"read_approved_models","arguments":args})),
            Err(FAILED)
        );
        assert!(s.submitted.is_none() && s.approved.is_none());
        assert_eq!(s.call(&original), Err(FAILED));
        f.no_request();
    }
}

pub(crate) fn fixture_window(dir: &Path, pin: &str, http: read::Transport, state: &str, uses: u8) {
    assert!(http.loopback.is_some());
    let mut s = Session::new(dir, pin, false, false, http);
    let q = json!({"name":"get_window_status"});
    assert!(s.call(&q).is_err());
    s.window_checks = Some(1);
    assert!(
        s.call(&json!({"name":"get_window_status","arguments":{"device":"other"}}))
            .is_err()
    );
    let before = s.call(&json!({"name":"get_status"})).unwrap();
    let v = s.call(&q).unwrap();
    assert!(v.get("windowGuard").is_none());
    assert_eq!(v["windowState"], state);
    assert_eq!(v["remainingUses"], uses);
    assert_eq!(v["grantRequested"], false);
    assert_eq!(v["readPerformed"], false);
    assert!(v.get("device").is_none() && v.get("owner").is_none() && v.get("token").is_none());
    if state == "cooldown" {
        assert_eq!(v["localBusyUntil"], v["serverBusyUntil"]);
        assert!(v["localBusyUntil"].is_number());
    }
    if state == "inactive" {
        assert!(v["expiresAt"].is_null());
    }
    assert!(s.call(&q).is_err());
    assert_eq!(s.call(&json!({"name":"get_status"})).unwrap(), before);
    if state == "available" && uses == 2 {
        remote::window::exercise(dir, pin, http);
    }
    println!("Verified read-only environment snapshot: {state} ({uses})");
}

#[test]
fn separate_key_rechecks_both_directories_before_submission() {
    use std::os::unix::fs::PermissionsExt;
    for replace_state in [true, false] {
        let f = Temp::new();
        let volume = Temp::new();
        let spare = Temp::new();
        for (d, state) in [(&f, true), (&volume, false), (&spare, replace_state)] {
            if state {
                fs::remove_file(d.0.join("client.key")).unwrap();
            } else {
                fs::remove_file(d.0.join("client.json")).unwrap();
                fs::set_permissions(d.0.join("client.key"), fs::Permissions::from_mode(0o400))
                    .unwrap();
                if d.0 == volume.0 {
                    fs::set_permissions(&d.0, fs::Permissions::from_mode(0o500)).unwrap();
                }
            }
        }
        let mut session = f.session(true);
        session.mount = Some(mount::Mount::new(&f.0, &volume.0).unwrap());
        let args = request(&mut session);
        let source = if replace_state { &f.0 } else { &volume.0 };
        let moved = source.with_extension("held");
        // macOS needs write access to rename a directory. Change the test
        // fixture only while offline, restoring the required modes before RPC.
        fs::set_permissions(source, fs::Permissions::from_mode(0o700)).unwrap();
        fs::rename(source, &moved).unwrap();
        fs::rename(&spare.0, source).unwrap();
        if !replace_state {
            fs::set_permissions(&moved, fs::Permissions::from_mode(0o500)).unwrap();
            fs::set_permissions(source, fs::Permissions::from_mode(0o500)).unwrap();
        }
        assert!(
            mount::identity(
                &f.0,
                Some(&mount::Mount::new(&f.0, &volume.0).unwrap()),
                &f.1
            )
            .is_ok()
        );
        // Both directories have identical contents. Only a new process may
        // accept a new volume, and no request guard may cross this change.
        let changed = session.call(&json!({"name":"get_status"}));
        let result = session.call(&args);
        for dir in [source, &moved, &volume.0] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::rename(source, &spare.0).unwrap();
        fs::rename(moved, source).unwrap();
        assert!(changed.is_err() && result.is_err());
        assert!(session.attempted && session.guard.is_none());
        f.no_request();
        spare.no_request();
    }
}

#[test]
fn review_link_requires_this_submission_and_does_not_spend_the_request_guard() {
    let f = Temp::new();
    let id = format!("cg-{}", B64.encode([1; 32]));
    for allow in [false, true] {
        let mut session = f.session(allow);
        let advertised = tools(allow, false, false, false, false, false);
        let status = advertised["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "get_status")
            .unwrap();
        assert_eq!(
            status["inputSchema"]["properties"]
                .get("reviewId")
                .is_some(),
            allow
        );
        assert_eq!(status["inputSchema"]["maxProperties"], 1);
        assert_eq!(
            status["inputSchema"]["properties"]["resumeId"]["pattern"],
            GRANT_PATTERN
        );
        assert_eq!(
            status["inputSchema"]["properties"]["outcomeId"]["pattern"],
            GRANT_PATTERN
        );
        assert_eq!(status["annotations"]["openWorldHint"], false);
        assert_eq!(status["annotations"]["readOnlyHint"], true);
        let ordinary = json!({"name":"get_status"});
        let before = session.call(&ordinary).unwrap();
        for args in [
            json!({"reviewId":id}),
            json!({"reviewId":null}),
            json!({"grantId":id}),
            json!({"reviewId":id,"host":"untrusted"}),
            json!({"reviewId":"bad"}),
            json!({"resumeId":id}),
            json!({"resumeId":"bad"}),
            json!({"resumeId":null}),
            json!({"outcomeId":null}),
            json!({"outcomeId":"bad"}),
            json!({"outcomeId":id,"resumeId":id}),
            json!({"outcomeId":id,"summaryOnly":true}),
            json!({"outcomeId":id,"reviewId":id}),
            json!({"resumeId":id,"reviewId":id}),
            json!({"resumeId":id,"host":"untrusted"}),
            json!([]),
        ] {
            let request = json!({"name":"get_status","arguments":args});
            assert!(session.call(&request).is_err());
        }
        assert_eq!(session.call(&ordinary).unwrap(), before);
        assert!(!session.attempted && session.review.is_none() && session.queries == 0);
        f.no_request();
    }
}

#[test]
fn watch_rejects_invalid_check_limits_without_polling_or_preserving_read_access() {
    let f = Temp::new();
    let id = format!("cg-{}", B64.encode([1; 32]));
    let mut session = f.session(true);
    session.watch = true;
    let mut session = session.enable_read().unwrap();
    for bad in [
        json!(0),
        json!(-1),
        json!(5),
        json!(true),
        json!(null),
        json!(1.5),
        json!("1"),
        json!([]),
    ] {
        session.approved = Some(Guard::new(json!(id)).unwrap());
        let params = json!({"name":"wait_for_approval","arguments":{"grantId":id,"maxChecks":bad}});
        assert_eq!(session.call(&params), Err(INVALID));
        assert!(session.approved.is_none());
    }
    let extra =
        json!({"name":"wait_for_approval","arguments":{"grantId":id,"maxChecks":1,"site":"other"}});
    assert_eq!(session.call(&extra), Err(INVALID));
    assert_eq!(session.queries, 0);
    let original = json!({"grantId":id});
    assert_eq!(watch_checks(&original, 0), Ok((id.as_str(), 4)));
    assert_eq!(watch_checks(&original, 7), Ok((id.as_str(), 1)));
    assert_eq!(watch_checks(&original, 8), Err(FAILED));
    assert_eq!(
        watch_checks(&json!({"grantId":"cg-bad","maxChecks":1}), 0),
        Err(INVALID)
    );
    for limit in 1..=4 {
        let params =
            json!({"name":"wait_for_approval","arguments":{"grantId":id,"maxChecks":limit}});
        assert!(session.call(&params).is_err()); // no journal, no network
        assert_eq!(session.queries, limit);
    }
    f.no_request();
}

#[test]
fn review_link_expires_on_either_clock_and_rejects_another_id() {
    let wall = SystemTime::now();
    let deadline = wall
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 120;
    let mut review = Review {
        receipt: json!({"deadline":deadline,"grantId":"original"}),
        started: Instant::now(),
        wall,
    };
    assert!(review.matches("original") && !review.matches("other"));
    review.started -= Duration::from_secs(121);
    assert!(!review.matches("original"));
    review.started = Instant::now();
    review.wall = wall + Duration::from_secs(1_000);
    assert!(!review.matches("original"));
    review.wall = wall - Duration::from_secs(grants::REVIEW + 1);
    assert!(!review.matches("original"));
}

// Exercise the actual MCP dispatch against both packaged Workers. Only
// invoked by the loopback-only grant_client_with_packaged_workers test.
pub(crate) fn fixture_window_read(dir: &Path, pin: &str, http: read::Transport) {
    assert!(http.loopback.is_some());
    let mut s = Session::new(dir, pin, false, false, http);
    s.window_checks = Some(4);
    s.window_read = true;
    let state = s.call(&json!({"name":"get_window_status"})).unwrap();
    assert_eq!(state["windowState"], "available");
    assert_eq!(state["remainingUses"], 2);
    assert!(state["windowGuard"].as_str().is_some_and(grants::id));
    let rpc = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{
        "name":"read_window_models","arguments":{"windowGuard":state["windowGuard"],
        "provider":state["provider"],"environment":state["environment"]}}});
    let mut phase = 2;
    // A new process cannot use this connection's permit.
    let mut other = Session::new(dir, pin, false, false, http);
    other.window_read = true;
    other.window_checks = Some(4);
    assert_eq!(
        other.handle(rpc.clone(), &mut phase).unwrap()["result"]["isError"],
        true
    );
    assert!(!dir.join("catalog-request.json").exists());
    let reply = s.handle(rpc.clone(), &mut phase).unwrap();
    let local = s.call(&json!({"name":"get_status"})).unwrap();
    assert_eq!(local["state"], "read");
    let expected = model_list(
        local["grantId"].as_str().unwrap(),
        "openai",
        vec!["sample-v1".into()],
    );
    assert_eq!(reply["result"]["structuredContent"], expected);
    assert_eq!(reply["result"]["content"][0]["text"], expected.to_string());
    assert_eq!(
        s.handle(rpc, &mut phase).unwrap()["result"]["isError"],
        true
    );
    assert!(s.window_permit.is_none());
    println!("Verified one MCP window read, another connection refused and no replay.");
}

#[test]
fn window_read_never_retries_after_bad_input_a_stale_offer_or_a_new_status_query() {
    let f = Temp::new();
    for case in [
        "expired", "rollback", "provider", "target", "token", "extra", "refresh", "identity",
    ] {
        let mut s = f.session(false);
        s.window_read = true;
        s.window_checks = Some(4);
        let mut guard = Guard::new(json!({"environment":"demo","provider":"openai"})).unwrap();
        let permit = read::catalog::window::Permit::fixture(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        );
        let mut args = guard.prior.clone();
        args["windowGuard"] = json!(guard.token);
        let valid = json!({"name":"read_window_models","arguments":args});
        match case {
            "expired" => guard.created -= Duration::from_secs(15),
            "rollback" => guard.wall_time += Duration::from_secs(100),
            "provider" => args["provider"] = json!("gemini"),
            "target" => args["environment"] = json!("other"),
            "token" => args["windowGuard"] = json!("invalid"),
            "extra" => args["url"] = json!("other"),
            "identity" => s.pin = "dc1-invalid",
            _ => {}
        }
        s.window_permit = Some((guard, permit));
        if case == "refresh" {
            assert!(
                s.call(&json!({"name":"get_window_status","arguments":{"other":1}}))
                    .is_err()
            );
            assert!(s.window_permit.is_none());
        }
        assert!(
            s.call(&json!({"name":"read_window_models","arguments":args}))
                .is_err()
        );
        assert!(s.window_permit.is_none() && s.attempted);
        assert!(s.call(&valid).is_err());
        f.no_request();
    }
}

#[test]
fn models_expose_only_the_first_fifty_identifiers() {
    let model_ids: Vec<_> = (0..52).map(|i| format!("id-{i}")).collect();
    let result = model_list("original", "openai", model_ids.clone());
    assert_eq!(
        result,
        json!({"grantId":"original","provider":"openai","models":&model_ids[..50],
        "modelsInPage":52,"truncated":true,"readPerformed":true})
    );
}

#[test]
fn gateway_probe_requires_latest_local_snapshot_and_spends_every_attempt() {
    use gateway::Mode;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    for case in [
        "offline",
        "before",
        "other",
        "older",
        "bad-snapshot",
        "elapsed",
        "wall",
        "path",
        "args",
        "client",
        "plan",
    ] {
        let f = Temp::new();
        let mut s = f.session(false);
        s.http.loopback = Some(listener.local_addr().unwrap());
        s.gateway = Some(if case == "offline" {
            Mode::Offline
        } else {
            Mode::Ready(None)
        });
        let get = json!({"name":"get_gateway"});
        let plan = s.call(&get).unwrap();
        assert!(plan["health"].is_null());
        let mut check =
            json!({"name":"check_gateway","arguments":{"checkGuard":plan["checkGuard"]}});
        match case {
            "offline" => assert!(plan.get("checkGuard").is_none()),
            "before" => s.gateway = Some(Mode::Ready(None)),
            "other" => {
                let mut b = f.session(false);
                b.gateway = Some(Mode::Ready(None));
                check["arguments"]["checkGuard"] = b.call(&get).unwrap()["checkGuard"].clone();
            }
            "older" => assert_ne!(s.call(&get).unwrap()["checkGuard"], plan["checkGuard"]),
            "bad-snapshot" => assert!(
                s.call(&json!({"name":"get_gateway","arguments":{"path":"canary"}}))
                    .is_err()
            ),
            "elapsed" | "wall" | "plan" => {
                let Some(Mode::Ready(Some(g))) = &mut s.gateway else {
                    panic!()
                };
                match case {
                    "elapsed" => g.created -= Duration::from_secs(61),
                    "wall" => g.wall_time -= Duration::from_secs(61),
                    _ => g.prior["environment"] = json!("other"),
                }
            }
            "path" => check["url"] = json!("https://canary.example.org"),
            "args" => check["arguments"]["gateway"] = json!("canary.example.org"),
            "client" => fs::write(f.0.join("client.key"), [7; 32]).unwrap(),
            _ => unreachable!(),
        }
        assert!(s.call(&check).is_err());
        assert!(matches!(s.gateway, Some(Mode::Offline | Mode::Spent)));
        assert!(s.call(&check).is_err());
        if case != "client" {
            assert!(s.call(&get).unwrap().get("checkGuard").is_none());
        }
        f.no_request();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
}

fn accept_fixture(listener: &std::net::TcpListener) -> std::net::TcpStream {
    let timeout = Duration::from_secs(5);
    let start = Instant::now();
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && start.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => panic!("missing loopback call: {e}"),
        }
    };
    // macOS can inherit O_NONBLOCK from the listener. The peer may still
    // be writing headers, so use bounded blocking IO on this stream only.
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(timeout)).unwrap();
    socket.set_write_timeout(Some(timeout)).unwrap();
    socket
}

#[test]
fn gateway_mode_gets_only_the_public_marker_and_never_returns_untrusted_content() {
    use std::io::BufReader;
    use std::net::TcpListener;
    for (body, ok) in [
        (r#"{"service":"devkey-gateway","version":1}"#, true),
        (
            r#"{"service":"devkey-gateway","version":1,"unexpected":"PRIVATE_CANARY"}"#,
            false,
        ),
    ] {
        let f = Temp::new();
        let mut s = f.session(false);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        s.http.loopback = Some(listener.local_addr().unwrap());
        s.gateway = Some(gateway::Mode::Ready(None));
        let mut plan = s.call(&json!({"name":"get_gateway"})).unwrap();
        let guard = plan.as_object_mut().unwrap().remove("checkGuard").unwrap();
        assert!(grants::id(guard.as_str().unwrap()));
        let rpc = json!({"jsonrpc":"2.0","method":"tools/call","id":1,
            "params":{"name":"check_gateway","arguments":{"checkGuard":guard}}});
        std::thread::scope(|scope| {
            scope.spawn(||{
                let mut sock = accept_fixture(&listener);
                let mut lines=BufReader::new(&sock).lines();
                assert_eq!(lines.next().unwrap().unwrap(),"GET /catalog.example.org/healthz HTTP/1.1");
                for line in lines {
                    let line=line.unwrap();
                    if line.is_empty(){break;}
                    for part in ["authorization", "cookie", "api-key", "sk1.",guard.as_str().unwrap(),&f.1] {
                        assert!(!line.to_lowercase().contains(&part.to_lowercase()));
                    }
                }
                write!(sock,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            });
            let reply = s.handle(rpc.clone(), &mut 2).unwrap();
            assert_eq!(reply["result"]["isError"], !ok);
            assert!(!reply.to_string().contains("PRIVATE_CANARY"));
            assert!(!reply.to_string().contains(guard.as_str().unwrap()));
            if ok {
                plan["health"] = json!("up");
                assert_eq!(reply["result"]["structuredContent"], plan);
                assert_eq!(plan["routes"], json!([]));
                assert!(plan["token"].is_null());
                assert_eq!(plan["credentialsReturned"], false);
            }
        });
        assert_eq!(s.handle(rpc, &mut 2).unwrap()["result"]["isError"], true);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        f.no_request();
    }
}

// Called only by the isolated packaged Worker recovery test. The session
// ends before the separate, phone-reviewed model request starts.
pub(crate) fn fixture_gateway(dir: &Path, pin: &str, http: read::Transport) {
    assert!(http.loopback.is_some());
    let mut session = Session::new(dir, pin, false, false, http);
    session.gateway = Some(gateway::Mode::Ready(None));
    let mut plan = session.call(&json!({"name":"get_gateway"})).unwrap();
    let guard = plan.as_object_mut().unwrap().remove("checkGuard").unwrap();
    assert!(plan["health"].is_null() && plan["token"].is_null());
    assert_eq!(plan["routes"], json!([]));
    let check = json!({"name":"check_gateway","arguments":{"checkGuard":guard}});
    plan["health"] = json!("up");
    assert_eq!(session.call(&check).unwrap(), plan);
    assert!(session.call(&check).is_err());
    assert!(!dir.join("catalog-request.json").exists());
    println!("Verified pinned gateway-only MCP against packaged Worker.");
}

fn probe_request(s: &mut Session<'_>) -> Value {
    let info = s.call(&json!({"name":"get_deployment"})).unwrap();
    assert_eq!(info["enrollmentChecked"], false);
    assert!(grants::id(info["probeGuard"].as_str().unwrap()));
    json!({"name":"check_enrollment","arguments":{"probeGuard":info["probeGuard"]}})
}

#[test]
fn enrollment_probe_is_explicit_pinned_and_spent_before_io() {
    let f = Temp::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut disabled = f.session(true);
    let status = json!({"name":"get_status"});
    assert!(
        disabled
            .call(&json!({"name":"get_deployment"}))
            .unwrap()
            .get("probeGuard")
            .is_none()
    );
    assert!(disabled.call(&json!({"name":"check_enrollment"})).is_err());
    for i in 0..8 {
        let mut s = f.session(true);
        s.probe = Some(probe::Gate::default());
        s.http.loopback = Some(listener.local_addr().unwrap());
        let mut params = probe_request(&mut s);
        assert_eq!(params, probe_request(&mut s));
        let valid = params.clone();
        let state = s.call(&status).unwrap();
        assert_eq!(state["probeFresh"], false);
        assert!(state.get("requestGuard").is_none());
        let probe::Channel::Offered(guard) = &mut s.probe.as_mut().unwrap().channel else {
            panic!()
        };
        match i {
            0 => params["arguments"]["profile"] = json!("wrong"),
            1 => params["arguments"]["probeGuard"] = json!("foreign"),
            2 => params["arguments"] = json!({}),
            3 => params["site"] = json!("https://untrusted.example.org"),
            4 => guard.created -= Duration::from_secs(61),
            5 => guard.wall_time += Duration::from_secs(61),
            6 => guard.prior["environment"] = json!("other"),
            _ => s.pin = "invalid",
        }
        assert!(s.call(&params).is_err());
        s.pin = &f.1;
        assert!(s.call(&valid).is_err());
        assert!(
            s.call(&json!({"name":"get_deployment"}))
                .unwrap()
                .get("probeGuard")
                .is_none()
        );
        assert!(s.call(&status).unwrap().get("requestGuard").is_none());
        assert!(s.call(&request(&mut disabled)).is_err());
        f.no_request();
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn enrollment_expiry_blocks_a_previously_issued_request_guard() {
    let f = Temp::new();
    for monotonic in [true, false] {
        let mut s = f.session(true);
        s.probe = Some(probe::Gate::default());
        let _ = probe_request(&mut s);
        let gate = s.probe.as_mut().unwrap();
        let accepted = gate.take().unwrap();
        gate.channel = probe::Channel::Confirmed(accepted);
        let submission = request(&mut s);
        let probe::Channel::Confirmed(g) = &mut s.probe.as_mut().unwrap().channel else {
            panic!()
        };
        if monotonic {
            g.created -= Duration::from_secs(61)
        } else {
            g.wall_time += Duration::from_secs(61)
        };
        assert!(s.call(&submission).is_err());
        let state = s.call(&json!({"name":"get_status"})).unwrap();
        assert_eq!(state["probeFresh"], false);
        assert!(state.get("requestGuard").is_none());
        f.no_request();
    }
}

// Runs against the real packaged account and gateway Workers with an
// isolated D1 fixture. The signed device was just enrolled by invitation.
pub(crate) fn fixture_probe(profile: &Profile, pin: &str, http: read::Transport) -> Value {
    assert!(http.loopback.is_some());
    let f = Temp::new();
    fs::write(
        f.0.join("client.json"),
        serde_json::to_vec(profile).unwrap(),
    )
    .unwrap();
    let mut s = Session::new(&f.0, pin, true, false, http);
    s.probe = Some(probe::Gate::default());
    let status = json!({"name":"get_status"});
    let initial = s.call(&status).unwrap();
    assert_eq!(initial["probeFresh"], false);
    assert!(initial.get("requestGuard").is_none());
    let params = probe_request(&mut s);
    let rpc = json!({"jsonrpc":"2.0","method":"tools/call","id":33,"params":params});
    let response = s.handle(rpc.clone(), &mut 2).unwrap();
    assert_eq!(response["result"]["isError"], false);
    let report = response["result"]["structuredContent"].clone();
    let after = s.call(&status).unwrap();
    assert_eq!(after["probeFresh"], true);
    assert!(grants::id(after["requestGuard"].as_str().unwrap()));
    assert_eq!(s.handle(rpc, &mut 2).unwrap()["result"]["isError"], true);
    f.no_request();
    println!("Verified signed MCP enrollment check before offering a grant, without submitting.");
    report
}

#[test]
fn enrollment_requires_matching_account_then_gateway_before_one_submission() {
    use std::{io::BufReader, net::TcpListener};
    // Simulate an account refusal, a replayed reply, a bad gateway and a
    // valid ordered exchange. Unexpected calls must not leave loopback.
    for case in ["revoked", "nonce", "health", "active"] {
        let f = Temp::new();
        let mut s = f.session(true);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        s.http.loopback = Some(listener.local_addr().unwrap());
        s.probe = Some(probe::Gate::default());
        let offer = probe_request(&mut s);
        let rpc = json!({"jsonrpc":"2.0","id":44,"method":"tools/call","params":offer});
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let receive=|line:&str| {
                    let socket = accept_fixture(&listener);
                    let mut reader=BufReader::new(&socket);
                    let mut headers=(&mut reader).lines();
                    assert_eq!(headers.next().unwrap().unwrap(),line);
                    let mut n=0;
                    for header in headers {
                        let header=header.unwrap().to_lowercase();
                        if header.is_empty(){break;}
                        assert!(!header.starts_with("authorization:") && !header.starts_with("cookie:"));
                        if let Some(length)=header.strip_prefix("content-length: ") {
                            n=length.parse::<usize>().unwrap();
                        }
                    }
                    assert!(n<16384);
                    let mut bytes=vec![0;n];
                    reader.read_exact(&mut bytes).unwrap();
                    let body=if bytes.is_empty(){ Value::Null } else {serde_json::from_slice(&bytes).unwrap()};
                    (socket,body)
                };
                let send=|mut socket:std::net::TcpStream,body:Value| {
                    let b=body.to_string();
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",b.len()).unwrap();
                };
                let (account,proof)=receive("POST /accounts.example.org/v1/grants/enroll HTTP/1.1");
                assert_eq!(proof["action"],"check");
                assert!(!proof.to_string().contains(offer["arguments"]["probeGuard"].as_str().unwrap()));
                let mut ack=json!({"device":proof["device"],"nonce":proof["nonce"],"state":"active"});
                match case {
                    "revoked"=>ack["state"]=json!("revoked"),
                    "nonce"=>ack["nonce"]=json!("PRIVATE_CANARY"),
                    _=>{}
                }
                send(account,ack);
                if matches!(case,"revoked"|"nonce"){return;}
                let (gateway,body)=receive("GET /catalog.example.org/healthz HTTP/1.1");
                assert!(body.is_null());
                if case=="health" {
                    send(gateway,json!({"service":"PRIVATE_CANARY","version":1}));
                    return;
                }
                send(gateway,json!({"service":"devkey-gateway","version":1}));
                let (submit,data)=receive("POST /accounts.example.org/v1/grants/request HTTP/1.1");
                assert_eq!(data["claim"]["device"],proof["device"]);
                send(submit,json!({"ticket":data["claim"]["ticket"],"state":"pending"}));
            });
            let reply = s.handle(rpc.clone(), &mut 2).unwrap();
            assert_eq!(reply["result"]["isError"], case != "active");
            assert!(!reply.to_string().contains("PRIVATE_CANARY"));
            f.no_request();
            let status = s.call(&json!({"name":"get_status"})).unwrap();
            assert_eq!(status["probeFresh"], case == "active");
            if case == "active" {
                let command = request(&mut s);
                let pending = s.call(&command).unwrap();
                assert_eq!(pending["state"], "submitted");
                assert!(s.call(&command).is_err());
                let link = s
                    .call(&json!({"name":"get_status","arguments":{"reviewId":pending["grantId"]}}))
                    .unwrap();
                assert_eq!(link["review"]["id"], pending["grantId"]);
            } else {
                assert!(status.get("requestGuard").is_none());
                assert!(s.call(&offer).is_err());
                f.no_request();
            }
        });
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }
}

#[test]
fn offline_summary_preserves_guards_and_reports_only_process_budgets() {
    let f = Temp::new();
    let view = json!({"name":"get_status","arguments":{"summaryOnly":true}});
    let mut s = f.session(true);
    s.watch = true;
    s.queries = 3;
    let summary = s.call(&view).unwrap();
    assert!(s.guard.is_none());
    let (profile, _) = s.identity().unwrap();
    assert_eq!(
        summary,
        json!({
            "localOnly":true,"remoteChecked":false,"deployment":deployment(&profile),
            "capabilities":s.call(&json!({"name":"list_capabilities"})).unwrap(),
            "catalog":{"state":"empty","deadline":null,"expired":null},
            "processBudget":{"approvalChecksRemaining":5,"windowChecksRemaining":0,
                "submissionAttemptsRemaining":1,"windowReadAttemptsRemaining":0}
        })
    );
    let params = request(&mut s);
    for invalid in [
        json!({"summaryOnly":false}),
        json!({"summaryOnly":1}),
        json!({"summaryOnly":"true"}),
        json!({"summaryOnly":true,"reviewId":null}),
        json!({"summaryOnly":true,"resumeId":"other"}),
        json!({"summaryOnly":true,"provider":"openai"}),
    ] {
        assert!(
            s.call(&json!({"name":"get_status","arguments":invalid}))
                .is_err()
        );
    }
    assert_eq!(s.call(&view).unwrap(), summary);
    assert_eq!(
        s.guard.as_ref().unwrap().token,
        params["arguments"]["requestGuard"]
    );
    assert_eq!(s.queries, 3);
    assert!(!s.attempted);
    // A failed submission spends the attempt even when capabilities stay enabled.
    assert!(
        s.call(&json!({"name":"request_grant","arguments":{}}))
            .is_err()
    );
    assert_eq!(
        s.call(&view).unwrap()["processBudget"]["submissionAttemptsRemaining"],
        0
    );

    let mut w = f.session(false);
    w.window_read = true;
    w.window_checks = Some(2);
    let guard = Guard::new(json!({})).unwrap();
    let token = guard.token.clone();
    w.window_permit = Some((guard, read::catalog::window::Permit::fixture(100)));
    let status = w.call(&view).unwrap();
    assert!(!status.to_string().contains(&token));
    assert_eq!(
        status["processBudget"],
        json!({"windowChecksRemaining":2,"windowReadAttemptsRemaining":1,
        "approvalChecksRemaining":0,"submissionAttemptsRemaining":0})
    );
    assert_eq!(w.window_permit.as_ref().unwrap().0.token, token);
    assert_eq!(w.window_checks, Some(2));
    let lock = fs::File::open(&f.0).unwrap();
    lock.try_lock().unwrap();
    assert!(w.call(&view).is_err());
    drop(lock);
    assert_eq!(w.call(&view).unwrap(), status);
    f.no_request();
}

#[test]
fn offline_summary_does_not_create_an_enrollment_offer() {
    let f = Temp::new();
    let mut s = f.session(true);
    s.probe = Some(probe::Gate::default());
    let view = s
        .call(&json!({"name":"get_status","arguments":{"summaryOnly":true}}))
        .unwrap();
    assert_eq!(view["capabilities"]["probeRequired"], true);
    assert!(view["deployment"].get("probeGuard").is_none());
    assert!(matches!(s.probe.unwrap().channel, probe::Channel::Idle));
    assert!(s.guard.is_none());
    f.no_request();
}

#[test]
fn deployment_identifies_a_public_route_without_claiming_registration() {
    let f = Temp::new();
    let mut session = f.session(true);
    let (mut profile, key) = session.identity().unwrap();
    let device = Enrollment::new(&profile, &key).unwrap().device;
    let view = session
        .call(&json!({"name":"get_deployment","arguments":{}}))
        .unwrap();
    assert_eq!(view["scope"], "cloudTestCatalog");
    assert_eq!(view["resource"], profile.target.resource(&profile.site));
    assert_eq!(view["name"], "accounts.example.org");
    assert_eq!(view["newEnvironments"], "deviceEnrollmentRequired");
    for field in ["approvalPage", "app"] {
        assert_eq!(view.get(field), Some(&Value::Null));
    }
    for field in [
        "remoteChecked",
        "permissionChecked",
        "enrollmentChecked",
        "deployApprovals",
    ] {
        assert_eq!(view[field], false);
    }
    let raw = view.to_string();
    for private in [&device, &profile.owner, &profile.target.issuer, &f.1] {
        assert!(!raw.contains(private.as_str()));
    }
    assert_eq!(deployment(&profile), view);
    profile.owner = B64.encode([4; 32]);
    assert_eq!(deployment(&profile), view);
    profile.target.environment = "stage".into();
    assert_ne!(deployment(&profile)["resource"], view["resource"]);
    assert!(!session.attempted && session.guard.is_none());
    f.no_request();
}
