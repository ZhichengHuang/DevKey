//! Operator-assisted acceptance. This target deliberately has no signing code.
#[path = "support/client.rs"]
mod client;

#[test]
#[ignore = "requires an already paired preview Mac, iPhone and Codex CLI"]
fn paired_preview() {
    assert_eq!(
        (std::env::consts::OS, std::env::consts::ARCH),
        ("macos", "aarch64"),
        "requires Apple Silicon macOS"
    );
    assert_ne!(unsafe { libc::geteuid() }, 0);
    let mode = std::env::var("DEVKEY_PAIRED_TEST").expect("select revoke or wake");
    assert!(matches!(mode.as_str(), "revoke" | "wake"));
    let helper =
        std::env::var("DEVKEY_PAIRED_HELPER").expect("supply the absolute installed helper path");
    assert!(std::path::Path::new(&helper).ends_with("DevKey.app/Contents/Helpers/devkey"));
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".devkey");
    assert!(
        home.join("control.sock").try_exists().unwrap(),
        "start the paired preview first"
    );
    let mut session = client::Session::new();
    client::run(&mut session, &helper, &home, |tool| {
        let deployment = tool(19, "get_deployment", serde_json::json!({}), true);
        assert_eq!(deployment["bindingChecked"], true);
        assert_eq!(deployment["preview"], true);
        client::probe(tool, &home, mode == "wake", |scope, action| match action {
            "once" => eprintln!(
                "在 iPhone 刷新，核对项目 {}、核对码 {}、申请 {}、目标 {} 和理由「{}」，仅批准本次。",
                scope.project,
                scope.check_code(),
                scope.id,
                scope.resource,
                scope.reason
            ),
            "wake" => eprintln!("请通过苹果菜单让 Mac 睡眠，约 15 秒后唤醒。请勿手动撤销。"),
            "revoke" => eprintln!("请在 iPhone 刷新并撤销同一申请 {}。", scope.id),
            _ => unreachable!(),
        });
    });
}

#[test]
fn wake_evidence_requires_the_exact_cause_and_request() {
    use client::check_events;
    use serde_json::json;
    let mut events: Vec<_>=["requested","once","reserved","completed","network_restored","wake_revoked","finished"]
        .into_iter().map(|event|json!({"id":if matches!(event,"network_restored"|"wake_revoked"){"-"}else{"a"},"event":event})).collect();
    assert!(check_events(&events, "a", true));
    assert!(!check_events(&events, "b", true));
    assert!(!check_events(&events, "a", false));
    events.remove(5);
    assert!(!check_events(&events, "a", true));
    events.insert(4, json!({"id":"a","event":"revoke"}));
    assert!(check_events(&events, "a", false));
    assert!(!check_events(&events, "a", true));
    events.swap(4, 5);
    assert!(!check_events(&events, "a", false));
}
