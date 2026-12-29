use super::*;

fn pin(c: &Claim) -> String {
    client_fingerprint(&c.target.resource(SITE), &c.owner, &c.device).unwrap()
}

pub(super) fn fill_pinned(app: &mut Headless, ticket: &str, fingerprint: &str) {
    app.press("按编号和指纹查找").unwrap();
    app.wait_for("核对指纹并查找").unwrap();
    assert!(!app.shows("查找计费生成申请") && !app.shows("查找模型列表授权"));
    app.type_text("text:模型列表授权编号 cg-…", &format!("cg-{ticket}"))
        .unwrap();
    if !fingerprint.is_empty() {
        app.type_text("text:客户端指纹 dc1-…", fingerprint).unwrap();
    }
}

#[test]
fn pinned_lookup_requires_both_fields_and_forgets_them_on_background() {
    let c = claim();
    let expected = pin(&c);
    let (mut app, net) = ready(&c, "approved", &c.ticket, "withdrawn", &c.ticket);
    for bad in [
        "",
        &expected[4..],
        &format!("{expected}x"),
        &format!("{SITE}/{expected}"),
        &format!("dc1-{}", "Z".repeat(43)),
    ] {
        fill_pinned(&mut app, &c.ticket, bad);
        app.press("核对指纹并查找").unwrap();
        app.wait_for("请填写以 dc1- 开头的完整客户端指纹。")
            .unwrap();
        app.press("取消查找").unwrap();
    }
    fill_pinned(&mut app, &c.ticket, &expected);
    app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
        .unwrap();
    app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
        .unwrap();
    app.wait_for("按编号和指纹查找").unwrap();
    app.press("按编号和指纹查找").unwrap();
    app.press("核对指纹并查找").unwrap();
    app.wait_for("请填写以 cg- 开头的完整授权编号。").unwrap();
    app.type_text("text:模型列表授权编号 cg-…", &format!("cg-{}", c.ticket))
        .unwrap();
    app.press("核对指纹并查找").unwrap();
    app.wait_for("请填写以 dc1- 开头的完整客户端指纹。")
        .unwrap();
    assert!(net.requests().is_empty());
}

#[test]
fn pinned_lookup_rejects_same_name_device_and_route_swaps_before_display() {
    let original = claim();
    let expected = pin(&original);
    for change in 0..8 {
        let mut c = original.clone();
        match change {
            0 => c.device = URL_SAFE_NO_PAD.encode([11; 32]),
            1 => c.target.gateway = "other.example.org".into(),
            2 => c.target.environment = "other".into(),
            3 => c.target.provider = "anthropic".into(),
            4 => c.owner = URL_SAFE_NO_PAD.encode([10; 32]),
            5 => {
                c.target.issuer = URL_SAFE_NO_PAD.encode(
                    devkey_cloud::grants::key(&URL_SAFE_NO_PAD.encode([33; 32]))
                        .unwrap()
                        .verifying_key()
                        .as_bytes(),
                )
            }
            6 => c.ticket = URL_SAFE_NO_PAD.encode([42; 32]),
            _ => {
                c.generation = Some(devkey_cloud::grants::Generation {
                    details: None,
                    model: "demo-model".into(),
                    text: "private test content".into(),
                    max_tokens: 32,
                })
            }
        }
        assert!(c.valid(SITE, now()));
        let (mut app, net) = ready(&c, "approved", &c.ticket, "withdrawn", &c.ticket);
        fill_pinned(&mut app, &original.ticket, &expected);
        app.press("核对指纹并查找").unwrap();
        app.wait_for("未能同时核实申请和客户端。请核对原编号、指纹、站点、设备和有效期。")
            .unwrap();
        let screen = app.screen().texts().join("");
        for hidden in [
            &expected[..],
            &c.ticket,
            &c.device,
            "private test content",
            "已核对，批准",
            "拒绝申请",
            "客户端指纹匹配",
        ] {
            assert!(!screen.contains(hidden));
        }
        let req = net.requests();
        assert_eq!(req.len(), 1);
        assert_eq!(req[0].url, format!("{SITE}/v1/grants/next"));
        let HttpBody::Bytes(bytes) = &req[0].body else {
            panic!()
        };
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(bytes).unwrap(),
            serde_json::json!({"ticket":original.ticket})
        );
    }
}

#[test]
fn pinned_decision_checks_client_again_before_signing() {
    let c = claim();
    let s = session();
    let mut review = Review::load(&s, &serde_json::to_string(&c).unwrap(), now(), false).unwrap();
    review.expected_client = Some(pin(&c));
    assert!(review.client_matches(SITE));
    assert!(!review.client_matches("https://another.example.org"));
    review.claim.device = URL_SAFE_NO_PAD.encode([45; 32]);
    assert!(!review.client_matches(SITE));
    for approve in [true, false] {
        assert!(review.decision(&s, approve).is_err());
    }
}

#[test]
fn pinned_lookup_signs_only_the_reviewed_request_after_confirmation() {
    for approve in [true, false] {
        let c = claim();
        let expected = pin(&c);
        review_with_pin(c, approve, Some(&expected));
    }
}
