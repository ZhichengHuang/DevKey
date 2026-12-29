use super::*;

fn approve(app: &mut Headless, paid: bool) {
    for button in if paid {
        [
            "查看计费生成申请",
            "已核对，批准一次计费生成",
            "确认签名并允许计费",
        ]
    } else {
        ["查看云端模型申请", "已核对，批准读取", "确认签名批准"]
    } {
        app.wait_for(button).unwrap();
        app.press(button).unwrap();
    }
    app.wait_for("暂存回执并返回").unwrap();
}

fn save(app: &mut Headless) {
    app.press("暂存回执并返回").unwrap();
    app.wait_for("本页暂存回执").unwrap();
    assert!(!app.shows("查询领取状态"));
}

fn query(net: &StubNetwork, index: usize, kind: &str, c: &Claim, withdraw: bool) {
    let calls = net.requests();
    let request = &calls[index];
    assert_eq!(request.url, format!("{SITE}/v1/{kind}/status"));
    assert!(!request.follow_redirects && request.cache == HttpCache::NoStore);
    let HttpBody::Bytes(body) = &request.body else {
        panic!()
    };
    let status: ReviewStatus = serde_json::from_slice(body).unwrap();
    assert_eq!(status.ticket, c.ticket);
    assert_eq!(status.device, c.device);
    assert_eq!(status.issued, c.issued);
    assert_eq!(status.withdraw, withdraw);
}

fn pair() -> (Claim, Claim) {
    let catalog = claim();
    let mut paid = claim();
    paid.device = URL_SAFE_NO_PAD.encode([24; 32]);
    paid.ticket = URL_SAFE_NO_PAD.encode([25; 32]);
    paid.generation = Some(devkey_cloud::grants::Generation {
        details: None,
        model: "demo-model".into(),
        text: "不可暂存的计费正文".into(),
        max_tokens: 32,
    });
    (catalog, paid)
}

#[test]
fn saved_cloud_receipts_keep_separate_tickets_and_require_fresh_withdrawal() {
    let (catalog, paid) = pair();
    let mut endpoints = routes(
        &catalog,
        "approved",
        &paid.ticket,
        "withdrawn",
        &catalog.ticket,
    );
    endpoints.extend(routes(
        &paid,
        "approved",
        &paid.ticket,
        "spent",
        &paid.ticket,
    ));
    let (mut app, net) = open_account(endpoints);
    approve(&mut app, false);
    app.wait_for("未确认决定。请在发起端核查，不会自动重试。")
        .unwrap();
    app.press("撤回本次批准").unwrap();
    app.wait_for("确认撤回这笔批准").unwrap();
    save(&mut app);
    let first = format!("打开回执 1 · 模型列表 · {}", catalog.code(SITE));
    let second = format!("打开回执 2 · 计费生成 · {}", paid.code(SITE));
    app.wait_for(&first).unwrap();
    approve(&mut app, true);
    assert!(!app.shows("确认撤回这笔批准"));
    save(&mut app);
    app.wait_for(&second).unwrap();
    assert!(
        !app.screen()
            .texts()
            .join("")
            .contains(&paid.generation.as_ref().unwrap().text)
    );
    app.press(&first).unwrap();
    app.wait_for("已打开暂存回执，尚未查询云端。请核对完整编号。")
        .unwrap();
    let screen = app.screen().texts().join("");
    assert!(screen.contains(&catalog.ticket) && screen.contains("提交回复未确认"));
    assert!(!screen.contains(&paid.ticket));
    app.press("撤回本次批准").unwrap();
    app.wait_for("确认撤回这笔批准").unwrap();
    assert_eq!(net.requests().len(), 4);
    app.press("确认撤回这笔批准").unwrap();
    app.wait_for("已撤回本次批准，客户端无法再领取。").unwrap();
    query(&net, 4, "grants", &catalog, true);
    assert!(!app.shows(&first));
    app.press(&second).unwrap();
    app.wait_for("查询领取状态").unwrap();
    assert_eq!(net.requests().len(), 5);
    app.press("查询领取状态").unwrap();
    app.wait_for("批准已被领取，无法撤回。请核对服务商账单。")
        .unwrap();
    query(&net, 5, "streams", &paid, false);
    assert_eq!(net.requests().len(), 6);
    assert!(!app.shows("本页暂存回执"));
}

#[test]
fn saved_receipts_clear_on_background_expiry_or_manual_removal_without_requests() {
    for exit in ["background", "expiry", "forget"] {
        let c = claim();
        let (mut app, net) = ready(&c, "approved", &c.ticket, "approved", &c.ticket);
        approve(&mut app, false);
        save(&mut app);
        let row = format!("打开回执 1 · 模型列表 · {}", c.code(SITE));
        app.wait_for(&row).unwrap();
        match exit {
            "background" => {
                app.set_environment("away", |env| env.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("back", |env| env.lifecycle = Lifecycle::Active)
                    .unwrap();
                app.wait_for("已清除暂存回执，未改变云端批准状态。")
                    .unwrap();
            }
            "expiry" => app.fast_forward(Duration::from_secs(REVIEW + 6)).unwrap(),
            _ => {
                app.press(&row).unwrap();
                app.wait_for("查询领取状态").unwrap();
                save(&mut app);
                assert!(!app.shows(&format!("打开回执 2 · 模型列表 · {}", c.code(SITE))));
                app.press(&row).unwrap();
                app.wait_for("移除本机这笔回执").unwrap();
                app.press("移除本机这笔回执").unwrap();
                app.wait_for("已移除本机回执，未改变云端批准状态。")
                    .unwrap();
            }
        }
        assert!(
            !app.shows("本页暂存回执") && !app.shows("撤回本次批准"),
            "{exit}"
        );
        assert!(!app.screen().texts().join("").contains(&c.code(SITE)));
        assert_eq!(net.requests().len(), 2);
    }
}

#[test]
fn saved_receipt_expiry_does_not_close_a_new_paid_review() {
    let (mut catalog, paid) = pair();
    catalog.issued = now() - REVIEW + 25;
    let mut endpoints = routes(
        &catalog,
        "approved",
        &catalog.ticket,
        "approved",
        &catalog.ticket,
    );
    endpoints.extend(routes(
        &paid,
        "approved",
        &paid.ticket,
        "spent",
        &paid.ticket,
    ));
    let (mut app, net) = open_account(endpoints);
    approve(&mut app, false);
    save(&mut app);
    app.press("查看计费生成申请").unwrap();
    app.wait_for("已核对，批准一次计费生成").unwrap();
    app.fast_forward(Duration::from_secs(35)).unwrap();
    assert!(app.shows("已核对，批准一次计费生成"));
    assert_eq!(net.requests().len(), 3);
    app.press("已核对，批准一次计费生成").unwrap();
    app.wait_for("确认签名并允许计费").unwrap();
    app.press("确认签名并允许计费").unwrap();
    app.wait_for("暂存回执并返回").unwrap();
    save(&mut app);
    app.wait_for(&format!("打开回执 1 · 计费生成 · {}", paid.code(SITE)))
        .unwrap();
    assert!(!app.screen().texts().join("").contains(&catalog.code(SITE)));
    assert_eq!(net.requests().len(), 4);
}

#[test]
fn matching_ticket_text_never_merges_paid_and_catalog_or_drops_unknown_results() {
    let (catalog, mut paid) = pair();
    paid.ticket = catalog.ticket.clone();
    let mut endpoints = routes(
        &catalog,
        "approved",
        &catalog.ticket,
        "spent",
        &catalog.ticket,
    );
    endpoints.extend(routes(
        &paid,
        "approved",
        &paid.ticket,
        "spent",
        &paid.ticket,
    ));
    let (mut app, net) = open_account(endpoints);
    for paid in [false, true] {
        approve(&mut app, paid);
        save(&mut app);
    }
    let first = format!("打开回执 1 · 模型列表 · {}", catalog.code(SITE));
    let second = format!("打开回执 2 · 计费生成 · {}", paid.code(SITE));
    app.press(&first).unwrap();
    app.wait_for("查询领取状态").unwrap();
    app.press("查询领取状态").unwrap();
    app.wait_for("未确认申请状态，请重新查询。").unwrap();
    query(&net, 4, "grants", &catalog, false);
    save(&mut app);
    app.press(&second).unwrap();
    app.wait_for("查询领取状态").unwrap();
    app.press("查询领取状态").unwrap();
    app.wait_for("批准已被领取，无法撤回。请核对服务商账单。")
        .unwrap();
    query(&net, 5, "streams", &paid, false);
    app.wait_for(&first).unwrap();
    assert!(!app.shows(&second));
    app.press(&first).unwrap();
    app.wait_for("查询领取状态").unwrap();
    assert!(app.screen().texts().join("").contains(&catalog.device));
    assert_eq!(net.requests().len(), 6);
}

mod declarations;
