// Foreground reads of an explicitly selected signed decision, including when
// a more recent non-network decision owns the home screen shortcut.
use super::*;

fn label(e: &Entry) -> String {
    format!(
        "跟踪此申请的网络恢复 · {} · network.vpn\n申请 {}",
        e.scope.check_code(),
        e.scope.id
    )
}

fn approve(app: &mut Headless, entry: &Entry) {
    let once = "允许一次 · 60 秒内开始";
    app.press("刷新申请").unwrap();
    app.wait_for(once).unwrap();
    app.press(once).unwrap();
    app.wait_for(&format!("跟踪网络恢复 · {}", entry.scope.check_code()))
        .unwrap();
}

#[test]
fn older_network_approval_can_be_followed_without_moving_the_shortcut() -> Result<()> {
    let dir = std::env::temp_dir().join(random());
    let (mut app, transport, server, vpn) = tracking_screen(&dir, Duration::ZERO, Duration::ZERO)?;
    approve(&mut app, &vpn);
    let other = foreground_request(&server)?;
    app.press("刷新申请").unwrap();
    app.wait_for("选择要核对的申请").unwrap();
    app.press(&format!(
        "{} · 等待审批\nDemo · service.restart\n申请 {}",
        other.scope.check_code(),
        other.scope.id
    ))
    .unwrap();
    app.press("拒绝").unwrap();
    let shortcut = format!("核实上次决定 · {}", other.scope.check_code());
    app.wait_for(&shortcut).unwrap();
    assert!(!app.shows(&format!("跟踪网络恢复 · {}", vpn.scope.check_code())));
    app.press("最近决定 · 2").unwrap();
    app.wait_for(&label(&vpn)).unwrap();
    assert_eq!(transport.requests().len(), 4);
    assert_eq!(
        app.screen()
            .texts()
            .iter()
            .filter(|s| s.starts_with("跟踪此申请的网络恢复"))
            .count(),
        1
    );
    app.press(&label(&vpn)).unwrap();
    let progress = |n, state: &str, note: &str| {
        format!(
            "跟踪中 · 第 {n}/24 次查询 · 前台最多 2 分钟\nMac 已收到「允许一次」 · 核对码 {}\n申请 {}\n授权状态 · {state}\n执行结果请在 Mac 核实。\n预览模拟 · {note}",
            vpn.scope.check_code(),
            vpn.scope.id
        )
    };
    app.wait_for(&progress(1, "已批准", "本申请没有启用尝试记录。"))
        .unwrap();
    assert!(app.shows(&shortcut) && app.shows("停止跟踪"));
    server.lock().unwrap().0.local(
        &vpn.scope.session,
        "mac_perform",
        json!({"id":vpn.scope.id,"callId":"trial"}),
        now(),
    )?;
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&progress(
        2,
        "网络测试中",
        "第 1 次启用尝试\n尚未记录恢复，请在 Mac 核查。",
    ))
    .unwrap();
    server.lock().unwrap().0.finish(&vpn.scope.session);
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&format!("Mac 已收到「允许一次」 · 核对码 {}\n申请 {}\n授权状态 · 会话任务已结束\n执行结果请在 Mac 核实。\n预览模拟 · 第 1 次启用尝试\n当时已核实恢复。当前连接请在 Mac 核查。",vpn.scope.check_code(),vpn.scope.id)).unwrap();
    assert!(!app.shows("停止跟踪") && app.shows(&shortcut));
    app.fast_forward(Duration::from_secs(20)).unwrap();
    assert_eq!(transport.requests().len(), 7);
    let state = server.lock().unwrap();
    assert_eq!(state.1.iter().filter(|id| **id == vpn.scope.id).count(), 1);
    assert_eq!(
        state.1.iter().filter(|id| **id == other.scope.id).count(),
        1
    );
    let reads = &state.1[4..];
    assert_eq!(
        reads.iter().collect::<std::collections::HashSet<_>>().len(),
        3
    );
    assert!(
        reads
            .iter()
            .all(|id| id.split(':').nth(2) == reads[0].split(':').nth(2))
    );
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn interrupted_history_tracking_requires_a_new_selection_and_drops_late_results() -> Result<()> {
    use nsh_core::platform::{Network as Route, NetworkKind};
    for reason in [
        "background",
        "offline",
        "open-history",
        "expiry",
        "timeout-after-expiry",
    ] {
        let dir = std::env::temp_dir().join(random());
        let (mut app, wire, server, vpn) =
            tracking_screen(&dir, Duration::ZERO, Duration::from_secs(4))?;
        approve(&mut app, &vpn);
        if matches!(reason, "expiry" | "timeout-after-expiry") {
            app.fast_forward(Duration::from_secs(598)).unwrap();
        }
        app.press("最近决定 · 1").unwrap();
        app.wait_for(&label(&vpn)).unwrap();
        app.press(&label(&vpn)).unwrap();
        app.wait_for(&format!(
            "正在查询网络恢复 · 前台最多 2 分钟\n{} · network.vpn\n申请 {}",
            vpn.scope.check_code(),
            vpn.scope.id
        ))
        .unwrap();
        assert_eq!(wire.requests().len(), 3);
        match reason {
            "background" => {
                background_and_return(&mut app);
                app.wait_for("离开前台，已停止跟踪。请在最近决定中核实原申请。")
                    .unwrap();
            }
            "offline" => {
                app.set_environment("down", |e| e.network = Route::new(NetworkKind::None))
                    .unwrap();
                app.wait_for(
                    "网络不可用或已启用低数据模式，已停止跟踪。请在最近决定中核实原申请。",
                )
                .unwrap();
                app.set_environment("back", |e| e.network = Route::new(NetworkKind::Wifi))
                    .unwrap();
            }
            "open-history" => app.press("最近决定 · 1").unwrap(),
            _ => (),
        }
        // Cross the receipt lifetime but deliver before the ten-second
        // read deadline. A separate case advances past both deadlines.
        if reason == "expiry" {
            app.fast_forward(Duration::from_secs(5)).unwrap();
            app.wait_for("无法核实网络恢复，已停止跟踪。请在 Mac 核对，勿重复审批。")
                .unwrap();
        }
        app.fast_forward(Duration::from_secs(16)).unwrap();
        assert!(!app.shows("停止跟踪"));
        assert!(
            app.screen()
                .texts()
                .iter()
                .all(|s| !s.contains("跟踪中 ·") && !s.contains("授权状态 ·"))
        );
        assert_eq!(wire.requests().len(), 3);
        if matches!(reason, "expiry" | "timeout-after-expiry") {
            assert!(!app.shows("最近决定 · 1") && !app.shows(&label(&vpn)));
            if reason == "timeout-after-expiry" {
                app.wait_for("网络恢复查询超时，已停止跟踪。请在最近决定中核实原申请，记录失效时在 Mac 检查。勿重复审批。").unwrap();
            }
        } else {
            if reason != "open-history" {
                app.press("最近决定 · 1").unwrap();
            }
            app.wait_for(&label(&vpn)).unwrap();
            app.press(&label(&vpn)).unwrap();
            app.wait_for("停止跟踪").unwrap();
            app.press("停止跟踪").unwrap();
            assert_eq!(wire.requests().len(), 4);
        }
        assert_eq!(
            server
                .lock()
                .unwrap()
                .1
                .iter()
                .filter(|n| **n == vpn.scope.id)
                .count(),
            1
        );
        std::fs::remove_dir(dir)?;
    }
    Ok(())
}

#[test]
fn lost_approval_can_be_followed_from_pending_filter_without_resigning() -> Result<()> {
    let dir = std::env::temp_dir().join(random());
    let (mut app, net, server, vpn) =
        tracking_screen(&dir, Duration::from_secs(50), Duration::ZERO)?;
    app.press("刷新申请").unwrap();
    app.wait_for("允许一次 · 60 秒内开始").unwrap();
    app.press("允许一次 · 60 秒内开始").unwrap();
    app.wait_for("处理中…").unwrap();
    app.fast_forward(Duration::from_secs(46)).unwrap();
    app.wait_for("未确认送达 · 1 条").unwrap();
    let second = foreground_request(&server)?;
    app.press("刷新申请").unwrap();
    app.wait_for("选择要核对的申请").unwrap();
    app.press(&format!(
        "{} · 等待审批\nDemo · service.restart\n申请 {}",
        second.scope.check_code(),
        second.scope.id
    ))
    .unwrap();
    app.press("拒绝").unwrap();
    app.wait_for("最近决定 · 2").unwrap();
    app.press("最近决定 · 2").unwrap();
    app.press("只看未确认送达").unwrap();
    app.wait_for(&label(&vpn)).unwrap();
    assert_eq!(net.requests().len(), 4);
    app.press(&label(&vpn)).unwrap();
    app.wait_for("停止跟踪").unwrap();
    app.wait_for(&format!("跟踪中 · 第 1/24 次查询 · 前台最多 2 分钟\nMac 已收到「允许一次」 · 核对码 {}\n申请 {}\n授权状态 · 已批准\n执行结果请在 Mac 核实。\n预览模拟 · 本申请没有启用尝试记录。",vpn.scope.check_code(),vpn.scope.id)).unwrap();
    assert!(!app.shows("未确认送达 · 1 条"));
    app.press("停止跟踪").unwrap();
    app.fast_forward(Duration::from_secs(10)).unwrap();
    assert_eq!(net.requests().len(), 5);
    assert_eq!(
        server
            .lock()
            .unwrap()
            .1
            .iter()
            .filter(|n| **n == vpn.scope.id)
            .count(),
        1
    );
    std::fs::remove_dir(dir)?;
    Ok(())
}
