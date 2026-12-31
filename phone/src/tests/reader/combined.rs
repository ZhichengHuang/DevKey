use super::*;
use devkey_cloud::{grants::summary::CountRequest, session_hash, sessions::session_id};

const SITE: &str = "https://accounts.example.org";
const START: &str = "汇总 Mac 与云端";

fn signed_in(multi: bool, fault: &'static str) -> Result<(Headless, Arc<StubNetwork>, Server)> {
    login(Some(multi), fault)
}

fn login(
    paired: Option<bool>,
    fault: &'static str,
) -> Result<(Headless, Arc<StubNetwork>, Server)> {
    let (mac, first) = mock_mac(MAC, 7, None, Duration::ZERO, (1, Duration::ZERO))?;
    let (_, second) = mock_mac(
        overview::OTHER,
        8,
        None,
        Duration::ZERO,
        (1, Duration::ZERO),
    )?;
    let issued = now() - 4;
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
            path @ ("/v1/grants/decide" | "/v1/streams/decide") => {
                let secret = auth.unwrap().1.strip_prefix("Bearer ").unwrap();
                assert_eq!(session_hash(SITE, secret).unwrap(), state.0);
                let decision: devkey_cloud::grants::Decision =
                    serde_json::from_slice(&data).unwrap();
                let key = SigningKey::from_slice(&[8; 32]).unwrap();
                let public = B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
                assert!(decision.valid(SITE, &public, &session_id(SITE, &state.0).unwrap(), now()));
                assert_eq!(
                    path == "/v1/streams/decide",
                    matches!(fault, "paid" | "turn-paid")
                );
                assert_eq!(
                    decision.claim.generation.is_some(),
                    matches!(fault, "paid" | "turn-paid")
                );
                assert_eq!(decision.claim.device, id(4));
                assert_eq!(decision.claim.ticket, id(2));
                assert_eq!(decision.claim.issued, issued);
                json!({"ticket":id(2),"state":if decision.approve {"approved"} else {"denied"}})
            }
            path => {
                let secret = auth.unwrap().1.strip_prefix("Bearer ").unwrap();
                assert_eq!(session_hash(SITE, secret).unwrap(), state.0);
                let (queue, waiting) = match path {
                    "/v1/grants/next" => ("catalog", 100),
                    "/v1/streams/next" => (
                        "paid",
                        match fault {
                            "turn-paid" => 10,
                            "paid" => 2,
                            _ => 0,
                        },
                    ),
                    _ => panic!(),
                };
                if let Some(query) = devkey_cloud::grants::summary::ListRequest::parse(&data) {
                    assert!(!state.1.contains(&query.list_nonce));
                    state.1.push(query.list_nonce.clone());
                    assert_eq!(queue == "paid", matches!(fault, "paid" | "turn-paid"));
                    let mut page = json!({"owner":owner,"session_id":session_id(SITE,&state.0).unwrap(),
                        "queue":queue,"list_nonce":query.list_nonce,
                        "entries":[{"ticket":id(1),"device":id(3),"issued":issued-1},
                                   {"ticket":id(2),"device":id(4),"issued":issued}]});
                    match fault {
                        "page-delay" => response.delay = Duration::from_secs(9),
                        "page-tuple" => page["entries"][1] = json!([id(2), id(4), issued]),
                        "page-owner" => page["owner"] = json!(id(14)),
                        "page-queue" => page["queue"] = json!("paid"),
                        "page-secret" => page["entries"][1]["prompt"] = json!("PRIVATE-CANARY"),
                        "page-session" => page["session_id"] = json!("A".repeat(22)),
                        "page-replay" => page["list_nonce"] = json!(state.1[0]),
                        "page-duplicate" => page["entries"][1]["ticket"] = json!(id(1)),
                        "page-empty" => page["entries"] = json!([]),
                        "page-order" => page["entries"].as_array_mut().unwrap().reverse(),
                        _ => (),
                    }
                    let mut position = serde_json::to_value(&query.position).unwrap();
                    let mut more = false;
                    if fault.starts_with("turn-") {
                        let first=(0..8u8).map(|i|json!({"ticket":id(i+40),"device":id(i+10),"issued":issued-9+u64::from(i)})).collect::<Vec<_>>();
                        match position["direction"].as_str().unwrap() {
                            "first" => {
                                page["entries"] = json!(first);
                                more = true;
                            }
                            "after" => {
                                assert_eq!(
                                    position,
                                    json!({"direction":"after","issued":issued-2,"device":id(17)})
                                );
                                match fault {
                                    "turn-delay" => response.delay = Duration::from_secs(9),
                                    "turn-boundary" => page["entries"][0] = first[7].clone(),
                                    "turn-back" => page["entries"][0] = first[0].clone(),
                                    "turn-position" => position["device"] = json!(id(13)),
                                    "turn-direction" => position["direction"] = json!("before"),
                                    "turn-more" => more = true,
                                    "turn-replay" => page["list_nonce"] = json!(state.1[2]),
                                    "turn-denied" => response.status = 403,
                                    _ => (),
                                }
                            }
                            "before" => {
                                assert_eq!(
                                    position,
                                    json!({"direction":"before","issued":issued-1,"device":id(3)})
                                );
                                page["entries"] = json!(&first[1..]);
                            }
                            _ => panic!(),
                        }
                    }
                    json!({"page":page,"position":position,"more":more})
                } else if let Some(query) = CountRequest::parse(&data) {
                    assert!(!state.1.contains(&query.count_nonce));
                    state.1.push(query.count_nonce.clone());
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
                } else {
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&data).unwrap(),
                        json!({"ticket":id(2)})
                    );
                    assert_eq!(queue == "paid", matches!(fault, "paid" | "turn-paid"));
                    let issuer = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
                        devkey_cloud::grants::key(&id(20))
                            .unwrap()
                            .verifying_key()
                            .as_bytes(),
                    );
                    let mut claim = json!({"owner":owner,"ticket":id(2),"device":id(4),"issued":issued,
                        "target":{"gateway":"catalog.example.org","environment":"demo","provider":"openai","issuer":issuer}});
                    match fault {
                        "detail-ticket" => claim["ticket"] = json!(id(1)),
                        "detail-owner" => claim["owner"] = json!(id(12)),
                        "detail-device" => claim["device"] = json!(id(3)),
                        "detail-issued" => claim["issued"] = json!(issued - 1),
                        "detail-delay" => response.delay = Duration::from_secs(4),
                        "paid" | "turn-paid" | "detail-kind" => {
                            claim["generation"] =
                                serde_json::to_value(devkey_cloud::grants::Generation {
                                    details: None,
                                    model: "demo-model".into(),
                                    text: "PRIVATE-CANARY".into(),
                                    max_tokens: 32,
                                })
                                .unwrap()
                        }
                        _ => (),
                    }
                    claim
                }
            }
        };
        response.body = serde_json::to_vec(&body).unwrap();
        reply.send(response);
    });
    let mut routes = vec![
        ("POST https://watch.example.org/devkey/v2".into(), first),
        ("POST https://second.example.org/devkey/v2".into(), second),
    ];
    for path in [
        "session",
        "grants/next",
        "streams/next",
        "grants/decide",
        "streams/decide",
    ] {
        routes.push((
            format!("POST {SITE}/v1/{path}"),
            StubRoute::Handler(handler.clone()),
        ));
    }
    let root = match paired {
        Some(true) => nsh_engine::Root::of::<overview::MultiMac>(),
        Some(false) => nsh_engine::Root::of::<WaitingApp>(),
        None => nsh_engine::Root::of::<FirstRun>(),
    };
    let (mut app, network) = start_screen(root, routes)?;
    if paired.is_some() {
        app.press("连接设置").unwrap();
    }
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
    if paired.is_some() {
        app.press("收起账号设置").unwrap();
        app.wait_for(START).unwrap();
    }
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

fn id(seed: u8) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([seed; 32])
}
const LIST: &str = "列出模型列表申请";
const PAID: &str = "列出计费生成申请";
fn second(paid: bool) -> String {
    let kind = if paid {
        "计费生成 · "
    } else {
        "模型列表 · cg-"
    };
    format!("{kind}{}\n客户端 {}", id(2), id(4))
}

fn listed(fault: &'static str) -> Result<(Headless, Arc<StubNetwork>)> {
    let (mut app, network, _) = signed_in(false, fault)?;
    app.press(START).unwrap();
    app.wait_for(LIST).unwrap();
    assert_eq!(network.requests().len(), 4);
    assert_eq!(app.shows(PAID), matches!(fault, "paid" | "turn-paid"));
    app.press(if matches!(fault, "paid" | "turn-paid") {
        PAID
    } else {
        LIST
    })
    .unwrap();
    Ok((app, network))
}

#[test]
fn selecting_the_second_cloud_entry_reads_only_that_ticket_before_review() -> Result<()> {
    for fault in ["catalog", "paid"] {
        let paid = matches!(fault, "paid" | "turn-paid");
        let (mut app, network) = listed(fault)?;
        app.wait_for(&second(paid)).unwrap();
        assert_eq!(network.requests().len(), 5);
        assert!(!app.shows("拒绝申请"));
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|s| s.contains("PRIVATE-CANARY"))
        );
        app.press(&second(paid)).unwrap();
        app.wait_for(if paid {
            "已核对，批准一次计费生成"
        } else {
            "已核对，批准读取"
        })
        .unwrap();
        assert!(app.shows("拒绝申请") && !app.shows(&second(paid)));
        assert_eq!(
            app.screen()
                .texts()
                .iter()
                .any(|s| s.contains("PRIVATE-CANARY")),
            paid
        );
        app.press("拒绝申请").unwrap();
        app.wait_for("确认签名拒绝").unwrap();
        app.press("收起账号设置").unwrap();
        assert_eq!(network.requests().len(), 6);
        assert!(!app.shows("确认签名拒绝") && !app.shows(LIST));
    }
    Ok(())
}

#[test]
fn changed_cloud_entries_never_fall_back_to_the_queue_head() -> Result<()> {
    for fault in [
        "detail-owner",
        "detail-device",
        "detail-issued",
        "detail-ticket",
        "detail-kind",
    ] {
        let (mut app, network) = listed(fault)?;
        app.wait_for(&second(false)).unwrap();
        app.press(&second(false)).unwrap();
        app.wait_for("无法核实所选申请，可能已变化或失效。请重新查看待审申请。")
            .unwrap();
        assert!(!app.shows("拒绝申请"));
        assert_eq!(network.requests().len(), 6);
    }
    Ok(())
}

#[test]
fn untrusted_cloud_pages_cannot_enable_detail_or_decision() -> Result<()> {
    for fault in [
        "page-owner",
        "page-tuple",
        "page-queue",
        "page-secret",
        "page-session",
        "page-replay",
        "page-duplicate",
        "page-empty",
        "page-order",
        "page-delay",
    ] {
        let (mut app, network) = listed(fault)?;
        if fault == "page-delay" {
            app.fast_forward(Duration::from_secs(10)).unwrap()
        }
        app.wait_for("未能核实列表，申请可能已变化。请重新查看待审申请。")
            .unwrap();
        assert!(!app.shows(&second(false)) && !app.shows("拒绝申请"));
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|s| s.contains("PRIVATE-CANARY"))
        );
        assert_eq!(network.requests().len(), 5);
    }
    Ok(())
}

#[test]
fn interrupted_lists_and_details_never_reappear() -> Result<()> {
    for reason in ["close", "late", "background", "expiry", "pairing", "detail"] {
        let (mut app, network) = if reason == "pairing" {
            let (mut app, network, _) = signed_in(true, "catalog")?;
            app.press(START).unwrap();
            app.wait_for(LIST).unwrap();
            app.press(LIST).unwrap();
            (app, network)
        } else {
            listed(match reason {
                "late" => "page-delay",
                "detail" => "detail-delay",
                _ => "catalog",
            })?
        };
        if reason != "late" {
            app.wait_for(&second(false)).unwrap()
        }
        match reason {
            "close" | "late" => app.press("关闭申请列表").unwrap(),
            "background" => background_and_return(&mut app),
            "expiry" => app.fast_forward(Duration::from_secs(60)).unwrap(),
            "pairing" => {
                app.press("test-remove-pairing").unwrap();
                app.press(&second(false)).unwrap();
            }
            _ => {
                app.press(&second(false)).unwrap();
                app.wait_for("正在查询本站模型申请…").unwrap();
                app.press("收起账号设置").unwrap();
            }
        }
        app.fast_forward(Duration::from_secs(10)).unwrap();
        assert!(!app.shows(&second(false)) && !app.shows("拒绝申请"));
        assert_eq!(
            network.requests().len(),
            if matches!(reason, "detail" | "pairing") {
                6
            } else {
                5
            }
        );
    }
    Ok(())
}

#[test]
fn only_a_confirmed_decision_signs_the_selected_cloud_entry() -> Result<()> {
    for (fault, action, confirm, status) in [
        (
            "catalog",
            "已核对，批准读取",
            "确认签名批准",
            "已批准模型列表读取，领取和使用结果请在发起端核对。",
        ),
        (
            "paid",
            "已核对，批准一次计费生成",
            "确认签名并允许计费",
            "已批准一次计费生成，请在发起端核对结果。",
        ),
        ("catalog", "拒绝申请", "确认签名拒绝", "已拒绝此模型申请。"),
        ("paid", "拒绝申请", "确认签名拒绝", "已拒绝计费生成。"),
    ] {
        let (mut app, network) = listed(fault)?;
        let label = second(matches!(fault, "paid" | "turn-paid"));
        app.wait_for(&label).unwrap();
        app.press(&label).unwrap();
        app.wait_for(action).unwrap();
        app.press(action).unwrap();
        app.wait_for(confirm).unwrap();
        assert_eq!(network.requests().len(), 6);
        app.press(confirm).unwrap();
        app.wait_for(status).unwrap();
        assert_eq!(network.requests().len(), 7);
        assert!(!app.shows("拒绝申请"));
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|s| s.contains("PRIVATE-CANARY"))
        );
    }
    Ok(())
}

const NEXT_PAGE: &str = "下一页申请";
const PREVIOUS_PAGE: &str = "上一页申请";

#[test]
fn paging_both_queues_reloads_reversed_boundaries_and_reviews_the_exact_later_ticket() -> Result<()>
{
    for fault in ["turn-catalog", "turn-paid"] {
        let paid = fault == "turn-paid";
        let (mut app, network) = listed(fault)?;
        let contains = |app: &Headless, n| app.screen().texts().iter().any(|s| s.contains(&id(n)));
        app.wait_for(NEXT_PAGE).unwrap();
        assert!(!app.shows(PREVIOUS_PAGE) && contains(&app, 40) && contains(&app, 47));
        assert_eq!(network.requests().len(), 5);
        app.press(NEXT_PAGE).unwrap();
        app.wait_for(&second(paid)).unwrap();
        assert!(!app.shows(NEXT_PAGE) && app.shows(PREVIOUS_PAGE) && !contains(&app, 47));
        app.press(PREVIOUS_PAGE).unwrap();
        app.wait_for(NEXT_PAGE).unwrap();
        assert!(!app.shows(PREVIOUS_PAGE) && !contains(&app, 40) && contains(&app, 41));
        assert!(!app.shows(&second(paid)));
        app.press(NEXT_PAGE).unwrap();
        app.wait_for(&second(paid)).unwrap();
        assert_eq!(network.requests().len(), 8);
        app.press(&second(paid)).unwrap();
        app.wait_for("拒绝申请").unwrap();
        assert!(!app.shows(PREVIOUS_PAGE) && !app.shows(NEXT_PAGE));
        app.press("拒绝申请").unwrap();
        app.press("确认签名拒绝").unwrap();
        app.wait_for(if paid {
            "已拒绝计费生成。"
        } else {
            "已拒绝此模型申请。"
        })
        .unwrap();
        assert_eq!(network.requests().len(), 10);
    }
    Ok(())
}

#[test]
fn invalid_page_transitions_discard_both_pages_without_fallback() -> Result<()> {
    for fault in [
        "turn-boundary",
        "turn-back",
        "turn-position",
        "turn-direction",
        "turn-more",
        "turn-replay",
        "turn-denied",
        "turn-delay",
    ] {
        let (mut app, network) = listed(fault)?;
        app.wait_for(NEXT_PAGE).unwrap();
        app.press(NEXT_PAGE).unwrap();
        if fault == "turn-delay" {
            app.fast_forward(Duration::from_secs(10)).unwrap()
        }
        app.wait_for("未能核实列表，申请可能已变化。请重新查看待审申请。")
            .unwrap();
        assert!(!app.shows(&second(false)) && !app.shows(PREVIOUS_PAGE) && !app.shows(NEXT_PAGE));
        assert!(!app.screen().texts().iter().any(|s| s.contains(&id(47))));
        assert_eq!(network.requests().len(), 6);
    }
    Ok(())
}

#[test]
fn paging_never_extends_the_original_snapshot_or_restarts_after_interruption() -> Result<()> {
    for reason in ["close", "background", "timeout", "visible"] {
        let (mut app, network) = listed(if reason == "visible" {
            "turn-catalog"
        } else {
            "turn-delay"
        })?;
        app.wait_for(NEXT_PAGE).unwrap();
        app.fast_forward(Duration::from_secs(58)).unwrap();
        app.press(NEXT_PAGE).unwrap();
        if reason == "visible" {
            app.wait_for(&second(false)).unwrap()
        }
        match reason {
            "background" => background_and_return(&mut app),
            "close" => app.press("关闭申请列表").unwrap(),
            _ => (),
        }
        app.fast_forward(Duration::from_secs(10)).unwrap();
        assert!(!app.shows(&second(false)) && !app.shows(NEXT_PAGE) && !app.shows(PREVIOUS_PAGE));
        assert!(!app.shows("关闭申请列表") && !app.shows("拒绝申请"));
        assert_eq!(network.requests().len(), 6);
    }
    Ok(())
}

#[test]
fn combined_shortcut_clears_cloud_list_and_only_refreshes_selected_mac() -> Result<()> {
    let (mut app, network, mac) = signed_in(false, "")?;
    let entry = foreground_request(&mac)?;
    app.press(START).unwrap();
    let control = format!("定位 · {}", entry.scope.check_code());
    app.wait_for(&control).unwrap();
    assert!(app.shows("列出模型列表申请"));
    let reads = network.requests().len();
    app.press(&control).unwrap();
    app.wait_for("刷新并查找申请").unwrap();
    assert_eq!(network.requests().len(), reads);
    assert!(!app.shows("列出模型列表申请") && !app.shows("拒绝"));
    app.press("刷新并查找申请").unwrap();
    app.wait_for("选择要核对的申请").unwrap();
    assert_eq!(network.requests().len(), reads + 1);
    assert_eq!(mac.lock().unwrap().1.len(), 2);
    assert!(!app.shows("拒绝"));
    Ok(())
}

const INBOX: &str = "查看本站待审收件箱";
const CLOSE: &str = "关闭本站收件箱";

#[test]
fn standalone_inbox_paginates_without_mac_and_requires_a_confirmed_decision() -> Result<()> {
    for fault in ["turn-catalog", "turn-paid"] {
        let paid = fault == "turn-paid";
        let (mut app, network, _) = login(None, fault)?;
        app.press(INBOX).unwrap();
        app.wait_for(LIST).unwrap();
        assert_eq!(network.requests().len(), 3);
        assert!(!app.shows(START) && !app.shows("刷新会话"));
        app.press(if paid { PAID } else { LIST }).unwrap();
        app.wait_for(NEXT_PAGE).unwrap();
        app.press(NEXT_PAGE).unwrap();
        app.wait_for(&second(paid)).unwrap();
        assert_eq!(network.requests().len(), 5);
        assert!(!app.shows("拒绝申请"));
        let canary = |a: &Headless| {
            a.screen()
                .texts()
                .iter()
                .any(|s| s.contains("PRIVATE-CANARY"))
        };
        assert!(!canary(&app));
        app.press(&second(paid)).unwrap();
        app.wait_for("拒绝申请").unwrap();
        assert_eq!(canary(&app), paid);
        assert!(!app.shows(CLOSE));
        let (action, confirm, result) = if paid {
            ("拒绝申请", "确认签名拒绝", "已拒绝计费生成。")
        } else {
            (
                "已核对，批准读取",
                "确认签名批准",
                "已批准模型列表读取，领取和使用结果请在发起端核对。",
            )
        };
        app.press(action).unwrap();
        app.wait_for(confirm).unwrap();
        assert_eq!(network.requests().len(), 6);
        app.press(confirm).unwrap();
        app.wait_for(result).unwrap();
        assert_eq!(network.requests().len(), 7);
        assert!(network.requests().iter().all(|r| r.url.starts_with(SITE)));
        assert!(!canary(&app));
    }
    Ok(())
}

#[test]
fn standalone_inbox_never_reads_paired_macs_or_opens_changed_entries() -> Result<()> {
    let (mut app, network, _) = signed_in(true, "detail-ticket")?;
    app.press("独立部署账号设置").unwrap();
    app.press(INBOX).unwrap();
    app.wait_for(LIST).unwrap();
    app.press(LIST).unwrap();
    app.wait_for(&second(false)).unwrap();
    app.press(&second(false)).unwrap();
    app.wait_for("无法核实所选申请，可能已变化或失效。请重新查看待审申请。")
        .unwrap();
    assert!(!app.shows("拒绝申请"));
    assert_eq!(network.requests().len(), 5);
    assert!(network.requests().iter().all(|r| r.url.starts_with(SITE)));
    Ok(())
}

#[test]
fn standalone_inbox_discards_late_reads_after_close_background_or_expiry() -> Result<()> {
    use nsh_core::platform::{Network, NetworkKind};
    for interrupt in [
        "close",
        "background",
        "offline",
        "constrained",
        "collapse",
        "page",
        "short",
        "ttl",
    ] {
        let fault = match interrupt {
            "page" => "page-delay",
            "short" => "short",
            "ttl" => "replay",
            _ => "delay",
        };
        let (mut app, network, _) = login(None, fault)?;
        app.press(INBOX).unwrap();
        let rows = matches!(interrupt, "page" | "short" | "ttl");
        if rows {
            app.wait_for(LIST).unwrap();
            if interrupt == "ttl" {
                app.wait_for(&format!(
                    "text:{SITE}\n模型列表待审批 100+ 条\n计费生成待核对 未核实"
                ))
                .unwrap();
                assert!(!app.shows(PAID));
            }
            app.press(LIST).unwrap();
            if interrupt == "page" {
                app.wait_for("正在读取申请编号…").unwrap();
            } else {
                app.wait_for(&second(false)).unwrap();
            }
        } else {
            app.wait_for("正在查询云端 · 模型列表待审批").unwrap();
        }
        match interrupt {
            "background" => background_and_return(&mut app),
            "offline" | "constrained" => {
                app.set_environment("unavailable", |env| {
                    env.network = if interrupt == "offline" {
                        Network::new(NetworkKind::None)
                    } else {
                        Network::new(NetworkKind::Cellular).constrained(true)
                    }
                })
                .unwrap();
                app.set_environment("back", |env| env.network = Network::new(NetworkKind::Wifi))
                    .unwrap();
            }
            "collapse" => app.press("收起账号设置").unwrap(),
            "short" | "ttl" => {
                app.fast_forward(Duration::from_secs(if interrupt == "short" {
                    20
                } else {
                    60
                }))
                .unwrap();
                app.wait_for("收件箱已过期，请关闭后重新查看。").unwrap();
                assert!(!app.shows(LIST) && !app.shows(&second(false)));
                app.press(CLOSE).unwrap();
            }
            _ => app.press(CLOSE).unwrap(),
        }
        app.fast_forward(Duration::from_secs(10)).unwrap();
        if interrupt == "collapse" {
            app.press("独立部署账号设置").unwrap();
        }
        app.wait_for(INBOX).unwrap();
        assert!(!app.shows(CLOSE) && !app.shows(LIST) && !app.shows(&second(false)));
        assert_eq!(network.requests().len(), if rows { 4 } else { 2 });
    }
    Ok(())
}
