use super::*;
use devkey::{Config, Handler, Manager, random};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::json;
struct Preview;
impl Handler for Preview {
    fn record(&mut self, _: u64, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    fn restart(&mut self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn phone_and_mac_interoperate() -> Result<()> {
    let key = |decision: bool| SigningKey::from_slice(&[if decision { 2 } else { 1 }; 32]).unwrap();
    let public = |d| B64.encode(key(d).verifying_key().to_encoded_point(false).as_bytes());
    let sign = |d: bool, input: &[u8]| {
        let sig: Signature = key(d).sign(input);
        Ok(sig.to_der().as_bytes().to_vec())
    };
    let mac = random();
    let mut manager = Manager::new(
        Config {
            mac: mac.clone(),
            project: "VPN".into(),
            uid: 501,
            service: "preview".into(),
            reader: public(false),
            approver: public(true),
        },
        Preview,
        false,
    )?;
    let t = now();
    let session = random();
    let grant = manager.local(&session, "mac_request", json!({"reason":"测试重启"}), t)?;
    let inbox: Inbox =
        serde_json::from_value(manager.phone(request(&mac, None, "inbox", t, sign)?, t)?)?;
    let e = &inbox.grants[0];
    assert_eq!(grant["checkCode"], e.scope.check_code());
    assert_eq!(e.reported_code, Some(e.scope.check_code()));
    let mut malformed = e.clone();
    malformed.scope.reason.push('!');
    assert!(
        request(&mac, Some(&malformed), "once", t, |_, _| panic!(
            "invalid hint must not prompt"
        ))
        .is_err()
    );
    malformed = e.clone();
    malformed.scope.project.push_str("\nother");
    assert!(request(&mac, Some(&malformed), "once", t, sign).is_err());
    assert!(request(&random(), Some(e), "session", t, sign).is_err());
    assert!(request(&mac, Some(e), "once", t + 120, sign).is_err());
    assert!(request(&mac, Some(e), "revoke", t, sign).is_err());
    let reply = manager.phone(request(&mac, Some(e), "session", t, sign)?, t)?;
    assert_eq!(reply["state"], "active");
    let args = json!({"id":grant["scope"]["id"],"callId":"first"});
    assert_eq!(
        manager.local(&session, "mac_perform", args, t)?["remaining"],
        9
    );
    let inbox: Inbox =
        serde_json::from_value(manager.phone(request(&mac, None, "inbox", t, sign)?, t)?)?;
    manager.phone(request(&mac, inbox.grants.first(), "revoke", t, sign)?, t)?;
    assert!(
        manager
            .local(
                &session,
                "mac_perform",
                json!({"id":e.scope.id,"callId":"next"}),
                t
            )
            .is_err()
    );
    Ok(())
}
#[test]
fn signed_declaration_survives_phone_inbox_and_cannot_override_the_target() -> Result<()> {
    let key = |decision: bool| SigningKey::from_slice(&[if decision { 2 } else { 1 }; 32]).unwrap();
    let public = |d| B64.encode(key(d).verifying_key().to_encoded_point(false).as_bytes());
    let sign = |d: bool, input: &[u8]| {
        let sig: Signature = key(d).sign(input);
        Ok(sig.to_der().as_bytes().to_vec())
    };
    let mac = random();
    let mut manager = Manager::new(
        Config {
            mac: mac.clone(),
            project: "VPN".into(),
            uid: 501,
            service: "preview".into(),
            reader: public(false),
            approver: public(true),
        },
        Preview,
        false,
    )?;
    let t = now();
    let session = random();
    let ask = manager.local(
        &session,
        "request_capability",
        json!({
            "capability":"service.restart","why":"核对预览","title":"测试构建",
            "spend":{"limitUsd":8,"estimateUsd":0.29,"services":["fal","runpod"]}
        }),
        t,
    )?;
    let wire = serde_json::to_vec(&manager.phone(request(&mac, None, "inbox", t, sign)?, t)?)?;
    let inbox: Inbox = serde_json::from_slice(&wire)?;
    let e = &inbox.grants[0];
    let text = describe(e);
    for field in [
        "申请方声明",
        "测试构建",
        "USD 8.00",
        "USD 0.29",
        "不强制限额",
        "fal、runpod",
        "模拟测试",
        "不会重启真实服务",
        "核对预览",
        &session,
    ] {
        assert!(text.contains(field), "{field}");
    }
    assert!(text.find("测试构建") < text.find("核对预览"));
    assert_eq!(ask["checkCode"], e.scope.check_code());
    let mut changed = e.clone();
    changed.scope.details.as_mut().unwrap().title = Some("更换任务".into());
    assert!(request(&mac, Some(&changed), "once", t, |_, _| panic!("stale code")).is_err());
    changed.scope.details.as_mut().unwrap().title = Some("invalid\nlabel".into());
    changed.reported_code = Some(changed.scope.check_code());
    assert!(
        request(&mac, Some(&changed), "once", t, |_, _| panic!(
            "invalid data"
        ))
        .is_err()
    );
    let decision = request(&mac, Some(e), "once", t, sign)?;
    assert_eq!(manager.phone(decision, t)?["state"], "active");
    Ok(())
}

#[test]
fn requires_a_host_and_mac_id() {
    let mac = random();
    assert_eq!(
        endpoint("mac.example.org", &mac).unwrap(),
        "https://mac.example.org/devkey/v2"
    );
    for host in [
        "http://mac.example.org",
        "x@mac.example.org",
        "mac.example.org/path",
        "mac.example.org?to=evil",
        "",
    ] {
        assert!(endpoint(host, &mac).is_err())
    }
    assert!(endpoint("mac.example.org", "").is_err());
}
#[test]
fn missing_pairing() {
    let mut app =
        nsh_testing::Headless::start(nsh_engine::EngineConfig::new(nsh_engine::Root::of::<App>()))
            .unwrap();
    app.wait_for("刷新申请").unwrap();
    let brief = std::time::Duration::from_millis(250);
    app.wait_for_gone("暂停此环境的全部网关授权", brief)
        .unwrap();
    app.wait_for_gone("等待申请 · 前台最多 2 分钟", brief)
        .unwrap();
    app.wait_for_gone("拒绝", brief).unwrap();
    app.wait_for_gone("撤销现有授权", brief).unwrap();
    app.wait_for_gone("注册并登录", brief).unwrap();
    app.press("独立部署账号设置").unwrap();
    app.wait_for("注册并登录").unwrap();
    app.wait_for("登录已有账号").unwrap();
    app.press("复制本站账号 ID").unwrap();
    app.wait_for("请输入账号域名").unwrap();
    app.press("登录已有账号").unwrap();
    app.wait_for("请输入账号域名").unwrap();
    app.wait_for_gone("退出所有会话", brief).unwrap();
    app.press("收起账号设置").unwrap();
    app.wait_for_gone("注册并登录", brief).unwrap();
    app.press("刷新申请").unwrap();
    app.wait_for("请填写 HTTPS 域名和 Mac 配对码").unwrap();
}

#[test]
fn review_code_tracks_the_full_scope_and_is_never_a_decision() -> Result<()> {
    let scope = json!({"mac":"00000000-0000-4000-8000-000000000001","id":"00000000-0000-4000-8000-000000000002","session":"00000000-0000-4000-8000-000000000003","uid":501,
    "project":"Demo","operation":"service.restart","resource":"preview","reason":"测试","deadline":1700000120});
    let mut entry: Entry =
        serde_json::from_value(json!({"scope":scope,"remaining":0,"state":"waiting"}))?;
    assert_eq!(entry.scope.check_code(), "3D66-EADF");
    assert!(!entry.offers("check-code"));
    assert!(entry.matches_scope(&entry.scope.mac)); // Legacy response.
    entry.reported_code = Some("3D66-EADF".into());
    for k in [
        "project",
        "operation",
        "id",
        "session",
        "uid",
        "mac",
        "resource",
        "reason",
        "deadline",
    ] {
        let mut changed = scope.clone();
        changed[k] = match k {
            "deadline" => json!(1700000121),
            "uid" => json!(502),
            _ => json!("other"),
        };
        let mut other = entry.clone();
        other.scope = serde_json::from_value(changed)?;
        assert_ne!(other.scope.check_code(), "3D66-EADF", "{k}");
    }
    let mut reply: Inbox = serde_json::from_value(
        json!({"mac":entry.scope.mac,"service":"preview","stopped":false,"recoveryRequired":false,"grants":[]}),
    )?;
    let code = format!(
        "{}.{}",
        entry.scope.mac,
        wire::Identity::generate()?.public()
    );
    reply.grants.push(entry);
    let book = Book::default().verified("demo.example.org", &code, &reply)?;
    reply.grants[0].reported_code = Some("bogus".into());
    assert!(book.verified("demo.example.org", &code, &reply).is_err());
    Ok(())
}

#[test]
fn network_proposals_are_exact_and_single_use() {
    let mac = random();
    let t = now();
    let fake = |decision: bool, _: &[u8]| -> Result<Vec<u8>> {
        assert!(decision);
        Ok(vec![1])
    };
    let mut entry = Entry {
        reported_code: None,
        network_rounds: false,
        network_receipt: false,
        network_baseline: false,
        restart_receipt: false,
        reason_revision: 0,
        scope: Scope {
            mac: mac.clone(),
            project: "App".into(),
            session: random(),
            id: random(),
            uid: 501,
            operation: "network.socks".into(),
            resource: "system|Wi-Fi|127.0.0.1:1080|300s".into(),
            reason: "测试代理".into(),
            details: None,
            deadline: t + 120,
        },
        state: "waiting".into(),
        remaining: 0,
    };
    assert!(entry.offers("once") && entry.offers("deny"));
    assert!(!entry.offers("session") && !entry.offers("revoke"));
    let description = describe(&entry);
    assert!(description.contains("修改 Mac 网络") && description.contains("127.0.0.1:1080"));
    assert!(request(&mac, Some(&entry), PAUSE_ENVIRONMENT, t, fake).is_err());
    assert!(request(&mac, Some(&entry), "session", t, fake).is_err());
    assert!(request(&mac, Some(&entry), "once", t, fake).is_ok());
    let rounds = devkey_protocol::NETWORK_ROUNDS;
    assert!(!entry.offers(rounds));
    entry.network_rounds = true;
    assert!(entry.offers(rounds));
    assert!(describe(&entry).contains("批准后共用 5 分钟"));
    request(&mac, Some(&entry), rounds, t, |approved, bytes| {
        assert!(approved);
        assert_eq!(bytes, entry.scope.message("network-rounds").as_bytes());
        assert_ne!(bytes, entry.scope.message("once").as_bytes());
        Ok(vec![1])
    })
    .unwrap();
    let mut codes = vec![entry.scope.check_code()];
    for name in ["HTTP", "HTTPS"] {
        let mut proxy = entry.clone();
        proxy.scope.operation = format!("network.{}", name.to_ascii_lowercase());
        let description = describe(&proxy);
        assert!(description.contains(&format!("启用 {name} 代理 127.0.0.1:1080")));
        assert!(description.contains(&format!("只变更 {name} 开关")));
        assert!(!codes.contains(&proxy.scope.check_code()));
        codes.push(proxy.scope.check_code());
        assert!(request(&mac, Some(&proxy), "once", t, fake).is_ok());
        assert!(request(&mac, Some(&proxy), "session", t, fake).is_err());
        proxy.state = "applied".into();
        assert!(request(&mac, Some(&proxy), "revoke", t, fake).is_ok());
        proxy.scope.resource = "system|Wi-Fi|127.0.0.1:80|300s".into();
        assert!(request(&mac, Some(&proxy), "revoke", t, fake).is_err());
    }
    entry.state = "applied".into();
    entry.remaining = 2;
    assert!(!entry.offers(rounds));
    assert!(describe(&entry).contains("还可启用 2 次"));
    assert!(entry.offers("revoke") && !entry.offers("once") && !entry.offers("deny"));
    assert!(request(&mac, Some(&entry), "revoke", t, fake).is_ok());
    entry.scope.resource = "system|Wi-Fi|proxy.example:1080|300s".into();
    assert!(request(&mac, Some(&entry), "revoke", t, fake).is_err());
}

#[test]
fn a_pending_recovery_has_priority_over_stop_status() {
    let mut inbox: Inbox = serde_json::from_value(json!({
        "mac":random(), "grants":[], "stopped":true, "recoveryRequired":true
    }))
    .unwrap();
    assert!(inbox.warning().unwrap().contains("网络尚未恢复"));
    inbox.recovery_required = false;
    assert!(inbox.warning().unwrap().contains("已停止授权"));
    inbox.stopped = false;
    assert!(inbox.warning().is_none());
}

#[test]
fn phone_distinguishes_gateway_tokens_from_mac_commands() -> Result<()> {
    let key = |d: bool| SigningKey::from_slice(&[if d { 2 } else { 1 }; 32]).unwrap();
    let public = |d| B64.encode(key(d).verifying_key().to_encoded_point(false).as_bytes());
    let sign = |d: bool, input: &[u8]| {
        let sig: Signature = key(d).sign(input);
        Ok(sig.to_der().as_bytes().to_vec())
    };
    let mac = random();
    let mut manager = Manager::new(
        Config {
            mac: mac.clone(),
            project: "Demo".into(),
            uid: 501,
            reader: public(false),
            approver: public(true),
            service: "preview".into(),
        },
        Preview,
        false,
    )?
    .with_gateway(serde_json::from_str(include_str!(
        "../../devkey/macos/gateway.example.json"
    ))?)?;
    let at = now();
    let session = random();
    let resource = grant::verification("demo", "openai", "gateway.example.com").unwrap();
    let idle = manager.grant_tool(&session, &resource, "get_status", &json!({}), at)?;
    let pending = manager.grant_tool(
        &session,
        &resource,
        "request_grant",
        &json!({"why":"本机校验","requestGuard":idle["requestGuard"]}),
        at,
    )?;
    let entry: Entry = serde_json::from_value(manager.snapshot()["grants"][0].clone())?;
    assert!(describe(&entry).contains("随即注销"));
    for bad in ["once", "issue", "renewable", "session", catalog::ACTION] {
        assert!(request(&mac, Some(&entry), bad, at, sign).is_err());
    }
    assert!(entry.offers("deny") && entry.offers(PAUSE_ENVIRONMENT));
    manager.phone(request(&mac, Some(&entry), grant::VERIFY, at, sign)?, at)?;
    let ticket = json!({"ticket":pending["ticket"]});
    assert_eq!(
        manager.grant_tool(&session, &resource, "verify_grant", &ticket, at)?["verifiedAndRetired"],
        true
    );
    manager.grant_tool(&session, &resource, "finish_grant", &ticket, at)?;

    // A profile list is local to the MCP connection. The authenticated
    // inbox and its lookup link carry one concrete verification scope.
    let selected = grant::verification("demo", "anthropic", "gateway.example.com").unwrap();
    let profiles = json!([resource, selected]);
    let other = random();
    let idle = manager.grant_profile_tool(&other, &profiles, "get_status", &json!({}), at)?;
    let pending = manager.grant_profile_tool(
        &other,
        &profiles,
        "request_grant",
        &json!({"profile":"anthropic","why":"核验另一项本机服务","requestGuard":idle["requestGuard"],
            "title":"验证开发环境","spend":{"limitUsd":1.25,"estimateUsd":0.25,"services":["demo"]}}),
        at,
    )?;
    let lookup = |manager: &mut Manager<Preview>| -> Result<ReviewLink> {
        let response = manager.grant_profile_tool(
            &other,
            &profiles,
            "get_status",
            &json!({"reviewId":pending["requestId"]}),
            at,
        )?;
        Ok(ReviewLink::parse(response["review"]["url"].as_str().unwrap()).unwrap())
    };
    let original = lookup(&mut manager)?;
    let revised = manager.grant_profile_tool(
        &other,
        &profiles,
        "add_reason",
        &json!({"ticket":pending["ticket"],"why":"核验第二项服务的签发与注销"}),
        at,
    )?;
    let link = lookup(&mut manager)?;
    let rows: Inbox =
        serde_json::from_value(manager.phone(request(&mac, None, "inbox", at, sign)?, at)?)?;
    assert!(inbox::find(rows.grants.clone(), true, original, at).is_err());
    assert!(inbox::find(rows.grants.clone(), false, link.clone(), at).is_err());
    let entry = inbox::find(rows.grants, true, link.clone(), at).unwrap();
    assert_eq!(entry.scope.resource, selected);
    assert_eq!(entry.scope.check_code(), revised["checkCode"]);
    let details = describe(&entry);
    assert!(details.contains("anthropic") && !details.contains("openai"));
    assert_eq!(revised["title"], "验证开发环境");
    assert_eq!(revised["spend"], pending["spend"]);
    for term in [
        "任务 · 验证开发环境",
        "USD 1.25",
        "USD 0.25",
        "不强制限额",
        "申报服务 · demo",
        "不会访问外部服务",
    ] {
        assert!(details.contains(term), "{term}");
    }
    let mut changed = entry.clone();
    changed.scope.details = None;
    assert!(
        request(&mac, Some(&changed), grant::VERIFY, at, |_, _| panic!(
            "stale code"
        ))
        .is_err()
    );
    changed.reported_code = Some(changed.scope.check_code());
    assert!(
        manager
            .phone(request(&mac, Some(&changed), grant::VERIFY, at, sign)?, at)
            .is_err()
    );
    assert!(entry.offers(grant::VERIFY) && !entry.offers("issue") && !entry.offers("renewable"));
    manager.phone(request(&mac, Some(&entry), grant::VERIFY, at, sign)?, at)?;
    let ticket = json!({"ticket":revised["ticket"]});
    let result = manager.grant_profile_tool(&other, &profiles, "verify_grant", &ticket, at)?;
    assert_eq!(result["verifiedAndRetired"], true);
    let rows: Inbox =
        serde_json::from_value(manager.phone(request(&mac, None, "inbox", at, sign)?, at)?)?;
    assert!(
        inbox::find(rows.grants, true, link, at)
            .err()
            .unwrap()
            .contains("测试令牌已注销")
    );
    manager.grant_profile_tool(&other, &profiles, "finish_grant", &ticket, at)?;
    manager.gateway(
        &session,
        json!({"action":"request","provider":"openai","reason":"API 测试"}),
        at,
    )?;
    let inbox: Inbox =
        serde_json::from_value(manager.phone(request(&mac, None, "inbox", at, sign)?, at)?)?;
    let mut e = inbox.grants[0].clone();
    assert_eq!(e.reported_code, Some(e.scope.check_code()));
    let text = describe(&e);
    assert!(
        text.contains("openai") && text.contains("demo") && text.contains("gateway.example.com")
    );
    // The same declaration cannot decorate a private-pipe issue or renewal.
    let mut forged = e.clone();
    forged.scope.details = entry.scope.details.clone();
    assert!(forged.scope.details.is_some());
    forged.reported_code = Some(forged.scope.check_code());
    for action in ["issue", "renewable", "deny", PAUSE_ENVIRONMENT] {
        assert!(
            request(&mac, Some(&forged), action, at, |_, _| panic!(
                "unexpected signature"
            ))
            .is_err()
        );
        assert!(e.offers(action));
    }
    for action in ["session", "once", "revoke", grant::VERIFY] {
        assert!(request(&mac, Some(&e), action, at, sign).is_err());
    }
    for bad in [
        "prod|demo|openai|gateway.example.com|300s|1800s",
        "test|demo|openai|gateway.example.com|300s|1801s",
        "test|demo|openai|user@other.example|300s|1800s",
    ] {
        let mut invalid = e.clone();
        invalid.scope.resource = bad.into();
        assert!(request(&mac, Some(&invalid), "issue", at, sign).is_err());
    }
    manager.phone(request(&mac, Some(&e), "renewable", at, sign)?, at)?;
    let issue = manager.gateway(&session, json!({"action":"collect","id":e.scope.id}), at)?;
    assert_eq!(issue["renewUntil"], at + 1800);
    e.state = "active".into();
    assert!(!e.offers("issue") && !e.offers("renewable") && e.offers("revoke"));
    manager.phone(request(&mac, Some(&e), "revoke", at, sign)?, at)?;
    assert!(manager.gateway(&session,json!({"action":"check","provider":"openai","id":e.scope.id,"token":issue["token"]}),at).is_err());
    let next = manager.gateway(
        &random(),
        json!({"action":"request","provider":"openai","reason":"pause"}),
        at,
    )?;
    let next: Entry = serde_json::from_value(next)?;
    let pause = request(
        &mac,
        Some(&next),
        PAUSE_ENVIRONMENT,
        at,
        |approve, input| {
            assert!(approve);
            assert_eq!(input, next.scope.message(PAUSE_ENVIRONMENT).as_bytes());
            sign(approve, input)
        },
    )?;
    let paused = manager.phone(pause, at)?;
    assert_eq!(paused["environment"], "demo");
    assert_eq!(paused["saved"], false);
    let inbox: Inbox = serde_json::from_value(manager.snapshot())?;
    assert!(inbox.pause_notice()?.contains("暂勿重启"));
    assert!(request(&mac, Some(&next), "resume-environment", at, sign).is_err());
    Ok(())
}

#[test]
fn external_provider_approval_never_reuses_test_token_buttons() -> Result<()> {
    let mac = random();
    let at = now();
    let mut e = Entry {
        reported_code: None,
        network_rounds: false,
        network_receipt: false,
        network_baseline: false,
        restart_receipt: false,
        reason_revision: 0,
        scope: Scope {
            mac: mac.clone(),
            project: "Project".into(),
            uid: 501,
            id: random(),
            session: random(),
            operation: "gateway.models".into(),
            resource: catalog::Provider::Openai.resource("demo"),
            reason: "Check available models".into(),
            details: None,
            deadline: at + 120,
        },
        state: "waiting".into(),
        remaining: 0,
    };
    let signer = |decision: bool, input: &[u8]| -> Result<Vec<u8>> {
        assert!(decision);
        assert!(std::str::from_utf8(input)?.contains("\nmodels\n"));
        Ok(vec![1])
    };
    let label = describe(&e);
    assert!(
        label.contains("真实外部请求") && label.contains("GET https://api.openai.com/v1/models")
    );
    assert!(e.offers("deny") && e.offers("models"));
    for other in ["session", "issue", "renewable", "once", "revoke"] {
        assert!(!e.offers(other));
    }
    assert!(request(&mac, Some(&e), "models", at, signer).is_ok());
    for bad in [
        "external|demo|openai|GET|https://api.openai.com/v1/models?foo=1|60s",
        "external|demo|openai|GET|https://api.anthropic.com/v1/models|60s",
        "external|demo|openai|POST|https://api.openai.com/v1/models|60s",
        "external|demo|openai|GET|https://api.openai.com/v1/models|600s",
    ] {
        e.scope.resource = bad.into();
        assert!(request(&mac, Some(&e), "models", at, signer).is_err());
    }
    e.scope.resource = catalog::Provider::Anthropic.resource("demo");
    e.state = "active".into();
    assert!(e.offers("revoke") && !e.offers("models"));
    assert!(describe(&e).contains("撤销后不再返回结果"));
    Ok(())
}

#[test]
fn one_phone_cannot_mix_two_paired_mac_inboxes_or_approvals() -> Result<()> {
    let key = |decision: bool| SigningKey::from_slice(&[if decision { 2 } else { 1 }; 32]).unwrap();
    let public = |d| B64.encode(key(d).verifying_key().to_encoded_point(false).as_bytes());
    let sign = |d: bool, data: &[u8]| {
        let sig: Signature = key(d).sign(data);
        Ok(sig.to_der().as_bytes().to_vec())
    };
    let make = |system: bool| {
        Manager::new(
            Config {
                mac: random(),
                uid: 501,
                project: "Test".into(),
                service: if system {
                    "devkey.test.server"
                } else {
                    "preview"
                }
                .into(),
                reader: public(false),
                approver: public(true),
            },
            Preview,
            system,
        )
    };
    let mut a = make(false)?;
    let mut b = make(true)?;
    let at = now();
    let session = random();
    for manager in [&mut a, &mut b] {
        manager.local(&session, "mac_request", json!({"reason":"same job"}), at)?;
    }
    let key_a = wire::Identity::generate()?;
    let key_b = wire::Identity::generate()?;
    let pair_a = format!("{}.{}", a.config.mac, key_a.public());
    let pair_b = format!("{}.{}", b.config.mac, key_b.public());
    let exchange = |manager: &mut Manager<Preview>,
                    right: &wire::Identity,
                    wrong: &wire::Identity,
                    p: &Phone|
     -> Result<Vec<u8>> {
        let (msg, response) = wire::start(&right.public(), &serde_json::to_vec(p)?)?;
        assert!(wrong.open(&msg).is_err());
        let (bytes, reply) = right.open(&msg)?;
        // Manager compares arrival time against a running monotonic clock.
        // Do not reuse the original request time for later encrypted exchanges.
        let result = manager.phone(serde_json::from_slice(&bytes)?, now())?;
        response.finish(&reply.seal(&serde_json::to_vec(&result)?)?)
    };
    let read_a = request(&a.config.mac, None, "inbox", at, sign)?;
    let read_b = request(&b.config.mac, None, "inbox", at, sign)?;
    assert!(exchange(&mut b, &key_b, &key_a, &read_a).is_err());
    let inbox_a: Inbox = serde_json::from_slice(&exchange(&mut a, &key_a, &key_b, &read_a)?)?;
    let inbox_b: Inbox = serde_json::from_slice(&exchange(&mut b, &key_b, &key_a, &read_b)?)?;
    let book = Book::default()
        .verified("preview.example.org", &pair_a, &inbox_a)?
        .verified("system.example.org", &pair_b, &inbox_b)?;
    assert!(
        book.verified("system.example.org", &pair_b, &inbox_a)
            .is_err()
    );
    let site_b = book.selected("system.example.org", &pair_b).unwrap();
    assert!(!site_b.accepts(&inbox_a.grants[0]));
    assert!(site_b.accepts(&inbox_b.grants[0]));
    let decision = request(&a.config.mac, inbox_a.grants.first(), "once", at, sign)?;
    let prior = confirmation::Last::sent(
        book.selected("preview.example.org", &pair_a)
            .unwrap()
            .clone(),
        &inbox_a.grants[0],
        &decision,
    )?;
    assert!(prior.query(site_b, at).is_err());
    let mut response = json!({"mac":a.config.mac,"id":decision.id,"action":"once","state":"active","digest":receipt::digest(&decision),"stopped":false,"recoveryRequired":false,"pauseSaved":null});
    let report = |d: &serde_json::Value| {
        json!({"decision":d,"preview":true,"progress":{"attempts":0,"succeeded":0,"auditMissing":false}}).to_string()
    };
    assert!(prior.describe(&response.to_string()).is_err());
    assert!(prior.describe(&report(&response))?.contains("已批准"));
    for (field, value) in [
        ("mac", json!(b.config.mac)),
        ("id", json!(inbox_b.grants[0].scope.id)),
        ("action", json!("deny")),
        ("digest", json!(inbox_a.grants[0].scope.check_code())),
        ("state", json!("waiting")),
        ("stopped", json!(true)),
        ("pauseSaved", json!(true)),
        ("extra", json!(true)),
    ] {
        let mut wrong = response.clone();
        wrong[field] = value;
        assert!(prior.describe(&report(&wrong)).is_err(), "{field}");
    }
    response["state"] = json!("revoked");
    response["recoveryRequired"] = json!(true);
    response["stopped"] = json!(true);
    let message = prior.describe(&report(&response))?;
    assert!(message.contains("已撤销") && message.contains("网络尚未恢复"));
    assert!(exchange(&mut b, &key_b, &key_a, &decision).is_err());
    let substituted = Phone {
        id: inbox_b.grants[0].scope.id.clone(),
        action: decision.action.clone(),
        signature: decision.signature.clone(),
    };
    assert!(exchange(&mut b, &key_b, &key_a, &substituted).is_err());
    assert_eq!(b.snapshot()["grants"][0]["state"], "waiting");
    exchange(&mut a, &key_a, &key_b, &decision)?;
    assert_eq!(a.snapshot()["grants"][0]["state"], "active");
    let deny = request(&b.config.mac, inbox_b.grants.first(), "deny", at, sign)?;
    exchange(&mut b, &key_b, &key_a, &deny)?;
    assert_eq!(b.snapshot()["grants"][0]["state"], "denied");
    assert_eq!(a.snapshot()["grants"][0]["state"], "active");
    Ok(())
}

// Only the headless engine thread running WaitingApp has a saved pairing.
// Decision keys and the paired preview service are confined to this test module.
#[cfg(not(target_os = "ios"))]
pub(super) mod reader {
    use super::*;
    use nsh_core::platform::{HttpBody, HttpCache};
    use nsh_testing::{Headless, StubHandler, StubNetwork, StubResponse, StubRoute};
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };

    mod combined;
    mod delivery;
    mod lookup;
    mod overview;
    mod paste;
    mod tracking;

    const MAC: &str = "00000000-0000-4000-8000-000000000001";
    thread_local! {
        static UNPAIR_DURING_SIGNATURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static DELAY_SIGNATURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static CANCEL_ONCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static EMPTY_START: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static SAVED: std::cell::RefCell<Option<Vec<u8>>> = const { std::cell::RefCell::new(None) };
        static ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    pub fn save(data: Option<&[u8]>) -> Result<()> {
        ensure!(EMPTY_START.get(), "read-only test storage");
        SAVED.set(data.map(<[u8]>::to_vec));
        Ok(())
    }
    pub fn saved() -> Result<Option<Vec<u8>>> {
        if EMPTY_START.get() {
            return Ok(SAVED.with(|store| store.borrow().clone()));
        }
        if !ENABLED.get() {
            return Ok(None);
        }
        let pin = wire::Identity::load(&[7; 32])?.public();
        Ok(Some(serde_json::to_vec(&json!({"version":3,"sites":[{
            "host":"watch.example.org", "code":format!("{MAC}.{pin}"), "mode":"preview"
        }]}))?))
    }
    pub fn sign(decision: bool, input: &[u8]) -> Result<Vec<u8>> {
        ensure!(ENABLED.get(), "Requires iPhone");
        // V2 wraps the original decision and appends the signed declaration.
        // Inspect its action for the mock biometric check, sign the full input.
        let action_message = input.strip_prefix(b"devkey.mac.v2\n").unwrap_or(input);
        assert!(if decision {
            input.starts_with(b"devkey.alerts.v1\n")
                || input.starts_with(b"devkey.lock-alert.v1\n")
                || input.starts_with(b"devkey.default-file-alert.v1\n")
                || input.starts_with(b"devkey.selected-file-alert.v1\n")
                || [
                    "deny",
                    "once",
                    "revoke",
                    grant::VERIFY,
                    devkey_protocol::NETWORK_ROUNDS,
                ]
                .iter()
                .any(|action| {
                    action_message.starts_with(format!("devkey.mac.v1\n{action}\n").as_bytes())
                })
        } else {
            input.starts_with(b"devkey.inbox.v1\n")
                || input.starts_with(b"devkey.receipt.v1\n")
                || input.starts_with(b"devkey.network-baseline.v1\n")
                || input.starts_with(b"devkey.network-receipt.v1\n")
                || input.starts_with(b"devkey.restart-receipt.v1\n")
        });
        if decision
            && action_message.starts_with(b"devkey.mac.v1\nonce\n")
            && CANCEL_ONCE.replace(false)
        {
            anyhow::bail!("cancelled signature");
        }
        if decision && UNPAIR_DURING_SIGNATURE.replace(false) {
            save(None)?;
        }
        if decision && DELAY_SIGNATURE.replace(false) {
            let clock = nsh_core::time::current();
            assert!(clock.is_manual());
            clock.advance_to(clock.now() + Duration::from_secs(121));
        }
        let sig: Signature =
            SigningKey::from_slice(&[if decision { 2 } else { 1 }; 32])?.sign(input);
        Ok(sig.to_der().as_bytes().to_vec())
    }

    #[component]
    fn WaitingApp() -> impl IntoElement {
        ENABLED.set(true);
        screen(Book::load())
    }

    #[component]
    fn FirstRun() -> impl IntoElement {
        EMPTY_START.set(true);
        ENABLED.set(true);
        screen(Book::load())
    }

    type Server = Arc<Mutex<(Manager<Preview>, Vec<String>)>>;
    fn paired_screen(delay: Duration) -> Result<(Headless, Arc<StubNetwork>, Server)> {
        simulated_screen(delay, nsh_engine::Root::of::<WaitingApp>())
    }
    fn simulated_screen(
        delay: Duration,
        root: nsh_engine::Root,
    ) -> Result<(Headless, Arc<StubNetwork>, Server)> {
        configured_screen(delay, root, None)
    }

    fn configured_screen(
        delay: Duration,
        root: nsh_engine::Root,
        controller: Option<devkey::network::Controller>,
    ) -> Result<(Headless, Arc<StubNetwork>, Server)> {
        configured_screen_with_delay(delay, root, controller, (1, Duration::ZERO))
    }

    fn configured_screen_with_delay(
        delay: Duration,
        root: nsh_engine::Root,
        controller: Option<devkey::network::Controller>,
        delayed_read: (usize, Duration),
    ) -> Result<(Headless, Arc<StubNetwork>, Server)> {
        let (server, route) = mock_mac(MAC, 7, controller, delay, delayed_read)?;
        let (app, network) = start_screen(
            root,
            [("POST https://watch.example.org/devkey/v2".into(), route)],
        )?;
        Ok((app, network, server))
    }

    fn mock_mac(
        id: &str,
        seed: u8,
        controller: Option<devkey::network::Controller>,
        delay: Duration,
        delayed_read: (usize, Duration),
    ) -> Result<(Server, StubRoute)> {
        mock_mac_with_hint(id, seed, controller, delay, delayed_read, None)
    }

    fn mock_mac_with_hint(
        id: &str,
        seed: u8,
        controller: Option<devkey::network::Controller>,
        delay: Duration,
        delayed_read: (usize, Duration),
        hint: Option<&'static str>,
    ) -> Result<(Server, StubRoute)> {
        mock_mac_with_hints(id, seed, controller, delay, delayed_read, move |_| {
            (hint, serde_json::Value::Null)
        })
    }

    type MockSample = (Option<&'static str>, serde_json::Value);
    fn mock_mac_with_hints(
        id: &str,
        seed: u8,
        controller: Option<devkey::network::Controller>,
        delay: Duration,
        delayed_read: (usize, Duration),
        hints: impl Fn(usize) -> MockSample + Send + Sync + 'static,
    ) -> Result<(Server, StubRoute)> {
        mock_mac_with_sensors(id, seed, controller, delay, delayed_read, move |i| {
            (hints(i), serde_json::Value::Null)
        })
    }

    fn preview_manager(id: &str) -> Result<Manager<Preview>> {
        let public = |n| {
            B64.encode(
                SigningKey::from_slice(&[n; 32])
                    .unwrap()
                    .verifying_key()
                    .to_encoded_point(false)
                    .as_bytes(),
            )
        };
        Manager::new(
            Config {
                mac: id.into(),
                uid: 501,
                project: "Demo".into(),
                service: "preview".into(),
                reader: public(1),
                approver: public(2),
            },
            Preview,
            false,
        )
    }

    fn mock_mac_with_sensors(
        id: &str,
        seed: u8,
        controller: Option<devkey::network::Controller>,
        delay: Duration,
        delayed_read: (usize, Duration),
        hints: impl Fn(usize) -> (MockSample, serde_json::Value) + Send + Sync + 'static,
    ) -> Result<(Server, StubRoute)> {
        let manager = preview_manager(id)?;
        let manager = if let Some(controller) = controller {
            manager.with_network(controller)
        } else {
            manager
        };
        mock_transport(manager, seed, delay, delayed_read, hints)
    }

    fn mock_transport(
        manager: Manager<Preview>,
        seed: u8,
        delay: Duration,
        delayed_read: (usize, Duration),
        hints: impl Fn(usize) -> (MockSample, serde_json::Value) + Send + Sync + 'static,
    ) -> Result<(Server, StubRoute)> {
        let server = Arc::new(Mutex::new((manager, Vec::<String>::new())));
        let state = server.clone();
        let identity = wire::Identity::load(&[seed; 32])?;
        let challenge = random();
        let armed = std::sync::OnceLock::new();
        let handler: StubHandler = Arc::new(move |req, reply| {
            assert!(!req.follow_redirects);
            assert_eq!(req.cache, HttpCache::NoStore);
            assert!(
                !req.headers
                    .iter()
                    .any(|(h, _)| h.eq_ignore_ascii_case("Authorization"))
            );
            let HttpBody::Bytes(data) = req.body else {
                panic!("missing encrypted request")
            };
            let (plain, back) = identity
                .open(&serde_json::from_slice(&data).unwrap())
                .unwrap();
            let p: Phone = serde_json::from_slice(&plain).unwrap();
            assert!(matches!(
                p.action.as_str(),
                "inbox"
                    | "deny"
                    | "once"
                    | "revoke"
                    | grant::VERIFY
                    | receipt::QUERY
                    | receipt::RESTART_QUERY
                    | receipt::BASELINE_QUERY
                    | receipt::NETWORK_QUERY
                    | devkey_protocol::NETWORK_ROUNDS
                    | devkey_protocol::alerts::ACTION
                    | devkey_protocol::alerts::LOCK_ACTION
                    | devkey_protocol::alerts::DEFAULT_FILE_ACTION
                    | devkey_protocol::alerts::SELECTED_FILE_ACTION
            ));
            let inbox = p.action == "inbox";
            let delayed = p.action == "once";
            let mut lock = state.lock().unwrap();
            let (manager, nonces) = &mut *lock;
            let ((hint, continuity), file) = hints(nonces.len() + 1);
            nonces.push(p.id.clone());
            let is_readback = matches!(
                p.action.as_str(),
                receipt::QUERY
                    | receipt::BASELINE_QUERY
                    | receipt::NETWORK_QUERY
                    | receipt::RESTART_QUERY
            );
            use devkey_protocol::alerts::Trigger;
            let file_mode = file["fileOnlyAlert"] == true;
            let response = if let Some(trigger) = Trigger::from_action(&p.action) {
                let expected = if !file_mode {
                    Trigger::Screen
                } else if file.get("selectedFileLock").is_some() {
                    Trigger::SelectedFile
                } else {
                    Trigger::DefaultFile
                };
                assert_eq!(trigger, expected);
                assert_eq!(hint, Some("absent"));
                let nonce = if file_mode {
                    assert!(manager.verify_lock_alert(&p, &challenge, now()).is_err());
                    manager.verify_window_alert(&p, expected, &challenge, now())
                } else {
                    manager.verify_lock_alert(&p, &challenge, now())
                }
                .unwrap();
                armed.set(nonce.clone()).unwrap();
                Ok(json!({"nonce":nonce,"mac":manager.config.mac,"id":p.id,"armed":true}))
            } else {
                manager.phone(p, now())
            };
            let mut result = match response {
                Ok(result) => result,
                Err(e) if is_readback || (delayed && e.to_string() == "invalid signature") => {
                    let mut response = StubResponse::default();
                    response.status = 403;
                    reply.send(response);
                    return;
                }
                Err(e) => panic!("Unexpected failure: {e}"),
            };
            if inbox {
                for key in [
                    "refreshCode",
                    "defaultFileLock",
                    "selectedFileLock",
                    "fileLockEpisode",
                ] {
                    if let Some(value) = file.get(key) {
                        result[key] = value.clone();
                    }
                }
            }
            if inbox && let Some(hint) = hint {
                result["screenLockHint"] = json!(hint);
                if !continuity.is_null() {
                    result["screenLockContinuity"] = continuity;
                }
                if hint == "absent"
                    && result["alerts"]["until"]
                        .as_u64()
                        .is_some_and(|t| t > now())
                {
                    if file["alsoScreen"] == true {
                        result["lockAlertChallenge"] = json!(random());
                    }
                    match armed.get() {
                        Some(nonce) if result["alerts"]["nonce"] == nonce.as_str() => {
                            result[if file_mode {
                                "fileAlertArmed"
                            } else {
                                "lockAlertArmed"
                            }] = json!(true)
                        }
                        None => {
                            result[if file_mode {
                                "fileAlertChallenge"
                            } else {
                                "lockAlertChallenge"
                            }] = json!(challenge)
                        }
                        _ => (),
                    }
                }
            }
            let mut res = StubResponse::default();
            res.status = 200;
            if delayed {
                res.delay = delay;
            } else if (inbox || is_readback) && nonces.len() == delayed_read.0 {
                res.delay = delayed_read.1;
            }
            res.body =
                serde_json::to_vec(&back.seal(&serde_json::to_vec(&result).unwrap()).unwrap())
                    .unwrap();
            reply.send(res);
        });
        Ok((server, StubRoute::Handler(handler)))
    }

    fn start_screen(
        root: nsh_engine::Root,
        routes: impl IntoIterator<Item = (String, StubRoute)>,
    ) -> Result<(Headless, Arc<StubNetwork>)> {
        let mut config =
            nsh_engine::EngineConfig::new(root.url_schemes([devkey_protocol::pairing::SCHEME]));
        config.clock = nsh_core::time::Clock::manual(UNIX_EPOCH);
        let network = Arc::new(StubNetwork::new(routes).with_clock(config.clock.clone()));
        config.network = Some(network.clone());
        let mut app = Headless::start(config).unwrap();
        app.first_render().unwrap();
        app.pause_clock().unwrap();
        Ok((app, network))
    }

    #[component]
    fn DelayedLockNotice() -> impl IntoElement {
        ENABLED.set(true);
        view().flex_1().child(screen(Book::load())).child(
            view()
                .on_press(|| DELAY_SIGNATURE.set(true))
                .child(text("delay-on-sign")),
        )
    }

    #[test]
    fn build_alert_keeps_file_status_in_manual_inbox_and_requires_separate_consent() -> Result<()> {
        let window = random();
        let episode = random();
        let file = random();
        let (server, route) = mock_mac_with_sensors(
            MAC,
            7,
            None,
            Duration::ZERO,
            (0, Duration::ZERO),
            move |_| {
                (
                    (Some("absent"), json!({"window":window,"episode":episode})),
                    json!({"selectedFileLock":"L","fileLockEpisode":file}),
                )
            },
        )?;
        let (mut app, network) = start_screen(
            nsh_engine::Root::of::<WaitingApp>(),
            [("POST https://watch.example.org/devkey/v2".into(), route)],
        )?;
        let sender = devkey::alerts::Sender {
            instance: random(),
            topic: "test.example.devkey".into(),
            environment: "development".into(),
        };
        assert!(
            server
                .lock()
                .unwrap()
                .0
                .poll_reminder(sender, now(), false, true, None)?
                .is_null()
        );
        app.press("连接设置").unwrap();
        app.wait_for("锁屏提醒仅在本次共享期间有效。只锁定钥匙串不会触发锁屏提醒。Apple 会收到通用通知和发送时间。").unwrap();
        app.press("开启提醒 · 最长 8 小时").unwrap();
        app.wait_for("已登记此 Mac 的提醒，最长 8 小时。收到后请手动刷新申请。")
            .unwrap();
        let before = network.requests().len();
        app.press("查询提醒状态").unwrap();
        app.wait_for("已登记提醒，实际送达取决于 Apple 和设备设置。")
            .unwrap();
        assert_eq!(network.requests().len(), before + 1);
        app.press("本次共享锁屏时提醒一次").unwrap();
        app.wait_for("已开启本次共享的锁屏提醒，最多一次。收到后请手动刷新。")
            .unwrap();
        assert_eq!(network.requests().len(), before + 3);
        assert!(!app.screen().texts().join("").contains("所选钥匙串已锁定"));
        app.press("收起").unwrap();
        app.wait_for("刷新申请").unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("上次读取时未见锁屏信号。请核对原桌面，暂勿自动恢复测试。\n所选钥匙串已锁定。请本人核对打包命令使用的文件。").unwrap();
        assert_eq!(network.requests().len(), before + 4);
        assert_eq!(server.lock().unwrap().0.snapshot()["grants"], json!([]));
        Ok(())
    }

    #[test]
    fn file_notice_signs_only_for_matching_unlocked_files_in_a_fresh_window() -> Result<()> {
        let default = "默认钥匙串锁定时提醒一次";
        let selected = "所选钥匙串锁定时提醒一次";
        let screen = "本次共享锁屏时提醒一次";
        for case in [
            "selected",
            "default",
            "locked",
            "legacy",
            "both",
            "swapped",
            "screen-only",
            "ambiguous",
        ] {
            let window = random();
            let episode = random();
            let file = random();
            let (server, route) = mock_mac_with_sensors(
                MAC,
                7,
                None,
                Duration::ZERO,
                (0, Duration::ZERO),
                move |_| {
                    let mut frame =
                        json!({"fileOnlyAlert":true,"selectedFileLock":"U","fileLockEpisode":file});
                    match case {
                        "default" => {
                            frame.as_object_mut().unwrap().remove("selectedFileLock");
                            frame["defaultFileLock"] = json!("U");
                        }
                        "screen-only" => frame["fileOnlyAlert"] = json!(false),
                        "legacy" => frame["fileLockEpisode"] = json!(null),
                        "locked" => frame["selectedFileLock"] = json!("L"),
                        "both" => frame["defaultFileLock"] = json!("U"),
                        "swapped" => frame["fileLockEpisode"] = json!(window),
                        "ambiguous" => frame["alsoScreen"] = json!(true),
                        _ => (),
                    }
                    (
                        (Some("absent"), json!({"window":window,"episode":episode})),
                        frame,
                    )
                },
            )?;
            let (mut app, network) = start_screen(
                nsh_engine::Root::of::<DelayedLockNotice>(),
                [("POST https://watch.example.org/devkey/v2".into(), route)],
            )?;
            let sender = devkey::alerts::Sender {
                instance: random(),
                topic: "test.example.devkey".into(),
                environment: "development".into(),
            };
            assert!(
                server
                    .lock()
                    .unwrap()
                    .0
                    .poll_reminder(sender, now(), false, true, None)?
                    .is_null()
            );
            let (arm, wrong, ok) = if case == "default" {
                (
                    default,
                    selected,
                    "已开启默认钥匙串锁定提醒，最多一次。收到后请手动刷新。",
                )
            } else {
                (
                    selected,
                    default,
                    "已开启所选钥匙串锁定提醒，最多一次。收到后请手动刷新。",
                )
            };
            app.press("连接设置").unwrap();
            app.wait_for(arm).unwrap();
            app.press(arm).unwrap();
            app.wait_for("请先开启审批提醒，再为本次共享登记钥匙串锁定提醒。")
                .unwrap();
            app.press("开启提醒 · 最长 8 小时").unwrap();
            app.wait_for("已登记此 Mac 的提醒，最长 8 小时。收到后请手动刷新申请。")
                .unwrap();
            let count = network.requests().len();
            let mismatch = "无法核实对应钥匙串已解锁。请核对 Mac 共享类型和文件状态。";
            let stale = "未确认提醒设置，请检查连接并查询提醒状态。";
            if !matches!(case, "selected" | "default") {
                app.press(arm).unwrap();
                app.wait_for(match case {
                    "screen-only" => "请在 Mac 的「打包时只需钥匙串锁定提醒」中开启共享。",
                    "ambiguous" => stale,
                    _ => mismatch,
                })
                .unwrap();
                assert_eq!(network.requests().len(), count + 1);
                app.press("关闭此 Mac 的提醒").unwrap();
                app.wait_for("已关闭此 Mac 的提醒。已发出的通知仍可能到达。")
                    .unwrap();
                continue;
            }
            app.press(wrong).unwrap();
            app.wait_for(mismatch).unwrap();
            app.press(screen).unwrap();
            app.wait_for("请在 Mac 核对手机，选择允许提醒的共享。打包时可展开「打包时也需要锁屏提醒」。每次共享最多提醒一次。").unwrap();
            app.press("delay-on-sign").unwrap();
            app.press(arm).unwrap();
            app.wait_for(stale).unwrap();
            assert_eq!(network.requests().len(), count + 3);
            app.press(arm).unwrap();
            app.wait_for(ok).unwrap();
            app.press("查询提醒状态").unwrap();
            app.wait_for("已登记审批提醒，本次共享的钥匙串锁定提醒尚未发送。")
                .unwrap();
            app.press(arm).unwrap();
            app.wait_for("本次共享已开启一次提醒，无需重复登记。")
                .unwrap();
            assert_eq!(network.requests().len(), count + 7);
            assert_eq!(server.lock().unwrap().0.snapshot()["grants"], json!([]));
        }
        Ok(())
    }

    #[test]
    fn lock_notice_requires_active_enrollment_and_separate_phone_consent() -> Result<()> {
        let (server, route) = mock_mac_with_hint(
            MAC,
            7,
            None,
            Duration::ZERO,
            (0, Duration::ZERO),
            Some("absent"),
        )?;
        let (mut app, network) = start_screen(
            nsh_engine::Root::of::<DelayedLockNotice>(),
            [("POST https://watch.example.org/devkey/v2".into(), route)],
        )?;
        let sender = devkey::alerts::Sender {
            instance: random(),
            topic: "test.example.devkey".into(),
            environment: "development".into(),
        };
        assert!(
            server
                .lock()
                .unwrap()
                .0
                .poll_reminder(sender, now(), false, true, None)?
                .is_null()
        );
        let arm = "本次共享锁屏时提醒一次";
        app.press("连接设置").unwrap();
        app.wait_for(arm).unwrap();
        app.press(arm).unwrap();
        app.wait_for("请先开启审批提醒，再为本次共享登记锁屏提醒。")
            .unwrap();
        app.press("开启提醒 · 最长 8 小时").unwrap();
        app.wait_for("已登记此 Mac 的提醒，最长 8 小时。收到后请手动刷新申请。")
            .unwrap();
        let count = network.requests().len();
        app.press("delay-on-sign").unwrap();
        app.press(arm).unwrap();
        app.wait_for("未确认提醒设置，请检查连接并查询提醒状态。")
            .unwrap();
        assert_eq!(network.requests().len(), count + 1);
        app.press(arm).unwrap();
        app.wait_for("已开启本次共享的锁屏提醒，最多一次。收到后请手动刷新。")
            .unwrap();
        app.press("查询提醒状态").unwrap();
        app.wait_for("已登记审批提醒，本次共享的锁屏提醒尚未发送。")
            .unwrap();
        app.press(arm).unwrap();
        app.wait_for("本次共享已开启一次提醒，无需重复登记。")
            .unwrap();
        assert_eq!(network.requests().len(), count + 5);
        app.press("关闭此 Mac 的提醒").unwrap();
        app.wait_for("已关闭此 Mac 的提醒。已发出的通知仍可能到达。")
            .unwrap();
        assert_eq!(server.lock().unwrap().0.snapshot()["grants"], json!([]));
        Ok(())
    }

    #[test]
    fn encrypted_alert_enrollment_and_shutdown_never_approve_a_request() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let instance = random();
        let sender = || devkey::alerts::Sender {
            instance: instance.clone(),
            topic: "test.example.devkey".into(),
            environment: "development".into(),
        };
        app.press("连接设置").unwrap();
        app.wait_for("审批提醒").unwrap();
        app.press("查询提醒状态").unwrap();
        app.wait_for("提醒未启用。请先在此 Mac 启动新版提醒发送进程。")
            .unwrap();
        assert!(
            server
                .lock()
                .unwrap()
                .0
                .reminder(sender(), now())?
                .is_null()
        );
        app.press("开启提醒 · 最长 8 小时").unwrap();
        app.wait_for("已登记此 Mac 的提醒，最长 8 小时。收到后请手动刷新申请。")
            .unwrap();
        {
            let mut lock = server.lock().unwrap();
            let m = &mut lock.0;
            m.local(
                &random(),
                "mac_request",
                json!({"reason":"private reason"}),
                now(),
            )?;
            let push = m.reminder(sender(), now())?;
            assert_eq!(push["token"], "00ab12");
            assert!(!push.to_string().contains("private reason"));
            assert_eq!(m.snapshot()["grants"][0]["state"], "waiting");
        }
        app.press("查询提醒状态").unwrap();
        app.wait_for("已登记提醒，实际送达取决于 Apple 和设备设置。")
            .unwrap();
        app.press("关闭此 Mac 的提醒").unwrap();
        app.wait_for("已关闭此 Mac 的提醒。已发出的通知仍可能到达。")
            .unwrap();
        app.press("查询提醒状态").unwrap();
        app.wait_for("Mac 发送进程在线，尚未登记提醒。").unwrap();
        assert_eq!(network.requests().len(), 7);
        let mut lock = server.lock().unwrap();
        let m = &mut lock.0;
        assert_eq!(m.snapshot()["grants"][0]["state"], "waiting");
        assert!(m.reminder(sender(), now() + 11)?.is_null());
        Ok(())
    }

    fn refresh_screen(root: nsh_engine::Root) -> Result<(Headless, Arc<StubNetwork>, Server)> {
        let (server, route) =
            mock_mac_with_sensors(MAC, 7, None, Duration::ZERO, (0, Duration::ZERO), |n| {
                (
                    (None, json!(null)),
                    json!({"refreshCode":match n {
                        1 => "A012-3456-BCDE",
                        3 => "ZZZZ-0000-0000",
                        _ => "0123-4567-89AB",
                    }}),
                )
            })?;
        let (app, network) = start_screen(
            root,
            [("POST https://watch.example.org/devkey/v2".into(), route)],
        )?;
        Ok((app, network, server))
    }

    #[test]
    fn refresh_code_is_transient_and_never_grants_access() -> Result<()> {
        let (mut app, network, server) = refresh_screen(nsh_engine::Root::of::<WaitingApp>())?;
        let first = "本次刷新码 · A012-3456-BCDE";
        let next = "本次刷新码 · 0123-4567-89AB";
        app.press("刷新申请").unwrap();
        app.wait_for(first).unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for(next).unwrap();
        assert!(!app.shows(first));
        app.press("刷新申请").unwrap();
        app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
        assert!(!app.shows(next) && !app.shows("本次刷新码 · ZZZZ-0000-0000"));
        app.press("刷新申请").unwrap();
        app.wait_for(next).unwrap();
        app.fast_forward(Duration::from_secs(31)).unwrap();
        assert!(!app.shows(next));
        app.press("刷新申请").unwrap();
        app.wait_for(next).unwrap();
        background_and_return(&mut app);
        assert!(!app.shows(next));
        assert_eq!(network.requests().len(), 5);
        assert_eq!(server.lock().unwrap().0.snapshot()["grants"], json!([]));
        Ok(())
    }

    #[test]
    fn scanned_mac_must_authenticate_and_match_mode_before_storage() -> Result<()> {
        use devkey_protocol::pairing::Pairing;
        let (mut app, network, server) = refresh_screen(nsh_engine::Root::of::<FirstRun>())?;
        let code = format!("{MAC}.{}", wire::Identity::load(&[7; 32])?.public());
        for (index, system) in [true, false].into_iter().enumerate() {
            let pair = Pairing::new("watch.example.org", &code, system)?;
            app.send_url_scheme(&pair.url());
            app.wait_for(&pair.summary()).unwrap();
            app.press("核对一致，填入连接").unwrap();
            app.wait_for("刷新申请").unwrap();
            assert_eq!(network.requests().len(), index);
            app.press("刷新申请").unwrap();
            if system {
                app.wait_for("连接与扫码时的服务模式或身份不符，未保存。请核对 Mac")
                    .unwrap();
                assert!(!app.shows("本次刷新码 · A012-3456-BCDE"));
                app.press("取消扫码").unwrap();
                app.wait_for("复制配对公钥").unwrap();
            } else {
                app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
                app.wait_for("本次刷新码 · 0123-4567-89AB").unwrap();
                app.wait_for(&format!("预览服务 · watch.example.org\n{MAC}"))
                    .unwrap();
                app.press("刷新申请").unwrap();
                app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
            }
        }
        assert_eq!(network.requests().len(), 3);
        assert_eq!(server.lock().unwrap().0.snapshot()["grants"], json!([]));
        Ok(())
    }

    #[test]
    fn review_link_requires_refresh_and_selection_then_never_falls_back() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let add = || -> Result<(Entry, String)> {
            let session = random();
            let mut mac = server.lock().unwrap();
            let row: Entry = serde_json::from_value(mac.0.local(
                &session,
                "mac_request",
                json!({"reason":"same build"}),
                now(),
            )?)?;
            let reply = mac.0.local(
                &session,
                "get_status",
                json!({"reviewId":row.scope.id}),
                now(),
            )?;
            Ok((row, reply["review"]["url"].as_str().unwrap().into()))
        };
        let (a, link) = add()?;
        let (b, other) = add()?;
        let label = |e: &Entry| {
            format!(
                "{} · 等待审批\nDemo · service.restart\n申请 {}",
                e.scope.check_code(),
                e.scope.id
            )
        };
        app.send_url_scheme(&link);
        app.wait_for("刷新并查找申请").unwrap();
        app.send_url_scheme(&other);
        assert!(network.requests().is_empty() && !app.shows("拒绝"));
        app.press("刷新并查找申请").unwrap();
        app.wait_for("选择要核对的申请").unwrap();
        assert!(!app.shows(&label(&b)) && !app.shows("拒绝"));
        app.press(&label(&a)).unwrap();
        let hint = format!("核对码 {}", a.scope.check_code());
        app.wait_for(&hint).unwrap();
        assert!(!app.shows(crate::review::SIMILAR));
        assert_eq!(network.requests().len(), 1);
        app.press("拒绝").unwrap();
        app.wait_for(&format!("Mac 已确认 · 已拒绝 · {hint}。请刷新查看状态"))
            .unwrap();
        assert_eq!(server.lock().unwrap().1[1], a.scope.id);
        app.send_url_scheme(&link);
        app.wait_for("刷新并查找申请").unwrap();
        app.press("刷新并查找申请").unwrap();
        app.wait_for("Mac 回复时此申请已拒绝。").unwrap();
        assert!(!app.shows("拒绝") && !app.shows(&label(&b)));
        assert_eq!(network.requests().len(), 3);
        let snapshot = server.lock().unwrap().0.snapshot();
        assert!(
            snapshot["grants"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["scope"]["id"] == b.scope.id && g["state"] == "waiting")
        );
        Ok(())
    }

    #[test]
    fn review_link_cancel_is_offline_and_mode_or_reason_mismatch_shows_no_decisions() -> Result<()>
    {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let mut a: Entry = serde_json::from_value(server.lock().unwrap().0.local(
            &random(),
            "mac_request",
            json!({"reason":"build"}),
            now(),
        )?)?;
        app.send_url_scheme(ReviewLink::new(&a.scope, true).url());
        app.wait_for("取消查找").unwrap();
        app.press("取消查找").unwrap();
        app.wait_for("刷新申请").unwrap();
        assert!(network.requests().is_empty());
        let wrong_mode = ReviewLink::new(&a.scope, false);
        a.scope.reason = "another build".into();
        for link in [wrong_mode, ReviewLink::new(&a.scope, true)] {
            app.send_url_scheme(link.url());
            app.wait_for("刷新并查找申请").unwrap();
            app.press("刷新并查找申请").unwrap();
            app.wait_for("当前连接没有唯一匹配的待审批申请。请核对 Mac、理由和有效期。")
                .unwrap();
            assert!(!app.shows("拒绝") && !app.shows("允许一次 · 60 秒内开始"));
        }
        assert_eq!(network.requests().len(), 2);
        Ok(())
    }

    #[test]
    fn picking_similar_requests_only_denies_the_selected_full_id() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let add = || -> Result<Entry> {
            let v = server.lock().unwrap().0.local(
                &random(),
                "mac_request",
                json!({"reason":"same build"}),
                now(),
            )?;
            Ok(serde_json::from_value(v)?)
        };
        let a = add()?;
        let b = add()?;
        app.press("刷新申请").unwrap();
        app.wait_for("选择要核对的申请").unwrap();
        assert!(!app.shows("允许一次 · 60 秒内开始") && !app.shows("拒绝"));
        let label = |e: &Entry| {
            format!(
                "{} · 等待审批\nDemo · service.restart\n申请 {}",
                e.scope.check_code(),
                e.scope.id
            )
        };
        let hint = |e: &Entry| format!("核对码 {}", e.scope.check_code());
        app.press(&label(&a)).unwrap();
        app.wait_for(&hint(&a)).unwrap();
        app.wait_for(crate::review::SIMILAR).unwrap();
        let destination =
            |e: &Entry| format!("核对码 {}\n申请 {}", e.scope.check_code(), e.scope.id);
        app.wait_for(&destination(&a)).unwrap();
        app.press("下一条").unwrap();
        app.wait_for(&hint(&b)).unwrap();
        app.wait_for(&destination(&b)).unwrap();
        assert!(!app.shows(&destination(&a)));
        app.press("返回申请列表").unwrap();
        app.wait_for("选择要核对的申请").unwrap();
        app.press(&label(&b)).unwrap();
        app.wait_for(&hint(&b)).unwrap();
        assert_eq!(network.requests().len(), 1);
        app.press("拒绝").unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已拒绝 · {}。请刷新查看状态",
            hint(&b)
        ))
        .unwrap();
        assert_eq!(network.requests().len(), 2);
        let lock = server.lock().unwrap();
        assert_eq!(lock.1[1], b.scope.id);
        let snapshot = lock.0.snapshot();
        for row in snapshot["grants"].as_array().unwrap() {
            assert_eq!(
                row["state"],
                if row["scope"]["id"] == b.scope.id {
                    "denied"
                } else {
                    "waiting"
                }
            );
        }
        drop(lock);
        app.press("刷新申请").unwrap();
        app.wait_for(&hint(&a)).unwrap();
        assert!(!app.shows("返回申请列表"));
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已批准 · {}。请刷新查看状态",
            hint(&a)
        ))
        .unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for(&hint(&a)).unwrap();
        app.press("撤销现有授权").unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已撤销 · {}。请刷新查看状态",
            hint(&a)
        ))
        .unwrap();
        let lock = server.lock().unwrap();
        assert_eq!(lock.1[3], a.scope.id);
        assert_eq!(lock.1[5], a.scope.id);
        assert_eq!(lock.1.len(), 6);
        assert!(
            lock.0.snapshot()["grants"]
                .as_array()
                .unwrap()
                .iter()
                .any(|g| g["scope"]["id"] == a.scope.id && g["state"] == "revoked")
        );
        Ok(())
    }

    #[test]
    fn old_screen_cannot_approve_clarified_reason_and_refresh_shows_new_scope() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let session = random();
        let old = server.lock().unwrap().0.local(
            &session,
            "mac_request",
            json!({"reason":"original build"}),
            now(),
        )?;
        let old_code = old["checkCode"].as_str().unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for(&format!("核对码 {old_code}")).unwrap();
        let new = server.lock().unwrap().0.local(
            &session,
            "mac_update_reason",
            json!({"id":old["scope"]["id"], "expectedRevision":0,"reason":"模拟第二轮构建"}),
            now(),
        )?;
        // The screen still shows the old scope. Its valid signature cannot
        // authorize this revision, even though the grant ID is unchanged.
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for(&format!(
            "未确认结果 · 核对码 {old_code}。请核实上次决定，勿重复提交。"
        ))
        .unwrap();
        assert_eq!(server.lock().unwrap().0.snapshot()["grants"], json!([new]));
        app.press("刷新申请").unwrap();
        let current: Entry = serde_json::from_value(new)?;
        let code = current.scope.check_code();
        assert_ne!(old_code, code);
        app.wait_for(&format!("核对码 {code}")).unwrap();
        let details = describe(&current);
        assert!(details.starts_with("理由已更新 1 次") && details.ends_with("模拟第二轮构建"));
        app.wait_for(&details).unwrap();
        assert_eq!(network.requests().len(), 3);
        app.press("拒绝").unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已拒绝 · 核对码 {code}。请刷新查看状态"
        ))
        .unwrap();
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "denied"
        );
        app.press("最近决定 · 2").unwrap();
        let prior = format!(
            "核实 · {old_code} · 允许一次\nservice.restart\n申请 {}",
            current.scope.id
        );
        app.wait_for(&prior).unwrap();
        app.press(&prior).unwrap();
        app.wait_for("未能核实所选决定。请在 Mac 核对原申请，勿重复提交。")
            .unwrap();
        assert!(app.shows("未确认送达 · 1 条"));
        assert!(app.shows(&format!("核实上次决定 · {code}")));
        assert_eq!(network.requests().len(), 5);
        Ok(())
    }

    fn tracking_screen(
        dir: &std::path::Path,
        delay: Duration,
        receipt_delay: Duration,
    ) -> Result<(Headless, Arc<StubNetwork>, Server, Entry)> {
        std::fs::create_dir(dir)?;
        let controller =
            devkey::network::Controller::recover(dir, Box::<devkey::network::Preview>::default())?
                .configure(vec![Network::Vpn { uuid: random() }])?;
        let (app, transport, server) = configured_screen_with_delay(
            delay,
            nsh_engine::Root::of::<WaitingApp>(),
            Some(controller),
            (3, receipt_delay),
        )?;
        let proposal = server.lock().unwrap().0.local(
            &random(),
            "mac_request_network",
            json!({"operation":"network.vpn","reason":"verify recovery"}),
            now(),
        )?;
        Ok((app, transport, server, serde_json::from_value(proposal)?))
    }

    #[test]
    fn recovery_tracking_follows_rounds_until_disconnect_without_resubmitting() -> Result<()> {
        let dir = std::env::temp_dir().join(random());
        let (mut app, transport, server, entry) =
            tracking_screen(&dir, Duration::ZERO, Duration::ZERO)?;
        let code = entry.scope.check_code();
        let id = &entry.scope.id;
        let label = format!("跟踪网络恢复 · {code}");
        app.press("刷新申请").unwrap();
        let rounds = "同一目标 · 5 分钟内最多 3 轮";
        app.wait_for(rounds).unwrap();
        assert!(!app.shows(&label));
        app.press(rounds).unwrap();
        app.wait_for(&label).unwrap();
        assert_eq!(transport.requests().len(), 2);
        let proof = |state: &str| {
            format!(
                "Mac 已收到「同一目标 5 分钟内最多 3 轮」 · 核对码 {code}\n申请 {id}\n授权状态 · {state}\n执行结果请在 Mac 核实。\n预览模拟 · "
            )
        };
        let following = |n, state: &str, note: &str| {
            format!(
                "跟踪中 · 第 {n}/24 次查询 · 前台最多 2 分钟\n{}{note}",
                proof(state)
            )
        };
        app.press(&label).unwrap();
        app.wait_for(&following(1, "已批准", "本申请没有启用尝试记录。"))
            .unwrap();
        assert!(app.shows("停止跟踪") && !app.shows(&label));
        let change = |name, call| {
            server.lock().unwrap().0.local(
                &entry.scope.session,
                name,
                json!({"id":id,"callId":call}),
                now(),
            )
        };
        change("mac_perform", "first")?;
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for(&following(
            2,
            "网络测试中",
            "第 1 次启用尝试\n尚未记录恢复，请在 Mac 核查。",
        ))
        .unwrap();
        change("mac_restore_network", "first")?;
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for(&following(
            3,
            "已批准",
            "第 1 次启用尝试\n当时已核实恢复。当前连接请在 Mac 核查。",
        ))
        .unwrap();
        change("mac_perform", "second")?;
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for(&following(
            4,
            "网络测试中",
            "第 2 次启用尝试\n尚未记录恢复，请在 Mac 核查。",
        ))
        .unwrap();
        assert!(dir.join("pending-network.json").exists());
        server.lock().unwrap().0.finish(&entry.scope.session);
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for(&format!(
            "{}第 2 次启用尝试\n当时已核实恢复。当前连接请在 Mac 核查。",
            proof("会话任务已结束")
        ))
        .unwrap();
        assert!(!app.shows("停止跟踪"));
        app.fast_forward(Duration::from_secs(130)).unwrap();
        assert_eq!(transport.requests().len(), 7);
        let lock = server.lock().unwrap();
        assert_eq!(lock.0.snapshot()["grants"], json!([]));
        assert_eq!(lock.1[1], *id);
        let reads = &lock.1[2..];
        assert_eq!(
            reads.iter().collect::<std::collections::HashSet<_>>().len(),
            5
        );
        let digest = reads[0].split(':').nth(2).unwrap();
        assert!(
            reads
                .iter()
                .all(|nonce| nonce.split(':').nth(2) == Some(digest))
        );
        std::fs::remove_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn recovery_tracking_after_timeout_stops_offline_and_requires_a_new_tap() -> Result<()> {
        use nsh_core::platform::{Network as Route, NetworkKind};
        let dir = std::env::temp_dir().join(random());
        let (mut app, transport, server, entry) =
            tracking_screen(&dir, Duration::from_secs(50), Duration::ZERO)?;
        let id = &entry.scope.id;
        let code = entry.scope.check_code();
        let label = format!("跟踪网络恢复 · {code}");
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("处理中…").unwrap();
        app.fast_forward(Duration::from_secs(46)).unwrap();
        app.wait_for(&label).unwrap();
        assert_eq!(transport.requests().len(), 2);
        app.press(&label).unwrap();
        app.wait_for("停止跟踪").unwrap();
        assert_eq!(transport.requests().len(), 3);
        app.set_environment("offline", |e| e.network = Route::new(NetworkKind::None))
            .unwrap();
        app.wait_for(&label).unwrap();
        app.set_environment("online", |e| e.network = Route::new(NetworkKind::Wifi))
            .unwrap();
        app.fast_forward(Duration::from_secs(12)).unwrap();
        assert_eq!(transport.requests().len(), 3);
        assert!(!app.shows("停止跟踪"));
        app.press(&label).unwrap();
        app.wait_for("停止跟踪").unwrap();
        app.press("停止跟踪").unwrap();
        app.wait_for("已停止跟踪，未请求撤销或恢复。请在 Mac 核对当前状态。")
            .unwrap();
        app.fast_forward(Duration::from_secs(10)).unwrap();
        assert_eq!(transport.requests().len(), 4);
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "active"
        );
        app.press(&label).unwrap();
        app.wait_for("停止跟踪").unwrap();
        background_and_return(&mut app);
        app.fast_forward(Duration::from_secs(15)).unwrap();
        assert!(!app.shows("停止跟踪"));
        assert_eq!(transport.requests().len(), 5);
        app.press(&label).unwrap();
        app.wait_for("停止跟踪").unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("撤销现有授权").unwrap();
        assert!(!app.shows(&label) && !app.shows("停止跟踪"));
        app.press("撤销现有授权").unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已撤销 · 核对码 {code}。请刷新查看状态"
        ))
        .unwrap();
        app.fast_forward(Duration::from_secs(120)).unwrap();
        assert!(!app.shows(&label));
        assert_eq!(transport.requests().len(), 8);
        let lock = server.lock().unwrap();
        assert_eq!(lock.1.iter().filter(|nonce| *nonce == id).count(), 2);
        assert_eq!(lock.0.snapshot()["grants"][0]["state"], "revoked");
        std::fs::remove_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn recovery_tracking_drops_a_late_receipt_on_timeout_refresh_or_background() -> Result<()> {
        for end in ["timeout", "refresh", "background"] {
            let dir = std::env::temp_dir().join(random());
            let (mut app, transport, server, entry) =
                tracking_screen(&dir, Duration::ZERO, Duration::from_secs(14))?;
            let label = format!("跟踪网络恢复 · {}", entry.scope.check_code());
            app.press("刷新申请").unwrap();
            app.wait_for("允许一次 · 60 秒内开始").unwrap();
            app.press("允许一次 · 60 秒内开始").unwrap();
            app.wait_for(&label).unwrap();
            app.press(&label).unwrap();
            app.wait_for(&format!(
                "正在查询网络恢复 · 前台最多 2 分钟\n{} · network.vpn\n申请 {}",
                entry.scope.check_code(),
                entry.scope.id
            ))
            .unwrap();
            assert_eq!(transport.requests().len(), 3);
            match end {
                "timeout" => {
                    app.fast_forward(Duration::from_secs(10)).unwrap();
                    app.wait_for(
                        "网络恢复查询超时，已停止跟踪。请在最近决定中核实原申请，记录失效时在 Mac 检查。勿重复审批。",
                    )
                    .unwrap();
                }
                "background" => background_and_return(&mut app),
                _ => (),
            }
            app.press("刷新申请").unwrap();
            app.wait_for("撤销现有授权").unwrap();
            app.fast_forward(Duration::from_secs(20)).unwrap();
            assert_eq!(transport.requests().len(), 4);
            assert!(app.shows("撤销现有授权") && app.shows("已验证 Mac · 可处理的申请 1"));
            assert!(!app.shows("停止跟踪") && !app.shows(&label));
            assert_eq!(
                server.lock().unwrap().0.snapshot()["grants"][0]["state"],
                "active"
            );
            std::fs::remove_dir(&dir)?;
        }
        Ok(())
    }

    #[test]
    fn recovery_tracking_honors_read_limit_and_stops_on_revoked_pairing() -> Result<()> {
        let dir = std::env::temp_dir().join(random());
        let (mut app, transport, server, entry) =
            tracking_screen(&dir, Duration::ZERO, Duration::ZERO)?;
        let label = format!("跟踪网络恢复 · {}", entry.scope.check_code());
        app.press("刷新申请").unwrap();
        app.wait_for("同一目标 · 5 分钟内最多 3 轮").unwrap();
        app.press("同一目标 · 5 分钟内最多 3 轮").unwrap();
        app.wait_for(&label).unwrap();
        let before = server.lock().unwrap().0.snapshot();
        app.press(&label).unwrap();
        app.wait_for("停止跟踪").unwrap();
        for _ in 1..24 {
            app.fast_forward(Duration::from_secs(5)).unwrap();
        }
        app.wait_for("跟踪结束，尚未确认任务结束。请在最近决定中核实原申请或在 Mac 检查。")
            .unwrap();
        app.fast_forward(Duration::from_secs(15)).unwrap();
        assert_eq!(transport.requests().len(), 26);
        assert_eq!(server.lock().unwrap().0.snapshot(), before);
        app.press(&label).unwrap();
        app.wait_for("停止跟踪").unwrap();
        {
            let mut lock = server.lock().unwrap();
            let phone = lock.0.phone_id().to_owned();
            lock.0.revoke_phone(&phone, |_| Ok(()))?;
        }
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for("无法核实网络恢复，已停止跟踪。请在 Mac 核对，勿重复审批。")
            .unwrap();
        app.fast_forward(Duration::from_secs(120)).unwrap();
        assert_eq!(transport.requests().len(), 28);
        assert!(!app.shows("停止跟踪"));
        std::fs::remove_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn encrypted_screen_confirms_simulated_recovery_after_lost_reply_and_disconnect() -> Result<()>
    {
        let dir = std::env::temp_dir().join(random());
        std::fs::create_dir(&dir)?;
        let network =
            devkey::network::Controller::recover(&dir, Box::<devkey::network::Preview>::default())?
                .configure(vec![Network::Vpn { uuid: random() }])?;
        let (mut app, transport, server) = configured_screen(
            Duration::from_secs(50),
            nsh_engine::Root::of::<WaitingApp>(),
            Some(network),
        )?;
        let session = random();
        let proposal = server.lock().unwrap().0.local(
            &session,
            "mac_request_network",
            json!({"operation":"network.vpn","reason":"controlled VPN test"}),
            now(),
        )?;
        let code = proposal["checkCode"].as_str().unwrap();
        let id = proposal["scope"]["id"].as_str().unwrap();
        let label = format!("核实上次决定 · {code}");
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("处理中…").unwrap();
        app.fast_forward(Duration::from_secs(46)).unwrap();
        app.wait_for(&label).unwrap();
        assert_eq!(transport.requests().len(), 2);
        let proof = |state: &str, note: &str| {
            format!(
                "Mac 已收到「允许一次」 · 核对码 {code}\n申请 {id}\n授权状态 · {state}\n执行结果请在 Mac 核实。\n预览模拟 · 第 1 次启用尝试\n{note}"
            )
        };
        let active = server.lock().unwrap().0.local(
            &session,
            "mac_perform",
            json!({"id":id,"callId":"cycle"}),
            now(),
        )?;
        assert_eq!(active["state"], "applied");
        app.press(&label).unwrap();
        app.wait_for(&proof("网络测试中", "尚未记录恢复，请在 Mac 核查。"))
            .unwrap();
        assert!(dir.join("pending-network.json").exists());
        server.lock().unwrap().0.finish(&session);
        assert!(!dir.join("pending-network.json").exists());
        app.press(&label).unwrap();
        app.wait_for(&proof(
            "会话任务已结束",
            "当时已核实恢复。当前连接请在 Mac 核查。",
        ))
        .unwrap();
        assert_eq!(transport.requests().len(), 4);
        app.press("最近决定 · 1").unwrap();
        let check = format!("只读复查网络设置 · {code} · network.vpn\n申请 {id}");
        app.wait_for(&check).unwrap();
        app.press(&check).unwrap();
        app.wait_for(&proof("会话任务已结束","当时已核实恢复。当前连接请在 Mac 核查。\n本次复查 · 模拟目标符合初始状态。未检查系统网络。")).unwrap();
        assert_eq!(transport.requests().len(), 5);
        let lock = server.lock().unwrap();
        assert_eq!(lock.0.snapshot()["grants"], json!([]));
        assert_ne!(lock.1[3], lock.1[4]);
        assert_eq!(lock.1[3].split(':').nth(2), lock.1[4].split(':').nth(2));
        assert_ne!(lock.1[2], lock.1[3]);
        assert_eq!(lock.1[2].split(':').nth(2), lock.1[3].split(':').nth(2));
        std::fs::remove_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn lost_confirmation_does_not_repeat_or_block_the_next_read() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::from_secs(50))?;
        let proposal = server.lock().unwrap().0.local(
            &random(),
            "mac_request",
            json!({"reason":"test timeout"}),
            now(),
        )?;
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("处理中…").unwrap();
        app.fast_forward(Duration::from_secs(46)).unwrap();
        let code = proposal["checkCode"].as_str().unwrap();
        app.wait_for(&format!(
            "未确认结果 · 核对码 {code}。请核实上次决定，勿重复提交。"
        ))
        .unwrap();
        assert_eq!(network.requests().len(), 2);
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "active"
        );
        let label = format!("核实上次决定 · {code}");
        let id = proposal["scope"]["id"].as_str().unwrap();
        let session = proposal["scope"]["session"].as_str().unwrap();
        let proof = |state: &str| {
            format!(
                "Mac 已收到「允许一次」 · 核对码 {code}\n申请 {id}\n授权状态 · {state}\n预览模拟 · 本申请暂无重启尝试记录。"
            )
        };
        app.press(&label).unwrap();
        app.wait_for(&proof("已批准")).unwrap();
        assert!(!app.shows("撤销现有授权"));
        app.fast_forward(Duration::from_secs(10)).unwrap();
        assert!(app.shows(&proof("已批准")));
        assert_eq!(network.requests().len(), 3);
        app.press("刷新申请").unwrap();
        app.wait_for("撤销现有授权").unwrap();
        server.lock().unwrap().0.finish(session);
        app.press(&label).unwrap();
        app.wait_for(&proof("会话任务已结束")).unwrap();
        let lock = server.lock().unwrap();
        assert_eq!(lock.0.snapshot()["grants"], json!([]));
        assert_eq!(lock.1.len(), 5);
        assert_ne!(lock.1[2], lock.1[4]);
        assert_eq!(lock.1[2].split(':').nth(2), lock.1[4].split(':').nth(2));
        drop(lock);
        app.press("连接设置").unwrap();
        app.wait_for("选择连接 · 1/8").unwrap();
        app.press("收起").unwrap();
        app.wait_for("刷新申请").unwrap();
        assert!(!app.shows(&label));
        assert_eq!(network.requests().len(), 5);
        Ok(())
    }

    #[test]
    fn encrypted_restart_receipt_after_finish_counts_one_replayed_step() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let session = random();
        let grant = server.lock().unwrap().0.local(
            &session,
            "mac_request",
            json!({"reason":"build smoke test"}),
            now(),
        )?;
        let id = grant["scope"]["id"].as_str().unwrap();
        let code = grant["checkCode"].as_str().unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        let label = format!("核实上次决定 · {code}");
        app.wait_for(&label).unwrap();
        {
            let mut state = server.lock().unwrap();
            let args = json!({"id":id,"callId":"build-step"});
            for _ in 0..2 {
                let result = state
                    .0
                    .local(&session, "mac_perform", args.clone(), now())?;
                assert_eq!(result["ok"], true);
            }
            state.0.finish(&session);
        }
        app.press(&label).unwrap();
        app.wait_for(&format!("Mac 已收到「允许一次」 · 核对码 {code}\n申请 {id}\n授权状态 · 次数已用完\n预览模拟 · 重启尝试 1 次，返回成功 1 次。\n重启结果审计已记录。")).unwrap();
        assert_eq!(network.requests().len(), 3);
        assert!(!app.shows("允许一次 · 60 秒内开始") && !app.shows("撤销现有授权"));
        assert_eq!(server.lock().unwrap().0.snapshot()["grants"], json!([]));
        Ok(())
    }

    #[test]
    fn verify_denial_after_the_session_has_ended() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let session = random();
        let grant = server.lock().unwrap().0.local(
            &session,
            "mac_request",
            json!({"reason":"deny only"}),
            now(),
        )?;
        let code = grant["checkCode"].as_str().unwrap();
        let id = grant["scope"]["id"].as_str().unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("拒绝").unwrap();
        app.press("拒绝").unwrap();
        let label = format!("核实上次决定 · {code}");
        app.wait_for(&format!(
            "Mac 已确认 · 已拒绝 · 核对码 {code}。请刷新查看状态"
        ))
        .unwrap();
        server.lock().unwrap().0.finish(&session);
        app.press("刷新申请").unwrap();
        app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
        app.press(&label).unwrap();
        app.wait_for(&format!("Mac 已收到「拒绝」 · 核对码 {code}\n申请 {id}\n授权状态 · 已拒绝\n预览模拟 · 本申请暂无重启尝试记录。")).unwrap();
        assert_eq!(network.requests().len(), 4);
        assert!(!app.shows("拒绝") && !app.shows("允许一次 · 60 秒内开始"));
        let mut lock = server.lock().unwrap();
        let phone = lock.0.phone_id().to_owned();
        lock.0.revoke_phone(&phone, |_| Ok(()))?;
        drop(lock);
        app.press(&label).unwrap();
        app.wait_for(
            "未能核实上次决定。记录可能已过期、服务重启或连接中断。请在 Mac 核实，勿重复提交。",
        )
        .unwrap();
        assert_eq!(network.requests().len(), 5);
        Ok(())
    }

    #[test]
    fn history_separates_approval_and_revocation_for_the_same_network_task() -> Result<()> {
        let dir = std::env::temp_dir().join(random());
        std::fs::create_dir(&dir)?;
        let controller =
            devkey::network::Controller::recover(&dir, Box::<devkey::network::Preview>::default())?
                .configure(vec![Network::Vpn { uuid: random() }])?;
        let (mut app, transport, server) = configured_screen(
            Duration::ZERO,
            nsh_engine::Root::of::<WaitingApp>(),
            Some(controller),
        )?;
        let session = random();
        let proposal = server.lock().unwrap().0.local(
            &session,
            "mac_request_network",
            json!({"operation":"network.vpn","reason":"test network"}),
            now(),
        )?;
        let code = proposal["checkCode"].as_str().unwrap();
        let id = proposal["scope"]["id"].as_str().unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已批准 · 核对码 {code}。请刷新查看状态"
        ))
        .unwrap();
        let active = server.lock().unwrap().0.local(
            &session,
            "mac_perform",
            json!({"id":id,"callId":"cycle"}),
            now(),
        )?;
        assert_eq!(active["state"], "applied");
        app.press("刷新申请").unwrap();
        app.wait_for("撤销现有授权").unwrap();
        app.press("撤销现有授权").unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已撤销 · 核对码 {code}。请刷新查看状态"
        ))
        .unwrap();
        assert!(!dir.join("pending-network.json").exists());
        server.lock().unwrap().0.finish(&session);

        let item = |action: &str| format!("核实 · {code} · {action}\nnetwork.vpn\n申请 {id}");
        let proof = |action: &str| {
            format!(
                "Mac 已收到「{action}」 · 核对码 {code}\n申请 {id}\n授权状态 · 已撤销\n执行结果请在 Mac 核实。\n预览模拟 · 第 1 次启用尝试\n当时已核实恢复。当前连接请在 Mac 核查。"
            )
        };
        app.press("最近决定 · 2").unwrap();
        app.wait_for(&item("允许一次")).unwrap();
        app.wait_for(&item("撤销")).unwrap();
        assert_eq!(transport.requests().len(), 4);
        app.press(&item("允许一次")).unwrap();
        app.wait_for(&proof("允许一次")).unwrap();
        let shortcut = format!("核实上次决定 · {code}");
        app.press(&shortcut).unwrap();
        app.wait_for(&proof("撤销")).unwrap();
        app.press("最近决定 · 2").unwrap();
        app.wait_for("清空本机查询入口").unwrap();
        app.press("清空本机查询入口").unwrap();
        app.wait_for("已清空本机查询入口。Mac 上的权限和记录未改变。")
            .unwrap();
        assert!(!app.shows(&shortcut) && !app.shows("最近决定 · 2"));
        assert_eq!(transport.requests().len(), 6);
        let lock = server.lock().unwrap();
        assert_eq!(lock.1[1], id);
        assert_eq!(lock.1[3], id);
        assert_ne!(lock.1[4].split(':').nth(2), lock.1[5].split(':').nth(2));
        std::fs::remove_dir(&dir)?;
        Ok(())
    }

    #[test]
    fn history_recovers_an_earlier_ambiguous_decision_after_a_newer_denial() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::from_secs(50))?;
        let session = random();
        let first = server.lock().unwrap().0.local(
            &session,
            "mac_request",
            json!({"reason":"first build"}),
            now(),
        )?;
        let code = first["checkCode"].as_str().unwrap();
        let id = first["scope"]["id"].as_str().unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("处理中…").unwrap();
        app.fast_forward(Duration::from_secs(46)).unwrap();
        app.wait_for(&format!("核实上次决定 · {code}")).unwrap();
        server.lock().unwrap().0.finish(&session);
        let second = server.lock().unwrap().0.local(
            &random(),
            "mac_request",
            json!({"reason":"another build"}),
            now(),
        )?;
        let latest = format!("核实上次决定 · {}", second["checkCode"].as_str().unwrap());
        app.press("刷新申请").unwrap();
        app.wait_for("拒绝").unwrap();
        app.press("拒绝").unwrap();
        app.wait_for(&latest).unwrap();
        app.press("最近决定 · 2").unwrap();
        let earlier = format!("核实 · {code} · 允许一次\nservice.restart\n申请 {id}");
        app.wait_for(&earlier).unwrap();
        assert_eq!(network.requests().len(), 4);
        app.press(&earlier).unwrap();
        app.wait_for(&format!(
            "Mac 已收到「允许一次」 · 核对码 {code}\n申请 {id}\n授权状态 · 会话任务已结束\n预览模拟 · 本申请暂无重启尝试记录。"
        )).unwrap();
        app.fast_forward(Duration::from_secs(10)).unwrap();
        assert!(app.shows(&latest));
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "denied"
        );
        app.press("连接设置").unwrap();
        app.wait_for("选择连接 · 1/8").unwrap();
        app.press("收起").unwrap();
        app.wait_for("刷新申请").unwrap();
        assert!(!app.shows("最近决定 · 2") && !app.shows(&latest));
        assert_eq!(network.requests().len(), 5);
        Ok(())
    }

    #[component]
    fn CancelOnce() -> impl IntoElement {
        CANCEL_ONCE.set(true);
        ENABLED.set(true);
        screen(Book::load())
    }

    #[test]
    fn history_never_substitutes_an_old_receipt_after_cancelled_signing() -> Result<()> {
        let (mut app, network, server) =
            simulated_screen(Duration::ZERO, nsh_engine::Root::of::<CancelOnce>())?;
        let session = random();
        let request = |s: &str| {
            server
                .lock()
                .unwrap()
                .0
                .local(s, "mac_request", json!({"reason":"approval"}), now())
        };
        let grant = request(&session)?;
        let code = grant["checkCode"].as_str().unwrap();
        let id = grant["scope"]["id"].as_str().unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("拒绝").unwrap();
        app.press("拒绝").unwrap();
        let shortcut = format!("核实上次决定 · {code}");
        app.wait_for(&shortcut).unwrap();
        server.lock().unwrap().0.finish(&session);
        request(&random())?;
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("未发送决定。请核对申请有效期和生物识别结果。")
            .unwrap();
        assert!(!app.shows(&shortcut));
        app.press("最近决定 · 1").unwrap();
        app.wait_for(&format!("核实 · {code} · 拒绝\nservice.restart\n申请 {id}"))
            .unwrap();
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "waiting"
        );
        assert_eq!(network.requests().len(), 3);
        Ok(())
    }

    #[test]
    fn history_expires_and_browsing_clears_pending_controls() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let session = random();
        let request = |s: &str| {
            server.lock().unwrap().0.local(
                s,
                "mac_request",
                json!({"reason":"another build"}),
                now(),
            )
        };
        let grant = request(&session)?;
        let code = grant["checkCode"].as_str().unwrap();
        app.press("刷新申请").unwrap();
        app.wait_for("拒绝").unwrap();
        app.press("拒绝").unwrap();
        let shortcut = format!("核实上次决定 · {code}");
        app.wait_for(&shortcut).unwrap();
        server.lock().unwrap().0.finish(&session);
        request(&random())?;
        app.press("刷新申请").unwrap();
        app.wait_for("拒绝").unwrap();
        app.press("最近决定 · 1").unwrap();
        app.wait_for("收起最近决定").unwrap();
        assert!(!app.shows("拒绝") && !app.shows("允许一次 · 60 秒内开始"));
        app.fast_forward(Duration::from_secs(605)).unwrap();
        app.wait_for("本机查询入口已过期，请在 Mac 核实。").unwrap();
        assert!(!app.shows(&shortcut) && !app.shows("最近决定 · 1"));
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "waiting"
        );
        assert_eq!(network.requests().len(), 3);
        Ok(())
    }

    fn foreground_request(server: &Server) -> Result<Entry> {
        let proposal = server.lock().unwrap().0.local(
            &random(),
            "mac_request",
            json!({"reason":"review build"}),
            now(),
        )?;
        Ok(serde_json::from_value(proposal)?)
    }

    fn background_and_return(app: &mut Headless) {
        use nsh_core::platform::Lifecycle;
        app.set_environment("leave", |env| env.lifecycle = Lifecycle::Background)
            .unwrap();
        app.set_environment("return", |env| env.lifecycle = Lifecycle::Active)
            .unwrap();
    }

    #[test]
    fn foreground_expiry_requires_reselection_even_for_one_remaining_request() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let active = foreground_request(&server)?;
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("最近决定 · 1").unwrap();
        let pending = foreground_request(&server)?;
        let label = |e: &Entry, state: &str| {
            format!(
                "{} · {state}\nDemo · service.restart\n申请 {}",
                e.scope.check_code(),
                e.scope.id
            )
        };
        app.press("刷新申请").unwrap();
        app.wait_for("选择要核对的申请").unwrap();
        app.press(&label(&pending, "等待审批")).unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        // Advance only the phone clock. Existing grants use their own
        // Mac-side lifetime, independent of the original review deadline.
        app.fast_forward(Duration::from_secs(121)).unwrap();
        app.wait_for("选择要核对的申请").unwrap();
        assert!(!app.shows("拒绝") && !app.shows("撤销现有授权"));
        assert!(!app.shows(&label(&pending, "等待审批")));
        app.press(&label(&active, "已批准")).unwrap();
        app.wait_for("撤销现有授权").unwrap();
        assert_eq!(network.requests().len(), 3);
        Ok(())
    }

    #[test]
    fn foreground_background_clears_controls_until_explicit_refresh() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::ZERO)?;
        let e = foreground_request(&server)?;
        app.press("刷新申请").unwrap();
        app.wait_for("拒绝").unwrap();
        background_and_return(&mut app);
        app.wait_for("已离开前台，请重新刷新申请并核对").unwrap();
        assert!(!app.shows("拒绝") && !app.shows(&describe(&e)));
        assert_eq!(network.requests().len(), 1);
        app.press("刷新申请").unwrap();
        app.wait_for(&describe(&e)).unwrap();
        assert_eq!(network.requests().len(), 2);
        Ok(())
    }

    #[test]
    fn foreground_cancelled_refresh_cannot_replace_a_newer_inbox() -> Result<()> {
        let (mut app, network, server) = configured_screen_with_delay(
            Duration::ZERO,
            nsh_engine::Root::of::<WaitingApp>(),
            None,
            (1, Duration::from_secs(12)),
        )?;
        let old = foreground_request(&server)?;
        app.press("刷新申请").unwrap();
        app.wait_for("处理中…").unwrap();
        assert_eq!(network.requests().len(), 1);
        background_and_return(&mut app);
        app.wait_for("已离开前台，请重新刷新申请并核对").unwrap();
        server.lock().unwrap().0.finish(&old.scope.session);
        let fresh = foreground_request(&server)?;
        app.press("刷新申请").unwrap();
        app.wait_for(&describe(&fresh)).unwrap();
        app.fast_forward(Duration::from_secs(46)).unwrap();
        assert!(app.shows(&describe(&fresh)) && !app.shows(&describe(&old)));
        assert_eq!(network.requests().len(), 2);
        Ok(())
    }

    #[component]
    fn SlowSignature() -> impl IntoElement {
        DELAY_SIGNATURE.set(true);
        ENABLED.set(true);
        screen(Book::load())
    }

    #[test]
    fn foreground_expiry_during_signing_discards_signature_before_transport() -> Result<()> {
        let (mut app, network, server) =
            simulated_screen(Duration::ZERO, nsh_engine::Root::of::<SlowSignature>())?;
        foreground_request(&server)?;
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("未发送决定。请核对申请有效期和生物识别结果。")
            .unwrap();
        assert!(!app.shows("最近决定 · 1"));
        assert_eq!(network.requests().len(), 1);
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "waiting"
        );
        Ok(())
    }

    #[test]
    fn foreground_background_keeps_sent_decision_and_revocation_available() -> Result<()> {
        let (mut app, network, server) = paired_screen(Duration::from_secs(8))?;
        let e = foreground_request(&server)?;
        let code = e.scope.check_code();
        app.press("刷新申请").unwrap();
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        app.press("允许一次 · 60 秒内开始").unwrap();
        app.wait_for("处理中…").unwrap();
        background_and_return(&mut app);
        app.fast_forward(Duration::from_secs(9)).unwrap();
        app.wait_for(&format!(
            "Mac 已确认 · 已批准 · 核对码 {code}。请刷新查看状态"
        ))
        .unwrap();
        assert_eq!(network.requests().len(), 2);
        app.press("刷新申请").unwrap();
        app.wait_for("撤销现有授权").unwrap();
        app.fast_forward(Duration::from_secs(121)).unwrap();
        assert!(app.shows("撤销现有授权"));
        background_and_return(&mut app);
        assert!(!app.shows("撤销现有授权"));
        app.press(&format!("核实上次决定 · {code}")).unwrap();
        app.wait_for(&format!("Mac 已收到「允许一次」 · 核对码 {code}\n申请 {}\n授权状态 · 已批准\n预览模拟 · 本申请暂无重启尝试记录。", e.scope.id)).unwrap();
        assert_eq!(network.requests().len(), 4);
        Ok(())
    }

    #[test]
    fn foreground_wait_reads_authenticated_inbox_and_leaves_grant_pending() -> Result<()> {
        let (mut app, network, server) = refresh_screen(nsh_engine::Root::of::<WaitingApp>())?;
        assert!(network.requests().is_empty());
        app.press("等待申请 · 前台最多 2 分钟").unwrap();
        app.wait_for("停止等待").unwrap();
        assert_eq!(network.requests().len(), 1);
        server.lock().unwrap().0.local(
            &random(),
            "mac_request",
            json!({"reason":"test read"}),
            now(),
        )?;
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for("已验证 Mac · 可处理的申请 1").unwrap();
        assert!(!app.shows("本次刷新码 · 0123-4567-89AB"));
        app.wait_for("允许一次 · 60 秒内开始").unwrap();
        assert!(!app.shows("停止等待") && !app.shows("等待申请 · 前台最多 2 分钟"));
        app.fast_forward(Duration::from_secs(130)).unwrap();
        app.wait_for("已移除过期或时间异常的申请 · 剩余 0。请核对设备时间或刷新")
            .unwrap();
        assert!(!app.shows("拒绝") && !app.shows("允许一次 · 60 秒内开始"));
        assert_eq!(network.requests().len(), 2);
        let lock = server.lock().unwrap();
        assert_ne!(lock.1[0], lock.1[1]);
        assert_eq!(lock.0.snapshot()["grants"][0]["state"], "waiting");
        Ok(())
    }
}

#[test]
fn phone_approves_limited_vpn_rounds_and_revokes_between_them() -> Result<()> {
    use devkey::network::{Controller, Preview as Simulated};
    let key = |d: bool| SigningKey::from_slice(&[if d { 2 } else { 1 }; 32]).unwrap();
    let sign = |d: bool, data: &[u8]| {
        let sig: Signature = key(d).sign(data);
        Ok(sig.to_der().as_bytes().to_vec())
    };
    let public = |d| B64.encode(key(d).verifying_key().to_encoded_point(false).as_bytes());
    let mac = random();
    let dir = std::env::temp_dir().join(random());
    std::fs::create_dir(&dir)?;
    let network = Controller::recover(&dir, Box::<Simulated>::default())?
        .configure(vec![Network::Vpn { uuid: random() }])?;
    let mut m = Manager::new(
        Config {
            mac: mac.clone(),
            uid: 501,
            project: "Test".into(),
            service: "preview".into(),
            reader: public(false),
            approver: public(true),
        },
        Preview,
        false,
    )?
    .with_network(network);
    let session = random();
    let t = now();
    let grant = m.local(
        &session,
        "mac_request_network",
        json!({"operation":"network.vpn","reason":"controlled VPN cycles"}),
        t,
    )?;
    let refresh = |m: &mut Manager<Preview>| -> Result<Inbox> {
        Ok(serde_json::from_value(
            m.phone(request(&mac, None, "inbox", t, sign)?, t)?,
        )?)
    };
    let initial = refresh(&mut m)?;
    let entry = &initial.grants[0];
    assert!(describe(entry).contains("共用 5 分钟"));
    let packet = request(&mac, Some(entry), devkey_protocol::NETWORK_ROUNDS, t, sign)?;
    let pair = format!("{mac}.{}", wire::Identity::generate()?.public());
    let book = Book::default().verified("preview.example.org", &pair, &initial)?;
    let site = book.selected("preview.example.org", &pair).unwrap();
    let prior = confirmation::Last::sent(site.clone(), entry, &packet)?;
    let digest = receipt::digest(&packet);
    assert_eq!(m.phone(packet, t)?["state"], "active");
    let args = |call| json!({"id":grant["scope"]["id"],"callId":call});
    let verify = |m: &mut Manager<Preview>| -> Result<String> {
        let id = format!("{t}:{}:{digest}", random());
        let signature = B64.encode(sign(false, receipt::network_message(&mac, &id).as_bytes())?);
        let reply = m.phone(
            Phone {
                id,
                signature,
                action: receipt::NETWORK_QUERY.into(),
            },
            t,
        )?;
        prior.describe(&reply.to_string())
    };
    assert!(verify(&mut m)?.contains("没有启用尝试记录"));
    for (index, n) in ["one", "two"].into_iter().enumerate() {
        assert_eq!(
            m.local(&session, "mac_perform", args(n), t)?["state"],
            "applied"
        );
        let note = verify(&mut m)?;
        assert!(note.contains("网络测试中") && note.contains("最多 3 轮"));
        assert!(
            note.contains(&format!("预览模拟 · 第 {} 次启用尝试", index + 1))
                && note.contains("尚未记录恢复")
        );
        assert_eq!(
            m.local(&session, "mac_restore_network", args(n), t)?["state"],
            "active"
        );
        assert!(verify(&mut m)?.contains("当时已核实恢复"));
    }
    let active = refresh(&mut m)?;
    let entry = &active.grants[0];
    assert!(entry.offers("revoke") && !entry.offers(devkey_protocol::NETWORK_ROUNDS));
    assert!(describe(entry).contains("还可启用 1 次"));
    m.phone(request(&mac, Some(entry), "revoke", t, sign)?, t)?;
    let revoked = verify(&mut m)?;
    assert!(
        revoked.contains("已撤销")
            && revoked.contains("第 2 次启用尝试")
            && revoked.contains("当时已核实恢复")
    );
    assert!(m.local(&session, "mac_perform", args("third"), t).is_err());
    std::fs::remove_dir(&dir)?;
    Ok(())
}

#[test]
fn cloud_catalog_phone_signs_only_the_reviewed_gateway_and_deadline() -> Result<()> {
    let mac = random();
    let at = now();
    let key = SigningKey::from_slice(&[18; 32])?;
    let sign = |decision: bool, input: &[u8]| {
        assert!(decision);
        let sig: Signature = key.sign(input);
        Ok(sig.to_der().as_bytes().to_vec())
    };
    let mut e = Entry {
        reported_code: None,
        network_rounds: false,
        network_receipt: false,
        network_baseline: false,
        restart_receipt: false,
        reason_revision: 0,
        scope: Scope {
            mac: mac.clone(),
            id: random(),
            session: random(),
            project: "PrivateProject".into(),
            uid: 501,
            operation: catalog::OPERATION.into(),
            resource: catalog::cloud_resource(
                "demo",
                catalog::Provider::Openai,
                "catalog.example.com",
            )
            .unwrap(),
            reason: "private application reason".into(),
            details: None,
            deadline: at + 60,
        },
        state: "waiting".into(),
        remaining: 0,
    };
    assert!(e.matches_scope(&mac));
    let label = describe(&e);
    for text in ["允许", "钥匙串"] {
        assert!(!label.contains(text));
    }
    for text in [
        "云端读取一次",
        "https://catalog.example.com/v1/phone-models",
        "GET https://api.openai.com/v1/models",
        "环境 demo",
        "60 秒",
        "签名",
    ] {
        assert!(label.contains(text))
    }
    for action in ["issue", "renewable", "once", "session", "revoke"] {
        assert!(request(&mac, Some(&e), action, at, sign).is_err());
    }
    let packet = request(&mac, Some(&e), catalog::ACTION, at, sign)?;
    let proof = catalog::Claim::from_scope(&e.scope).unwrap();
    let msg = proof.message(&e.scope.resource);
    assert!(msg.starts_with("devkey.edge.models.v1\n"));
    assert_eq!(msg, e.scope.message(catalog::ACTION));
    for v in [
        &e.scope.mac,
        &e.scope.session,
        &e.scope.reason,
        &e.scope.project,
    ] {
        assert!(!msg.contains(v))
    }
    use p256::ecdsa::signature::Verifier;
    let sig = Signature::from_der(&B64.decode(packet.signature)?)?;
    key.verifying_key().verify(msg.as_bytes(), &sig)?;
    let original = e.scope.clone();
    for field in 0..6 {
        e.scope = original.clone();
        match field {
            0 => e.scope.resource = catalog::Provider::Openai.resource("demo"),
            1 => {
                e.scope.resource = e
                    .scope
                    .resource
                    .replace("catalog.example.com", "other.example.com")
            }
            2 => e.scope.reason.push('x'),
            3 => e.scope.uid += 1,
            4 => e.scope.session = random(),
            _ => e.scope.deadline += 1,
        }
        assert!(
            key.verifying_key()
                .verify(e.scope.message(catalog::ACTION).as_bytes(), &sig)
                .is_err()
        );
    }
    assert!(request(&mac, Some(&e), catalog::ACTION, at, sign).is_err());
    e.scope = original;
    assert!(request(&mac, Some(&e), catalog::ACTION, at + 60, sign).is_err());
    for bad in [
        "https://catalog.example.com",
        "catalog.example.com:443",
        "catalog.example.com/",
        "catalog.example.com?key=x",
        "catalog.example.com@other.example.com",
    ] {
        assert!(catalog::cloud_resource("demo", catalog::Provider::Openai, bad).is_none());
    }
    Ok(())
}

// Optional offline interop step for a freshly unpacked, trusted gateway package.
// Only generated test identities and synthetic requests enter the child process.
#[test]
fn phone_catalog_mac_approval_and_optional_worker() -> Result<()> {
    paired_lookup(false)?;
    paired_lookup(true)
}
fn paired_lookup(apple: bool) -> Result<()> {
    let mac = random();
    let sign_key = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let reader_key = SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
    let sign = |decide: bool, input: &[u8]| {
        let signature: Signature = if decide { &sign_key } else { &reader_key }.sign(input);
        Ok(signature.to_der().as_bytes().to_vec())
    };
    let config = Config {
        mac: mac.clone(),
        project: "TestProject".into(),
        uid: 501,
        service: "preview".into(),
        reader: B64.encode(
            reader_key
                .verifying_key()
                .to_encoded_point(false)
                .as_bytes(),
        ),
        approver: B64.encode(sign_key.verifying_key().to_encoded_point(false).as_bytes()),
    };
    let (policy, tool, args, action) = if apple {
        (
            json!({"allowExternalRead":true,"environment":"demo","providers":[],"phoneGateway":"asc.example.com","asc":{"appId":"1234567890","bundleId":"org.example.DevKey"}}),
            "asc_request",
            json!({"reason":"Synthetic test only"}),
            catalog::ASC_ACTION,
        )
    } else {
        (
            json!({"allowExternalRead":true,"environment":"demo","providers":["openai"],"phoneGateway":"catalog.example.com"}),
            "provider_request_models",
            json!({"provider":"openai","reason":"Synthetic test only"}),
            catalog::ACTION,
        )
    };
    let policy: devkey::catalog::Policy = serde_json::from_value(policy)?;
    let registration = policy.registration(&config)?;
    let mut manager = Manager::new(config, Preview, false)?.with_catalog(policy)?;
    let t = now();
    let proposal = manager.local(&random(), tool, args, t)?;
    let inbox: Inbox =
        serde_json::from_value(manager.phone(request(&mac, None, "inbox", t, sign)?, t)?)?;
    let e = &inbox.grants[0];
    assert_eq!(proposal["checkCode"], e.scope.check_code());
    if apple {
        let label = describe(e);
        for word in [
            "App Store Connect",
            "1234567890",
            "org.example.DevKey",
            "asc.example.com/v1/phone-asc",
            "demo",
            "60 秒",
        ] {
            assert!(label.contains(word));
        }
        assert_eq!(e.scope.deadline, t + 60);
        assert!(e.offers(PAUSE_ENVIRONMENT) && e.offers("deny"));
        for other in [catalog::ACTION, "once", "issue", "session"] {
            assert!(request(&mac, Some(e), other, t, sign).is_err());
        }
        assert!(request(&mac, Some(e), action, t + 60, sign).is_err());
        assert!(e.scope.message(action).starts_with("devkey.edge.asc.v1\n"));
        let mut bad = e.clone();
        bad.scope.resource = bad
            .scope
            .resource
            .replace("org.example.DevKey", "org.example.Other");
        bad.reported_code = None;
        assert!(
            manager
                .phone(request(&mac, Some(&bad), action, t, sign)?, t)
                .is_err()
        );
        bad.scope.resource.push_str("?debug");
        assert!(request(&mac, Some(&bad), action, t, sign).is_err());
    }
    let packet = request(&mac, Some(e), action, t, sign)?;
    let proof = catalog::Proof {
        claim: catalog::Claim::from_scope(&e.scope).unwrap(),
        signature: packet.signature.clone(),
    };
    let reply = manager.phone(packet, t)?;
    assert_eq!(reply["state"], "active");
    assert_eq!(registration["binding"], proof.claim.binding);
    if let Some(dir) = std::env::var_os("DEVKEY_EDGE_TEST_DIR") {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        assert!(std::path::Path::new(&dir).is_absolute());
        let mut child = Command::new("node")
            .args([
                if apple {
                    "check-asc-phone.cjs"
                } else {
                    "check-phone.cjs"
                },
                "--fixture",
            ])
            .current_dir(dir)
            .stdin(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(&serde_json::to_vec(
            &json!({"registration":registration,"proof":proof}),
        )?)?;
        assert!(child.wait()?.success());
    }
    Ok(())
}
