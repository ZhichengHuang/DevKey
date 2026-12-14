// Two encrypted Mac authorities, one iPhone reader, no live network.
use super::*;

const OTHER: &str = "00000000-0000-4000-8000-000000000002";
const START: &str = "汇总全部申请";
const FULL: &str = "本次快照 · 已统计 2/2 个连接 · 待审批 2 条";
const PARTIAL: &str = "仅统计 1/2 个连接 · 已核实待审批 1 条";

#[component]
fn MultiMac() -> impl IntoElement {
    ENABLED.set(true);
    EMPTY_START.set(true);
    let site = |host: &str, mac: &str, seed| {
        let pin = wire::Identity::load(&[seed; 32]).unwrap().public();
        json!({"host":host,"code":format!("{mac}.{pin}"),"mode":"preview"})
    };
    let payload = json!({"version":3,"sites":[site("watch.example.org",MAC,7),site("second.example.org",OTHER,8)]});
    save(Some(&serde_json::to_vec(&payload).unwrap())).unwrap();
    view().flex_1().child(screen(Book::load())).child(
        view()
            .on_press(|| save(None).unwrap())
            .child(text("test-remove-pairing")),
    )
}

fn two(delay: u64) -> Result<(Headless, Arc<StubNetwork>, Server, Server)> {
    let (a, first) = mock_mac(
        MAC,
        7,
        None,
        Duration::ZERO,
        (1, Duration::from_secs(delay)),
    )?;
    let (b, second) = mock_mac(OTHER, 8, None, Duration::ZERO, (1, Duration::ZERO))?;
    let (mut app, network) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [
            ("POST https://watch.example.org/devkey/v2".into(), first),
            ("POST https://second.example.org/devkey/v2".into(), second),
        ],
    )?;
    app.press("连接设置").unwrap();
    app.wait_for(START).unwrap();
    assert!(network.requests().is_empty());
    Ok((app, network, a, b))
}

fn label(host: &str, mac: &str, code: &str) -> String {
    format!("预览服务 · {host}\n{mac}\n待审批 1 · 已批准或执行中 0\n核对码 {code}")
}

#[test]
fn summary_never_grants_and_selected_mac_needs_a_fresh_read() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    let one = foreground_request(&a)?;
    let two = foreground_request(&b)?;
    app.press(START).unwrap();
    app.wait_for(FULL).unwrap();
    let first = label("watch.example.org", MAC, &one.scope.check_code());
    let second = label("second.example.org", OTHER, &two.scope.check_code());
    assert!(app.shows(&first) && app.shows(&second));
    for private in [
        "拒绝",
        "允许一次 · 60 秒内开始",
        "review build",
        &two.scope.id,
        &one.scope.id,
    ] {
        assert!(!app.screen().texts().iter().any(|t| t.contains(private)));
    }
    assert_eq!(wire.requests().len(), 2);
    for server in [&a, &b] {
        let guard = server.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
        assert_eq!(guard.1.len(), 1);
        assert!(guard.1[0].contains(':'));
    }
    app.press(&second).unwrap();
    assert!(!app.shows(FULL) && !app.shows("拒绝"));
    assert_eq!(wire.requests().len(), 2);
    b.lock().unwrap().0.finish(&two.scope.session);
    let replacement = foreground_request(&b)?;
    app.press("刷新申请").unwrap();
    app.wait_for(&describe(&replacement)).unwrap();
    assert!(!app.shows(&describe(&two)));
    app.press("拒绝").unwrap();
    app.wait_for(&format!(
        "Mac 已确认 · 已拒绝 · 核对码 {}。请刷新查看状态",
        replacement.scope.check_code()
    ))
    .unwrap();
    assert_eq!(
        a.lock().unwrap().0.snapshot()["grants"][0]["state"],
        "waiting"
    );
    assert_eq!(
        b.lock().unwrap().0.snapshot()["grants"][0]["state"],
        "denied"
    );
    assert_eq!(wire.requests().len(), 4);
    Ok(())
}

#[test]
fn timeout_is_partial_late_results_are_discarded_and_snapshot_expires() -> Result<()> {
    let (mut app, wire, a, b) = two(9)?;
    foreground_request(&a)?;
    foreground_request(&b)?;
    app.press(START).unwrap();
    app.wait_for("停止汇总").unwrap();
    assert_eq!(wire.requests().len(), 1);
    app.fast_forward(Duration::from_secs(5)).unwrap();
    app.wait_for(PARTIAL).unwrap();
    assert!(app.shows(&format!(
        "预览服务 · watch.example.org\n{MAC}\n未能核实，请单独刷新"
    )));
    app.fast_forward(Duration::from_secs(5)).unwrap();
    assert!(app.shows(PARTIAL));
    app.fast_forward(Duration::from_secs(50)).unwrap();
    app.wait_for("快照已过期，请重新汇总").unwrap();
    assert!(!app.shows(PARTIAL));
    assert_eq!(wire.requests().len(), 2);
    app.press(START).unwrap();
    app.wait_for(FULL).unwrap();
    assert_eq!(wire.requests().len(), 4);
    background_and_return(&mut app);
    assert!(!app.shows(FULL));
    assert_eq!(wire.requests().len(), 4);
    Ok(())
}

#[test]
fn interruption_cancels_remaining_reads_and_never_resumes() -> Result<()> {
    use nsh_core::platform::{Network, NetworkKind};
    for reason in [
        "cancel",
        "background",
        "switch",
        "offline",
        "constrained",
        "accounts",
    ] {
        let (mut app, wire, a, b) = two(3)?;
        foreground_request(&a)?;
        foreground_request(&b)?;
        app.press(START).unwrap();
        app.wait_for("停止汇总").unwrap();
        match reason {
            "cancel" => app.press("停止汇总").unwrap(),
            "background" => background_and_return(&mut app),
            "switch" => app
                .press(&format!("预览服务 · second.example.org\n{OTHER}"))
                .unwrap(),
            "accounts" => app.press("独立部署账号设置").unwrap(),
            _ => {
                app.set_environment("unavailable", |env| {
                    env.network = if reason == "offline" {
                        Network::new(NetworkKind::None)
                    } else {
                        Network::new(NetworkKind::Cellular).constrained(true)
                    }
                })
                .unwrap();
                app.set_environment("back", |env| env.network = Network::new(NetworkKind::Wifi))
                    .unwrap();
            }
        }
        app.fast_forward(Duration::from_secs(10)).unwrap();
        assert_eq!(wire.requests().len(), 1, "{reason}");
        assert!(b.lock().unwrap().1.is_empty());
        assert!(!app.shows(FULL) && !app.shows("停止汇总") && !app.shows("拒绝"));
    }
    Ok(())
}

#[test]
fn pairing_change_during_read_discards_the_snapshot_and_stops() -> Result<()> {
    let (mut app, wire, a, b) = two(3)?;
    foreground_request(&a)?;
    foreground_request(&b)?;
    app.press(START).unwrap();
    app.wait_for("停止汇总").unwrap();
    app.press("test-remove-pairing").unwrap();
    app.fast_forward(Duration::from_secs(4)).unwrap();
    app.wait_for("无法核实已保存的连接，请重新打开应用核对。")
        .unwrap();
    app.press(START).unwrap();
    app.fast_forward(Duration::from_secs(10)).unwrap();
    assert_eq!(wire.requests().len(), 1);
    assert!(b.lock().unwrap().1.is_empty());
    assert!(!app.shows(FULL) && !app.shows("拒绝"));
    Ok(())
}

#[test]
fn stopped_macs_are_not_counted_as_empty_or_pending() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    foreground_request(&a)?;
    foreground_request(&b)?;
    a.lock().unwrap().0.stop();
    app.press(START).unwrap();
    app.wait_for(PARTIAL).unwrap();
    assert!(
        app.screen()
            .texts()
            .iter()
            .any(|text| text.contains("Mac 已停止授权"))
    );
    b.lock().unwrap().0.stop();
    app.press(START).unwrap();
    app.wait_for("未取得可统计的申请，请逐项核对连接").unwrap();
    assert!(!app.shows(PARTIAL));
    assert_eq!(wire.requests().len(), 4);
    Ok(())
}
