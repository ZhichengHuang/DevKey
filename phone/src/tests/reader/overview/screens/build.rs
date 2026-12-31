use super::*;

const DEFAULT: &str = "复查桌面和默认钥匙串 15 秒";
const SELECTED: &str = "复查桌面和所选钥匙串 15 秒";
const CLEAR_INTERVAL: &str = "至少 15 秒内未见锁屏或钥匙串锁定提示";
const FILE_STOP: &str = "复查期间钥匙串曾锁定";
const MISSING: &str = "无法连续核实桌面与钥匙串";
const BREAK: Duration = Duration::from_secs(5);

fn setup_build(
    delay: (usize, u64),
    samples: impl Fn(usize) -> (MockSample, serde_json::Value) + Send + Sync + 'static,
) -> Result<(Headless, Arc<StubNetwork>, Server)> {
    let (mac, route) = mock_mac_with_sensors(
        MAC,
        7,
        None,
        Duration::ZERO,
        (delay.0, Duration::from_secs(delay.1)),
        samples,
    )?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<OneDesktop>(),
        [("POST https://watch.example.org/devkey/v2".into(), route)],
    )?;
    app.press("连接设置").unwrap();
    select_one(&mut app, first());
    assert!(app.shows(DEFAULT) && app.shows(SELECTED));
    assert!(wire.requests().is_empty());
    Ok((app, wire, mac))
}

fn file(selected: bool, state: &str, episode: u8) -> serde_json::Value {
    let key = if selected {
        "selectedFileLock"
    } else {
        "defaultFileLock"
    };
    json!({(key):state,"fileLockEpisode":file_marker(episode)})
}

#[test]
fn requires_four_new_reads_of_the_chosen_file_kind_after_handoff() -> Result<()> {
    for (selected, action, label) in [
        (false, DEFAULT, FILE_OPEN),
        (true, SELECTED, "所选钥匙串已解锁。尚未验证签名私钥。"),
    ] {
        let (mut app, wire, mac) = setup_build((0, 0), move |i| {
            if i == 1 {
                (marked("locked", 1, 2), file(selected, "L", 1))
            } else {
                (marked("absent", 3, 4), file(selected, "U", 2))
            }
        })?;
        foreground_request(&mac)?;
        app.press(ONCE).unwrap();
        app.wait_for(HELP).unwrap();
        app.press(HELP).unwrap();
        app.wait_for(BACK).unwrap();
        background_and_return(&mut app);
        app.press(BACK).unwrap();
        app.wait_for(action).unwrap();
        assert_eq!(wire.requests().len(), 1);
        app.press(action).unwrap();
        app.wait_for(STOP).unwrap();
        for i in 1..=4 {
            let text = app.screen().texts().join("");
            assert!(
                text.contains(&format!("打包复查 · 第 {i}/4 次")) && text.contains(label),
                "{text}"
            );
            assert_eq!(text.contains(CLEAR_INTERVAL), i == 4);
            for hidden in [
                LOCK,
                FILE_STOP,
                "efab1234-",
                "12345678-",
                "review build",
                "允许一次",
            ] {
                assert!(!text.contains(hidden));
            }
            app.fast_forward(Duration::from_secs(4)).unwrap();
            assert_eq!(wire.requests().len(), i + 1);
            if i < 4 {
                app.fast_forward(Duration::from_secs(1)).unwrap();
            }
        }
        app.fast_forward(Duration::from_secs(6)).unwrap();
        app.wait_for(SINGLE).unwrap();
        assert!(!app.screen().texts().join("").contains(label));
        assert!(app.screen().opened_urls().is_empty());
        let guard = mac.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
        assert_eq!(guard.1.len(), 5);
        assert!(guard.1.windows(2).all(|v| v[0] != v[1]));
    }
    Ok(())
}

#[test]
fn stops_on_current_or_between_read_locks_of_either_kind() -> Result<()> {
    for (at, case, warning) in [
        (1, "file", FILE_LOCKED),
        (2, "file", FILE_LOCKED),
        (4, "short-file", FILE_DURING),
        (1, "screen", LOCK),
        (2, "short-screen", DURING),
        (3, "both", LOCK),
        (2, "no-file", LOCK),
    ] {
        let (mut app, wire, _) = setup_build((0, 0), move |i| {
            if i < at {
                return (marked("absent", 1, 2), file(false, "U", 1));
            }
            match case {
                "file" => (marked("absent", 1, 2), file(false, "L", 2)),
                "short-file" => (marked("absent", 1, 2), file(false, "U", 2)),
                "short-screen" => (marked("absent", 1, 3), file(false, "U", 1)),
                "both" => (marked("locked", 1, 3), file(false, "L", 2)),
                "no-file" => (marked("locked", 1, 3), json!(null)),
                _ => (marked("locked", 1, 3), file(false, "U", 1)),
            }
        })?;
        app.press(DEFAULT).unwrap();
        app.wait_for(STOP).unwrap();
        for _ in 1..at {
            app.fast_forward(BREAK).unwrap();
        }
        let text = app.screen().texts().join("");
        assert!(
            text.contains(warning) && !text.contains(CLEAR_INTERVAL),
            "{case}: {text}"
        );
        if case == "both" {
            assert!(text.contains(FILE_LOCKED));
        }
        if case == "file" || case == "short-file" {
            assert!(text.contains(FILE_STOP));
        }
        if case == "no-file" {
            assert!(text.contains(MISSING));
        }
        app.fast_forward(Duration::from_secs(35)).unwrap();
        app.wait_for(SINGLE).unwrap();
        assert_eq!(wire.requests().len(), at);
        assert!(app.screen().opened_urls().is_empty());
    }
    Ok(())
}

#[test]
fn never_substitutes_another_file_or_assumes_a_legacy_sample_is_stable() -> Result<()> {
    for (at, bad) in [
        (1, file(false, "U", 1)),
        (2, file(false, "U", 1)),
        (2, json!({"selectedFileLock":"U"})),
        (
            2,
            json!({"selectedFileLock":"U","defaultFileLock":"U","fileLockEpisode":file_marker(1)}),
        ),
        (
            2,
            json!({"selectedFileLock":"U","fileLockEpisode":"12345678-1234-4000-8000-000000000001"}),
        ),
        (2, file(true, "L", 1)), // unchanged episode conflicts with unlocked -> locked
        (3, json!(null)),
        (4, file(true, "path-like input", 1)),
    ] {
        let (mut app, wire, _) = setup_build((0, 0), move |i| {
            (
                marked("absent", 1, 2),
                if i < at {
                    file(true, "U", 1)
                } else {
                    bad.clone()
                },
            )
        })?;
        app.press(SELECTED).unwrap();
        for _ in 1..at {
            app.fast_forward(BREAK).unwrap();
        }
        app.wait_for(SINGLE).unwrap();
        let text = app.screen().texts().join("");
        assert!(text.contains(MISSING), "{text}");
        for hidden in [
            CLEAR_INTERVAL,
            FILE_OPEN,
            "所选钥匙串已解锁",
            "path-like input",
            CLEAR,
        ] {
            assert!(!text.contains(hidden));
        }
        app.fast_forward(Duration::from_secs(60)).unwrap();
        assert_eq!(wire.requests().len(), at);
    }
    Ok(())
}

#[test]
fn rejects_pair_mode_and_cancels_on_interruption_or_late_read() -> Result<()> {
    let (app, wire, _, _) =
        setup_samples((0, 0), |_| [marked("absent", 1, 2), marked("absent", 3, 4)])?;
    assert!(!app.shows(DEFAULT) && !app.shows(SELECTED));
    assert!(wire.requests().is_empty());
    for event in [
        "background",
        "change",
        "stop",
        "late",
        "restart",
        "downgrade",
    ] {
        let delay = if event == "late" { 7 } else { 0 };
        let (mut app, wire, _) = setup_build((2, delay), move |i| {
            let screen = match (event, i) {
                ("restart", 2) => marked("absent", 3, 4),
                ("downgrade", 2) => (Some("absent"), json!(null)),
                _ => marked("absent", 1, 2),
            };
            (screen, file(false, "U", 1))
        })?;
        app.press(DEFAULT).unwrap();
        app.wait_for(STOP).unwrap();
        match event {
            "background" => background_and_return(&mut app),
            "change" => app.press("test-remove-pairing").unwrap(),
            "stop" => app.press(STOP).unwrap(),
            _ => app.fast_forward(BREAK).unwrap(),
        }
        app.fast_forward(Duration::from_secs(60)).unwrap();
        app.wait_for(SINGLE).unwrap();
        let text = app.screen().texts().join("");
        assert!(!text.contains(FILE_OPEN) && !text.contains(CLEAR_INTERVAL));
        assert_eq!(
            wire.requests().len(),
            if matches!(event, "restart" | "late" | "downgrade") {
                2
            } else {
                1
            }
        );
    }
    Ok(())
}
