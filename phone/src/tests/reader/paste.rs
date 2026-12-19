use super::*;

const OPEN: &str = "粘贴申请链接";
const INPUT: &str = "text:DevKey 申请查找链接";
const CHECK: &str = "检查链接格式";
const FIND: &str = "刷新并查找申请";
const INVALID: &str = "查找链接格式不符，请只粘贴完整原文。";

fn edit(app: &mut Headless, s: &str) {
    app.press(OPEN).unwrap();
    app.wait_for(CHECK).unwrap();
    assert!(!app.shows("刷新申请") && !app.shows("等待申请 · 前台最多 2 分钟"));
    app.type_text(INPUT, s).unwrap();
}

fn hint(row: &Entry) -> String {
    ReviewLink::new(&row.scope, true).url().into()
}

#[test]
fn pasted_codex_hint_only_reads_one_inbox_then_requires_selection() -> Result<()> {
    let (mut app, network, server) = paired_screen(Duration::ZERO)?;
    let other = foreground_request(&server)?;
    let row = foreground_request(&server)?;
    let reply = server.lock().unwrap().0.local(
        &row.scope.session,
        "get_status",
        json!({"reviewId":row.scope.id}),
        now(),
    )?;
    let link = reply["review"]["url"].as_str().unwrap();
    assert_eq!(link, hint(&row));
    edit(&mut app, link);
    // An unsolicited URL must not replace the draft or the confirmed hint.
    app.send_url_scheme(&hint(&other));
    app.press(CHECK).unwrap();
    app.wait_for(FIND).unwrap();
    app.send_url_scheme(&hint(&other));
    assert!(network.requests().is_empty() && !app.shows("拒绝"));
    assert!(!app.screen().texts().iter().any(|s| s.contains(link)));
    app.press(FIND).unwrap();
    app.wait_for("选择要核对的申请").unwrap();
    let label = format!(
        "{} · 等待审批\nDemo · service.restart\n申请 {}",
        row.scope.check_code(),
        row.scope.id
    );
    assert!(app.shows(&label) && !app.shows("拒绝") && !app.shows(OPEN));
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|s| s.contains(&other.scope.id))
    );
    app.press(&label).unwrap();
    app.wait_for("拒绝").unwrap();
    assert!(app.shows("本次决定发往") && !app.shows(crate::review::SIMILAR));
    assert_eq!(network.requests().len(), 1);
    let guard = server.lock().unwrap();
    assert_eq!(guard.1.len(), 1);
    assert!(guard.1[0].contains(':'));
    assert!(
        guard.0.snapshot()["grants"]
            .as_array()
            .unwrap()
            .iter()
            .all(|g| g["state"] == "waiting")
    );
    Ok(())
}

#[test]
fn invalid_pastes_never_contact_mac_or_fall_back() -> Result<()> {
    let (mut app, net, server) = paired_screen(Duration::ZERO)?;
    let row = foreground_request(&server)?;
    let link = hint(&row);
    for s in [
        row.scope.id.clone(),
        row.scope.check_code(),
        link.to_uppercase(),
        format!(" {link}"),
        format!("{link}?x"),
        format!("{link}#end"),
        format!("{link}{}", "0".repeat(128)),
        format!("https://example.org/{link}"),
        format!("devkey-pair://pair/v1/{}", "a".repeat(64)),
        link[..link.len() - 1].to_owned(),
    ] {
        edit(&mut app, &s);
        app.press(CHECK).unwrap();
        app.wait_for(INVALID).unwrap();
        assert!(!app.shows(FIND) && !app.shows("拒绝"));
        app.press("取消粘贴").unwrap();
        app.wait_for(OPEN).unwrap();
    }
    assert!(net.requests().is_empty());
    Ok(())
}

#[test]
fn paste_clears_on_cancel_settings_and_background() -> Result<()> {
    let (mut app, net, server) = paired_screen(Duration::ZERO)?;
    let link = hint(&foreground_request(&server)?);
    for exit in [
        "取消粘贴",
        "连接设置",
        "独立部署账号设置",
        "draft",
        "checked",
        "取消查找",
    ] {
        edit(&mut app, &link);
        if matches!(exit, "checked" | "取消查找") {
            app.press(CHECK).unwrap();
            app.wait_for(FIND).unwrap();
        }
        match exit {
            "draft" | "checked" => background_and_return(&mut app),
            "连接设置" => {
                app.press(exit).unwrap();
                app.press("收起").unwrap();
            }
            "独立部署账号设置" => {
                app.press(exit).unwrap();
                app.press("收起账号设置").unwrap();
            }
            _ => app.press(exit).unwrap(),
        }
        app.wait_for(OPEN).unwrap();
        app.press(OPEN).unwrap();
        app.press(CHECK).unwrap();
        app.wait_for(INVALID).unwrap();
        app.press("取消粘贴").unwrap();
    }
    assert!(net.requests().is_empty());
    Ok(())
}

#[test]
fn stale_paste_cannot_display_a_similar_request() -> Result<()> {
    let (mut app, net, server) = paired_screen(Duration::ZERO)?;
    let mut row = foreground_request(&server)?;
    row.scope.reason = "old reason".to_owned();
    edit(&mut app, &hint(&row));
    app.press(CHECK).unwrap();
    app.press(FIND).unwrap();
    app.wait_for("当前连接没有唯一匹配的待审批申请。请核对 Mac、理由和有效期。")
        .unwrap();
    assert_eq!(net.requests().len(), 1);
    assert!(!app.shows("拒绝") && !app.shows("选择要核对的申请"));
    assert!(app.shows(OPEN));
    Ok(())
}

#[test]
fn pasted_hint_drops_late_inbox_after_background() -> Result<()> {
    let (mut app, net, server) = configured_screen_with_delay(
        Duration::ZERO,
        nsh_engine::Root::of::<WaitingApp>(),
        None,
        (1, Duration::from_secs(3)),
    )?;
    let row = foreground_request(&server)?;
    edit(&mut app, &hint(&row));
    app.press(CHECK).unwrap();
    app.press(FIND).unwrap();
    app.wait_for("处理中…").unwrap();
    background_and_return(&mut app);
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(OPEN).unwrap();
    assert_eq!(net.requests().len(), 1);
    assert!(!app.shows("选择要核对的申请") && !app.shows("拒绝") && !app.shows(FIND));
    assert!(
        app.screen()
            .texts()
            .iter()
            .all(|s| !s.contains(&row.scope.id))
    );
    Ok(())
}
