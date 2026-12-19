use super::*;
use devkey_cloud::{grants::summary::CountRequest, session_hash, sessions::session_id};

const SITE: &str = "https://accounts.example.org";
const START: &str = "汇总 Mac 与云端";

fn signed_in(multi: bool, fault: &'static str) -> Result<(Headless, Arc<StubNetwork>, Server)> {
    let (mac, first) = mock_mac(MAC, 7, None, Duration::ZERO, (1, Duration::ZERO))?;
    let (_, second) = mock_mac(
        overview::OTHER,
        8,
        None,
        Duration::ZERO,
        (1, Duration::ZERO),
    )?;
    let state = Arc::new(Mutex::new((String::new(), Vec::new())));
    let handler: StubHandler = Arc::new(move |req, reply| {
        assert!(!req.follow_redirects);
        assert_eq!(req.cache, HttpCache::NoStore);
        let HttpBody::Bytes(data) = req.body else {
            panic!()
        };
        let auth = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Authorization"));
        let mut response = StubResponse::default();
        response.status = 200;
        let mut state = state.lock().unwrap();
        let owner = enclave::enrollment_id(SITE).unwrap();
        let body = match req.url.strip_prefix(SITE).unwrap() {
            "/v1/session" => {
                assert!(auth.is_none());
                let login: devkey_cloud::Login = serde_json::from_slice(&data).unwrap();
                assert_eq!(login.account_id(SITE, now()).unwrap(), owner);
                state.0 = login.session_hash;
                let ttl = if fault == "short" { 20 } else { 600 };
                json!({"account_id":owner,"expires":now()+ttl,"active_sessions":1})
            }
            path => {
                let secret = auth.unwrap().1.strip_prefix("Bearer ").unwrap();
                assert_eq!(session_hash(SITE, secret).unwrap(), state.0);
                let query = CountRequest::parse(&data).unwrap();
                assert!(!state.1.contains(&query.count_nonce));
                state.1.push(query.count_nonce.clone());
                let (queue, waiting) = match path {
                    "/v1/grants/next" => ("catalog", 100),
                    "/v1/streams/next" => ("paid", 0),
                    _ => panic!(),
                };
                let mut out = json!({"count_nonce":query.count_nonce,"session_id":session_id(SITE,&state.0).unwrap(),"owner":owner,"queue":queue,"waiting":waiting});
                match (queue, fault) {
                    ("catalog", "delay") => response.delay = Duration::from_secs(8),
                    ("paid", "off") => response.status = 404,
                    ("paid", "secret") => out["prompt"] = json!("PRIVATE-CANARY"),
                    ("paid", "large") => out["waiting"] = json!(101),
                    ("paid", "replay") => out["count_nonce"] = json!(state.1[0]),
                    ("paid", "queue") => out["queue"] = json!("catalog"),
                    ("paid", key @ ("session_id" | "owner")) => out[key] = json!("other"),
                    _ => (),
                }
                out
            }
        };
        response.body = serde_json::to_vec(&body).unwrap();
        reply.send(response);
    });
    let mut routes = vec![
        ("POST https://watch.example.org/devkey/v2".into(), first),
        ("POST https://second.example.org/devkey/v2".into(), second),
    ];
    for path in ["session", "grants/next", "streams/next"] {
        routes.push((
            format!("POST {SITE}/v1/{path}"),
            StubRoute::Handler(handler.clone()),
        ));
    }
    let root = if multi {
        nsh_engine::Root::of::<overview::MultiMac>()
    } else {
        nsh_engine::Root::of::<WaitingApp>()
    };
    let (mut app, network) = start_screen(root, routes)?;
    app.press("连接设置").unwrap();
    assert!(!app.shows(START));
    app.press("独立部署账号设置").unwrap();
    app.type_text(
        "text:账号域名，如 accounts.example.com",
        "accounts.example.org",
    )
    .unwrap();
    app.press("登录已有账号").unwrap();
    app.wait_for("刷新会话").unwrap();
    assert!(!app.shows(START));
    app.press("收起账号设置").unwrap();
    app.wait_for(START).unwrap();
    assert_eq!(network.requests().len(), 1);
    Ok((app, network, mac))
}

#[test]
fn combined_counts_require_a_tap_and_leave_each_authority_unchanged() -> Result<()> {
    for multi in [false, true] {
        let (mut app, network, mac) = signed_in(multi, "")?;
        foreground_request(&mac)?;
        let mut reads = 1;
        if multi {
            app.press("只汇总 Mac 申请").unwrap();
            app.wait_for("本次快照 · 已统计 2/2 个连接 · 待审批 1 条")
                .unwrap();
            reads += 2;
            assert_eq!(network.requests().len(), reads);
        }
        app.press(START).unwrap();
        let label = format!("text:{SITE}\n模型列表待审批 100+ 条\n计费生成待核对 0 条");
        app.wait_for(&label).unwrap();
        let total = if multi { 2 } else { 1 };
        assert!(app.shows(&format!(
            "Mac · 本次快照 · 已统计 {total}/{total} 个连接 · 待审批 1 条"
        )));
        assert!(!app.shows("拒绝") && !app.shows("退出登录"));
        assert_eq!(
            mac.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "waiting"
        );
        app.fast_forward(Duration::from_secs(60)).unwrap();
        app.wait_for("快照已过期，请重新汇总").unwrap();
        assert!(!app.shows(&label));
        assert_eq!(network.requests().len(), reads + total + 2);
    }
    Ok(())
}

#[test]
fn unknown_and_unbound_counts_never_appear_as_zero() -> Result<()> {
    for fault in [
        "off",
        "secret",
        "large",
        "replay",
        "queue",
        "session_id",
        "owner",
    ] {
        let (mut app, network, _) = signed_in(false, fault)?;
        app.press(START).unwrap();
        app.wait_for(&format!(
            "text:{SITE}\n模型列表待审批 100+ 条\n计费生成待核对 未核实"
        ))
        .unwrap();
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|s| s.contains("PRIVATE-CANARY"))
        );
        assert_eq!(network.requests().len(), 4);
    }
    Ok(())
}

#[test]
fn late_counts_do_not_survive_interruption_or_reopen_an_account() -> Result<()> {
    for interrupt in ["background", "stop", "account", "timeout"] {
        let (mut app, network, _) = signed_in(false, "delay")?;
        app.press(START).unwrap();
        app.wait_for("正在查询云端 · 模型列表待审批").unwrap();
        match interrupt {
            "background" => background_and_return(&mut app),
            "stop" => app.press("停止汇总").unwrap(),
            "account" => app.press("独立部署账号设置").unwrap(),
            _ => app.fast_forward(Duration::from_secs(5)).unwrap(),
        }
        app.fast_forward(Duration::from_secs(10)).unwrap();
        if interrupt == "timeout" {
            app.wait_for(&format!(
                "text:{SITE}\n模型列表待审批 未核实\n计费生成待核对 0 条"
            ))
            .unwrap();
            assert_eq!(network.requests().len(), 4);
        } else {
            assert_eq!(network.requests().len(), 3);
            assert!(
                !app.screen()
                    .texts()
                    .iter()
                    .any(|s| s.contains("计费生成待核对"))
            );
        }
    }
    Ok(())
}

#[test]
fn short_login_bounds_the_combined_snapshot() -> Result<()> {
    let (mut app, network, _) = signed_in(false, "short")?;
    app.press(START).unwrap();
    let label = format!("text:{SITE}\n模型列表待审批 100+ 条\n计费生成待核对 0 条");
    app.wait_for(&label).unwrap();
    app.fast_forward(Duration::from_secs(20)).unwrap();
    app.wait_for("快照已过期，请重新汇总").unwrap();
    assert!(!app.shows(&label));
    assert_eq!(network.requests().len(), 4);
    Ok(())
}
