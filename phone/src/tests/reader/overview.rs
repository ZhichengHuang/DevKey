// Two encrypted Mac authorities, one iPhone reader, no live network.
mod declarations;
mod screens;
use super::*;

pub(super) const OTHER: &str = "00000000-0000-4000-8000-000000000002";
const START: &str = "汇总全部申请";
const FULL: &str = "本次快照 · 已统计 2/2 个连接 · 待审批 2 条";
const PARTIAL: &str = "仅统计 1/2 个连接 · 已核实待审批 1 条";

#[component]
pub(super) fn MultiMac() -> impl IntoElement {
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
    two_with_delay(delay, Duration::ZERO)
}
fn two_with_delay(
    delay: u64,
    approval: Duration,
) -> Result<(Headless, Arc<StubNetwork>, Server, Server)> {
    let (a, first) = mock_mac(MAC, 7, None, approval, (1, Duration::from_secs(delay)))?;
    let (b, second) = mock_mac(OTHER, 8, None, approval, (1, Duration::ZERO))?;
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
fn decision_destination_follows_only_the_selected_mac_for_identical_projects() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    let first = foreground_request(&a)?;
    let second = foreground_request(&b)?;
    assert_eq!(first.scope.project, second.scope.project);
    assert_eq!(first.scope.operation, second.scope.operation);
    let pair = |host, mac, seed| {
        let pin = wire::Identity::load(&[seed; 32]).unwrap().public();
        devkey_protocol::pairing::Pairing::new(host, &format!("{mac}.{pin}"), false).unwrap()
    };
    let one = pair("watch.example.org", MAC, 7);
    let two = pair("second.example.org", OTHER, 8);
    for (next, prior, selected, row) in [(false, &two, &one, &first), (true, &one, &two, &second)] {
        select_mac(&mut app, next);
        assert!(!app.shows("本次决定发往"));
        app.press("刷新申请").unwrap();
        app.wait_for(&selected.summary()).unwrap();
        app.wait_for(&format!(
            "核对码 {}\n申请 {}",
            row.scope.check_code(),
            row.scope.id
        ))
        .unwrap();
        assert!(app.shows("本次决定发往") && app.shows("拒绝"));
        assert!(!app.shows(crate::review::SIMILAR));
        for secret in [
            prior.fingerprint(),
            selected.code().split_once('.').unwrap().1.to_owned(),
        ] {
            assert!(!app.screen().texts().iter().any(|t| t.contains(&secret)));
        }
        app.press("连接设置").unwrap();
        app.wait_for(START).unwrap();
        assert!(!app.shows("本次决定发往") && !app.shows("拒绝"));
    }
    assert_eq!(wire.requests().len(), 2);
    for server in [a, b] {
        assert_eq!(
            server.lock().unwrap().0.snapshot()["grants"][0]["state"],
            "waiting"
        );
    }
    Ok(())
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

const KEEP: &str = "切换连接时保留最近决定";
const CLEAR: &str = "关闭并清空所有连接的查询入口";

fn select_mac(app: &mut Headless, second: bool) {
    let label = if second {
        format!("预览服务 · second.example.org\n{OTHER}")
    } else {
        format!("预览服务 · watch.example.org\n{MAC}")
    };
    app.press(&label).unwrap();
    app.wait_for("刷新申请").unwrap();
}

fn denied(app: &mut Headless, server: &Server) -> Result<Entry> {
    let e = foreground_request(server)?;
    app.press("刷新申请").unwrap();
    app.wait_for(&describe(&e)).unwrap();
    app.press("拒绝").unwrap();
    app.wait_for(&format!("核实上次决定 · {}", e.scope.check_code()))
        .unwrap();
    server.lock().unwrap().0.finish(&e.scope.session);
    Ok(e)
}

fn lookup(e: &Entry) -> String {
    format!(
        "核实 · {} · 拒绝\nservice.restart\n申请 {}",
        e.scope.check_code(),
        e.scope.id
    )
}

#[test]
fn retained_history_only_queries_the_reselected_mac_after_explicit_choice() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    select_mac(&mut app, false);
    let first = denied(&mut app, &a)?;
    app.press("最近决定 · 1").unwrap();
    app.press(KEEP).unwrap();
    app.wait_for(CLEAR).unwrap();
    app.press("连接设置").unwrap();
    select_mac(&mut app, true);
    assert!(!app.shows("最近决定 · 1"));
    let second = denied(&mut app, &b)?;
    assert_eq!(wire.requests().len(), 4);
    for (index, (is_b, own, other)) in [(false, &first, &second), (true, &second, &first)]
        .into_iter()
        .enumerate()
    {
        app.press("连接设置").unwrap();
        select_mac(&mut app, is_b);
        app.wait_for("最近决定 · 1").unwrap();
        assert!(!app.shows(&format!("核实上次决定 · {}", own.scope.check_code())));
        app.press("最近决定 · 1").unwrap();
        app.wait_for(&lookup(own)).unwrap();
        assert!(!app.shows(&lookup(other)) && !app.shows("拒绝"));
        assert_eq!(wire.requests().len(), 4 + index);
        app.press(&lookup(own)).unwrap();
        app.wait_for(&format!(
            "Mac 已收到「拒绝」 · 核对码 {}\n申请 {}\n授权状态 · 已拒绝\n预览模拟 · 本申请暂无重启尝试记录。",
            own.scope.check_code(),
            own.scope.id
        ))
        .unwrap();
        assert_eq!(wire.requests().len(), 5 + index);
    }
    for server in [a, b] {
        let lock = server.lock().unwrap();
        assert_eq!(lock.1.len(), 3);
        assert_eq!(lock.1[2].split(':').count(), 3);
        assert_eq!(lock.0.snapshot()["grants"], json!([]));
    }
    app.press("最近决定 · 1").unwrap();
    app.press(CLEAR).unwrap();
    assert!(!app.shows("最近决定 · 1"));
    app.press("连接设置").unwrap();
    app.wait_for(KEEP).unwrap();
    select_mac(&mut app, false);
    assert!(!app.shows("最近决定 · 1"));
    assert_eq!(wire.requests().len(), 6);
    Ok(())
}

#[test]
fn retained_history_never_extends_deadline_or_survives_lost_pairing() -> Result<()> {
    for reason in ["expiry", "changed", "disabled", "default"] {
        let (mut app, wire, a, _) = two(0)?;
        if reason != "default" {
            app.press(KEEP).unwrap();
        }
        select_mac(&mut app, false);
        let first = denied(&mut app, &a)?;
        app.press("连接设置").unwrap();
        select_mac(&mut app, true);
        assert!(!app.shows("最近决定 · 1"));
        app.press("连接设置").unwrap();
        match reason {
            "expiry" => app.fast_forward(Duration::from_secs(600)).unwrap(),
            "changed" => app.press("test-remove-pairing").unwrap(),
            "disabled" => app.press(CLEAR).unwrap(),
            _ => (),
        }
        select_mac(&mut app, false);
        assert!(
            !app.shows("最近决定 · 1") && !app.shows(&lookup(&first)),
            "{reason}"
        );
        if reason == "changed" {
            app.wait_for("无法核实已保存的连接，已清空查询入口。请解锁设备并重新打开应用。")
                .unwrap();
        }
        assert_eq!(wire.requests().len(), 2);
    }
    Ok(())
}

#[test]
fn retained_history_for_another_mac_survives_removal_of_its_neighbor() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    app.press(KEEP).unwrap();
    select_mac(&mut app, false);
    let first = denied(&mut app, &a)?;
    app.press("连接设置").unwrap();
    select_mac(&mut app, true);
    let second = denied(&mut app, &b)?;
    app.press("连接设置").unwrap();
    app.press("移除当前连接").unwrap();
    app.press("确认移除当前连接").unwrap();
    app.wait_for("最近决定 · 1").unwrap();
    app.press("最近决定 · 1").unwrap();
    app.wait_for(&lookup(&first)).unwrap();
    assert!(!app.shows(&lookup(&second)));
    assert_eq!(wire.requests().len(), 4);
    Ok(())
}

#[test]
fn delivery_batch_queries_only_the_reselected_mac() -> Result<()> {
    let (mut app, wire, a, b) = two_with_delay(0, Duration::from_secs(50))?;
    app.press(KEEP).unwrap();
    let mut entries = Vec::new();
    for (second, server) in [(false, &a), (true, &b)] {
        select_mac(&mut app, second);
        for i in 1..=2 {
            let entry = foreground_request(server)?;
            app.press("刷新申请").unwrap();
            app.wait_for("允许一次 · 60 秒内开始").unwrap();
            app.press("允许一次 · 60 秒内开始").unwrap();
            app.wait_for("处理中…").unwrap();
            app.fast_forward(Duration::from_secs(46)).unwrap();
            app.wait_for(&format!("未确认送达 · {i} 条")).unwrap();
            server.lock().unwrap().0.finish(&entry.scope.session);
            entries.push(entry);
        }
        app.press("连接设置").unwrap();
    }
    app.press(ACTIVITY).unwrap();
    app.press(TIMELINE).unwrap();
    app.press(PENDING).unwrap();
    let chosen = &entries[1].scope;
    app.press(&format!(
        "3 · 未确认送达\n预览服务 · watch.example.org\n{MAC}\n允许一次 · {}",
        chosen.check_code()
    ))
    .unwrap();
    app.wait_for(&format!(
        "核实 · {} · 允许一次\nservice.restart\n申请 {}",
        chosen.check_code(),
        chosen.id
    ))
    .unwrap();
    assert!(!app.shows("核实全部未确认决定") && !app.shows("未确认送达 · 2 条"));
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|s| s.contains(&entries[0].scope.id))
    );
    assert_eq!(wire.requests().len(), 8);
    app.press(GROUP).unwrap();
    app.wait_for("核实全部未确认决定").unwrap();
    assert_eq!(wire.requests().len(), 8);
    app.press("核实全部未确认决定").unwrap();
    app.wait_for("已核实送达 2/2 条。仅确认 Mac 收到决定，执行和恢复结果请单独核对。")
        .unwrap();
    assert_eq!(a.lock().unwrap().1.len(), 6);
    assert_eq!(b.lock().unwrap().1.len(), 4);
    app.press("连接设置").unwrap();
    select_mac(&mut app, true);
    app.wait_for("未确认送达 · 2 条").unwrap();
    assert_eq!(wire.requests().len(), 10);
    Ok(())
}

#[test]
fn pasted_hint_never_switches_macs_or_queries_another_inbox() -> Result<()> {
    let (mut app, net, a, b) = two(0)?;
    let row = foreground_request(&a)?;
    let link = ReviewLink::new(&row.scope, true);
    foreground_request(&b)?;
    select_mac(&mut app, false);
    app.press("粘贴申请链接").unwrap();
    app.type_text("text:DevKey 申请查找链接", link.url())
        .unwrap();
    app.press("检查链接格式").unwrap();
    app.wait_for("刷新并查找申请").unwrap();
    app.press("连接设置").unwrap();
    select_mac(&mut app, true);
    assert!(!app.shows("刷新并查找申请") && net.requests().is_empty());
    app.press("粘贴申请链接").unwrap();
    app.type_text("text:DevKey 申请查找链接", link.url())
        .unwrap();
    app.press("检查链接格式").unwrap();
    app.press("刷新并查找申请").unwrap();
    app.wait_for("当前连接没有唯一匹配的待审批申请。请核对 Mac、理由和有效期。")
        .unwrap();
    assert!(a.lock().unwrap().1.is_empty());
    assert_eq!(b.lock().unwrap().1.len(), 1);
    assert_eq!(net.requests().len(), 1);
    assert!(!app.shows("拒绝") && !app.shows("选择要核对的申请"));
    Ok(())
}

#[test]
fn link_read_discards_reply_when_saved_pairing_disappears() -> Result<()> {
    let (mut app, wire, a, b) = two(3)?;
    let row = foreground_request(&a)?;
    select_mac(&mut app, false);
    app.send_url_scheme(ReviewLink::new(&row.scope, true).url());
    app.wait_for("刷新并查找申请").unwrap();
    app.press("刷新并查找申请").unwrap();
    app.press("test-remove-pairing").unwrap();
    app.fast_forward(Duration::from_secs(4)).unwrap();
    app.wait_for("无法核实已保存的连接，已清空查询入口。请解锁设备并重新打开应用。")
        .unwrap();
    assert_eq!(wire.requests().len(), 1);
    assert!(b.lock().unwrap().1.is_empty());
    assert!(!app.shows("选择要核对的申请") && !app.shows("拒绝"));
    assert!(!app.screen().texts().join("").contains(&row.scope.id));
    Ok(())
}

fn shortcut(e: &Entry) -> String {
    format!("定位 · {}", e.scope.check_code())
}

#[test]
fn shortcut_targets_only_the_original_mac_and_scope_after_manual_refresh() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    let other = foreground_request(&a)?;
    let first = foreground_request(&b)?;
    let chosen = foreground_request(&b)?;
    app.press(START).unwrap();
    app.wait_for(&shortcut(&chosen)).unwrap();
    assert!(app.shows(&shortcut(&first)) && app.shows(&shortcut(&other)));
    for row in [&first, &other, &chosen] {
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|v| v.contains(&row.scope.id))
        );
    }
    app.press(&shortcut(&chosen)).unwrap();
    app.wait_for("刷新并查找申请").unwrap();
    assert_eq!(wire.requests().len(), 2);
    assert!(!app.shows("拒绝") && !app.shows(&shortcut(&first)));
    app.press("刷新并查找申请").unwrap();
    app.wait_for("选择要核对的申请").unwrap();
    let item = |row: &Entry| {
        format!(
            "{} · 等待审批\nDemo · service.restart\n申请 {}",
            row.scope.check_code(),
            row.scope.id
        )
    };
    assert!(app.shows(&item(&chosen)));
    assert!(!app.shows(&item(&first)) && !app.shows(&item(&other)) && !app.shows("拒绝"));
    assert_eq!(wire.requests().len(), 3);
    app.press(&item(&chosen)).unwrap();
    app.wait_for(&format!("核对码 {}", chosen.scope.check_code()))
        .unwrap();
    app.press("拒绝").unwrap();
    app.wait_for(&format!(
        "Mac 已确认 · 已拒绝 · 核对码 {}。请刷新查看状态",
        chosen.scope.check_code()
    ))
    .unwrap();
    assert_eq!(wire.requests().len(), 4);
    assert_eq!(a.lock().unwrap().1.len(), 1);
    let guard = b.lock().unwrap();
    assert_eq!(guard.1[2], chosen.scope.id);
    assert!(
        guard.0.snapshot()["grants"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["scope"]["id"] == first.scope.id && v["state"] == "waiting")
    );
    Ok(())
}

#[test]
fn shortcut_never_falls_back_on_revision_or_replacement() -> Result<()> {
    for changed in [true, false] {
        let (mut app, wire, _a, b) = two(0)?;
        let original = foreground_request(&b)?;
        app.press(START).unwrap();
        app.wait_for(&shortcut(&original)).unwrap();
        if changed {
            b.lock().unwrap().0.local(
                &original.scope.session,
                "mac_update_reason",
                json!({"id":original.scope.id,"expectedRevision":0,"reason":"new build"}),
                now(),
            )?;
        } else {
            b.lock().unwrap().0.finish(&original.scope.session);
        }
        let extra = foreground_request(&b)?;
        app.press(&shortcut(&original)).unwrap();
        app.wait_for("刷新并查找申请").unwrap();
        assert_eq!(wire.requests().len(), 2);
        app.press("刷新并查找申请").unwrap();
        app.wait_for("当前连接没有唯一匹配的待审批申请。请核对 Mac、理由和有效期。")
            .unwrap();
        assert!(!app.shows("拒绝") && !app.shows("选择要核对的申请"));
        assert!(
            !app.screen()
                .texts()
                .iter()
                .any(|s| s.contains(&extra.scope.id))
        );
        assert_eq!(wire.requests().len(), 3);
    }
    Ok(())
}

#[test]
fn shortcut_drops_expired_snapshots_and_changed_saved_pairings() -> Result<()> {
    for cause in ["expiry", "background", "changed"] {
        let (mut app, wire, _a, b) = two(0)?;
        let original = foreground_request(&b)?;
        let control = shortcut(&original);
        app.press(START).unwrap();
        app.wait_for(&control).unwrap();
        match cause {
            "expiry" => app.fast_forward(Duration::from_secs(60)).unwrap(),
            "background" => background_and_return(&mut app),
            _ => {
                app.press("test-remove-pairing").unwrap();
                app.press(&control).unwrap();
                app.wait_for("申请已过期或连接有变化，请重新汇总。")
                    .unwrap();
            }
        }
        assert!(!app.shows(&control) && !app.shows("刷新并查找申请") && !app.shows("拒绝"));
        assert_eq!(wire.requests().len(), 2);
    }
    Ok(())
}

fn queued(server: &Server, count: usize) -> Result<Vec<Entry>> {
    let mut entries = (0..count)
        .map(|_| foreground_request(server))
        .collect::<Result<Vec<_>>>()?;
    entries.sort_by_key(|e| (e.scope.deadline, e.scope.check_code()));
    Ok(entries)
}

#[test]
fn shortcut_paging_reaches_all_32_requests_offline_before_one_targeted_refresh() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    let neighbor = foreground_request(&a)?;
    let entries = queued(&b, 32)?;
    app.press(START).unwrap();
    app.wait_for(&shortcut(&entries[0])).unwrap();
    assert!(!app.shows("上一组核对码"));
    for (page, group) in entries.chunks(3).enumerate() {
        if page != 0 {
            app.press("下一组核对码").unwrap();
            app.wait_for(&shortcut(&group[0])).unwrap();
        }
        assert!(app.shows(&shortcut(&neighbor)));
        for (i, entry) in entries.iter().enumerate() {
            assert_eq!(
                app.shows(&shortcut(entry)),
                i / 3 == page,
                "page {page}, item {i}"
            );
        }
        assert_eq!(wire.requests().len(), 2);
        assert!(!app.shows("拒绝"));
    }
    assert!(!app.shows("下一组核对码"));
    app.press("上一组核对码").unwrap();
    app.wait_for(&shortcut(&entries[27])).unwrap();
    assert!(!app.shows(&shortcut(&entries[31])));
    app.press("下一组核对码").unwrap();
    let last = &entries[31];
    app.wait_for(&shortcut(last)).unwrap();
    app.press(&shortcut(last)).unwrap();
    app.wait_for("刷新并查找申请").unwrap();
    assert_eq!(wire.requests().len(), 2);
    app.press("刷新并查找申请").unwrap();
    app.wait_for("选择要核对的申请").unwrap();
    assert!(app.shows(&format!(
        "{} · 等待审批\nDemo · service.restart\n申请 {}",
        last.scope.check_code(),
        last.scope.id
    )));
    assert!(!app.shows("拒绝"));
    assert_eq!(wire.requests().len(), 3);
    assert_eq!(a.lock().unwrap().1.len(), 1);
    assert_eq!(b.lock().unwrap().1.len(), 2);
    Ok(())
}

#[test]
fn shortcut_paging_never_extends_the_snapshot_or_survives_a_pairing_change() -> Result<()> {
    for reset in ["expiry", "background", "pairing", "refresh"] {
        let (mut app, wire, _a, b) = two(0)?;
        let entries = queued(&b, 4)?;
        let first = shortcut(&entries[0]);
        let last = shortcut(&entries[3]);
        app.press(START).unwrap();
        app.wait_for("下一组核对码").unwrap();
        app.fast_forward(Duration::from_secs(55)).unwrap();
        app.press("下一组核对码").unwrap();
        app.wait_for(&last).unwrap();
        assert!(!app.shows(&first));
        match reset {
            "expiry" => {
                app.fast_forward(Duration::from_secs(5)).unwrap();
                app.wait_for("快照已过期，请重新汇总").unwrap();
            }
            "background" => background_and_return(&mut app),
            "pairing" => {
                app.press("test-remove-pairing").unwrap();
                app.press("上一组核对码").unwrap();
                app.wait_for("申请已过期或连接有变化，请重新汇总。")
                    .unwrap();
            }
            _ => {
                app.press(START).unwrap();
                app.wait_for(&first).unwrap();
            }
        }
        assert_eq!(
            wire.requests().len(),
            if reset == "refresh" { 4 } else { 2 }
        );
        assert!(!app.shows("上一组核对码") && !app.shows(&last) && !app.shows("拒绝"));
    }
    Ok(())
}

const ACTIVITY: &str = "各台 Mac 的最近决定";

#[test]
fn retained_history_activity_filters_pending_before_explicit_lookup() -> Result<()> {
    let (mut app, wire, a, b) = two_with_delay(0, Duration::from_secs(50))?;
    assert!(!app.shows(ACTIVITY));
    app.press(KEEP).unwrap();
    select_mac(&mut app, true);
    let received = denied(&mut app, &b)?;
    let pending = foreground_request(&b)?;
    app.press("刷新申请").unwrap();
    app.wait_for("允许一次 · 60 秒内开始").unwrap();
    app.press("允许一次 · 60 秒内开始").unwrap();
    app.wait_for("处理中…").unwrap();
    app.fast_forward(Duration::from_secs(46)).unwrap();
    app.wait_for("未确认送达 · 1 条").unwrap();
    b.lock().unwrap().0.finish(&pending.scope.session);
    let verify = format!(
        "核实 · {} · 允许一次\nservice.restart\n申请 {}",
        pending.scope.check_code(),
        pending.scope.id
    );
    app.press("连接设置").unwrap();
    select_mac(&mut app, false);
    let first = denied(&mut app, &a)?;
    app.press("连接设置").unwrap();
    app.press(ACTIVITY).unwrap();
    app.wait_for("本机暂存 3 条 · 未确认送达 1 条").unwrap();
    let one = format!("预览服务 · watch.example.org\n{MAC}\n查看全部决定 · 1");
    let two = format!("预览服务 · second.example.org\n{OTHER}\n查看未确认送达 · 1 / 2");
    let screen = app.screen();
    let texts = screen.texts();
    let position = |s: &str| texts.iter().position(|t| *t == s).unwrap();
    assert!(position(&two) < position(&one));
    assert!(!app.shows(START) && !app.shows("拒绝"));
    assert!(!app.shows("移除当前连接") && !app.shows("添加连接"));
    for entry in [&pending, &received, &first] {
        assert!(
            !texts
                .iter()
                .any(|s| s.contains(&entry.scope.id.to_string()))
        );
    }
    app.press(TIMELINE).unwrap();
    app.press(PENDING).unwrap();
    let unresolved = format!(
        "1 · 未确认送达\n预览服务 · second.example.org\n{OTHER}\n允许一次 · {}",
        pending.scope.check_code()
    );
    app.wait_for(&unresolved).unwrap();
    assert!(!app.shows("下一页决定"));
    assert!(
        !app.screen()
            .texts()
            .iter()
            .any(|s| s.contains("Mac 已确认收到"))
    );
    app.press(&unresolved).unwrap();
    app.wait_for(&verify).unwrap();
    assert!(app.shows(GROUP) && !app.shows("核实全部未确认决定") && !app.shows("显示全部决定"));
    assert!(!app.shows(&lookup(&received)) && !app.shows(&lookup(&first)));
    assert_eq!(wire.requests().len(), 6);
    app.press("连接设置").unwrap();
    app.press(ACTIVITY).unwrap();
    app.press(&two).unwrap();
    app.wait_for(&verify).unwrap();
    assert!(!app.shows(&lookup(&first)) && !app.shows(&lookup(&received)));
    app.press("显示全部决定").unwrap();
    app.wait_for(&lookup(&received)).unwrap();
    assert!(!app.shows(&lookup(&first)));
    app.press("连接设置").unwrap();
    app.press(ACTIVITY).unwrap();
    app.press(&one).unwrap();
    app.wait_for(&lookup(&first)).unwrap();
    assert!(!app.shows(&verify) && !app.shows(&lookup(&received)));
    assert_eq!(wire.requests().len(), 6);
    app.press(&lookup(&first)).unwrap();
    app.wait_for(&format!(
        "Mac 已收到「拒绝」 · 核对码 {}\n申请 {}\n授权状态 · 已拒绝\n预览模拟 · 本申请暂无重启尝试记录。",
        first.scope.check_code(), first.scope.id
    )).unwrap();
    assert_eq!(a.lock().unwrap().1.len(), 3);
    assert_eq!(b.lock().unwrap().1.len(), 4);
    Ok(())
}

#[test]
fn retained_history_activity_rechecks_pairing_lifecycle_and_expiry_offline() -> Result<()> {
    use nsh_core::platform::{Network, NetworkKind};
    for end in ["before", "after", "expired", "clear"] {
        let (mut app, wire, a, _) = two(0)?;
        app.press(KEEP).unwrap();
        select_mac(&mut app, false);
        let first = denied(&mut app, &a)?;
        app.press("连接设置").unwrap();
        app.set_environment("offline", |env| {
            env.network = Network::new(NetworkKind::None)
        })
        .unwrap();
        let row = format!("预览服务 · watch.example.org\n{MAC}\n查看全部决定 · 1");
        app.press(ACTIVITY).unwrap();
        app.wait_for(&row).unwrap();
        background_and_return(&mut app);
        app.wait_for(ACTIVITY).unwrap();
        assert!(!app.shows(&row));
        if end == "before" {
            app.press("test-remove-pairing").unwrap();
        }
        app.press(ACTIVITY).unwrap();
        match end {
            "after" => {
                app.press("test-remove-pairing").unwrap();
                app.press(&row).unwrap();
            }
            "expired" => {
                app.fast_forward(Duration::from_secs(605)).unwrap();
                app.wait_for("本机暂无保留的决定").unwrap();
                app.press("收起决定汇总").unwrap();
                app.wait_for(ACTIVITY).unwrap();
            }
            "clear" => {
                app.press(CLEAR).unwrap();
                app.wait_for(KEEP).unwrap();
                assert!(!app.shows(ACTIVITY));
            }
            _ => (),
        }
        if end == "before" || end == "after" {
            app.wait_for(HISTORY_UNAVAILABLE).unwrap();
            assert!(!app.shows(ACTIVITY));
        }
        assert!(!app.shows(&row) && !app.shows(&lookup(&first)), "{end}");
        assert_eq!(wire.requests().len(), 2);
    }
    Ok(())
}

#[test]
fn retained_history_activity_does_not_interrupt_or_restart_inbox_reads() -> Result<()> {
    let (mut app, wire, a, b) = two(3)?;
    foreground_request(&a)?;
    foreground_request(&b)?;
    app.press(KEEP).unwrap();
    app.press(START).unwrap();
    app.wait_for("停止汇总").unwrap();
    assert!(!app.shows(ACTIVITY));
    app.fast_forward(Duration::from_secs(4)).unwrap();
    app.wait_for(FULL).unwrap();
    app.press(ACTIVITY).unwrap();
    app.wait_for("本机暂无保留的决定").unwrap();
    assert!(!app.shows(FULL));
    app.press("收起决定汇总").unwrap();
    app.wait_for(START).unwrap();
    assert!(!app.shows(FULL));
    assert_eq!(wire.requests().len(), 2);
    Ok(())
}

#[test]
fn lock_hint_is_per_verified_site_transient_and_cannot_approve() -> Result<()> {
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
    let (a, first) = route(MAC, 7, "locked")?;
    let (b, second) = route(OTHER, 8, "absent")?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [
            ("POST https://watch.example.org/devkey/v2".into(), first),
            ("POST https://second.example.org/devkey/v2".into(), second),
        ],
    )?;
    let locked = "上次读取时 Mac 报告锁屏。请本人连接原桌面解锁。";
    let unclear = "上次读取时未见锁屏信号。请核对原桌面，暂勿自动恢复测试。";
    app.press("刷新申请").unwrap();
    app.wait_for(locked).unwrap();
    app.wait_for("已验证 Mac · 暂无可处理的申请").unwrap();
    assert!(!app.shows(unclear));
    background_and_return(&mut app);
    assert!(!app.shows(locked));
    app.press("刷新申请").unwrap();
    app.wait_for(locked).unwrap();
    app.fast_forward(Duration::from_secs(31)).unwrap();
    assert!(!app.shows(locked));
    let one = foreground_request(&a)?;
    let two = foreground_request(&b)?;
    app.press("连接设置").unwrap();
    app.press(START).unwrap();
    app.wait_for(FULL).unwrap();
    let a_row = format!(
        "{}\n{locked}",
        label("watch.example.org", MAC, &one.scope.check_code())
    );
    let b_row = format!(
        "{}\n{unclear}",
        label("second.example.org", OTHER, &two.scope.check_code())
    );
    app.wait_for(&a_row).unwrap();
    app.wait_for(&b_row).unwrap();
    assert!(!app.shows("拒绝"));
    app.press(&b_row).unwrap();
    assert!(!app.shows(unclear) && !app.shows(locked));
    app.press("刷新申请").unwrap();
    app.wait_for(unclear).unwrap();
    assert!(!app.shows(locked));
    app.press("连接设置").unwrap();
    assert!(!app.shows(unclear));
    assert_eq!(wire.requests().len(), 5);
    for server in [&a, &b] {
        let guard = server.lock().unwrap();
        assert_eq!(guard.0.snapshot()["grants"][0]["state"], "waiting");
    }
    Ok(())
}

#[test]
fn desktop_help_discards_stale_review_and_never_connects_or_approves() -> Result<()> {
    let (a, first) = mock_mac_with_hint(
        MAC,
        7,
        None,
        Duration::ZERO,
        (0, Duration::ZERO),
        Some("locked"),
    )?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [("POST https://watch.example.org/devkey/v2".into(), first)],
    )?;
    let help = "查看 Mac 解锁方法";
    let back = "返回并重新核对";
    let approve = "允许一次 · 60 秒内开始";
    let locked = "上次读取时 Mac 报告锁屏。请本人连接原桌面解锁。";
    let entry = foreground_request(&a)?;
    // Read the instructions even if the Mac is unreachable.
    app.wait_for(help).unwrap();
    app.press(help).unwrap();
    app.wait_for("确认目标机").unwrap();
    assert!(!app.shows("刷新申请"));
    app.press(back).unwrap();
    app.wait_for("刷新申请").unwrap();
    assert!(wire.requests().is_empty());
    app.press("刷新申请").unwrap();
    app.wait_for(locked).unwrap();
    app.wait_for(approve).unwrap();
    app.press(help).unwrap();
    app.wait_for("回到原会话").unwrap();
    assert!(!app.shows(approve) && !app.shows("拒绝") && !app.shows(locked));
    app.press("打包与签名").unwrap();
    app.wait_for("核对钥匙串提示").unwrap();
    app.wait_for("打包前如何等候解锁").unwrap();
    app.wait_for("默认文件钥匙串用 --wait-default-desktop")
        .unwrap();
    app.wait_for("独立签名钥匙串用 --wait-desktop").unwrap();
    assert!(!app.shows(approve) && wire.requests().len() == 1);
    app.press("跨 Mac 测试").unwrap();
    app.wait_for("A 通过共享窗口操作 B").unwrap();
    assert!(!app.shows("打包前如何等候解锁"));
    assert!(!app.shows("默认文件钥匙串用 --wait-default-desktop"));
    app.send_url_scheme(ReviewLink::new(&entry.scope, true).url());
    background_and_return(&mut app);
    app.wait_for("先核对，再恢复").unwrap();
    app.press(back).unwrap();
    app.wait_for("请重新核对 Mac 和原桌面，手动刷新申请。")
        .unwrap();
    assert!(!app.shows("刷新并查找申请") && !app.shows(approve) && !app.shows(locked));
    assert_eq!(wire.requests().len(), 1);
    app.press("刷新申请").unwrap();
    app.wait_for(locked).unwrap();
    app.wait_for(approve).unwrap();
    assert_eq!(wire.requests().len(), 2);
    assert_eq!(
        a.lock().unwrap().0.snapshot()["grants"][0]["state"],
        "waiting"
    );
    Ok(())
}

#[test]
fn desktop_help_before_pairing_ignores_links_and_leaves_setup_intact() -> Result<()> {
    let (mut app, wire) = start_screen(nsh_engine::Root::of::<FirstRun>(), [])?;
    let help = "查看 Mac 解锁方法";
    let code = format!("{MAC}.{}", wire::Identity::load(&[7; 32])?.public());
    let pair = devkey_protocol::pairing::Pairing::new("watch.example.org", &code, false)?;
    app.press(help).unwrap();
    app.wait_for("从 iPhone 连接").unwrap();
    app.send_url_scheme(&pair.url());
    app.fast_forward(Duration::from_secs(1)).unwrap();
    app.press("返回并重新核对").unwrap();
    app.wait_for("首次使用请复制公钥，在 Mac 上完成配对")
        .unwrap();
    assert!(!app.shows(&pair.summary()));
    app.send_url_scheme(&pair.url());
    app.wait_for(&pair.summary()).unwrap();
    assert!(!app.shows(help));
    assert!(wire.requests().is_empty());
    Ok(())
}

#[test]
fn desktop_screens_requires_fresh_explicit_confirmation_in_foreground() -> Result<()> {
    let (mut app, wire) = start_screen(nsh_engine::Root::of::<FirstRun>(), [])?;
    let help = "查看 Mac 解锁方法";
    let choose = "选择 devkey-a";
    let confirm = "确认打开 Screens";
    app.press(help).unwrap();
    app.wait_for(choose).unwrap();
    for reason in ["cancel", "timeout", "background", "topic", "close"] {
        app.press(choose).unwrap();
        app.wait_for("text:screens://devkey-a").unwrap();
        assert!(app.shows(confirm));
        match reason {
            "cancel" => app.press("取消连接").unwrap(),
            "timeout" => app.fast_forward(Duration::from_secs(31)).unwrap(),
            "background" => background_and_return(&mut app),
            "topic" => {
                app.press("打包与签名").unwrap();
                app.wait_for("核对钥匙串提示").unwrap();
                app.wait_for("打包前如何等候解锁").unwrap();
                assert!(!app.shows(choose) && !app.shows(confirm));
                app.press("连接原桌面").unwrap();
            }
            _ => {
                app.press("返回并重新核对").unwrap();
                app.wait_for(help).unwrap();
                app.press(help).unwrap();
            }
        }
        app.wait_for(choose).unwrap();
        assert!(!app.shows(confirm), "{reason}");
        assert!(app.screen().opened_urls().is_empty());
    }
    assert!(wire.requests().is_empty());
    Ok(())
}

#[test]
fn desktop_screens_failure_never_sends_a_fallback_or_uses_an_incoming_link() -> Result<()> {
    let (mut app, wire) = start_screen(nsh_engine::Root::of::<FirstRun>(), [])?;
    app.fail_open_urls("screens://devkey-b").unwrap();
    app.press("查看 Mac 解锁方法").unwrap();
    app.press("选择 devkey-b").unwrap();
    app.wait_for("text:screens://devkey-b").unwrap();
    let code = format!("{MAC}.{}", wire::Identity::load(&[7; 32])?.public());
    let pair = devkey_protocol::pairing::Pairing::new("watch.example.org", &code, false)?;
    app.send_url_scheme(&pair.url());
    app.fast_forward(Duration::from_secs(1)).unwrap();
    assert!(app.screen().opened_urls().is_empty());
    app.press("确认打开 Screens").unwrap();
    app.wait_for("无法打开 Screens。请检查是否已安装，或手动打开受信任的屏幕共享客户端。")
        .unwrap();
    app.fast_forward(Duration::from_secs(60)).unwrap();
    assert_eq!(app.screen().opened_urls(), ["screens://devkey-b"]);
    assert!(!app.shows("确认打开 Screens") && !app.shows(&pair.summary()));
    app.press("重新选择连接").unwrap();
    app.wait_for("选择 devkey-a").unwrap();
    assert!(wire.requests().is_empty());
    Ok(())
}

#[test]
fn desktop_screens_only_hands_off_saved_name_and_never_resumes_review() -> Result<()> {
    let (server, first) = mock_mac_with_hint(
        MAC,
        7,
        None,
        Duration::ZERO,
        (0, Duration::ZERO),
        Some("locked"),
    )?;
    let (mut app, wire) = start_screen(
        nsh_engine::Root::of::<MultiMac>(),
        [("POST https://watch.example.org/devkey/v2".into(), first)],
    )?;
    foreground_request(&server)?;
    let approve = "允许一次 · 60 秒内开始";
    app.press("刷新申请").unwrap();
    app.wait_for(approve).unwrap();
    assert!(app.screen().opened_urls().is_empty());
    app.press("查看 Mac 解锁方法").unwrap();
    app.press("选择 devkey-a").unwrap();
    app.wait_for("text:screens://devkey-a").unwrap();
    assert!(!app.shows(approve));
    assert!(app.screen().opened_urls().is_empty());
    app.press("确认打开 Screens").unwrap();
    app.wait_for("已交给系统处理。请在 Screens 核实原桌面，DevKey 无法确认连接或解锁。")
        .unwrap();
    background_and_return(&mut app);
    app.wait_for("选择 devkey-a").unwrap();
    app.press("返回并重新核对").unwrap();
    app.wait_for("请重新核对 Mac 和原桌面，手动刷新申请。")
        .unwrap();
    assert!(!app.shows(approve));
    assert_eq!(app.screen().opened_urls(), ["screens://devkey-a"]);
    assert_eq!(wire.requests().len(), 1);
    assert_eq!(
        server.lock().unwrap().0.snapshot()["grants"][0]["state"],
        "waiting"
    );
    Ok(())
}

const TIMELINE: &str = "按签署时间查看";
const PENDING: &str = "只看各台未确认送达";
const ALL_SAVED: &str = "显示各台全部决定";
const GROUP: &str = "显示此连接全部决定";

fn signed_row(index: usize, second: bool, entry: &Entry) -> String {
    let site = if second {
        format!("second.example.org\n{OTHER}")
    } else {
        format!("watch.example.org\n{MAC}")
    };
    format!(
        "{index} · Mac 已确认收到\n预览服务 · {site}\n拒绝 · {}",
        entry.scope.check_code()
    )
}

#[test]
fn retained_timeline_orders_both_sites_and_opens_one_exact_decision() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    app.press(KEEP).unwrap();
    select_mac(&mut app, true);
    let first = denied(&mut app, &b)?;
    app.fast_forward(Duration::from_secs(1)).unwrap();
    let second = denied(&mut app, &b)?;
    app.press("连接设置").unwrap();
    select_mac(&mut app, false);
    app.fast_forward(Duration::from_secs(1)).unwrap();
    let latest = denied(&mut app, &a)?;
    app.press("连接设置").unwrap();
    app.press(ACTIVITY).unwrap();
    app.press(TIMELINE).unwrap();
    let row = signed_row(2, true, &second);
    app.wait_for(&row).unwrap();
    let screen = app.screen();
    let texts = screen.texts();
    let position = |s: &str| texts.iter().position(|t| *t == s).unwrap();
    assert!(position(&signed_row(1, false, &latest)) < position(&row));
    assert!(position(&row) < position(&signed_row(3, true, &first)));
    for e in [&first, &second, &latest] {
        assert!(!texts.iter().any(|s| s.contains(&e.scope.id)));
    }
    assert!(!app.shows("核实全部未确认决定"));
    app.press(PENDING).unwrap();
    app.wait_for("本机暂无未确认送达的决定").unwrap();
    assert!(!app.shows(&row));
    app.press(ALL_SAVED).unwrap();
    app.press(&row).unwrap();
    app.wait_for(&lookup(&second)).unwrap();
    assert!(app.shows(GROUP));
    assert!(!app.shows(&lookup(&first)) && !app.shows(&lookup(&latest)));
    assert_eq!(wire.requests().len(), 6);
    app.press(&lookup(&second)).unwrap();
    app.wait_for(&format!(
        "Mac 已收到「拒绝」 · 核对码 {}\n申请 {}\n授权状态 · 已拒绝\n预览模拟 · 本申请暂无重启尝试记录。",
        second.scope.check_code(),second.scope.id
    )).unwrap();
    assert_eq!(a.lock().unwrap().1.len(), 2);
    assert_eq!(b.lock().unwrap().1.len(), 5);
    Ok(())
}

#[test]
fn retained_timeline_pages_offline_then_drops_expired_selection() -> Result<()> {
    use nsh_core::platform::{Network, NetworkKind};
    let (mut app, wire, a, _) = two(0)?;
    app.press(KEEP).unwrap();
    select_mac(&mut app, false);
    let oldest = denied(&mut app, &a)?;
    app.fast_forward(Duration::from_secs(60)).unwrap();
    for _ in 0..3 {
        denied(&mut app, &a)?;
    }
    let newest = denied(&mut app, &a)?;
    app.press("连接设置").unwrap();
    app.set_environment("offline", |env| {
        env.network = Network::new(NetworkKind::None)
    })
    .unwrap();
    app.press(ACTIVITY).unwrap();
    app.press(TIMELINE).unwrap();
    let last = signed_row(5, false, &oldest);
    app.wait_for("最近签署在前 · 第 1 / 2 页").unwrap();
    assert!(!app.shows(&last));
    app.press("下一页决定").unwrap();
    app.wait_for(&last).unwrap();
    assert!(!app.shows("下一页决定"));
    app.press("上一页决定").unwrap();
    app.wait_for("下一页决定").unwrap();
    app.press("按 Mac 查看").unwrap();
    app.press(TIMELINE).unwrap();
    app.press("下一页决定").unwrap();
    app.press(&last).unwrap();
    app.wait_for(&lookup(&oldest)).unwrap();
    assert!(!app.shows(&lookup(&newest)));
    app.press(GROUP).unwrap();
    app.wait_for(&lookup(&newest)).unwrap();
    app.press("连接设置").unwrap();
    app.press(ACTIVITY).unwrap();
    app.press(TIMELINE).unwrap();
    app.press("下一页决定").unwrap();
    app.press(&last).unwrap();
    app.fast_forward(Duration::from_secs(548)).unwrap();
    app.wait_for("选中的决定已过期，请在 Mac 核实。").unwrap();
    assert!(!app.shows(&lookup(&newest)) && !app.shows(&lookup(&oldest)));
    app.wait_for("最近决定 · 4").unwrap();
    assert_eq!(wire.requests().len(), 10);
    Ok(())
}

#[test]
fn retained_timeline_rechecks_binding_before_selection_and_discards_stale_pages() -> Result<()> {
    for end in ["binding", "filter", "expired", "background", "clear"] {
        let (mut app, wire, a, b) = two(0)?;
        app.press(KEEP).unwrap();
        select_mac(&mut app, false);
        let old = denied(&mut app, &a)?;
        app.fast_forward(Duration::from_secs(60)).unwrap();
        app.press("连接设置").unwrap();
        select_mac(&mut app, true);
        let recent = denied(&mut app, &b)?;
        app.press("连接设置").unwrap();
        app.press(ACTIVITY).unwrap();
        app.press(TIMELINE).unwrap();
        let row = signed_row(2, false, &old);
        app.wait_for(&row).unwrap();
        match end {
            "expired" => {
                app.fast_forward(Duration::from_secs(548)).unwrap();
                app.wait_for(TIMELINE).unwrap();
                app.press(TIMELINE).unwrap();
                app.wait_for(&signed_row(1, true, &recent)).unwrap();
            }
            "background" => {
                background_and_return(&mut app);
                app.wait_for(ACTIVITY).unwrap();
            }
            "clear" => {
                app.press(CLEAR).unwrap();
                app.wait_for(KEEP).unwrap();
            }
            _ => {
                app.press("test-remove-pairing").unwrap();
                app.press(if end == "binding" { &row } else { PENDING })
                    .unwrap();
                app.wait_for(HISTORY_UNAVAILABLE).unwrap();
                assert!(!app.shows(ACTIVITY));
            }
        }
        assert!(!app.shows(&row) && !app.shows(&lookup(&old)), "{end}");
        assert_eq!(wire.requests().len(), 4);
    }
    Ok(())
}
