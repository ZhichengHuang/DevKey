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
    let (a, one) = mock_mac_with_hints(
        MAC,
        7,
        None,
        Duration::ZERO,
        (1, Duration::from_secs(delay)),
        |i| Some(if i == 1 { "locked" } else { "absent" }),
    )?;
    let (b, two) = mock_mac_with_hints(
        OTHER,
        8,
        None,
        Duration::ZERO,
        (0, Duration::ZERO),
        move |i| if i == 1 { other } else { Some("locked") },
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
        let expected = if delay == 0 {
            snapshot(1, LOCK, "未收到锁屏提示 · 请检查限时共享")
        } else {
            app.fast_forward(Duration::from_secs(6)).unwrap();
            snapshot(1, "无法核实 · 请检查连接和服务", CLEAR)
        };
        app.wait_for(&format!("{expected}\n\n{LOST}")).unwrap();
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
