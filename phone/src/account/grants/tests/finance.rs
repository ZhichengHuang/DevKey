use super::*;
use devkey_cloud::grants::finance::{Member, Offer, Summary, Vote};

fn owner_screen(o: &Offer, allow: bool, pin: &str) -> (Headless, Arc<StubNetwork>) {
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
    app.press("所有者复核成员费用").unwrap();
    app.wait_for("核对指纹并查找费用").unwrap();
    assert!(!app.shows("查找计费生成申请"));
    app.type_text("text:计费申请编号（43 位）", &c.ticket)
        .unwrap();
    app.type_text("text:客户端指纹 dc1-…", pin).unwrap();
    app.press("核对指纹并查找费用").unwrap();
    (app, net)
}

fn pin(c: &Claim) -> String {
    client_fingerprint(&c.target.resource(SITE), &c.owner, &c.device).unwrap()
}

fn owner_vote(o: &Offer, allow: bool) -> Vote {
    let c = &o.summary.claim;
    let (mut app, net) = owner_screen(o, allow, &pin(c));
    app.wait_for("已核对费用，允许计费一次").unwrap();
    let shown = app.screen().texts().join("\n");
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

fn member_decision(m: &Member) -> Decision {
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
    app.press("查询领取状态").unwrap();
    app.wait_for("成员已确认，正在等所有者复核。未领取前仍可撤回。")
        .unwrap();
    assert!(app.shows("撤回本次批准"));
    d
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
        let mut v = owner_vote(&o, allow);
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
    let mut c = claim();
    c.generation=Some(serde_json::from_value(serde_json::json!({"text":"只回复 OK","model":"example-text","max_tokens":32,"details":{"spend":{"services":["openai"],"limitUsd":1.5}}})).unwrap());
    let mut d = member_decision(&Member {
        claim: c,
        finance_reviewer: URL_SAFE_NO_PAD.encode([7; 32]),
    });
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
        let (mut app, net) = owner_screen(&o, true, &expected);
        app.wait_for("无法核实费用，请核对成员已确认、所有者身份、编号和指纹。")
            .unwrap();
        assert_eq!(net.requests().len(), 1);
    }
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
        ))
        .unwrap()
    } else {
        serde_json::to_string(&member_decision(&serde_json::from_str(&raw).unwrap())).unwrap()
    };
    println!("TEST_FINANCE={result}");
}
