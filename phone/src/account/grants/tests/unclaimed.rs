use super::*;
use devkey_cloud::grants::{
    summary::{Position, Queue},
    unclaimed::{Entry, Page, Query, SIZE},
};
use nsh_testing::StubRoute;

fn open(case: &'static str) -> (Headless, Arc<StubNetwork>, Claim) {
    let paid = case.starts_with("paid");
    let kind = if paid { "streams" } else { "grants" };
    let c = claim();
    let target = c.target.clone();
    let issued = c.issued;
    let session_id = session_id(SITE, &session_hash(SITE, &session().secret).unwrap()).unwrap();
    let route = StubRoute::Handler(Arc::new(move |req, reply| {
        assert!(!req.follow_redirects && req.cache == HttpCache::NoStore);
        assert!(
            req.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("authorization")
                    && v == &format!("Bearer {}", session().secret.as_str()))
        );
        let HttpBody::Bytes(bytes) = req.body else {
            panic!()
        };
        let q = Query::parse(&bytes).unwrap();
        let first = matches!(q.position, Position::First {});
        let pages = matches!(case, "pages" | "swapped" | "paid-pages" | "paid-switch");
        let count = if case == "empty" {
            0
        } else if pages && first {
            SIZE
        } else {
            1
        };
        let mut entries = vec![];
        for i in 0..count {
            let n = if first { i as u8 } else { 6 };
            entries.push(Entry {
                ticket: URL_SAFE_NO_PAD.encode([7 + n; 32]),
                device: URL_SAFE_NO_PAD.encode([4 + n; 32]),
                issued,
                approved_until: issued + 50,
            });
        }
        if !first {
            assert!(pages);
            let Position::After { issued: at, device } = &q.position else {
                panic!()
            };
            assert_eq!(*at, issued);
            assert_eq!(device, &URL_SAFE_NO_PAD.encode([9; 32]));
        }
        let mut page = Page {
            owner: session().id,
            session_id: session_id.clone(),
            queue: if paid { Queue::Paid } else { Queue::Catalog },
            target: (!paid).then(|| target.clone()),
            unclaimed_nonce: q.unclaimed_nonce,
            position: q.position,
            entries,
            more: first && pages,
        };
        match case {
            "session" => page.session_id.push('A'),
            "owner" => page.owner = URL_SAFE_NO_PAD.encode([25; 32]),
            "nonce" => page.unclaimed_nonce = URL_SAFE_NO_PAD.encode([8; 32]),
            "expired" => page.entries[0].approved_until = issued,
            "paid-target" => page.target = Some(target.clone()),
            "paid-cross" => {
                page.queue = Queue::Catalog;
                page.target = Some(target.clone());
            }
            "paid-switch" if !first => {
                page.queue = Queue::Catalog;
                page.target = Some(target.clone());
            }
            "catalog-cross" => {
                page.queue = Queue::Paid;
                page.target = None;
            }
            "swapped" if !first => page.target.as_mut().unwrap().environment = "other".into(),
            "duplicate" => page.entries.push(page.entries[0].clone()),
            "cursor" => {
                page.position = Position::After {
                    issued,
                    device: URL_SAFE_NO_PAD.encode([1; 32]),
                }
            }
            _ => {}
        }
        let mut response = StubResponse::default();
        response.status = 200;
        response.body = serde_json::to_vec(&page).unwrap();
        reply.send(response);
    }));
    let mut status = StubResponse::default();
    status.status = 200;
    status.body = serde_json::to_vec(&Receipt {
        ticket: c.ticket.clone(),
        state: "withdrawn".into(),
    })
    .unwrap();
    let mut cfg = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<GrantScreen>());
    cfg.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
    let network = Arc::new(
        StubNetwork::new([
            (format!("POST {SITE}/v1/{kind}/next"), route),
            (
                format!("POST {SITE}/v1/{kind}/status"),
                StubRoute::from(status),
            ),
        ])
        .with_clock(cfg.clock.clone()),
    );
    cfg.network = Some(network.clone());
    let mut app = Headless::start(cfg).unwrap();
    app.first_render().unwrap();
    app.pause_clock().unwrap();
    assert!(network.requests().is_empty());
    app.press(if paid {
        "查看未领取计费批准"
    } else {
        "查看未领取授权"
    })
    .unwrap();
    (app, network, c)
}

#[test]
fn opening_an_unclaimed_receipt_is_offline_and_withdrawal_needs_two_taps() {
    let (mut app, net, c) = open("ok");
    app.wait_for("核对未领取授权 1").unwrap();
    assert!(app.screen().texts().join("").contains(&c.ticket));
    app.press("核对未领取授权 1").unwrap();
    app.wait_for("撤回本次批准").unwrap();
    let text = app.screen().texts().join("");
    assert!(text.contains(&c.code(SITE)) && text.contains(&c.ticket) && text.contains(&c.device));
    app.press("撤回本次批准").unwrap();
    app.wait_for("确认撤回这笔批准").unwrap();
    assert_eq!(net.requests().len(), 1);
    app.press("确认撤回这笔批准").unwrap();
    app.wait_for("已撤回本次批准，客户端无法再领取。").unwrap();
    let requests = net.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].url, format!("{SITE}/v1/grants/status"));
    let HttpBody::Bytes(ref body) = requests[1].body else {
        panic!()
    };
    let q: ReviewStatus = serde_json::from_slice(body).unwrap();
    assert!(q.withdraw && q.ticket == c.ticket && q.device == c.device && q.issued == c.issued);
}

#[test]
fn unclaimed_pages_never_accept_swaps_or_fall_back_to_pending() {
    for case in [
        "paid-cross",
        "catalog-cross",
        "paid-target",
        "paid-switch",
        "session",
        "owner",
        "nonce",
        "expired",
        "duplicate",
        "cursor",
        "swapped",
    ] {
        let (mut app, net, c) = open(case);
        if case == "paid-switch" {
            app.wait_for("下一页未领取计费批准").unwrap();
            app.press("下一页未领取计费批准").unwrap();
        }
        if case == "swapped" {
            app.wait_for("下一页未领取授权").unwrap();
            app.press("下一页未领取授权").unwrap();
        }
        app.wait_for("无法核实未领取授权。请检查会话、网络和站点版本。")
            .unwrap();
        assert!(
            !app.shows("核对未领取授权 1") && !app.screen().texts().join("").contains(&c.ticket)
        );
        assert_eq!(
            net.requests().len(),
            if matches!(case, "swapped" | "paid-switch") {
                2
            } else {
                1
            }
        );
    }
    let (mut app, net, _) = open("empty");
    app.wait_for("此页没有仍可领取的授权。").unwrap();
    assert!(!app.shows("撤回本次批准"));
    assert_eq!(net.requests().len(), 1);
}

#[test]
fn unclaimed_pages_clear_on_navigation_background_and_expiry() {
    for case in ["pages", "leave", "timeout", "close"] {
        let (mut app, net, c) = open(case);
        app.wait_for("核对未领取授权 1").unwrap();
        match case {
            "pages" => {
                app.press("下一页未领取授权").unwrap();
                app.wait_for("核对未领取授权 1").unwrap();
                assert!(
                    app.screen()
                        .texts()
                        .join("")
                        .contains(&URL_SAFE_NO_PAD.encode([13; 32]))
                );
                assert!(!app.shows("下一页未领取授权"));
            }
            "leave" => {
                app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                    .unwrap();
            }
            "timeout" => app.fast_forward(Duration::from_secs(55)).unwrap(),
            _ => app.press("关闭未领取授权列表").unwrap(),
        }
        assert!(!app.screen().texts().join("").contains(&c.ticket));
        assert!(!app.shows("撤回本次批准"));
        assert_eq!(net.requests().len(), if case == "pages" { 2 } else { 1 });
    }
}

#[test]
fn paid_receipt_recovery_has_no_prompt_or_fabricated_code_and_only_uses_stream_status() {
    let (mut app, net, c) = open("paid");
    app.wait_for("核对未领取计费批准 1").unwrap();
    let text = app.screen().texts().join("");
    assert!(text.contains(&c.ticket) && !text.contains(&c.target.gateway));
    app.press("核对未领取计费批准 1").unwrap();
    app.wait_for("撤回本次批准").unwrap();
    let text = app.screen().texts().join("");
    assert!(
        text.contains(&c.ticket) && text.contains(&c.device) && text.contains("未保留正文和核对码")
    );
    assert!(
        !text.contains(&c.code(SITE)) && !text.contains("cg-") && !app.shows("确认签名并允许计费")
    );
    app.press("撤回本次批准").unwrap();
    app.wait_for("确认撤回这笔批准").unwrap();
    assert_eq!(net.requests().len(), 1);
    app.press("确认撤回这笔批准").unwrap();
    app.wait_for("已撤回本次批准，客户端无法再领取。").unwrap();
    let requests = net.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].url, format!("{SITE}/v1/streams/next"));
    assert_eq!(requests[1].url, format!("{SITE}/v1/streams/status"));
    let HttpBody::Bytes(ref body) = requests[1].body else {
        panic!()
    };
    let q: ReviewStatus = serde_json::from_slice(body).unwrap();
    assert!(q.withdraw && q.ticket == c.ticket && q.device == c.device && q.issued == c.issued);
}

#[test]
fn paid_unclaimed_paging_and_background_never_send_decisions() {
    let (mut app, net, _) = open("paid-pages");
    app.wait_for("下一页未领取计费批准").unwrap();
    app.press("下一页未领取计费批准").unwrap();
    app.wait_for("核对未领取计费批准 1").unwrap();
    let last = URL_SAFE_NO_PAD.encode([13; 32]);
    assert!(app.screen().texts().join("").contains(&last));
    app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
        .unwrap();
    app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
        .unwrap();
    assert!(!app.screen().texts().join("").contains(&last));
    assert_eq!(net.requests().len(), 2);
}

// Test-only stdio adapter. The local harness provides the two Worker
// replies after receiving the exact native UI request for each step.
#[test]
#[ignore = "requires isolated D1 and the grant harness"]
fn recover_and_withdraw_with_worker() {
    use std::io::Write;
    let paid = match std::env::var("DEVKEY_TEST_UNCLAIMED").as_deref() {
        Ok("local-d1") => false,
        Ok("paid-d1") => true,
        _ => panic!(),
    };
    let kind = if paid { "streams" } else { "grants" };
    let select = if paid {
        "核对未领取计费批准 1"
    } else {
        "核对未领取授权 1"
    };
    let mut cfg = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<GrantScreen>());
    cfg.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
    let routes = ["next", "status"].map(|action| {
        let route = StubRoute::Handler(Arc::new(move |req, reply| {
            assert!(!req.follow_redirects && req.cache == HttpCache::NoStore);
            assert!(
                req.headers
                    .iter()
                    .any(|(k, v)| k.eq_ignore_ascii_case("authorization")
                        && v == &format!("Bearer {}", session().secret.as_str()))
            );
            let HttpBody::Bytes(body) = req.body else {
                panic!()
            };
            println!(
                "TEST_RECEIPT={action} {}",
                std::str::from_utf8(&body).unwrap()
            );
            std::io::stdout().flush().unwrap();
            let mut input = String::new();
            std::io::stdin().read_line(&mut input).unwrap();
            let mut response = StubResponse::default();
            response.status = 200;
            response.body = input.trim_end().as_bytes().to_vec();
            reply.send(response);
        }));
        (format!("POST {SITE}/v1/{kind}/{action}"), route)
    });
    let network = Arc::new(StubNetwork::new(routes).with_clock(cfg.clock.clone()));
    cfg.network = Some(network.clone());
    let mut app = Headless::start(cfg).unwrap();
    app.first_render().unwrap();
    app.press(if paid {
        "查看未领取计费批准"
    } else {
        "查看未领取授权"
    })
    .unwrap();
    app.wait_for(select).unwrap();
    app.press(select).unwrap();
    app.wait_for("撤回本次批准").unwrap();
    app.press("撤回本次批准").unwrap();
    app.wait_for("确认撤回这笔批准").unwrap();
    assert_eq!(network.requests().len(), 1);
    app.press("确认撤回这笔批准").unwrap();
    app.wait_for("已撤回本次批准，客户端无法再领取。").unwrap();
    assert_eq!(network.requests().len(), 2);
    println!("TEST_RECOVERED=ok");
}
