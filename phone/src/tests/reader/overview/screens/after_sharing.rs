use super::*;

const RECHECK: &str = "断开后复查 15 秒";
const FINISHED: &str = "至少 15 秒内未见锁屏提示。仍需本人核对原桌面和签名状态。";
const HALT: &str = "发现锁屏，已停止复查。请核对上方对应的 Mac。";
const GAP: &str = "无法连续核实锁屏提示";
const BREAK: Duration = Duration::from_secs(5);

#[test]
fn uses_four_fresh_paired_reads_after_return_without_grant_or_restart() -> Result<()> {
    let (mut app, wire, a, b) = setup_samples((0, 0), |i| {
        if i == 1 {
            [marked("absent", 1, 2), marked("locked", 3, 4)]
        } else {
            [marked("absent", 10, 11), marked("absent", 20, 21)]
        }
    })?;
    for mac in [&a, &b] {
        foreground_request(mac)?;
    }
    app.press(ONCE).unwrap();
    app.wait_for(HELP).unwrap();
    app.press(HELP).unwrap();
    app.wait_for("选择 devkey-b").unwrap();
    app.press("选择 devkey-b").unwrap();
    app.press("确认打开 Screens").unwrap();
    app.wait_for("已交给系统处理。请在 Screens 核实原桌面，DevKey 无法确认连接或解锁。")
        .unwrap();
    background_and_return(&mut app);
    app.press(BACK).unwrap();
    app.wait_for(RECHECK).unwrap();
    assert_eq!(wire.requests().len(), 2);
    app.press(RECHECK).unwrap();
    for i in 1..=4 {
        let title = format!("断开后复查 · 第 {i}/4 次 · 请保持测试暂停");
        let end = if i == 4 {
            format!("\n\n{FINISHED}")
        } else {
            String::new()
        };
        app.wait_for(&format!(
            "{title}\n\nA · {}\n{CLEAR}\n\nB · {}\n{CLEAR}{end}",
            first(),
            second()
        ))
        .unwrap();
        let text = app.screen().texts().join("");
        for secret in [LOCK, "review build", "12345678-", "允许一次"] {
            assert!(!text.contains(secret));
        }
        app.fast_forward(Duration::from_secs(4)).unwrap();
        assert_eq!(wire.requests().len(), (i + 1) * 2);
        if i < 4 {
            app.fast_forward(Duration::from_secs(1)).unwrap();
        }
    }
    app.fast_forward(Duration::from_secs(6)).unwrap();
    app.wait_for(OPEN).unwrap();
    assert!(!app.screen().texts().join("").contains(CLEAR));
    app.fast_forward(Duration::from_secs(60)).unwrap();
    assert_eq!(wire.requests().len(), 10);
    assert_eq!(app.screen().opened_urls(), ["screens://devkey-b"]);
    for mac in [a, b] {
        let guard = mac.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
        assert_eq!(guard.1.len(), 5);
        assert!(guard.1.windows(2).all(|v| v[0] != v[1]));
    }
    Ok(())
}

#[test]
fn stops_at_first_current_or_transient_lock_on_either_mac() -> Result<()> {
    for (side, at, transient) in [(0, 1, false), (1, 2, false), (1, 3, true), (0, 4, true)] {
        let (mut app, wire, _, _) = setup_samples((0, 0), move |i| {
            let mut pair = [marked("absent", 1, 2), marked("absent", 3, 4)];
            if i >= at {
                pair[side] = marked(
                    if transient { "absent" } else { "locked" },
                    if side == 0 { 1 } else { 3 },
                    5,
                );
            }
            pair
        })?;
        app.press(RECHECK).unwrap();
        app.wait_for(STOP).unwrap();
        for _ in 1..at {
            app.fast_forward(BREAK).unwrap();
        }
        let screen = app.screen().texts().join("");
        let note = if transient { DURING } else { LOCK };
        let affected = if side == 0 { first() } else { second() };
        assert!(screen.contains(&format!("{affected}\n{note}")), "{screen}");
        assert!(screen.contains(HALT) && !screen.contains(FINISHED));
        app.fast_forward(Duration::from_secs(20)).unwrap();
        app.wait_for(OPEN).unwrap();
        assert_eq!(wire.requests().len(), at * 2);
        assert!(app.screen().opened_urls().is_empty());
    }
    Ok(())
}

#[test]
fn no_partial_result_on_legacy_changed_missing_or_late_peer() -> Result<()> {
    for fault in ["legacy", "changed", "downgrade", "missing", "late"] {
        let delay = if fault == "late" { 8 } else { 0 };
        let (mut app, wire, _, _) = setup_samples((2, delay), move |i| {
            let peer = match fault {
                "legacy" => (Some("absent"), json!(null)),
                "changed" if i == 2 => marked("absent", 5, 6),
                "downgrade" if i == 2 => (Some("absent"), json!(null)),
                "missing" if i == 2 => (None, json!(null)),
                _ => marked("absent", 3, 4),
            };
            [marked("absent", 1, 2), peer]
        })?;
        app.press(RECHECK).unwrap();
        if fault != "legacy" {
            app.wait_for(STOP).unwrap();
            app.fast_forward(BREAK).unwrap();
        }
        if delay != 0 {
            app.fast_forward(BREAK).unwrap();
        }
        app.wait_for(OPEN).unwrap();
        let text = app.screen().texts().join("");
        assert!(
            text.contains(GAP) || text.contains("无法确认是同一次锁屏共享"),
            "{text}"
        );
        assert!(!text.contains(CLEAR) && !text.contains(FINISHED));
        app.fast_forward(Duration::from_secs(60)).unwrap();
        assert_eq!(wire.requests().len(), if fault == "legacy" { 2 } else { 4 });
    }
    Ok(())
}

#[test]
fn one_mac_recheck_cancels_on_interrupt_or_missed_round() -> Result<()> {
    for action in ["stop", "background", "change", "late"] {
        let (mut app, wire, _) = one_with_samples((0, 0), |_| marked("absent", 1, 2))?;
        app.press(RECHECK).unwrap();
        app.wait_for(STOP).unwrap();
        app.fast_forward(BREAK).unwrap();
        assert_eq!(wire.requests().len(), 2);
        match action {
            "stop" => app.press(STOP).unwrap(),
            "background" => background_and_return(&mut app),
            "change" => app.press("test-remove-pairing").unwrap(),
            _ => app.fast_forward(Duration::from_secs(11)).unwrap(),
        }
        app.fast_forward(Duration::from_secs(60)).unwrap();
        app.wait_for(SINGLE).unwrap();
        assert_eq!(wire.requests().len(), 2);
        assert!(!app.screen().texts().join("").contains(CLEAR));
    }
    Ok(())
}

#[test]
fn one_mac_retains_short_keychain_lock_warning_until_report_expires() -> Result<()> {
    let (mac, route) =
        mock_mac_with_sensors(MAC, 7, None, Duration::ZERO, (0, Duration::ZERO), |i| {
            (
                marked("absent", 2, 3),
                json!({"selectedFileLock":"U","fileLockEpisode":file_marker(if i<3 {1} else {2})}),
            )
        })?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<OneDesktop>(),
        [("POST https://watch.example.org/devkey/v2".into(), route)],
    )?;
    app.press("连接设置").unwrap();
    select_one(&mut app, first());
    app.press(RECHECK).unwrap();
    app.wait_for(STOP).unwrap();
    for _ in 1..4 {
        app.fast_forward(BREAK).unwrap();
    }
    let text = app.screen().texts().join("");
    assert!(
        text.contains(FINISHED) && text.contains("本轮观察中钥匙串曾锁定"),
        "{text}"
    );
    assert!(!text.contains("efab1234-"));
    app.fast_forward(Duration::from_secs(10)).unwrap();
    app.wait_for(SINGLE).unwrap();
    assert!(!app.screen().texts().join("").contains("钥匙串曾锁定"));
    assert_eq!(wire.requests().len(), 4);
    assert_eq!(mac.lock().unwrap().1.len(), 4);
    Ok(())
}
