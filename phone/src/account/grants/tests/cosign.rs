use super::*;
use devkey_cloud::grants::team::cosign::{Offer, Vote};

fn offer() -> Offer {
    let mut c = claim();
    c.owner = URL_SAFE_NO_PAD.encode([23; 32]);
    Offer {
        claim: c,
        reviewer: session().id,
        session_id: session_id(SITE, &session_hash(SITE, &session().secret).unwrap()).unwrap(),
    }
}

fn lookup(o: &Offer, pin: &str, endorse: bool) -> (Headless, Arc<StubNetwork>) {
    let mut replies = routes(
        &o.claim,
        if endorse { "endorsed" } else { "denied" },
        &o.claim.ticket,
        "withdrawn",
        &o.claim.ticket,
    );
    replies[0].1.body = serde_json::to_vec(o).unwrap();
    let (mut app, net) = open_account(replies);
    app.press("所有者联签成员申请").unwrap();
    app.wait_for("核对指纹并查找成员申请").unwrap();
    assert!(!app.shows("查找计费生成申请") && !app.shows("查找模型列表授权"));
    app.type_text(
        "text:模型列表授权编号 cg-…",
        &format!("cg-{}", o.claim.ticket),
    )
    .unwrap();
    app.type_text("text:客户端指纹 dc1-…", pin).unwrap();
    app.press("核对指纹并查找成员申请").unwrap();
    (app, net)
}

fn pin(c: &Claim) -> String {
    client_fingerprint(&c.target.resource(SITE), &c.owner, &c.device).unwrap()
}

fn decide(o: &Offer, endorse: bool) -> Vote {
    let (mut app, net) = lookup(o, &pin(&o.claim), endorse);
    app.wait_for("已核对成员，联签读取").unwrap();
    assert!(!app.shows("已核对，批准读取"));
    let shown = app.screen().texts().join("\n");
    for field in [
        &o.claim.owner,
        &o.claim.ticket,
        &o.claim.device,
        &o.claim.code(SITE),
        &o.claim.audience(),
    ] {
        assert!(shown.contains(field));
    }
    app.press(if endorse {
        "已核对成员，联签读取"
    } else {
        "拒绝申请"
    })
    .unwrap();
    let confirm = if endorse {
        "确认所有者联签"
    } else {
        "确认签名拒绝"
    };
    app.wait_for(confirm).unwrap();
    assert_eq!(net.requests().len(), 1);
    app.press(confirm).unwrap();
    app.wait_for(if endorse {
        "已联签，仍需成员本人批准。退出本次会话会使联签失效。"
    } else {
        "已拒绝成员的模型列表申请。"
    })
    .unwrap();
    assert!(!app.shows("查询领取状态"));
    let requests = net.requests();
    assert_eq!(requests.len(), 2);
    let HttpBody::Bytes(body) = &requests[0].body else {
        panic!()
    };
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(body).unwrap(),
        serde_json::json!({"cosign_ticket":o.claim.ticket})
    );
    let HttpBody::Bytes(body) = &requests[1].body else {
        panic!()
    };
    let vote: Vote = serde_json::from_slice(body).unwrap();
    assert!(vote.offer == *o && vote.endorse == endorse);
    let key = p256::ecdsa::SigningKey::from_slice(&[8; 32]).unwrap();
    let public = B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
    assert!(vote.valid(SITE, &public, &o.session_id, now()));
    vote
}

#[test]
fn distinct_owner_confirmation_and_denial() {
    for endorse in [false, true] {
        let o = offer();
        let mut vote = decide(&o, endorse);
        vote.endorse = !endorse;
        let key = p256::ecdsa::SigningKey::from_slice(&[8; 32]).unwrap();
        let public = B64.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        assert!(!vote.valid(SITE, &public, &o.session_id, now()));
    }
}

#[test]
fn wrong_account_session_pin_and_self_review_fail_closed() {
    for i in 0..4 {
        let mut o = offer();
        let mut expected = pin(&o.claim);
        match i {
            0 => o.reviewer = URL_SAFE_NO_PAD.encode([7; 32]),
            1 => o.session_id = URL_SAFE_NO_PAD.encode([7; 16]),
            2 => expected = pin(&claim()),
            _ => {
                o.claim.owner = o.reviewer.clone();
                expected = pin(&o.claim);
            }
        }
        let (mut app, net) = lookup(&o, &expected, true);
        app.wait_for("无法联签，请核对本站所有者身份、双人模式、成员申请编号和客户端指纹。")
            .unwrap();
        assert_eq!(net.requests().len(), 1);
        assert!(!app.shows("已核对成员，联签读取"));
    }
}

#[cfg(not(target_os = "ios"))]
#[test]
#[ignore = "only the synthetic local D1 bridge provides a live offer"]
fn with_worker() {
    let o: Offer = serde_json::from_str(&std::env::var("DEVKEY_TEST_COSIGN").unwrap()).unwrap();
    let vote = decide(&o, true);
    println!("TEST_COSIGN={}", serde_json::to_string(&vote).unwrap());
}
