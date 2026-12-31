mod after_sharing;
mod build;
use super::*;
const OPEN: &str = "对照两台 Mac 锁屏";
const START_WATCH: &str = "开始观察 · 最多 1 分钟";
const STOP: &str = "停止并清空锁屏观察";
const LOCK: &str = "报告锁屏 · 请本人连接原桌面";
const CLEAR: &str = "未见锁屏信号 · 请核对原桌面";
const SEEN: &str = "未见锁屏信号 · 本轮观察中曾锁屏";
const LOST: &str = "已停止观察。至少一台 Mac 无法核实，请检查共享、网络和原会话。";
fn first() -> String {
    format!("预览服务 · watch.example.org\n{MAC}")
}
fn second() -> String {
    format!("预览服务 · second.example.org\n{OTHER}")
}
fn select_pair(app: &mut Headless) {
    app.press(OPEN).unwrap();
    app.wait_for("返回连接列表").unwrap();
    app.press(&format!("选择 · {}", first())).unwrap();
    app.wait_for(&format!("已选 A · {}", first())).unwrap();
    app.press(&format!("选择 · {}", second())).unwrap();
    app.wait_for(&format!("已选 B · {}", second())).unwrap();
}

fn setup(
    delay: u64,
    other: Option<&'static str>,
) -> Result<(Headless, Arc<StubNetwork>, Server, Server)> {
    setup_rounds((1, delay), move |i| {
        if i == 1 {
            [Some("locked"), other]
        } else {
            [Some("absent"), Some("locked")]
        }
    })
}

fn setup_rounds(
    delay: (usize, u64),
    hints: impl Fn(usize) -> [Option<&'static str>; 2] + Copy + Send + Sync + 'static,
) -> Result<(Headless, Arc<StubNetwork>, Server, Server)> {
    setup_samples(delay, move |i| {
        hints(i).map(|hint| (hint, serde_json::Value::Null))
    })
}

fn setup_samples(
    delay: (usize, u64),
    hints: impl Fn(usize) -> [MockSample; 2] + Copy + Send + Sync + 'static,
) -> Result<(Headless, Arc<StubNetwork>, Server, Server)> {
    let (a, one) = mock_mac_with_hints(
        MAC,
        7,
        None,
        Duration::ZERO,
        (delay.0, Duration::from_secs(delay.1)),
        move |i| hints(i)[0].clone(),
    )?;
    let (b, two) = mock_mac_with_hints(
        OTHER,
        8,
        None,
        Duration::ZERO,
        (0, Duration::ZERO),
        move |i| hints(i)[1].clone(),
    )?;
    let (mut app, network) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [
            ("POST https://watch.example.org/devkey/v2".into(), one),
            ("POST https://second.example.org/devkey/v2".into(), two),
        ],
    )?;
    app.press("连接设置").unwrap();
    app.wait_for(OPEN).unwrap();
    select_pair(&mut app);
    assert!(network.requests().is_empty());
    Ok((app, network, a, b))
}

fn snapshot(round: usize, left: &str, right: &str) -> String {
    format!(
        "第 {round}/12 次读取 · 请保持测试暂停\n\nA · {}\n{left}\n\nB · {}\n{right}",
        first(),
        second()
    )
}

#[test]
fn two_mac_watch_distinguishes_transient_locks_and_never_approves() -> Result<()> {
    let (mut app, wire, a, b) = setup(0, Some("absent"))?;
    let one = foreground_request(&a)?;
    let two = foreground_request(&b)?;
    app.press("返回连接列表").unwrap();
    select_pair(&mut app);
    assert!(wire.requests().is_empty());
    app.press(START_WATCH).unwrap();
    app.wait_for(&snapshot(1, LOCK, CLEAR)).unwrap();
    assert_eq!(wire.requests().len(), 2);
    for forbidden in [
        "拒绝",
        "允许一次",
        "review build",
        &one.scope.id,
        &two.scope.id,
        &one.scope.check_code(),
        &two.scope.check_code(),
    ] {
        assert!(!app.screen().texts().join("").contains(forbidden));
    }
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&snapshot(2, SEEN, LOCK)).unwrap();
    assert_eq!(wire.requests().len(), 4);
    app.press(STOP).unwrap();
    app.wait_for(OPEN).unwrap();
    app.fast_forward(Duration::from_secs(70)).unwrap();
    assert!(!app.screen().texts().join("").contains(SEEN));
    assert_eq!(wire.requests().len(), 4);
    for server in [a, b] {
        let guard = server.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
        assert_eq!(guard.1.len(), 2);
        assert_ne!(guard.1[0], guard.1[1]);
    }
    Ok(())
}

#[test]
fn two_mac_watch_stops_on_missing_hints_or_late_replies() -> Result<()> {
    for (delay, hint) in [(0, None), (0, Some("future")), (8, Some("absent"))] {
        let (mut app, wire, _, _) = setup(delay, hint)?;
        app.press(START_WATCH).unwrap();
        app.wait_for(STOP).unwrap();
        assert_eq!(wire.requests().len(), 2);
        if delay == 0 {
            let expected = snapshot(1, LOCK, "未收到锁屏提示 · 请检查限时共享");
            app.wait_for(&format!("{expected}\n\n{LOST}")).unwrap();
        } else {
            app.fast_forward(Duration::from_secs(6)).unwrap();
            app.wait_for(LOST).unwrap();
            assert!(!app.screen().texts().join("").contains(CLEAR));
        }
        app.fast_forward(Duration::from_secs(20)).unwrap();
        app.wait_for(LOST).unwrap();
        assert_eq!(wire.requests().len(), 2);
        assert!(!app.screen().texts().join("").contains(LOCK));
    }
    Ok(())
}

#[test]
fn two_mac_watch_interruptions_discard_both_results_without_restart() -> Result<()> {
    use nsh_core::platform::{Network, NetworkKind};
    for action in [
        "cancel",
        "background",
        "remove",
        "offline",
        "account",
        "low-data",
    ] {
        let (mut app, wire, _, _) = setup(3, Some("absent"))?;
        app.press(START_WATCH).unwrap();
        app.wait_for(STOP).unwrap();
        assert_eq!(wire.requests().len(), 2);
        match action {
            "cancel" => app.press(STOP).unwrap(),
            "background" => background_and_return(&mut app),
            "remove" => app.press("test-remove-pairing").unwrap(),
            "account" => app.press("独立部署账号设置").unwrap(),
            _ => {
                app.set_environment("offline", |env| {
                    env.network = if action == "low-data" {
                        Network::new(NetworkKind::Cellular).constrained(true)
                    } else {
                        Network::new(NetworkKind::None)
                    }
                })
                .unwrap();
                app.set_environment("restore", |env| {
                    env.network = Network::new(NetworkKind::Wifi)
                })
                .unwrap();
            }
        }
        app.fast_forward(Duration::from_secs(12)).unwrap();
        assert_eq!(wire.requests().len(), 2, "{action}");
        assert!(
            !app.shows(STOP) && !app.screen().texts().join("").contains(LOCK),
            "{action}"
        );
        if action == "remove" {
            assert!(app.shows("无法核实已保存的连接，请重新打开应用核对。"));
        }
    }
    Ok(())
}

#[test]
fn two_mac_watch_has_a_fixed_budget_and_drops_old_observations() -> Result<()> {
    let (mut app, wire, _, _) = setup(0, Some("absent"))?;
    app.press(START_WATCH).unwrap();
    app.wait_for(&snapshot(1, LOCK, CLEAR)).unwrap();
    for round in 2..=12 {
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for(&snapshot(round, SEEN, LOCK)).unwrap();
        assert_eq!(wire.requests().len(), round * 2);
    }
    app.fast_forward(Duration::from_secs(8)).unwrap();
    app.wait_for("观察已结束。请重新核对两台 Mac 的原桌面。")
        .unwrap();
    assert!(!app.screen().texts().join("").contains(SEEN));
    assert_eq!(wire.requests().len(), 24);
    Ok(())
}

const THIRD: &str = "00000000-0000-4000-8000-000000000003";
#[component]
fn ThreeDesktops() -> impl IntoElement {
    ENABLED.set(true);
    EMPTY_START.set(true);
    let site = |host: &str, id: &str, seed| {
        let pin = wire::Identity::load(&[seed; 32]).unwrap().public();
        json!({"host":host,"code":format!("{id}.{pin}"),"mode":"preview"})
    };
    let saved = json!({"version":3,"sites":[site("third.example.org",THIRD,9),site("watch.example.org",MAC,7),site("second.example.org",OTHER,8)]});
    save(Some(&serde_json::to_vec(&saved).unwrap())).unwrap();
    screen(Book::load())
}

#[test]
fn two_mac_watch_contacts_only_the_chosen_pair_and_preserves_original_selection() -> Result<()> {
    let route = |id, seed, hint| {
        mock_mac_with_hint(
            id,
            seed,
            None,
            Duration::ZERO,
            (0, Duration::ZERO),
            Some(hint),
        )
    };
    let (a, one) = route(MAC, 7, "locked")?;
    let (b, two) = route(OTHER, 8, "absent")?;
    let (c, three) = route(THIRD, 9, "locked")?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<ThreeDesktops>(),
        [
            ("POST https://third.example.org/devkey/v2".into(), three),
            ("POST https://watch.example.org/devkey/v2".into(), one),
            ("POST https://second.example.org/devkey/v2".into(), two),
        ],
    )?;
    app.press("连接设置").unwrap();
    app.wait_for(OPEN).unwrap();
    select_pair(&mut app);
    app.press(&format!("已选 A · {}", first())).unwrap();
    app.wait_for(&format!("已选 A · {}", second())).unwrap();
    app.press(&format!("选择 · {}", first())).unwrap();
    app.wait_for(&format!("已选 B · {}", first())).unwrap();
    assert!(wire.requests().is_empty());
    app.press(START_WATCH).unwrap();
    app.wait_for(&format!(
        "第 1/12 次读取 · 请保持测试暂停\n\nA · {}\n{CLEAR}\n\nB · {}\n{LOCK}",
        second(),
        first()
    ))
    .unwrap();
    assert_eq!(wire.requests().len(), 2);
    assert!(c.lock().unwrap().1.is_empty());
    app.press(STOP).unwrap();
    // The saved pairings live on the UI thread. Exercise the real selected
    // destination instead of reading the test caller's thread-local store.
    app.wait_for(OPEN).unwrap();
    app.press("收起").unwrap();
    app.press("刷新申请").unwrap();
    app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
    assert_eq!(wire.requests().len(), 3);
    assert_eq!(c.lock().unwrap().1.len(), 1);
    assert_eq!(a.lock().unwrap().1.len(), 1);
    assert_eq!(b.lock().unwrap().1.len(), 1);
    Ok(())
}

const HELP: &str = "停止观察并查看解锁方法";
const BACK: &str = "返回并重新核对";
const ONCE: &str = "仅核对一次";

#[test]
fn two_mac_handoff_returns_to_same_pair_without_refresh_or_approval() -> Result<()> {
    let (mut app, wire, a, b) = setup(0, Some("absent"))?;
    foreground_request(&a)?;
    foreground_request(&b)?;
    app.press(START_WATCH).unwrap();
    app.wait_for(&snapshot(1, LOCK, CLEAR)).unwrap();
    app.press(HELP).unwrap();
    app.wait_for("选择 devkey-b").unwrap();
    assert!(app.screen().opened_urls().is_empty());
    let ui = app.screen().texts().join("");
    assert!(ui.contains("已停止观察并清空读数"));
    for hidden in [
        MAC,
        OTHER,
        "watch.example.org",
        "second.example.org",
        LOCK,
        CLEAR,
        "允许一次",
        "review build",
    ] {
        assert!(!ui.contains(hidden), "{hidden}");
    }
    // Deliberately choose B, even though A was the one reporting a lock.
    app.press("选择 devkey-b").unwrap();
    assert!(app.screen().opened_urls().is_empty());
    app.press("确认打开 Screens").unwrap();
    app.wait_for("已交给系统处理。请在 Screens 核实原桌面，DevKey 无法确认连接或解锁。")
        .unwrap();
    background_and_return(&mut app);
    app.fast_forward(Duration::from_secs(70)).unwrap();
    app.press(BACK).unwrap();
    app.wait_for(&format!("已选 A · {}", first())).unwrap();
    app.wait_for(&format!("已选 B · {}", second())).unwrap();
    assert!(!app.shows(STOP) && !app.screen().texts().join("").contains(LOCK));
    assert_eq!(wire.requests().len(), 2);
    app.press(ONCE).unwrap();
    app.wait_for(&format!(
        "单次核对 · 请保持测试暂停\n\nA · {}\n{CLEAR}\n\nB · {}\n{LOCK}",
        first(),
        second()
    ))
    .unwrap();
    app.fast_forward(Duration::from_secs(11)).unwrap();
    app.wait_for("单次核对已结束，读数已清空。请核对原窗口、焦点和上一步结果。")
        .unwrap();
    assert!(app.shows(OPEN));
    assert!(!app.screen().texts().join("").contains(LOCK));
    assert_eq!(wire.requests().len(), 4);
    assert_eq!(app.screen().opened_urls(), ["screens://devkey-b"]);
    for mac in [a, b] {
        let guard = mac.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
        assert_eq!(guard.1.len(), 2);
        assert_ne!(guard.1[0], guard.1[1]);
    }
    Ok(())
}

#[test]
fn two_mac_handoff_rejects_expired_changed_and_unavailable_pairs() -> Result<()> {
    use nsh_core::platform::{Network, NetworkKind};
    for reason in ["timeout", "changed", "offline", "low-data"] {
        let (mut app, wire, _, _) = setup(0, Some("absent"))?;
        app.press(ONCE).unwrap();
        app.wait_for(HELP).unwrap();
        app.press(HELP).unwrap();
        app.wait_for(BACK).unwrap();
        match reason {
            "timeout" => app.fast_forward(Duration::from_secs(301)).unwrap(),
            "changed" => app.press("test-remove-pairing").unwrap(),
            _ => app
                .set_environment("connection", |env| {
                    env.network = if reason == "low-data" {
                        Network::new(NetworkKind::Cellular).constrained(true)
                    } else {
                        Network::new(NetworkKind::None)
                    }
                })
                .unwrap(),
        }
        app.press(BACK).unwrap();
        app.wait_for(OPEN).unwrap();
        app.set_environment("restore", |env| {
            env.network = Network::new(NetworkKind::Wifi)
        })
        .unwrap();
        app.fast_forward(Duration::from_secs(8)).unwrap();
        assert!(!app.shows(ONCE) && !app.shows(STOP), "{reason}");
        if reason == "changed" {
            app.wait_for("无法核实已保存的连接，请重新打开应用核对。")
                .unwrap();
        }
        assert!(app.screen().opened_urls().is_empty());
        assert_eq!(wire.requests().len(), 2, "{reason}");
    }
    Ok(())
}

#[test]
fn two_mac_handoff_drops_late_reply_and_preserves_reversed_order() -> Result<()> {
    let (mut app, wire, _, _) = setup(4, Some("absent"))?;
    app.press(&format!("已选 A · {}", first())).unwrap();
    app.press(&format!("选择 · {}", first())).unwrap();
    app.wait_for(&format!("已选 B · {}", first())).unwrap();
    app.press(START_WATCH).unwrap();
    app.wait_for(HELP).unwrap();
    app.press(HELP).unwrap();
    app.wait_for(BACK).unwrap();
    app.press(BACK).unwrap();
    app.fast_forward(Duration::from_secs(12)).unwrap();
    app.wait_for(&format!("已选 A · {}", second())).unwrap();
    app.wait_for(&format!("已选 B · {}", first())).unwrap();
    assert!(!app.shows(HELP) && !app.screen().texts().join("").contains(LOCK));
    assert_eq!(wire.requests().len(), 2);
    assert!(app.screen().opened_urls().is_empty());
    app.press("返回连接列表").unwrap();
    app.press(OPEN).unwrap();
    app.wait_for(&format!("选择 · {}", second())).unwrap();
    app.wait_for(&format!("选择 · {}", first())).unwrap();
    Ok(())
}

#[test]
fn two_mac_single_check_revalidates_after_return_and_never_retries() -> Result<()> {
    for action in ["change-before-read", "timeout", "leave", "missing"] {
        let delay = if action == "timeout" { 7 } else { 0 };
        let hint = (action != "missing").then_some("absent");
        let (mut app, wire, _, _) = setup(delay, hint)?;
        if action == "change-before-read" {
            app.press(START_WATCH).unwrap();
            app.wait_for(&snapshot(1, LOCK, CLEAR)).unwrap();
            app.press(HELP).unwrap();
            app.wait_for(BACK).unwrap();
            app.press(BACK).unwrap();
            app.wait_for(ONCE).unwrap();
            app.press("test-remove-pairing").unwrap();
        }
        app.press(ONCE).unwrap();
        match action {
            "leave" => {
                app.wait_for(HELP).unwrap();
                background_and_return(&mut app);
            }
            "change-before-read" => app
                .wait_for("无法核实已保存的连接，请重新打开应用核对。")
                .unwrap(),
            _ => {
                app.wait_for(HELP).unwrap();
                app.fast_forward(Duration::from_secs(6)).unwrap();
                assert!(app.screen().texts().join("").contains(LOST));
            }
        }
        app.fast_forward(Duration::from_secs(70)).unwrap();
        app.wait_for(OPEN).unwrap();
        assert_eq!(wire.requests().len(), 2, "{action}");
        assert!(!app.shows(HELP) && !app.screen().texts().join("").contains(LOCK));
        assert!(app.screen().opened_urls().is_empty());
    }
    Ok(())
}

const TWICE: &str = "间隔 5 秒核对两次";
const FOLLOW_UP: &str = "两次核对已结束，读数已清空。请核对原窗口、焦点和上一步结果。";
fn first_round() -> String {
    format!(
        "首次核对 · 5 秒后复查 · 请保持测试暂停\n\nA · {}\n{LOCK}\n\nB · {}\n{CLEAR}",
        first(),
        second()
    )
}

fn second_round(a: &str, b: &str) -> String {
    format!(
        "两次核对结果 · 请保持测试暂停\n\nA · {}\n{a}\n\nB · {}\n{b}",
        first(),
        second()
    )
}

#[test]
fn two_mac_recheck_reports_changes_then_forgets_both_readings() -> Result<()> {
    let (mut app, wire, a, b) = setup(0, Some("absent"))?;
    for mac in [&a, &b] {
        foreground_request(mac)?;
    }
    app.press(TWICE).unwrap();
    app.wait_for(&first_round()).unwrap();
    app.fast_forward(Duration::from_secs(4)).unwrap();
    assert_eq!(wire.requests().len(), 2);
    app.fast_forward(Duration::from_secs(1)).unwrap();
    app.wait_for(&second_round(
        "首次报告锁屏，第二次未见信号 · 请核对原桌面",
        "第二次报告锁屏 · 请本人连接原桌面",
    ))
    .unwrap();
    assert_eq!(wire.requests().len(), 4);
    assert!(!app.screen().texts().join("").contains("review build"));
    app.fast_forward(Duration::from_secs(10)).unwrap();
    app.wait_for(FOLLOW_UP).unwrap();
    app.fast_forward(Duration::from_secs(60)).unwrap();
    assert_eq!(wire.requests().len(), 4);
    assert!(app.screen().opened_urls().is_empty());
    assert!(!app.screen().texts().join("").contains("第二次报告锁屏"));
    for mac in [a, b] {
        let guard = mac.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
        assert_eq!(guard.1.len(), 2);
        assert_ne!(guard.1[0], guard.1[1]);
    }
    Ok(())
}

#[test]
fn two_mac_recheck_after_handoff_uses_only_fresh_hints() -> Result<()> {
    let (mut app, wire, _, _) = setup(0, Some("absent"))?;
    app.press(TWICE).unwrap();
    app.wait_for(&first_round()).unwrap();
    app.press(HELP).unwrap();
    app.wait_for("选择 devkey-a").unwrap();
    app.press("选择 devkey-a").unwrap();
    app.press("确认打开 Screens").unwrap();
    app.wait_for("已交给系统处理。请在 Screens 核实原桌面，DevKey 无法确认连接或解锁。")
        .unwrap();
    background_and_return(&mut app);
    app.fast_forward(Duration::from_secs(20)).unwrap();
    app.press(BACK).unwrap();
    app.wait_for(TWICE).unwrap();
    assert_eq!(wire.requests().len(), 2);
    assert!(!app.screen().texts().join("").contains(LOCK));
    app.press(TWICE).unwrap();
    app.wait_for(HELP).unwrap();
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&second_round(
        "两次均未见锁屏信号 · 仍需核对原桌面",
        "两次均报告锁屏 · 请本人连接原桌面",
    ))
    .unwrap();
    assert_eq!(wire.requests().len(), 6);
    assert_eq!(app.screen().opened_urls(), ["screens://devkey-a"]);
    Ok(())
}

#[test]
fn two_mac_recheck_stops_before_second_read_on_interruption_or_late_wakeup() -> Result<()> {
    for action in ["cancel", "changed", "background", "late"] {
        let (mut app, wire, _, _) = setup(0, Some("absent"))?;
        app.press(TWICE).unwrap();
        app.wait_for(&first_round()).unwrap();
        match action {
            "cancel" => app.press(STOP).unwrap(),
            "changed" => app.press("test-remove-pairing").unwrap(),
            "background" => background_and_return(&mut app),
            _ => app.fast_forward(Duration::from_secs(11)).unwrap(),
        }
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for(OPEN).unwrap();
        assert_eq!(wire.requests().len(), 2, "{action}");
        assert!(!app.screen().texts().join("").contains(CLEAR));
        assert!(app.screen().opened_urls().is_empty());
    }
    Ok(())
}

#[test]
fn two_mac_recheck_rejects_partial_and_timed_out_second_round() -> Result<()> {
    for delay in [0, 8] {
        let (mut app, wire, _, _) = setup_rounds((2, delay), move |i| {
            [Some("locked"), (i == 1 || delay != 0).then_some("absent")]
        })?;
        app.press(TWICE).unwrap();
        app.wait_for(&first_round()).unwrap();
        app.fast_forward(Duration::from_secs(5)).unwrap();
        if delay != 0 {
            app.fast_forward(Duration::from_secs(5)).unwrap();
        }
        let screen = app.screen().texts().join("");
        assert!(screen.contains(LOST), "{screen}");
        for old in [LOCK, CLEAR, "两次核对结果", "两次均"] {
            assert!(!screen.contains(old), "{old}");
        }
        app.fast_forward(Duration::from_secs(30)).unwrap();
        app.wait_for(OPEN).unwrap();
        assert_eq!(wire.requests().len(), 4);
        assert!(!app.screen().texts().join("").contains(CLEAR));
    }
    Ok(())
}

const SINGLE: &str = "观察一台 Mac 锁屏";
const SINGLE_LOST: &str = "已停止观察。无法核实所选 Mac，请检查共享、网络和原会话。";

#[component]
fn OneDesktop() -> impl IntoElement {
    ENABLED.set(true);
    EMPTY_START.set(true);
    let pin = wire::Identity::load(&[7; 32]).unwrap().public();
    let saved = json!({"version":3,"sites":[{"host":"watch.example.org","code":format!("{MAC}.{pin}"),"mode":"preview"}]});
    save(Some(&serde_json::to_vec(&saved).unwrap())).unwrap();
    view().flex_1().child(screen(Book::load())).child(
        view()
            .on_press(|| save(None).unwrap())
            .child(text("test-remove-pairing")),
    )
}

fn select_one(app: &mut Headless, site: String) {
    app.press(SINGLE).unwrap();
    app.wait_for("返回连接列表").unwrap();
    app.press(&format!("选择 · {site}")).unwrap();
    app.wait_for(&format!("已选 · {site}")).unwrap();
}

fn single(
    delay: (usize, u64),
    hints: impl Fn(usize) -> Option<&'static str> + Send + Sync + 'static,
) -> Result<(Headless, Arc<StubNetwork>, Server)> {
    one_with_samples(delay, move |i| (hints(i), serde_json::Value::Null))
}

fn one_with_samples(
    delay: (usize, u64),
    hints: impl Fn(usize) -> MockSample + Send + Sync + 'static,
) -> Result<(Headless, Arc<StubNetwork>, Server)> {
    let (mac, route) = mock_mac_with_hints(
        MAC,
        7,
        None,
        Duration::ZERO,
        (delay.0, Duration::from_secs(delay.1)),
        hints,
    )?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<OneDesktop>(),
        [("POST https://watch.example.org/devkey/v2".into(), route)],
    )?;
    app.press("连接设置").unwrap();
    app.wait_for(SINGLE).unwrap();
    assert!(!app.shows(OPEN) && !app.shows(START));
    select_one(&mut app, first());
    assert!(wire.requests().is_empty());
    Ok((app, wire, mac))
}

fn one_report(title: &str, reading: &str) -> String {
    format!(
        "{title} · 请保持测试暂停\n\n所选 Mac · {}\n{reading}",
        first()
    )
}

#[test]
fn one_mac_handoff_discards_hints_and_rechecks_for_relock_without_approval() -> Result<()> {
    let (mut app, wire, mac) = single((0, 0), |i| Some(if i == 2 { "absent" } else { "locked" }))?;
    foreground_request(&mac)?;
    app.press(ONCE).unwrap();
    app.wait_for(&one_report("单次核对", LOCK)).unwrap();
    assert_eq!(wire.requests().len(), 1);
    app.press(HELP).unwrap();
    app.wait_for("选择 devkey-a").unwrap();
    let help = app.screen().texts().join("");
    for hidden in [MAC, "watch.example.org", LOCK, "review build", "允许一次"] {
        assert!(!help.contains(hidden));
    }
    assert!(app.screen().opened_urls().is_empty());
    app.press("选择 devkey-a").unwrap();
    app.press("确认打开 Screens").unwrap();
    app.wait_for("已交给系统处理。请在 Screens 核实原桌面，DevKey 无法确认连接或解锁。")
        .unwrap();
    background_and_return(&mut app);
    app.fast_forward(Duration::from_secs(70)).unwrap();
    app.press(BACK).unwrap();
    app.wait_for(&format!("已选 · {}", first())).unwrap();
    assert!(!app.shows(STOP) && !app.screen().texts().join("").contains(LOCK));
    assert_eq!(wire.requests().len(), 1);
    app.press(TWICE).unwrap();
    app.wait_for(&one_report("首次核对 · 5 秒后复查", CLEAR))
        .unwrap();
    app.fast_forward(Duration::from_secs(4)).unwrap();
    assert_eq!(wire.requests().len(), 2);
    app.fast_forward(Duration::from_secs(1)).unwrap();
    let relock = "第二次报告锁屏 · 请本人连接原桌面";
    app.wait_for(&one_report("两次核对结果", relock)).unwrap();
    assert!(!app.screen().texts().join("").contains("review build"));
    app.fast_forward(Duration::from_secs(11)).unwrap();
    app.wait_for(FOLLOW_UP).unwrap();
    assert!(!app.screen().texts().join("").contains(relock));
    assert_eq!(wire.requests().len(), 3);
    assert_eq!(app.screen().opened_urls(), ["screens://devkey-a"]);
    let guard = mac.lock().unwrap();
    assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
    assert_eq!(guard.1.len(), 3);
    assert_ne!(guard.1[1], guard.1[2]);
    Ok(())
}

#[test]
fn one_mac_observation_reads_only_chosen_site_and_preserves_active_mac() -> Result<()> {
    let (mut app, wire, a, b) = setup_rounds((0, 0), |i| {
        [None, Some(if i == 1 { "locked" } else { "absent" })]
    })?;
    app.press("返回连接列表").unwrap();
    app.wait_for(SINGLE).unwrap();
    select_one(&mut app, second());
    app.press(START_WATCH).unwrap();
    for (i, label) in [(1, LOCK), (2, SEEN)] {
        if i > 1 {
            app.fast_forward(Duration::from_secs(5)).unwrap();
        }
        app.wait_for(&format!(
            "第 {i}/12 次读取 · 请保持测试暂停\n\n所选 Mac · {}\n{label}",
            second()
        ))
        .unwrap();
        assert_eq!(wire.requests().len(), i);
        assert!(!app.screen().texts().join("").contains("watch.example.org"));
        assert!(!app.shows("添加连接") && !app.shows("移除当前连接"));
    }
    assert!(a.lock().unwrap().1.is_empty());
    assert_eq!(b.lock().unwrap().1.len(), 2);
    app.press(STOP).unwrap();
    app.wait_for(OPEN).unwrap();
    assert!(app.shows("移除当前连接"));
    app.press("收起").unwrap();
    app.press("刷新申请").unwrap();
    app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
    assert_eq!(a.lock().unwrap().1.len(), 1);
    assert_eq!(b.lock().unwrap().1.len(), 2);
    Ok(())
}

#[test]
fn one_mac_recheck_stops_on_missing_hint_late_reply_and_interruption() -> Result<()> {
    for fault in ["missing", "late", "background", "removed", "cancel"] {
        let (mut app, wire, _) = single((2, if fault == "late" { 8 } else { 0 }), move |i| {
            if i == 1 {
                Some("absent")
            } else if fault == "missing" {
                None
            } else {
                Some("locked")
            }
        })?;
        app.press(TWICE).unwrap();
        app.wait_for(&one_report("首次核对 · 5 秒后复查", CLEAR))
            .unwrap();
        match fault {
            "background" => background_and_return(&mut app),
            "removed" => app.press("test-remove-pairing").unwrap(),
            "cancel" => app.press(STOP).unwrap(),
            _ => {}
        }
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.fast_forward(Duration::from_secs(12)).unwrap();
        let compare = matches!(fault, "missing" | "late");
        if compare {
            app.wait_for(SINGLE_LOST).unwrap();
        }
        assert_eq!(
            wire.requests().len(),
            if compare { 2 } else { 1 },
            "{fault}"
        );
        let texts = app.screen().texts().join("");
        assert!(
            !texts.contains(CLEAR) && !texts.contains("第二次报告锁屏") && !app.shows(STOP),
            "{fault}"
        );
        assert!(app.screen().opened_urls().is_empty());
    }
    Ok(())
}

#[component]
fn LegacyDesktop() -> impl IntoElement {
    ENABLED.set(true);
    EMPTY_START.set(true);
    let pin = wire::Identity::load(&[7; 32]).unwrap().public();
    let saved = json!(["watch.example.org", format!("{MAC}.{pin}")]);
    save(Some(&serde_json::to_vec(&saved).unwrap())).unwrap();
    screen(Book::load())
}

#[test]
fn one_mac_observation_requires_verified_mode_and_separate_read() -> Result<()> {
    let (mut app, wire, mac) =
        simulated_screen(Duration::ZERO, nsh_engine::Root::of::<LegacyDesktop>())?;
    app.press("连接设置").unwrap();
    app.wait_for("收起").unwrap();
    assert!(!app.shows(SINGLE) && !app.shows(OPEN));
    assert!(wire.requests().is_empty());
    app.press("收起").unwrap();
    app.press("刷新申请").unwrap();
    app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
    app.press("连接设置").unwrap();
    app.wait_for(SINGLE).unwrap();
    select_one(&mut app, first());
    assert!(!app.shows(OPEN));
    assert_eq!(wire.requests().len(), 1);
    assert_eq!(mac.lock().unwrap().1.len(), 1);
    Ok(())
}

fn marked(hint: &'static str, window: u8, episode: u8) -> MockSample {
    let tag = |n: u8| format!("12345678-1234-4000-8000-{n:012}");
    (
        Some(hint),
        json!({"window":tag(window),"episode":tag(episode)}),
    )
}

const DURING: &str = "两次读取间曾报告锁屏 · 现在未见信号，请核对原桌面";

#[test]
fn two_mac_recheck_reports_a_lock_between_clear_samples_only_on_the_matching_mac() -> Result<()> {
    let (mut app, wire, a, b) = setup_samples((0, 0), |i| {
        [
            marked("absent", 10, 11),
            marked("absent", 20, if i == 1 { 21 } else { 22 }),
        ]
    })?;
    for server in [&a, &b] {
        foreground_request(server)?;
    }
    app.press(TWICE).unwrap();
    app.wait_for(STOP).unwrap();
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&second_round("两次均未见锁屏信号 · 仍需核对原桌面", DURING))
        .unwrap();
    let text = app.screen().texts().join("");
    assert!(!text.contains("12345678-") && !text.contains("review build"));
    app.fast_forward(Duration::from_secs(11)).unwrap();
    app.wait_for(FOLLOW_UP).unwrap();
    assert!(!app.screen().texts().join("").contains(DURING));
    assert_eq!(wire.requests().len(), 4);
    for server in [a, b] {
        let guard = server.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
        assert_eq!(guard.1.len(), 2);
    }
    Ok(())
}

#[test]
fn one_mac_watch_remembers_a_sampled_lock_only_until_handoff() -> Result<()> {
    let (mut app, wire, _) = one_with_samples((0, 0), |i| {
        marked(
            "absent",
            10,
            if i == 1 {
                11
            } else if i <= 3 {
                12
            } else {
                13
            },
        )
    })?;
    app.press(START_WATCH).unwrap();
    for (i, reading) in [(1, CLEAR), (2, DURING), (3, SEEN)] {
        if i > 1 {
            app.fast_forward(Duration::from_secs(5)).unwrap();
        }
        app.wait_for(&one_report(&format!("第 {i}/12 次读取"), reading))
            .unwrap();
    }
    app.press(HELP).unwrap();
    app.wait_for(BACK).unwrap();
    assert!(!app.screen().texts().join("").contains("12345678-"));
    app.press(BACK).unwrap();
    app.wait_for(TWICE).unwrap();
    app.press(TWICE).unwrap();
    app.wait_for(&one_report("首次核对 · 5 秒后复查", CLEAR))
        .unwrap();
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&one_report(
        "两次核对结果",
        "两次均未见锁屏信号 · 仍需核对原桌面",
    ))
    .unwrap();
    assert_eq!(wire.requests().len(), 5);
    Ok(())
}

#[test]
fn two_mac_watch_discards_both_readings_on_changed_window_or_inconsistent_markers() -> Result<()> {
    for case in [
        "changed",
        "missing",
        "contradiction",
        "malformed",
        "repeated-lock",
    ] {
        let (mut app, wire, _, _) = setup_samples((0, 0), move |i| {
            let other = match (case, i) {
                ("repeated-lock", 1) => marked("locked", 20, 21),
                ("repeated-lock", _) => marked("locked", 20, 22),
                (_, 1) => marked("absent", 20, 21),
                ("changed", _) => marked("absent", 30, 31),
                ("missing", _) => (Some("absent"), serde_json::Value::Null),
                ("contradiction", _) => marked("locked", 20, 21),
                _ => (Some("absent"), json!({"window":"x","episode":"y"})),
            };
            [marked("absent", 10, if i == 1 { 11 } else { 12 }), other]
        })?;
        app.press(START_WATCH).unwrap();
        app.wait_for(STOP).unwrap();
        app.fast_forward(Duration::from_secs(5)).unwrap();
        if case == "repeated-lock" {
            app.wait_for(&snapshot(
                2,
                DURING,
                "两次读取间再次报告锁屏 · 请本人连接原桌面",
            ))
            .unwrap();
            app.press(STOP).unwrap();
        } else if case == "malformed" {
            app.fast_forward(Duration::from_secs(11)).unwrap();
            app.wait_for(LOST).unwrap();
        } else {
            app.wait_for("无法确认是同一次锁屏共享，已清空读数。请保持测试暂停，核对后重新观察。")
                .unwrap();
        }
        app.wait_for(OPEN).unwrap();
        app.fast_forward(Duration::from_secs(70)).unwrap();
        assert_eq!(wire.requests().len(), 4, "{case}");
        assert!(!app.screen().texts().join("").contains(DURING));
    }
    Ok(())
}

const FILE_LOCKED: &str = "默认文件钥匙串已锁定。请本人核对打包账户和钥匙串。";
const FILE_OPEN: &str = "默认文件钥匙串已解锁。尚未验证签名私钥。";

#[test]
fn build_hint_is_per_mac_transient_and_cannot_authorize() -> Result<()> {
    let (a, one) =
        mock_mac_with_sensors(MAC, 7, None, Duration::ZERO, (0, Duration::ZERO), |_| {
            (marked("absent", 2, 3), json!({"defaultFileLock":"L"}))
        })?;
    let (b, two) =
        mock_mac_with_sensors(OTHER, 8, None, Duration::ZERO, (0, Duration::ZERO), |_| {
            (marked("locked", 4, 5), json!({"defaultFileLock":"U"}))
        })?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [
            ("POST https://watch.example.org/devkey/v2".into(), one),
            ("POST https://second.example.org/devkey/v2".into(), two),
        ],
    )?;
    let clear = format!("上次读取时未见锁屏信号。请核对原桌面，暂勿自动恢复测试。\n{FILE_LOCKED}");
    let locked = format!("上次读取时 Mac 报告锁屏。请本人连接原桌面解锁。\n{FILE_OPEN}");
    app.press("刷新申请").unwrap();
    app.wait_for(&clear).unwrap();
    assert!(!app.screen().texts().join("").contains(FILE_OPEN));
    app.fast_forward(Duration::from_secs(31)).unwrap();
    assert!(!app.shows(&clear));
    let request_a = foreground_request(&a)?;
    let request_b = foreground_request(&b)?;
    app.press("连接设置").unwrap();
    app.press(START).unwrap();
    app.wait_for(FULL).unwrap();
    app.wait_for(&format!(
        "{}\n{clear}",
        label("watch.example.org", MAC, &request_a.scope.check_code())
    ))
    .unwrap();
    app.wait_for(&format!(
        "{}\n{locked}",
        label("second.example.org", OTHER, &request_b.scope.check_code())
    ))
    .unwrap();
    assert!(!app.shows("允许一次"));
    background_and_return(&mut app);
    assert!(!app.screen().texts().join("").contains("默认文件钥匙串"));
    assert_eq!(wire.requests().len(), 3);
    assert_eq!(a.lock().unwrap().1.len(), 2);
    assert_eq!(b.lock().unwrap().1.len(), 1);
    Ok(())
}

#[test]
fn build_hint_handoff_drops_file_state_and_ignores_unsupported_values() -> Result<()> {
    let (mac, route) = mock_mac_with_sensors(
        MAC,
        7,
        None,
        Duration::ZERO,
        (0, Duration::ZERO),
        |i| match i {
            1 => (marked("locked", 2, 3), json!({"defaultFileLock":"L"})),
            2 => (marked("absent", 2, 3), json!({"defaultFileLock":"U"})),
            3 => (
                marked("absent", 2, 3),
                json!({"defaultFileLock":"UNTRUSTED"}),
            ),
            _ => (
                (Some("absent"), serde_json::Value::Null),
                json!({"defaultFileLock":"L"}),
            ),
        },
    )?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<OneDesktop>(),
        [("POST https://watch.example.org/devkey/v2".into(), route)],
    )?;
    app.press("连接设置").unwrap();
    select_one(&mut app, first());
    app.press(ONCE).unwrap();
    app.wait_for(&one_report("单次核对", &format!("{LOCK}\n{FILE_LOCKED}")))
        .unwrap();
    app.press(HELP).unwrap();
    app.wait_for("选择 devkey-a").unwrap();
    assert!(!app.screen().texts().join("").contains(FILE_LOCKED));
    app.press(BACK).unwrap();
    app.wait_for(&format!("已选 · {}", first())).unwrap();
    assert_eq!(wire.requests().len(), 1);
    app.press(TWICE).unwrap();
    app.wait_for(&one_report(
        "首次核对 · 5 秒后复查",
        &format!("{CLEAR}\n{FILE_OPEN}"),
    ))
    .unwrap();
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&one_report(
        "两次核对结果",
        "两次均未见锁屏信号 · 仍需核对原桌面",
    ))
    .unwrap();
    let report = app.screen().texts().join("");
    assert!(!report.contains("UNTRUSTED") && !report.contains("默认文件钥匙串"));
    app.press(HELP).unwrap();
    app.press(BACK).unwrap();
    app.wait_for(&format!("已选 · {}", first())).unwrap();
    app.press(ONCE).unwrap();
    app.wait_for(&one_report("单次核对", CLEAR)).unwrap();
    assert!(!app.screen().texts().join("").contains(FILE_LOCKED));
    assert_eq!(wire.requests().len(), 4);
    assert_eq!(mac.lock().unwrap().1.len(), 4);
    Ok(())
}

#[test]
fn selected_file_is_distinct_from_default_and_stale_or_mixed_labels_are_hidden() -> Result<()> {
    let (a, one) = mock_mac_with_sensors(MAC, 7, None, Duration::ZERO, (0, Duration::ZERO), |n| {
        let v = match n {
            1 => json!({"selectedFileLock":"L"}),
            2 => json!({"selectedFileLock":"U"}),
            3 => json!({"defaultFileLock":"L","selectedFileLock":"U"}),
            _ => json!({"selectedFileLock":"PRIVATE_CANARY"}),
        };
        (marked("absent", 2, 3), v)
    })?;
    let (b, two) =
        mock_mac_with_sensors(OTHER, 8, None, Duration::ZERO, (0, Duration::ZERO), |_| {
            (marked("locked", 4, 5), json!({"defaultFileLock":"L"}))
        })?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [
            ("POST https://watch.example.org/devkey/v2".into(), one),
            ("POST https://second.example.org/devkey/v2".into(), two),
        ],
    )?;
    let selected = "所选钥匙串已锁定。请本人核对打包命令使用的文件。";
    let open = "所选钥匙串已解锁。尚未验证签名私钥。";
    app.press("刷新申请").unwrap();
    app.wait_for(&format!(
        "上次读取时未见锁屏信号。请核对原桌面，暂勿自动恢复测试。\n{selected}"
    ))
    .unwrap();
    background_and_return(&mut app);
    assert!(!app.screen().texts().join("").contains(selected));
    app.press("连接设置").unwrap();
    select_pair(&mut app);
    app.press(START_WATCH).unwrap();
    app.wait_for(&snapshot(
        1,
        &format!("{CLEAR}\n{open}"),
        &format!("{LOCK}\n{FILE_LOCKED}"),
    ))
    .unwrap();
    for round in [2, 3] {
        app.fast_forward(Duration::from_secs(5)).unwrap();
        app.wait_for(&snapshot(round, CLEAR, &format!("{LOCK}\n{FILE_LOCKED}")))
            .unwrap();
        let shown = app.screen().texts().join("");
        assert!(!shown.contains("PRIVATE_CANARY") && !shown.contains(open));
    }
    app.press(STOP).unwrap();
    assert!(!app.screen().texts().join("").contains(FILE_LOCKED));
    assert_eq!(wire.requests().len(), 7);
    assert_eq!(a.lock().unwrap().1.len(), 4);
    assert_eq!(b.lock().unwrap().1.len(), 3);
    Ok(())
}

const FILE_DURING: &str = "两次读取间钥匙串曾锁定，请核对打包结果。";
const FILE_INTERRUPTED: &str = "钥匙串状态无法连续核实，请重新观察。";

fn file_marker(n: u8) -> String {
    format!("efab1234-1234-4000-8000-{n:012}")
}

#[test]
fn paired_recheck_separates_file_and_screen_episodes_per_machine() -> Result<()> {
    let (a, one) = mock_mac_with_sensors(MAC, 7, None, Duration::ZERO, (0, Duration::ZERO), |i| {
        (
            marked("absent", 2, if i == 1 { 3 } else { 4 }),
            json!({"fileLockEpisode":file_marker(1),"defaultFileLock":"U"}),
        )
    })?;
    let (b, two) =
        mock_mac_with_sensors(OTHER, 8, None, Duration::ZERO, (0, Duration::ZERO), |i| {
            (
                marked("absent", 7, 8),
                json!({"fileLockEpisode":file_marker(if i==1 {1} else {2}),"selectedFileLock":"U"}),
            )
        })?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [
            ("POST https://watch.example.org/devkey/v2".into(), one),
            ("POST https://second.example.org/devkey/v2".into(), two),
        ],
    )?;
    app.press("连接设置").unwrap();
    select_pair(&mut app);
    app.press(TWICE).unwrap();
    app.wait_for(STOP).unwrap();
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&second_round(
        &format!("{DURING}\n{FILE_OPEN}"),
        &format!("两次均未见锁屏信号 · 仍需核对原桌面\n所选钥匙串已解锁。尚未验证签名私钥。\n{FILE_DURING}")
    )).unwrap();
    assert!(!app.screen().texts().join("").contains("efab1234-"));
    assert!(app.screen().clipboard().is_none());
    background_and_return(&mut app);
    assert!(!app.screen().texts().join("").contains(FILE_DURING));
    assert_eq!(wire.requests().len(), 4);
    assert_eq!(a.lock().unwrap().1.len(), 2);
    assert_eq!(b.lock().unwrap().1.len(), 2);
    Ok(())
}

#[test]
fn file_watch_tracks_short_locks_and_forgets_them_on_handoff() -> Result<()> {
    let (mac, route) = mock_mac_with_sensors(
        MAC,
        7,
        None,
        Duration::ZERO,
        (0, Duration::ZERO),
        |i| {
            let id = match i {
                1 => 1,
                2 | 3 => 2,
                4 => 3,
                5 => 4,
                _ => 5,
            };
            let locked = matches!(i, 4 | 5);
            (
                marked("absent", 2, 3),
                json!({"fileLockEpisode":file_marker(id),"defaultFileLock":if locked {"L"} else {"U"}}),
            )
        },
    )?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<OneDesktop>(),
        [("POST https://watch.example.org/devkey/v2".into(), route)],
    )?;
    app.press("连接设置").unwrap();
    select_one(&mut app, first());
    app.press(START_WATCH).unwrap();
    for (n, file) in [
        (1, FILE_OPEN.into()),
        (2, format!("{FILE_OPEN}\n{FILE_DURING}")),
        (
            3,
            format!("{FILE_OPEN}\n本轮观察中钥匙串曾锁定，请核对打包结果。"),
        ),
        (4, FILE_LOCKED.into()),
        (5, format!("{FILE_LOCKED}\n两次读取间钥匙串再次锁定。")),
    ] {
        if n > 1 {
            app.fast_forward(Duration::from_secs(5)).unwrap();
        }
        app.wait_for(&one_report(
            &format!("第 {n}/12 次读取"),
            &format!("{CLEAR}\n{file}"),
        ))
        .unwrap();
    }
    app.press(HELP).unwrap();
    app.wait_for(BACK).unwrap();
    assert!(!app.screen().texts().join("").contains(FILE_LOCKED));
    app.press(BACK).unwrap();
    app.wait_for(TWICE).unwrap();
    app.press(TWICE).unwrap();
    app.wait_for(&one_report(
        "首次核对 · 5 秒后复查",
        &format!("{CLEAR}\n{FILE_OPEN}"),
    ))
    .unwrap();
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(&one_report(
        "两次核对结果",
        &format!("两次均未见锁屏信号 · 仍需核对原桌面\n{FILE_OPEN}"),
    ))
    .unwrap();
    assert_eq!(wire.requests().len(), 7);
    assert_eq!(mac.lock().unwrap().1.len(), 7);
    Ok(())
}

#[test]
fn inconsistent_file_history_hides_file_readings_without_hiding_a_desktop_lock() -> Result<()> {
    for fault in [
        "missing",
        "different",
        "invalid",
        "copied",
        "mixed",
        "contradiction",
    ] {
        let (_, route) = mock_mac_with_sensors(
            MAC,
            7,
            None,
            Duration::ZERO,
            (0, Duration::ZERO),
            move |i| {
                let mut file = json!({"defaultFileLock":"U","fileLockEpisode":file_marker(1)});
                if i == 2 {
                    match fault {
                        "missing" => file = json!({"defaultFileLock":"U"}),
                        "different" => {
                            file = json!({"selectedFileLock":"U","fileLockEpisode":file_marker(2)})
                        }
                        "invalid" => file["fileLockEpisode"] = json!("PRIVATE_CANARY"),
                        "copied" => {
                            file["fileLockEpisode"] = marked("locked", 2, 4).1["window"].clone()
                        }
                        "mixed" => file["selectedFileLock"] = json!("L"),
                        "contradiction" => file["defaultFileLock"] = json!("L"),
                        _ => unreachable!(),
                    }
                }
                (
                    if i == 1 {
                        marked("absent", 2, 3)
                    } else {
                        marked("locked", 2, 4)
                    },
                    file,
                )
            },
        )?;
        let (mut app, wire) = start_screen(
            nsh_engine::Root::of::<OneDesktop>(),
            [("POST https://watch.example.org/devkey/v2".into(), route)],
        )?;
        app.press("连接设置").unwrap();
        select_one(&mut app, first());
        app.press(START_WATCH).unwrap();
        app.wait_for(&one_report(
            "第 1/12 次读取",
            &format!("{CLEAR}\n{FILE_OPEN}"),
        ))
        .unwrap();
        for i in 2..=3 {
            app.fast_forward(Duration::from_secs(5)).unwrap();
            app.wait_for(&one_report(
                &format!("第 {i}/12 次读取"),
                &format!("{LOCK}\n{FILE_INTERRUPTED}"),
            ))
            .unwrap();
            let text = app.screen().texts().join("");
            assert!(
                !text.contains("PRIVATE_CANARY")
                    && !text.contains(FILE_OPEN)
                    && !text.contains(FILE_LOCKED)
            );
        }
        app.press(STOP).unwrap();
        assert_eq!(wire.requests().len(), 3);
    }
    Ok(())
}
