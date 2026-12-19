//! Exercise the same foreground reader for QR codes, pasted links and manual
//! refresh. Only the test preview knows a signing key or a simulated network.
use super::*;
const FIND: &str = "刷新并查找申请";
const URL: &str = "POST https://watch.example.org/devkey/v2";
const WAIT: &str = "等待申请 · 前台最多 2 分钟";

fn lookup(app: &mut Headless, row: &Entry) {
    app.send_url_scheme(ReviewLink::new(&row.scope, true).url());
    app.wait_for(FIND).unwrap();
    app.press(FIND).unwrap();
}

fn only_status(app: &mut Headless, note: &str, row: &Entry) {
    app.wait_for(note).unwrap();
    for control in [
        "选择要核对的申请",
        "允许一次 · 60 秒内开始",
        "拒绝",
        "撤销现有授权",
        FIND,
    ] {
        assert!(!app.shows(control));
    }
    // Only the two pre-existing decision history controls may retain their
    // check code. No snapshot text can reveal it or any other request field.
    let code = row.scope.check_code();
    let visible = app
        .screen()
        .texts()
        .into_iter()
        .filter(|v| {
            *v != format!("跟踪网络恢复 · {code}") && *v != format!("核实上次决定 · {code}")
        })
        .collect::<Vec<_>>()
        .join("\n");
    for secret in [
        &row.scope.reason,
        &row.scope.id,
        &row.scope.session,
        &row.scope.resource,
        &row.scope.check_code(),
    ] {
        assert!(!visible.contains(secret));
    }
}

// Exercise the Mac's actual deadline transition independently of the phone clock.
#[test]
fn expired_lookup_distinguishes_authority_expiry_from_local_clock_and_absence() -> Result<()> {
    let (_, _, server) = paired_screen(Duration::ZERO)?;
    let row = foreground_request(&server)?;
    let link = ReviewLink::new(&row.scope, true);
    let deadline = row.scope.deadline;
    let mut guard = server.lock().unwrap();
    let manager = &mut guard.0;
    let note = |rows: Vec<Entry>, at| inbox::find(rows, true, link.clone(), at).err();
    assert!(note(vec![row.clone()], deadline - 1).is_none());
    assert!(
        note(vec![row.clone()], deadline)
            .unwrap()
            .contains("无法确认有效期")
    );
    assert!(
        note(vec![row.clone(), row.clone()], deadline)
            .unwrap()
            .contains("没有唯一匹配")
    );
    manager.tick(deadline);
    let snapshot: Inbox = serde_json::from_value(manager.snapshot())?;
    assert!(!snapshot.stopped);
    assert_eq!(
        note(snapshot.grants, deadline - 1),
        Some("Mac 回复时此申请已过期。请回到原会话核对，勿重复执行。")
    );
    manager.finish(&row.scope.session);
    let after: Inbox = serde_json::from_value(manager.snapshot())?;
    assert!(
        note(after.grants, deadline)
            .unwrap()
            .contains("没有唯一匹配")
    );
    Ok(())
}

#[test]
fn approved_and_spent_links_are_read_only_and_never_claim_success() -> Result<()> {
    let (mut app, net, server) = paired_screen(Duration::ZERO)?;
    let row = foreground_request(&server)?;
    app.press("刷新申请").unwrap();
    app.wait_for("允许一次 · 60 秒内开始").unwrap();
    app.press("允许一次 · 60 秒内开始").unwrap();
    app.wait_for("最近决定 · 1").unwrap();
    let unrelated = foreground_request(&server)?;
    lookup(&mut app, &row);
    only_status(
        &mut app,
        "Mac 回复时此申请已批准。执行结果请另行核实。如需撤销，请刷新申请。",
        &unrelated,
    );
    server.lock().unwrap().0.local(
        &row.scope.session,
        "mac_perform",
        json!({"id":row.scope.id,"callId":"one"}),
        now(),
    )?;
    lookup(&mut app, &row);
    only_status(
        &mut app,
        "Mac 回复时此申请已无可用次数。请另行核实执行结果，勿重复执行。",
        &unrelated,
    );
    server.lock().unwrap().0.finish(&row.scope.session);
    lookup(&mut app, &row);
    only_status(
        &mut app,
        "当前连接没有唯一匹配的待审批申请。请核对 Mac、理由和有效期。",
        &unrelated,
    );
    assert_eq!(net.requests().len(), 5);
    let guard = server.lock().unwrap();
    assert_eq!(guard.1.iter().filter(|id| *id == &row.scope.id).count(), 1);
    assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
    Ok(())
}

#[test]
fn applied_then_revoked_link_does_not_restore_or_confirm_the_network() -> Result<()> {
    let dir = std::env::temp_dir().join(random());
    let (mut app, net, server, row) = tracking_screen(&dir, Duration::ZERO, Duration::ZERO)?;
    app.press("刷新申请").unwrap();
    app.wait_for("允许一次 · 60 秒内开始").unwrap();
    app.press("允许一次 · 60 秒内开始").unwrap();
    app.wait_for("最近决定 · 1").unwrap();
    server.lock().unwrap().0.local(
        &row.scope.session,
        "mac_perform",
        json!({"id":row.scope.id,"callId":"vpn"}),
        now(),
    )?;
    let code = row.scope.check_code();
    let existing = [
        format!("核实上次决定 · {code}"),
        format!("跟踪网络恢复 · {code}"),
    ];
    assert!(existing.iter().all(|label| app.shows(label)));
    let pending = dir.join("pending-network.json");
    assert!(pending.exists());
    lookup(&mut app, &row);
    only_status(
        &mut app,
        "Mac 回复时网络测试中。如需撤销，请刷新申请。恢复结果请另行核实。",
        &row,
    );
    assert!(pending.exists());
    server
        .lock()
        .unwrap()
        .0
        .revoke_task(&row.scope.id, &row.scope.check_code(), true, now())?;
    assert!(!pending.exists());
    lookup(&mut app, &row);
    only_status(
        &mut app,
        "Mac 回复时此申请已撤销。网络是否恢复请另行核实。",
        &row,
    );
    assert!(existing.iter().all(|label| app.shows(label)));
    assert_eq!(net.requests().len(), 4);
    assert_eq!(
        server
            .lock()
            .unwrap()
            .1
            .iter()
            .filter(|id| *id == &row.scope.id)
            .count(),
        1
    );
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn inbox_deadline_drops_late_lookup_and_never_retries() -> Result<()> {
    let (mut app, net, server) = configured_screen_with_delay(
        Duration::ZERO,
        nsh_engine::Root::of::<WaitingApp>(),
        None,
        (1, Duration::from_secs(13)),
    )?;
    let row = foreground_request(&server)?;
    lookup(&mut app, &row);
    app.fast_forward(Duration::from_secs(10)).unwrap();
    only_status(
        &mut app,
        "读取超时，申请状态未知。请确认 Mac 保持唤醒、手机桥和隧道运行正常，再刷新。",
        &row,
    );
    server
        .lock()
        .unwrap()
        .0
        .revoke_task(&row.scope.id, &row.scope.check_code(), true, now())?;
    lookup(&mut app, &row);
    app.fast_forward(Duration::from_secs(60)).unwrap();
    only_status(&mut app, "Mac 回复时此申请已撤销。", &row);
    assert_eq!(net.requests().len(), 2);
    assert!(server.lock().unwrap().1.iter().all(|id| id.contains(':')));
    Ok(())
}

#[test]
fn inbox_failures_never_advertise_empty_or_show_server_errors() -> Result<()> {
    for (kind, expected) in [
        (
            "reset",
            "无法连接手机桥，申请状态未知。请检查手机网络、域名和隧道后刷新。",
        ),
        (
            "http",
            "手机桥地址未返回可用回复，申请状态未知。请检查隧道、服务和配对状态。",
        ),
        (
            "bad",
            "未能验证 Mac 回复，申请状态未知。请核对配对信息和设备时间。",
        ),
    ] {
        let mut res = StubResponse::default();
        res.status = if kind == "http" { 503 } else { 200 };
        res.error = (kind == "reset").then(|| "PRIVATE".to_owned());
        res.body = b"PRIVATE".to_vec();
        let (mut app, net) = start_screen(
            nsh_engine::Root::of::<WaitingApp>(),
            [(URL.into(), res.into())],
        )?;
        app.press("刷新申请").unwrap();
        app.wait_for(expected).unwrap();
        assert!(!app.shows("已验证 Mac · 暂无可处理的申请"));
        assert!(!app.screen().texts().join("").contains("PRIVATE"));
        app.press(WAIT).unwrap();
        app.fast_forward(Duration::from_secs(120)).unwrap();
        assert_eq!(net.requests().len(), 2);
        assert!(!app.shows("停止等待") && !app.shows("拒绝"));
        assert!(!app.screen().texts().join("").contains("PRIVATE"));
    }
    Ok(())
}

#[test]
fn inbox_rejects_unknown_states_and_impossible_operation_counts() -> Result<()> {
    let (_, _, server) = paired_screen(Duration::ZERO)?;
    let row = foreground_request(&server)?;
    let mut snapshot: Inbox = serde_json::from_value(server.lock().unwrap().0.snapshot())?;
    let code = format!("{MAC}.{}", wire::Identity::load(&[7; 32])?.public());
    let check = |s: &Inbox| {
        Book::default()
            .check_reply("watch.example.org", &code, s)
            .is_ok()
    };
    assert!(check(&snapshot));
    for (state, n) in [
        ("unknown", 0),
        ("waiting", 1),
        ("applied", 0),
        ("active", 0),
        ("active", 11),
        ("denied", 1),
        ("verified", 0),
        ("failed", 0),
        ("expired", 1),
    ] {
        snapshot.grants[0].state = state.into();
        snapshot.grants[0].remaining = n;
        assert!(!check(&snapshot));
    }
    let mut reserved = row.clone();
    reserved.scope.operation = catalog::OPERATION.into();
    reserved.scope.resource = catalog::Provider::Openai.resource("demo");
    reserved.state = "active".into();
    assert!(inbox::consistent(&reserved));
    for state in ["verified", "failed"] {
        let mut verified = row.clone();
        verified.scope.operation = grant::OPERATION.into();
        verified.scope.resource =
            grant::verification("demo", "test", "gateway.example.org").unwrap();
        verified.state = state.into();
        assert!(inbox::consistent(&verified));
        verified.scope.resource = grant::resource("demo", "test", "gateway.example.org").unwrap();
        assert!(!inbox::consistent(&verified));
    }
    Ok(())
}
