use super::*;

fn link(c: &Claim) -> String {
    CatalogLink::new(SITE, c, now()).unwrap().url()
}

#[test]
fn delivered_catalog_link_never_fetches_or_signs_and_never_replaces_a_draft() {
    let c = claim();
    let mut other = c.clone();
    other.ticket = URL_SAFE_NO_PAD.encode([33; 32]);
    let (mut app, net) = ready(&c, "approved", &c.ticket, "withdrawn", &c.ticket);
    app.send_url_scheme(&link(&c));
    app.wait_for("核对链接并查找").unwrap();
    app.send_url_scheme(&link(&other));
    let screen = app.screen().texts().join("");
    assert!(screen.contains(&c.ticket) && !screen.contains(&other.ticket));
    assert!(!screen.contains("批准读取"));
    assert!(net.requests().is_empty());
    app.press("核对链接并查找").unwrap();
    app.wait_for("申请与链接一致 · 请另行核对来源和核对码")
        .unwrap();
    app.press("已核对，批准读取").unwrap();
    app.wait_for("确认签名批准").unwrap();
    app.send_url_scheme(&link(&other));
    assert!(app.shows("确认签名批准") && !app.shows("核对链接并查找"));
    assert_eq!(net.requests().len(), 1);
    app.set_environment("away", |env| env.lifecycle = Lifecycle::Background)
        .unwrap();
    app.set_environment("back", |env| env.lifecycle = Lifecycle::Active)
        .unwrap();
    app.wait_for("粘贴模型列表查找链接").unwrap();
    assert!(!app.screen().texts().join("").contains(&c.ticket));
    app.press("按编号和指纹查找").unwrap();
    app.send_url_scheme(&link(&c));
    assert!(app.shows("核对指纹并查找") && !app.shows("核对链接并查找"));
    assert_eq!(net.requests().len(), 1);
}

#[test]
fn catalog_link_is_bound_to_the_active_account_before_any_network_request() {
    let c = claim();
    let mut other = c.clone();
    other.owner = URL_SAFE_NO_PAD.encode([44; 32]);
    let raw = link(&c);
    let (mut app, net) = ready(&c, "approved", &c.ticket, "withdrawn", &c.ticket);
    for bad in [
        link(&other),
        CatalogLink::new("https://other.example.org", &c, now())
            .unwrap()
            .url(),
        CatalogLink::new(
            SITE,
            &Claim {
                issued: now() - REVIEW,
                ..c.clone()
            },
            now() - REVIEW,
        )
        .unwrap()
        .url(),
        raw.replace(&c.ticket, &other.owner),
        format!("{raw}?action=approve"),
        format!(" {raw}"),
        format!("cg-{}", c.ticket),
        format!("https://other.example.org/{}", c.ticket),
    ] {
        app.press("粘贴模型列表查找链接").unwrap();
        app.type_text("text:模型列表查找链接", &bad).unwrap();
        app.press("核对链接并查找").unwrap();
        app.wait_for("链接无效、已过期或不属于当前站点和账号。未发起查询。")
            .unwrap();
        app.press("取消查找").unwrap();
    }
    app.send_url_scheme(&raw);
    app.wait_for("核对链接并查找").unwrap();
    app.set_environment("away", |env| env.lifecycle = Lifecycle::Background)
        .unwrap();
    app.set_environment("back", |env| env.lifecycle = Lifecycle::Active)
        .unwrap();
    assert!(!app.shows("核对链接并查找") && !app.screen().texts().join("").contains(&c.ticket));
    assert!(net.requests().is_empty());
}

#[test]
fn catalog_link_rechecks_the_full_request_before_display_and_signature() {
    let c = claim();
    let raw = link(&c);
    for change in 0..7 {
        let mut other = c.clone();
        match change {
            0 => other.device = URL_SAFE_NO_PAD.encode([8; 32]),
            1 => other.ticket = URL_SAFE_NO_PAD.encode([9; 32]),
            2 => other.target.gateway = "other.example.org".into(),
            3 => other.target.provider = "anthropic".into(),
            4 => other.issued -= 1,
            5 => other.target.environment = "other".into(),
            _ => {
                other.generation = Some(devkey_cloud::grants::Generation {
                    model: "test".into(),
                    text: "private text".into(),
                    max_tokens: 12,
                })
            }
        }
        let mut responses = routes(
            &other,
            "approved",
            &other.ticket,
            "withdrawn",
            &other.ticket,
        );
        responses[0].0 = format!("POST {SITE}/v1/grants/next");
        let (mut app, net) = open_account(responses);
        app.press("粘贴模型列表查找链接").unwrap();
        app.type_text("text:模型列表查找链接", &raw).unwrap();
        assert!(net.requests().is_empty());
        app.press("核对链接并查找").unwrap();
        app.wait_for("无法核实链接对应的模型列表申请。请在原客户端核对状态，勿重复提交。")
            .unwrap();
        let shown = app.screen().texts().join("");
        assert!(
            !shown.contains("私钥")
                && !shown.contains("private text")
                && !shown.contains("拒绝申请")
                && !shown.contains("已核对，批准")
                && !shown.contains(&other.ticket)
        );
        let reqs = net.requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].url, format!("{SITE}/v1/grants/next"));
        let HttpBody::Bytes(body) = &reqs[0].body else {
            panic!()
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(body).unwrap(),
            serde_json::json!({"ticket":c.ticket})
        );
        let mut review = Review::load(
            &session(),
            &serde_json::to_string(&c).unwrap(),
            now(),
            false,
        )
        .unwrap();
        review.link = CatalogLink::parse(&raw);
        review.claim = other;
        for approve in [true, false] {
            assert!(review.decision(&session(), approve).is_err());
        }
    }
}

#[test]
fn catalog_link_requires_manual_confirmation_to_approve_or_deny() {
    for approve in [true, false] {
        let c = claim();
        let url = link(&c);
        review_source(c, approve, None, Some(&url));
    }
}

#[test]
fn pasted_catalog_link_drops_late_results_after_background() {
    let c = claim();
    for leave in [true, false] {
        let mut replies = routes(&c, "approved", &c.ticket, "withdrawn", &c.ticket);
        replies[0].1.delay = Duration::from_secs(3);
        let (mut app, net) = open_account(replies);
        app.press("粘贴模型列表查找链接").unwrap();
        app.type_text("text:模型列表查找链接", &link(&c)).unwrap();
        assert!(net.requests().is_empty());
        app.press("核对链接并查找").unwrap();
        app.wait_for("正在查询本站模型申请…").unwrap();
        if leave {
            app.set_environment("away", |env| env.lifecycle = Lifecycle::Background)
                .unwrap();
            app.set_environment("back", |env| env.lifecycle = Lifecycle::Active)
                .unwrap();
        }
        app.fast_forward(Duration::from_secs(4)).unwrap();
        assert_eq!(net.requests().len(), 1);
        assert_eq!(app.shows("已核对，批准读取"), !leave);
        assert_eq!(app.shows("拒绝申请"), !leave);
        assert_eq!(app.screen().texts().join("").contains(&c.ticket), !leave);
    }
}
