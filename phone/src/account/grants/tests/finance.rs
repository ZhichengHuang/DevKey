use super::*;
use devkey_cloud::grants::finance::{Member, Offer, Summary, Vote};

fn owner_screen(
    o: &Offer,
    allow: bool,
    pin: &str,
    handoff: Option<(&str, bool)>,
) -> (Headless, Arc<StubNetwork>) {
    let c = &o.summary.claim;
    let mut replies = routes(
        c,
        if allow { "released" } else { "denied" },
        &c.ticket,
        "withdrawn",
        &c.ticket,
    );
    for (url, _) in &mut replies {
        *url = url.replace("/grants/", "/streams/");
    }
    replies[0].1.body = serde_json::to_vec(o).unwrap();
    let (mut app, net) = open_account(replies);
    if let Some((url, false)) = handoff {
        app.send_url_scheme(url);
    } else {
        app.press("所有者复核成员费用").unwrap();
        app.wait_for("核对指纹并查找费用").unwrap();
        app.type_text(
            "text:费用复核链接或 43 位编号",
            handoff.map_or(&c.ticket, |x| x.0),
        )
        .unwrap();
    }
    if handoff.is_some() {
        app.wait_for(&format!(
            "待复核申请 {}\n请核对来源。尚未查询或签名。",
            c.ticket
        ))
        .unwrap();
    }
    assert!(!app.shows("查找计费生成申请"));
    assert!(net.requests().is_empty());
    app.type_text("text:客户端指纹 dc1-…", pin).unwrap();
    app.press("核对指纹并查找费用").unwrap();
    (app, net)
}

fn pin(c: &Claim) -> String {
    client_fingerprint(&c.target.resource(SITE), &c.owner, &c.device).unwrap()
}

fn owner_vote(o: &Offer, allow: bool, handoff: Option<(&str, bool)>) -> Vote {
    let c = &o.summary.claim;
    let (mut app, net) = owner_screen(o, allow, &pin(c), handoff);
    app.wait_for("已核对费用，允许计费一次").unwrap();
    let shown = app.screen().texts().join("\n");
    assert_eq!(
        shown.contains("费用复核链接与申请匹配 · 请独立核对成员和金额"),
        handoff.is_some()
    );
    for field in [
        &c.owner,
        &c.ticket,
        &c.device,
        &o.summary.audience().unwrap(),
        &o.summary.model,
    ] {
        assert!(shown.contains(field));
    }
    assert!(
        shown.contains("USD 1.50")
            && !shown.contains("只回复 OK")
            && !shown.contains("已核对，批准读取")
    );
    app.press(if allow {
        "已核对费用，允许计费一次"
    } else {
        "拒绝申请"
    })
    .unwrap();
    let confirm = if allow {
        "确认所有者计费签名"
    } else {
        "确认签名拒绝"
    };
    app.wait_for(confirm).unwrap();
    assert_eq!(net.requests().len(), 1);
    app.press(confirm).unwrap();
    app.wait_for(if allow {
        "已批准本次费用。请成员核对领取结果，未延长领取期限。"
    } else {
        "已拒绝本次计费生成。"
    })
    .unwrap();
    let req = net.requests();
    assert_eq!(req.len(), 2);
    let HttpBody::Bytes(b) = &req[0].body else {
        panic!()
    };
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(b).unwrap(),
        serde_json::json!({"finance_ticket":c.ticket})
    );
    let HttpBody::Bytes(b) = &req[1].body else {
        panic!()
    };
    let v: Vote = serde_json::from_slice(b).unwrap();
    assert!(v.offer == *o && v.endorse == allow);
    v
}

fn submit_member(m: &Member) -> (Headless, Arc<StubNetwork>, Decision) {
    let c = &m.claim;
    let mut replies = routes(c, "approved", &c.ticket, "awaiting_owner", &c.ticket);
    replies[0].1.body = serde_json::to_vec(m).unwrap();
    let (mut app, net) = open_account(replies);
    app.press("查看计费生成申请").unwrap();
    app.wait_for("同意共享摘要并申请计费").unwrap();
    let shown = app.screen().texts().join("\n");
    assert!(
        shown.contains(&m.finance_reviewer) && shown.contains(&c.generation.as_ref().unwrap().text)
    );
    assert!(!app.shows("已核对，批准一次计费生成"));
    app.press("同意共享摘要并申请计费").unwrap();
    app.wait_for("确认签名并交所有者复核").unwrap();
    assert_eq!(net.requests().len(), 1);
    app.press("确认签名并交所有者复核").unwrap();
    app.wait_for("查询领取状态").unwrap();
    let req = net.requests();
    assert_eq!(req.len(), 2);
    let HttpBody::Bytes(b) = &req[1].body else {
        panic!()
    };
    let d: Decision = serde_json::from_slice(b).unwrap();
    assert_eq!(d.finance_reviewer.as_ref(), Some(&m.finance_reviewer));
    (app, net, d)
}

fn member_decision(m: &Member) -> (Decision, String) {
    let (mut app, net, d) = submit_member(m);
    assert!(app.screen().clipboard().is_none());
    app.press("复制费用复核链接").unwrap();
    app.wait_for("确认复制到本机").unwrap();
    assert!(app.screen().clipboard().is_none());
    app.press("确认复制到本机").unwrap();
    app.wait_for("测试剪贴板已更新").unwrap();
    let url = app.screen().clipboard().unwrap().to_owned();
    let link = FinanceLink::parse(&url).unwrap();
    let c = &m.claim;
    let g = c.generation.as_ref().unwrap();
    assert_eq!(link.ticket(), c.ticket);
    let fingerprint = pin(c);
    assert!(link.for_client(SITE, &m.finance_reviewer, &fingerprint, now()));
    for private in [
        SITE,
        &g.text,
        &g.model,
        &fingerprint,
        &c.target.issuer,
        &c.device,
        &c.owner,
        &m.finance_reviewer,
        &session().secret,
    ] {
        assert!(!url.contains(private));
    }
    assert_eq!(net.requests().len(), 2);
    app.press("查询领取状态").unwrap();
    app.wait_for("成员已确认，正在等所有者复核。未领取前仍可撤回。")
        .unwrap();
    assert!(app.shows("撤回本次批准"));
    (d, url)
}

fn member() -> Member {
    let mut c = claim();
    c.generation=Some(serde_json::from_value(serde_json::json!({"text":"只回复 OK","model":"example-text","max_tokens":32,"details":{"spend":{"services":["openai"],"limitUsd":1.5}}})).unwrap());
    Member {
        claim: c,
        finance_reviewer: URL_SAFE_NO_PAD.encode([17; 32]),
    }
}

fn example() -> Offer {
    let s = session();
    let mut c = claim();
    c.owner = URL_SAFE_NO_PAD.encode([45; 32]);
    Offer {
        summary: Summary {
            claim: c,
            commitment: URL_SAFE_NO_PAD.encode([25; 32]),
            reviewer: s.id,
            cents: 150,
            model: "example-text".into(),
            max_tokens: 32,
        },
        until: now() + 56,
        session_id: session_id(SITE, &session_hash(SITE, &s.secret).unwrap()).unwrap(),
    }
}

#[test]
fn separate_signatures_and_metadata_only() {
    for allow in [true, false] {
        let o = example();
        let mut v = owner_vote(&o, allow, None);
        let pubkey = B64.encode(
            p256::ecdsa::SigningKey::from_slice(&[8; 32])
                .unwrap()
                .verifying_key()
                .to_encoded_point(false)
                .as_bytes(),
        );
        assert!(v.valid(SITE, &pubkey, &o.session_id, now()));
        v.offer.summary.cents += 1;
        assert!(!v.valid(SITE, &pubkey, &o.session_id, now()));
    }
    let (mut d, _) = member_decision(&member());
    let msg = d.message(SITE);
    d.finance_reviewer = None;
    assert_ne!(msg, d.message(SITE));
}

#[test]
fn reject_wrong_session_pin_member_and_expiry() {
    for i in 0..5 {
        let mut o = example();
        let mut expected = pin(&o.summary.claim);
        match i {
            0 => o.until = now(),
            1 => o.summary.claim.owner = o.summary.reviewer.clone(),
            2 => o.session_id = URL_SAFE_NO_PAD.encode([31; 16]),
            3 => expected = pin(&claim()),
            _ => o.summary.cents = 0,
        }
        let (mut app, net) = owner_screen(&o, true, &expected, None);
        app.wait_for("无法核实费用，请核对成员已确认、所有者身份、编号和指纹。")
            .unwrap();
        assert_eq!(net.requests().len(), 1);
    }
}

fn locator(o: &Offer) -> FinanceLink {
    let mut c = o.summary.claim.clone();
    c.generation = member().claim.generation;
    let d = Decision {
        claim: c,
        finance_reviewer: Some(o.summary.reviewer.clone()),
        approve: true,
        signature: String::new(),
        session_id: String::new(),
    };
    FinanceLink::new(SITE, &d, now(), now() + 50).unwrap()
}

#[test]
fn owner_link_requires_independent_pin_and_current_offer() {
    let o = example();
    let l = locator(&o);
    let url = l.url();
    for paste in [false, true] {
        owner_vote(&o, paste, Some((&url, paste)));
        let (mut app, net) = owner_screen(&o, true, &pin(&claim()), Some((&url, paste)));
        app.wait_for("复核链接与本站、账号或指纹不符，或已到期。未发起查询。")
            .unwrap();
        assert!(net.requests().is_empty());
    }
    let mut other = o.clone();
    other.summary.claim.issued -= 1;
    let (mut app, net) = owner_screen(
        &other,
        true,
        &pin(&other.summary.claim),
        Some((&url, false)),
    );
    app.wait_for("无法核实费用，请核对成员已确认、所有者身份、编号和指纹。")
        .unwrap();
    assert_eq!(net.requests().len(), 1);
    other = o.clone();
    other.summary.claim.device = URL_SAFE_NO_PAD.encode([37; 32]);
    assert!(!l.matches(SITE, &other, now()));
    assert!(!l.for_account("https://other.example.org", &o.summary.reviewer, now()));
    assert!(!l.for_account(SITE, &o.summary.reviewer, l.until()));
    for bad in [
        format!("{url}/"),
        format!("{url}?approve=1"),
        format!("{url}#x"),
        format!(" {url}"),
        url.replace("/v1/", "/v1/0"),
        url.replace("/v1/", "/v1/+"),
        url.replace("finance", "generation"),
        "x".repeat(193),
    ] {
        assert!(FinanceLink::parse(&bad).is_none());
    }
    let altered = url.replace(l.ticket(), &other.summary.claim.device);
    assert!(
        !FinanceLink::parse(&altered)
            .unwrap()
            .for_account(SITE, &o.summary.reviewer, now())
    );
}

#[test]
fn handoff_cannot_replace_a_draft_or_outlive_the_receipt() {
    let mut o = example();
    let (mut app, net) = open_account(vec![]);
    let url = locator(&o).url();
    o.summary.reviewer = URL_SAFE_NO_PAD.encode([88; 32]);
    app.send_url_scheme(&locator(&o).url());
    app.wait_for("复核链接已过期或不属于本站所有者。未发起查询。")
        .unwrap();
    app.press("按编号和指纹查找").unwrap();
    app.send_url_scheme(&url);
    assert!(app.shows("核对指纹并查找") && !app.shows("核对指纹并查找费用"));
    assert!(net.requests().is_empty());
    let (mut app, net, _) = submit_member(&member());
    app.press("复制费用复核链接").unwrap();
    app.wait_for("确认复制到本机").unwrap();
    app.fast_forward(Duration::from_secs(66)).unwrap();
    app.wait_for("复核链接已过期。请查询原申请状态。").unwrap();
    assert!(!app.shows("确认复制到本机") && !app.shows("复制费用复核链接"));
    assert!(app.screen().clipboard().is_none());
    assert_eq!(net.requests().len(), 2);
}

#[cfg(not(target_os = "ios"))]
#[test]
#[ignore = "isolated local two-account bridge"]
fn with_worker() {
    let raw = std::env::var("DEVKEY_TEST_FINANCE").unwrap();
    let result = if let Ok(action) = std::env::var("DEVKEY_TEST_FINANCE_OWNER") {
        serde_json::to_string(&owner_vote(
            &serde_json::from_str(&raw).unwrap(),
            action == "approve",
            Some((
                &std::env::var("DEVKEY_TEST_FINANCE_LINK").unwrap(),
                action == "approve",
            )),
        ))
        .unwrap()
    } else {
        let (d, link) = member_decision(&serde_json::from_str(&raw).unwrap());
        println!("TEST_HANDOFF={link}");
        serde_json::to_string(&d).unwrap()
    };
    println!("TEST_FINANCE={result}");
}
