//! A decision can reach the Mac even when its encrypted reply is lost.
use super::*;

const PENDING: &str = "未确认送达 · 1 条";
const CONFIRMED: &str = "Mac 已确认收到";
const FILTER: &str = "只看未确认送达";
const ALL: &str = "显示全部决定";
const APPROVE: &str = "允许一次 · 60 秒内开始";

fn lost(app: &mut Headless) {
    app.press("刷新申请").unwrap();
    app.wait_for(APPROVE).unwrap();
    app.press(APPROVE).unwrap();
    app.wait_for("处理中…").unwrap();
    app.fast_forward(Duration::from_secs(46)).unwrap();
    app.wait_for(PENDING).unwrap();
}

#[test]
fn delivery_filter_never_credits_an_approval_from_a_revoke_with_the_same_id() -> Result<()> {
    let dir = std::env::temp_dir().join(random());
    let (mut app, network, server, entry) =
        tracking_screen(&dir, Duration::from_secs(50), Duration::ZERO)?;
    let code = entry.scope.check_code();
    let id = &entry.scope.id;
    let row = |action: &str| format!("核实 · {code} · {action}\nnetwork.vpn\n申请 {id}");
    lost(&mut app);
    app.press("刷新申请").unwrap();
    app.wait_for("撤销现有授权").unwrap();
    app.press("撤销现有授权").unwrap();
    app.wait_for(&format!(
        "Mac 已确认 · 已撤销 · 核对码 {code}。请刷新查看状态"
    ))
    .unwrap();
    app.fast_forward(Duration::from_secs(10)).unwrap();
    app.wait_for(PENDING).unwrap();
    app.press("最近决定 · 2").unwrap();
    app.wait_for(&row("撤销")).unwrap();
    assert!(app.shows(&row("允许一次")) && app.shows(CONFIRMED));
    app.press(FILTER).unwrap();
    app.wait_for(ALL).unwrap();
    assert!(app.shows(&row("允许一次")) && app.shows("未确认送达"));
    assert!(!app.shows(CONFIRMED) && !app.shows(&row("撤销")));
    assert!(!app.shows(&format!(
        "跟踪此申请的网络恢复 · {code} · network.vpn\n申请 {id}"
    )));
    app.press(ALL).unwrap();
    app.wait_for(&row("撤销")).unwrap();
    app.press(FILTER).unwrap();
    app.wait_for(ALL).unwrap();
    assert_eq!(network.requests().len(), 4);
    app.press(&row("允许一次")).unwrap();
    app.wait_for(&format!("Mac 已收到「允许一次」 · 核对码 {code}\n申请 {id}\n授权状态 · 已撤销\n执行结果请在 Mac 核实。\n预览模拟 · 本申请没有启用尝试记录。")).unwrap();
    assert!(!app.shows(PENDING));
    app.press("最近决定 · 2").unwrap();
    app.wait_for(&row("撤销")).unwrap();
    assert!(app.shows(&row("允许一次")) && !app.shows(FILTER) && !app.shows("未确认送达"));
    assert_eq!(network.requests().len(), 5);
    assert_eq!(
        server.lock().unwrap().1.iter().filter(|x| *x == id).count(),
        2
    );
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn delivery_needs_verified_readback_and_late_tracking_cannot_mark_received() -> Result<()> {
    let dir = std::env::temp_dir().join(random());
    let (mut app, network, server, entry) =
        tracking_screen(&dir, Duration::from_secs(50), Duration::from_secs(15))?;
    let label = format!("跟踪网络恢复 · {}", entry.scope.check_code());
    lost(&mut app);
    app.press(&label).unwrap();
    app.wait_for("停止跟踪").unwrap();
    app.fast_forward(Duration::from_secs(16)).unwrap();
    app.wait_for(&label).unwrap();
    assert!(app.shows(PENDING));
    assert_eq!(network.requests().len(), 3);
    app.press(&label).unwrap();
    app.wait_for("停止跟踪").unwrap();
    app.wait_for(&format!(
        "跟踪中 · 第 1/24 次查询 · 前台最多 2 分钟\nMac 已收到「允许一次」 · 核对码 {}\n申请 {}\n授权状态 · 已批准\n执行结果请在 Mac 核实。\n预览模拟 · 本申请没有启用尝试记录。",
        entry.scope.check_code(), entry.scope.id
    )).unwrap();
    assert!(!app.shows(PENDING));
    app.press("最近决定 · 1").unwrap();
    app.wait_for(CONFIRMED).unwrap();
    assert!(!app.shows("停止跟踪"));
    assert_eq!(network.requests().len(), 4);
    assert_eq!(
        server
            .lock()
            .unwrap()
            .1
            .iter()
            .filter(|x| **x == entry.scope.id)
            .count(),
        1
    );
    std::fs::remove_dir(dir)?;
    Ok(())
}

#[test]
fn delivery_expiry_does_not_substitute_another_record_under_the_filter() -> Result<()> {
    let (mut app, network, server) = paired_screen(Duration::from_secs(50))?;
    let first = foreground_request(&server)?;
    lost(&mut app);
    server.lock().unwrap().0.finish(&first.scope.session);
    let second = foreground_request(&server)?;
    app.press("刷新申请").unwrap();
    app.wait_for("拒绝").unwrap();
    app.press("拒绝").unwrap();
    app.wait_for("最近决定 · 2").unwrap();
    app.press("最近决定 · 2").unwrap();
    app.wait_for(FILTER).unwrap();
    app.press(FILTER).unwrap();
    app.wait_for(ALL).unwrap();
    app.fast_forward(Duration::from_secs(555)).unwrap();
    app.wait_for("未确认送达的查询入口已过期，请在 Mac 核实。")
        .unwrap();
    assert!(!app.shows(CONFIRMED) && !app.shows(PENDING));
    app.press(ALL).unwrap();
    app.wait_for(CONFIRMED).unwrap();
    assert!(app.shows(&format!(
        "核实 · {} · 拒绝\nservice.restart\n申请 {}",
        second.scope.check_code(),
        second.scope.id
    )));
    assert_eq!(network.requests().len(), 4);
    Ok(())
}

#[component]
fn PairingChange() -> impl IntoElement {
    ENABLED.set(true);
    EMPTY_START.set(false);
    let initial = saved().unwrap();
    EMPTY_START.set(true);
    save(initial.as_deref()).unwrap();
    view()
        .flex_1()
        .child(screen(Book::load()))
        .child(
            view()
                .on_press(|| UNPAIR_DURING_SIGNATURE.set(true))
                .child(text("unpair-on-sign")),
        )
        .child(
            view()
                .on_press(|| save(None).unwrap())
                .child(text("test-remove-pairing")),
        )
}

#[test]
fn delivery_rechecks_pairing_after_signing_and_after_the_reply() -> Result<()> {
    for during_sign in [true, false] {
        let (mut app, network, server) = simulated_screen(
            Duration::from_secs(2),
            nsh_engine::Root::of::<PairingChange>(),
        )?;
        foreground_request(&server)?;
        app.press("刷新申请").unwrap();
        app.wait_for(APPROVE).unwrap();
        if during_sign {
            app.press("unpair-on-sign").unwrap();
        }
        app.press(APPROVE).unwrap();
        if during_sign {
            app.wait_for("无法核实配对，未发送决定。请解锁并重新打开应用。")
                .unwrap();
        } else {
            app.wait_for("处理中…").unwrap();
            app.press("test-remove-pairing").unwrap();
            app.fast_forward(Duration::from_secs(3)).unwrap();
            app.wait_for("无法核实配对，已清空查询入口。请在 Mac 核对原决定，勿重复提交。")
                .unwrap();
        }
        assert!(!app.shows("最近决定 · 1") && !app.shows(CONFIRMED));
        assert_eq!(network.requests().len(), if during_sign { 1 } else { 2 });
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            if during_sign { "waiting" } else { "active" }
        );
    }
    Ok(())
}

#[test]
fn delivery_failed_refresh_preserves_prior_evidence_without_claiming_live_authority() -> Result<()>
{
    let (mut app, network, server) = paired_screen(Duration::ZERO)?;
    let entry = foreground_request(&server)?;
    let code = entry.scope.check_code();
    app.press("刷新申请").unwrap();
    app.wait_for(APPROVE).unwrap();
    app.press(APPROVE).unwrap();
    app.wait_for(&format!(
        "Mac 已确认 · 已批准 · 核对码 {code}。请刷新查看状态"
    ))
    .unwrap();
    {
        let mut lock = server.lock().unwrap();
        let phone = lock.0.phone_id().to_owned();
        lock.0.revoke_phone(&phone, |_| Ok(()))?;
    }
    app.press(&format!("核实上次决定 · {code}")).unwrap();
    app.wait_for(
        "未能核实上次决定。记录可能已过期、服务重启或连接中断。请在 Mac 核实，勿重复提交。",
    )
    .unwrap();
    app.press("最近决定 · 1").unwrap();
    app.wait_for(CONFIRMED).unwrap();
    assert!(!app.shows(PENDING) && !app.shows("撤销现有授权"));
    assert_eq!(network.requests().len(), 3);
    assert_eq!(
        server
            .lock()
            .unwrap()
            .1
            .iter()
            .filter(|x| **x == entry.scope.id)
            .count(),
        1
    );
    Ok(())
}

const BATCH: &str = "核实全部未确认决定";
const TWO: &str = "未确认送达 · 2 条";
const STOP: &str = "已停止核实。未重发任何决定，请在 Mac 检查未确认项。";

fn batch_start(delay_index: usize, seconds: u64) -> Result<(Headless, Arc<StubNetwork>, Server)> {
    let (mut app, network, server) = configured_screen_with_delay(
        Duration::from_secs(50),
        nsh_engine::Root::of::<PairingChange>(),
        None,
        (delay_index, Duration::from_secs(seconds)),
    )?;
    for i in 1..=2 {
        let e = foreground_request(&server)?;
        app.press("刷新申请").unwrap();
        app.wait_for(APPROVE).unwrap();
        app.press(APPROVE).unwrap();
        app.wait_for("处理中…").unwrap();
        app.fast_forward(Duration::from_secs(46)).unwrap();
        app.wait_for(if i == 1 { PENDING } else { TWO }).unwrap();
        server.lock().unwrap().0.finish(&e.scope.session);
    }
    app.press("最近决定 · 2").unwrap();
    app.wait_for(BATCH).unwrap();
    assert_eq!(network.requests().len(), 4);
    Ok((app, network, server))
}

#[test]
fn delivery_batch_checks_each_pending_digest_once_and_skips_confirmed() -> Result<()> {
    let (mut app, network, server) = batch_start(0, 0)?;
    app.press("收起最近决定").unwrap();
    foreground_request(&server)?;
    app.press("刷新申请").unwrap();
    app.wait_for("拒绝").unwrap();
    app.press("拒绝").unwrap();
    app.wait_for("最近决定 · 3").unwrap();
    app.press("最近决定 · 3").unwrap();
    app.wait_for(FILTER).unwrap();
    app.press(FILTER).unwrap();
    app.wait_for(ALL).unwrap();
    app.press(BATCH).unwrap();
    app.wait_for("已核实送达 2/2 条。仅确认 Mac 收到决定，执行和恢复结果请单独核对。")
        .unwrap();
    assert!(!app.shows("未确认送达") && !app.shows(BATCH) && !app.shows(CONFIRMED));
    app.press(ALL).unwrap();
    app.wait_for(CONFIRMED).unwrap();
    assert_eq!(network.requests().len(), 8);
    let locked = server.lock().unwrap();
    let ids = &locked.1;
    assert_eq!(ids.len(), 8);
    for n in [1, 3, 5] {
        assert_eq!(ids.iter().filter(|v| **v == ids[n]).count(), 1);
    }
    assert_ne!(ids[6].split(':').nth(1), ids[7].split(':').nth(1));
    assert_ne!(ids[6].split(':').nth(2), ids[7].split(':').nth(2));
    Ok(())
}

#[test]
fn delivery_batch_stops_on_cancel_background_and_timeout_without_replay() -> Result<()> {
    for stop in ["manual", "background", "offline", "constrained", "timeout"] {
        let (mut app, network, _server) = batch_start(5, 8)?;
        app.press(BATCH).unwrap();
        app.wait_for("正在核实送达 · 1/2").unwrap();
        assert_eq!(network.requests().len(), 5);
        match stop {
            "manual" => app.press("停止核实").unwrap(),
            "background" => background_and_return(&mut app),
            "offline" | "constrained" => {
                use nsh_core::platform::{Network, NetworkKind};
                app.set_environment("blocked", |env| {
                    env.network = if stop == "offline" {
                        Network::new(NetworkKind::None)
                    } else {
                        Network::new(NetworkKind::Cellular).constrained(true)
                    }
                })
                .unwrap();
                app.set_environment("back", |env| env.network = Network::new(NetworkKind::Wifi))
                    .unwrap();
            }
            _ => app.fast_forward(Duration::from_secs(6)).unwrap(),
        }
        app.wait_for(if stop == "timeout" {
            "已核实送达 0/2 条。遇到未确认项，已停止。请在 Mac 核对，勿重复提交。"
        } else {
            STOP
        })
        .unwrap();
        app.fast_forward(Duration::from_secs(12)).unwrap();
        assert!(app.shows(TWO) && app.shows(BATCH) && !app.shows(CONFIRMED));
        assert_eq!(network.requests().len(), 5);
    }
    Ok(())
}

#[test]
fn delivery_batch_preserves_the_verified_prefix_on_late_second_reply() -> Result<()> {
    let (mut app, network, _server) = batch_start(6, 8)?;
    app.press(BATCH).unwrap();
    app.wait_for("正在核实送达 · 2/2").unwrap();
    assert!(app.shows(CONFIRMED) && app.shows("停止核实"));
    app.fast_forward(Duration::from_secs(10)).unwrap();
    app.wait_for("已核实送达 1/2 条。遇到未确认项，已停止。请在 Mac 核对，勿重复提交。")
        .unwrap();
    assert!(app.shows(PENDING) && app.shows(CONFIRMED) && !app.shows(BATCH));
    assert_eq!(network.requests().len(), 6);
    Ok(())
}

#[test]
fn delivery_batch_never_uses_a_changed_pairing_or_credits_its_reply() -> Result<()> {
    for during in [true, false] {
        let (mut app, network, _server) = batch_start(5, 2)?;
        if during {
            app.press(BATCH).unwrap();
            app.wait_for("正在核实送达 · 1/2").unwrap();
        }
        app.press("test-remove-pairing").unwrap();
        if !during {
            app.press(BATCH).unwrap();
        }
        app.fast_forward(Duration::from_secs(3)).unwrap();
        app.wait_for("无法核实配对，已清空查询入口。请在 Mac 核对原决定，勿重复提交。")
            .unwrap();
        assert!(!app.shows(CONFIRMED) && !app.shows(TWO) && !app.shows(BATCH));
        assert_eq!(network.requests().len(), if during { 5 } else { 4 });
    }
    Ok(())
}

#[test]
fn delivery_batch_shows_stop_warning_and_does_not_hide_it_behind_totals() -> Result<()> {
    let (mut app, network, server) = batch_start(0, 0)?;
    server.lock().unwrap().0.stop();
    app.press(BATCH).unwrap();
    app.wait_for(PENDING).unwrap();
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|v| v.contains("已核实送达 1/2 条") && v.contains("Mac 已停止授权"))
    );
    assert_eq!(network.requests().len(), 5);
    Ok(())
}

#[test]
fn delivery_batch_does_not_query_an_expired_second_entry_or_replace_it() -> Result<()> {
    let (mut app, network, _server) = batch_start(5, 3)?;
    app.fast_forward(Duration::from_secs(506)).unwrap();
    app.press(BATCH).unwrap();
    app.wait_for("正在核实送达 · 1/2").unwrap();
    app.fast_forward(Duration::from_secs(4)).unwrap();
    app.wait_for(STOP).unwrap();
    app.fast_forward(Duration::from_secs(5)).unwrap();
    assert_eq!(network.requests().len(), 5);
    assert!(app.shows(CONFIRMED) && !app.shows(BATCH) && !app.shows(PENDING));
    Ok(())
}
