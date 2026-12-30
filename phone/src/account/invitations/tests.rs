use super::*;
use devkey_cloud::grants::{Target, invitations::Record};
use nsh_core::platform::{HttpBody, HttpCache};
use nsh_testing::{Headless, StubNetwork, StubResponse, StubRoute};
use std::sync::Arc;

const SITE: &str = "https://accounts.example.org";
fn session() -> Session {
    Session {
        origin: SITE.into(),
        id: enclave::enrollment_id(SITE).unwrap(),
        secret: Zeroizing::new(URL_SAFE_NO_PAD.encode([2; 32])),
        expires: now() + 600,
    }
}

#[component]
fn InvitationScreen() -> impl IntoElement {
    let panel = Panel::new();
    panel.current.set(Some(Rc::new(session())));
    panel.view()
}

fn open(handler: impl Fn(&str) -> String + Send + Sync + 'static) -> (Headless, Arc<StubNetwork>) {
    open_on("邀请新客户端", "invite", handler)
}

mod clients;

fn open_on(
    entry: &str,
    endpoint: &str,
    handler: impl Fn(&str) -> String + Send + Sync + 'static,
) -> (Headless, Arc<StubNetwork>) {
    let mut cfg = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<InvitationScreen>());
    cfg.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
    let route = StubRoute::Handler(Arc::new(move |req, reply| {
        assert!(!req.follow_redirects);
        assert_eq!(req.cache, HttpCache::NoStore);
        assert!(
            req.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("authorization")
                    && v == &format!("Bearer {}", session().secret.as_str()))
        );
        let HttpBody::Bytes(buf) = req.body else {
            panic!("missing request")
        };
        let body = std::str::from_utf8(&buf).unwrap();
        assert!(!body.contains("dk1."));
        let mut out = StubResponse::default();
        out.body = handler(body).into_bytes();
        out.status = if out.body == b"DENIED\n" { 403 } else { 200 };
        reply.send(out);
    }));
    let path = if endpoint == "streams/clients" {
        "/v1/streams/clients".to_owned()
    } else {
        format!("/v1/grants/{endpoint}")
    };
    let network = Arc::new(
        StubNetwork::new([(format!("POST {SITE}{path}"), route)]).with_clock(cfg.clock.clone()),
    );
    cfg.network = Some(network.clone());
    let mut app = Headless::start(cfg).unwrap();
    app.first_render().unwrap();
    app.pause_clock().unwrap();
    app.press(entry).unwrap();
    (app, network)
}

fn confirm(app: &mut Headless, net: &StubNetwork, start: &str, finish: &str) {
    app.wait_for(start).unwrap();
    let n = net.requests().len();
    app.press(start).unwrap();
    app.wait_for(finish).unwrap();
    assert_eq!(
        net.requests().len(),
        n + usize::from(start == "创建一次性登记码")
    );
    app.press(finish).unwrap();
}

fn copy(app: &mut Headless, net: &StubNetwork) -> String {
    assert!(app.screen().clipboard().is_none());
    confirm(app, net, "复制登记码到本机", "确认覆盖剪贴板");
    app.wait_for("测试剪贴板已更新").unwrap();
    let code = app.screen().clipboard().unwrap().to_owned();
    assert!(code.starts_with("dk1."));
    let seed = code.split('.').nth(2).unwrap();
    assert_eq!(seed.len(), 43);
    assert!(!app.screen().texts().join("").contains(seed));
    for req in net.requests() {
        let HttpBody::Bytes(bytes) = &req.body else {
            panic!()
        };
        assert!(!std::str::from_utf8(bytes).unwrap().contains(seed));
    }
    code
}

fn fixture() -> Overview {
    let issuer = catalog::key(&URL_SAFE_NO_PAD.encode([20; 32])).unwrap();
    Overview {
        session_id: label(&session()).unwrap(),
        owner: session().id,
        current: None,
        target: Target {
            gateway: "catalog.example.org".into(),
            provider: "openai".into(),
            environment: "demo".into(),
            issuer: URL_SAFE_NO_PAD.encode(issuer.verifying_key().as_bytes()),
        },
    }
}

fn review_reply(o: &Overview, query: &str, active: u32) -> serde_json::Value {
    let inspect: catalog::invitations::InspectDevices = serde_json::from_str(query).unwrap();
    assert!(catalog::id(&inspect.nonce));
    assert_eq!(inspect.review_for, o.target.resource(SITE));
    serde_json::json!({"owner":o.owner,"session_id":o.session_id,"resource":inspect.review_for,"review":{"nonce":inspect.nonce,"active":active,"snapshot":URL_SAFE_NO_PAD.encode([5;32])}})
}

#[test]
fn invitation_preflight_rejects_swaps_and_never_falls_back_to_legacy_creation() {
    for key in [
        "owner",
        "session_id",
        "resource",
        "nonce",
        "active",
        "snapshot",
        "oversize",
        "count-only",
        "legacy",
        "extra",
    ] {
        let (mut app, net) = open(move |body| {
            let o = fixture();
            if body == "{}" {
                return serde_json::to_string(&o).unwrap();
            }
            let mut reply = review_reply(&o, body, 2);
            if key == "legacy" {
                return serde_json::to_string(&o).unwrap();
            }
            match key {
                "count-only" => {
                    reply["nonce"] = reply["review"]["nonce"].clone();
                    reply["active"] = serde_json::json!(2);
                    reply.as_object_mut().unwrap().remove("review");
                }
                "snapshot" => reply["review"]["snapshot"] = serde_json::json!("malformed"),
                "oversize" => reply["review"]["active"] = serde_json::json!(1025),
                "nonce" | "active" => {
                    reply["review"][key] = serde_json::json!(URL_SAFE_NO_PAD.encode([1; 32]))
                }
                _ => reply[key] = serde_json::json!(URL_SAFE_NO_PAD.encode([1; 32])),
            }
            reply.to_string()
        });
        app.wait_for("创建一次性登记码").unwrap();
        app.press("创建一次性登记码").unwrap();
        app.wait_for("无法核对已有设备。请检查网络、账号和站点版本。未签名或创建登记码。")
            .unwrap();
        assert!(!app.shows("确认签名并创建") && !app.shows("复制登记码到本机"));
        assert_eq!(net.requests().len(), 2);
    }
}

#[test]
fn invitation_preflight_requires_fresh_confirmation_and_clears_on_background() {
    let (mut app, net) = setup(false);
    for action in ["return", "expire", "leave"] {
        app.wait_for("创建一次性登记码").unwrap();
        app.press("创建一次性登记码").unwrap();
        app.wait_for("确认签名并创建").unwrap();
        let text = app.screen().texts().join("");
        assert!(text.contains("登记设备 · 2 台") && text.contains("不会替换或撤销旧设备"));
        assert!(text.contains("设备清单有变将停止创建"));
        assert!(!text.contains(&URL_SAFE_NO_PAD.encode([5; 32])));
        assert!(!app.shows("复制登记码到本机") && !app.shows("查看邀请登记设备"));
        match action {
            "return" => app.press("返回核对设备").unwrap(),
            "expire" => app.fast_forward(Duration::from_secs(65)).unwrap(),
            _ => {
                app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                    .unwrap();
            }
        }
        assert!(!app.shows("确认签名并创建"));
    }
    assert_eq!(net.requests().len(), 4);
    assert!(app.screen().clipboard().is_none());
}

fn setup(swapped: bool) -> (Headless, Arc<StubNetwork>) {
    let state = std::sync::Mutex::new(fixture());
    open(move |body| {
        let mut o = state.lock().unwrap();
        if body.contains("review_for") {
            return review_reply(&o, body, 2).to_string();
        }
        if let Ok(c) = serde_json::from_str::<Command>(body) {
            assert!(
                matches!(&c.change,Change::CreateReviewed(r) if r.active==2 && r.snapshot==URL_SAFE_NO_PAD.encode([5;32]) && r.valid())
            );
            o.current = Some(Record {
                invite: if swapped {
                    o.target.issuer.clone()
                } else {
                    c.invite
                },
                issued: c.issued,
                expires: c.issued + 600,
                state: State::Pending,
                device: String::new(),
            });
        }
        serde_json::to_string(&*o).unwrap()
    })
}

#[test]
fn code_requires_matching_ack_and_disappears_on_background() {
    for swapped in [true, false] {
        let (mut app, net) = setup(swapped);
        confirm(&mut app, &net, "创建一次性登记码", "确认签名并创建");
        if swapped {
            app.wait_for("未确认邀请状态。请核对站点授权，再打开邀请查询。不会自动重试。")
                .unwrap();
            assert!(app.screen().clipboard().is_none());
        } else {
            app.wait_for("复制登记码到本机").unwrap();
            let _ = copy(&mut app, &net);
            app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                .unwrap();
            app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                .unwrap();
            app.press("邀请新客户端").unwrap();
            app.wait_for("取消本次邀请").unwrap();
            assert!(!app.shows("创建一次性登记码"));
        }
        assert!(!app.shows("复制登记码到本机"));
    }
}
#[test]
fn wrong_session_origin_scope_and_expired_code_fail_closed() {
    let original = fixture();
    let prior = Screen {
        overview: original.clone(),
        preview: None,
        history: None,
        filter: None,
        window: None,
        code: None,
    };
    let s = session();
    assert!(sign(&s, &prior, Step::Issue, Some(&secret().unwrap())).is_err());
    let c = sign_command(
        &s,
        &original,
        Change::CreateReviewed(catalog::invitations::DeviceReview {
            active: 0,
            nonce: URL_SAFE_NO_PAD.encode([4; 32]),
            snapshot: URL_SAFE_NO_PAD.encode([5; 32]),
        }),
        original.target.issuer.clone(),
        String::new(),
    )
    .unwrap();
    let mut ack = original;
    ack.current = Some(Record {
        invite: c.invite.clone(),
        issued: c.issued,
        expires: c.issued + 600,
        state: State::Pending,
        device: String::new(),
    });
    let good = |o: &Overview, t| {
        checked(
            &s,
            &serde_json::to_string(o).unwrap(),
            Some(&prior),
            Some(&c),
            t,
        )
        .is_ok()
    };
    assert!(good(&ack, c.issued));
    assert!(!good(&ack, c.issued + 600));
    for i in 0..4 {
        let mut bad = ack.clone();
        match i {
            0 => bad.session_id.clear(),
            1 => bad.owner.clear(),
            2 => bad.target.environment = "other".into(),
            _ => bad.current.as_mut().unwrap().expires += 1,
        };
        assert!(!good(&bad, c.issued));
    }
}

// A private pipe to check.cjs connects this headless UI to the two packaged
// Workers. Only synthetic test data, never an iOS build or a real pasteboard.
#[test]
#[ignore]
fn invitation_with_worker() {
    let mode = std::env::var("DEVKEY_TEST_INVITE_STEP").unwrap();
    let (mut app, net) = open(|body| {
        println!("\nPOST_INVITE={body}");
        let mut reply = String::new();
        assert!(std::io::stdin().read_line(&mut reply).unwrap() > 0);
        reply
    });
    match mode.as_str() {
        "open" | "stop" => {
            app.wait_for("查看环境授权").unwrap();
            let device = std::env::var("DEVKEY_TEST_INVITE_DEVICE").unwrap();
            assert!(app.screen().texts().join("").contains(&device));
            if mode == "open" {
                app.press("查看邀请登记设备").unwrap();
                app.wait_for("按原客户端指纹查找").unwrap();
                let pin = std::env::var("DEVKEY_TEST_DEVICE_PIN").unwrap();
                apply_filter(&mut app, &pin);
                let row = format!("查看设备 1 · 已登记\n{device}");
                app.wait_for(&row).unwrap();
                assert_eq!(net.requests().len(), 2);
                app.press(&row).unwrap();
                app.wait_for("查看环境授权").unwrap();
                let detail = app.screen().texts().join("");
                assert!(detail.contains("已匹配原指纹") && detail.contains(&pin));
            }
            assert!(!app.shows("允许此设备使用五分钟") && !app.shows("结束环境授权"));
            app.press("查看环境授权").unwrap();
            if mode == "open" {
                app.wait_for("允许此设备使用五分钟").unwrap();
                assert!(
                    app.screen()
                        .texts()
                        .join("")
                        .contains("五分钟内最多签发两枚令牌")
                );
                confirm(
                    &mut app,
                    &net,
                    "允许此设备使用五分钟",
                    "确认签名开启五分钟授权",
                );
                app.wait_for("已确认开启本次环境授权。").unwrap();
                assert!(app.shows("结束环境授权"));
            } else {
                app.wait_for("结束环境授权").unwrap();
                let used = std::env::var("DEVKEY_TEST_USES").unwrap();
                assert!(
                    app.screen()
                        .texts()
                        .join("")
                        .contains(&format!("已签发 {used} / 2 次"))
                );
                confirm(&mut app, &net, "结束环境授权", "确认签名结束本次授权");
                app.wait_for("已确认结束本次环境授权。").unwrap();
                assert!(app.shows("允许此设备使用五分钟"));
            }
            assert_eq!(net.requests().len(), if mode == "open" { 5 } else { 3 });
        }
        "stable" => {
            confirm(&mut app, &net, "创建一次性登记码", "确认签名并创建");
            app.wait_for("复制登记码到本机").unwrap();
            confirm(&mut app, &net, "取消本次邀请", "确认签名取消邀请");
            app.wait_for("创建一次性登记码").unwrap();
            assert!(!app.shows("复制登记码到本机") && app.screen().clipboard().is_none());
            assert_eq!(net.requests().len(), 4);
        }
        "stale" => {
            app.wait_for("创建一次性登记码").unwrap();
            app.press("创建一次性登记码").unwrap();
            app.wait_for("确认签名并创建").unwrap();
            assert!(app.screen().texts().join("").contains("登记设备 · 4 台"));
            app.press("确认签名并创建").unwrap();
            app.wait_for("未确认邀请状态。请核对站点授权，再打开邀请查询。不会自动重试。")
                .unwrap();
            assert!(!app.shows("复制登记码到本机") && app.screen().clipboard().is_none());
            assert_eq!(net.requests().len(), 3);
        }
        "issue" => {
            confirm(&mut app, &net, "取消本次邀请", "确认签名取消邀请");
            confirm(&mut app, &net, "创建一次性登记码", "确认签名并创建");
            app.wait_for("复制登记码到本机").unwrap();
            let code = copy(&mut app, &net);
            println!("\nTEST_HANDOFF={code}");
        }
        "revoke" => {
            app.wait_for("撤销此登记设备").unwrap();
            let device = std::env::var("DEVKEY_TEST_INVITE_DEVICE").unwrap();
            assert!(!app.screen().texts().join("").contains(&device));
            app.press("查看邀请登记设备").unwrap();
            app.wait_for("查看更早的设备").unwrap();
            assert!(!app.shows("撤销此登记设备"));
            assert!(!app.screen().texts().join("").contains(&device));
            let pin = std::env::var("DEVKEY_TEST_DEVICE_PIN").unwrap();
            apply_filter(&mut app, &pin);
            app.wait_for("查看更早的设备").unwrap();
            assert!(app.screen().texts().join("").contains("本页没有匹配"));
            assert_eq!(net.requests().len(), 2);
            app.press("查看更早的设备").unwrap();
            let row = format!("查看设备 1 · 已登记\n{device}");
            app.wait_for(&row).unwrap();
            assert!(!app.shows("查看更早的设备"));
            app.press(&row).unwrap();
            app.wait_for("撤销此登记设备").unwrap();
            assert!(app.screen().texts().join("").contains(&device));
            assert!(app.screen().texts().join("").contains(&pin));
            assert!(app.screen().texts().join("").contains("已匹配原指纹"));
            confirm(&mut app, &net, "撤销此登记设备", "确认签名撤销设备");
            app.wait_for("请核对本站邀请和设备状态。").unwrap();
            assert!(app.screen().texts().join("").contains("设备已撤销。"));
            assert!(!app.shows("撤销此登记设备"));
        }
        _ => panic!(),
    }
}

#[test]
fn registered_device_can_open_history_without_revoking_the_visible_device() {
    let mut current = fixture();
    let issued = now() - 30;
    let row = Record {
        device: URL_SAFE_NO_PAD.encode([40; 32]),
        invite: current.target.issuer.clone(),
        issued,
        expires: issued + 600,
        state: State::Used,
    };
    current.current = Some(row.clone());
    let (mut app, network) = open(move |body| {
        if body == "{}" {
            return serde_json::to_string(&current).unwrap();
        }
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(body).unwrap(),
            serde_json::json!({"devices_after":""})
        );
        serde_json::to_string(&Page {
            owner: current.owner.clone(),
            session_id: current.session_id.clone(),
            target: current.target.clone(),
            devices_after: String::new(),
            devices: vec![row.clone()],
            more: false,
        })
        .unwrap()
    });
    app.wait_for("撤销此登记设备").unwrap();
    app.press("查看邀请登记设备").unwrap();
    app.wait_for("按原客户端指纹查找").unwrap();
    assert!(!app.shows("撤销此登记设备"));
    assert_eq!(network.requests().len(), 2);
}

#[test]
fn selecting_a_row_rechecks_the_device_before_offering_revocation() {
    for changed in [false, true] {
        let f = fixture();
        let device = URL_SAFE_NO_PAD.encode([30; 32]);
        let issued = now() - 1000;
        let record = Record {
            device: device.clone(),
            issued,
            expires: issued + 600,
            invite: f.target.issuer.clone(),
            state: State::Used,
        };
        let (mut app, net) = open(move |body| {
            if body == "{}" {
                return serde_json::to_string(&f).unwrap();
            }
            if body.contains("devices_after") {
                return serde_json::to_string(&Page {
                    owner: f.owner.clone(),
                    session_id: f.session_id.clone(),
                    target: f.target.clone(),
                    devices_after: String::new(),
                    devices: vec![record.clone()],
                    more: false,
                })
                .unwrap();
            }
            let q: Lookup = serde_json::from_str(body).unwrap();
            assert_eq!(q.lookup, record.invite);
            let mut r = record.clone();
            if changed {
                r.device = URL_SAFE_NO_PAD.encode([31; 32])
            } else {
                r.state = State::Revoked
            }
            serde_json::to_string(&Overview {
                current: Some(r),
                ..f.clone()
            })
            .unwrap()
        });
        app.wait_for("查看邀请登记设备").unwrap();
        app.press("查看邀请登记设备").unwrap();
        let row = format!("查看设备 1 · 已登记\n{device}");
        app.wait_for(&row).unwrap();
        assert!(!app.shows("撤销此登记设备") && !app.shows("创建一次性登记码"));
        app.press(&row).unwrap();
        if changed {
            app.wait_for("未确认邀请状态。请核对站点授权，再打开邀请查询。不会自动重试。")
                .unwrap();
        } else {
            app.wait_for("创建一次性登记码").unwrap();
            assert!(app.screen().texts().join("").contains("设备已撤销"));
        }
        assert!(!app.shows("撤销此登记设备"));
        assert_eq!(net.requests().len(), 3);
    }
}

#[test]
fn history_rejects_wrong_session_owner_target_or_order_and_clears_in_background() {
    for i in 0..5 {
        let (mut app, net) = open(move |body| {
            let o = fixture();
            if body == "{}" {
                return serde_json::to_string(&o).unwrap();
            }
            let mut page = Page {
                owner: o.owner,
                session_id: o.session_id,
                target: o.target,
                devices_after: String::new(),
                devices: vec![],
                more: false,
            };
            match i {
                0 => page.owner.clear(),
                1 => page.session_id.clear(),
                2 => page.target.environment = "elsewhere".into(),
                3 => {
                    // Even a one-second difference takes priority over the invite key.
                    let issued = now() - 1000;
                    page.devices = vec![device(1, issued), device(2, issued + 1)];
                }
                _ => (),
            }
            serde_json::to_string(&page).unwrap()
        });
        app.wait_for("查看邀请登记设备").unwrap();
        app.press("查看邀请登记设备").unwrap();
        if i != 4 {
            app.wait_for("无法核对登记记录。请重新打开邀请页，检查账号和站点版本。")
                .unwrap();
        } else {
            app.wait_for("刷新并回到最新").unwrap();
            assert!(
                app.screen()
                    .texts()
                    .join("")
                    .contains("暂无通过邀请登记的设备")
            );
            app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                .unwrap();
            app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                .unwrap();
        }
        assert!(app.shows("邀请新客户端"));
        assert!(!app.shows("刷新并回到最新"));
        assert_eq!(net.requests().len(), 2);
    }
}

#[test]
fn background_drops_unconfirmed_window_and_swapped_device_never_offers_approval() {
    for changed in [true, false] {
        let mut o = fixture();
        let issued = now() - 30;
        let row = Record {
            device: URL_SAFE_NO_PAD.encode([40; 32]),
            invite: o.target.issuer.clone(),
            state: State::Used,
            issued,
            expires: issued + 600,
        };
        o.current = Some(row.clone());
        let (mut app, network) = open(move |body| {
            if body == "{}" {
                return serde_json::to_string(&o).unwrap();
            }
            assert!(body.contains("window_for"));
            let info = Info {
                owner: o.owner.clone(),
                session_id: o.session_id.clone(),
                resource: o.target.resource(SITE),
                device: if changed {
                    URL_SAFE_NO_PAD.encode([41; 32])
                } else {
                    row.device.clone()
                },
                invite: row.invite.clone(),
                opened: 0,
                uses: 0,
            };
            serde_json::to_string(&info).unwrap()
        });
        app.wait_for("查看环境授权").unwrap();
        app.press("查看环境授权").unwrap();
        if changed {
            app.wait_for("未确认环境授权状态。请检查站点开关和设备后重新查询，不会自动重试。")
                .unwrap();
        } else {
            app.wait_for("允许此设备使用五分钟").unwrap();
            app.press("允许此设备使用五分钟").unwrap();
            app.wait_for("确认签名开启五分钟授权").unwrap();
            app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
                .unwrap();
            app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
                .unwrap();
        }
        assert_eq!(network.requests().len(), 2);
        assert!(app.shows("邀请新客户端") && !app.shows("确认签名开启五分钟授权"));
    }
}

fn apply_filter(app: &mut Headless, pin: &str) {
    app.press("按原客户端指纹查找").unwrap();
    app.wait_for("仅显示匹配设备").unwrap();
    assert!(!app.shows("刷新并回到最新"));
    if !pin.is_empty() {
        app.type_text("text:原客户端指纹 dc1-…", pin).unwrap();
    }
    app.press("仅显示匹配设备").unwrap();
}

fn device(n: u8, issued: u64) -> Record {
    let key = catalog::key(&URL_SAFE_NO_PAD.encode([n; 32])).unwrap();
    Record {
        device: URL_SAFE_NO_PAD.encode([n + 10; 32]),
        invite: URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes()),
        issued,
        expires: issued + 600,
        state: State::Used,
    }
}

fn filter_fixture(changed: bool) -> (Headless, Arc<StubNetwork>, String, String, String) {
    let f = fixture();
    // Both records must share a timestamp for invite-only ordering.
    let issued = now() - 1000;
    let mut rows = vec![device(1, issued), device(2, issued)];
    rows.sort_by(|a, b| b.invite.cmp(&a.invite));
    let first = format!("查看设备 1 · 已登记\n{}", rows[0].device);
    let second = format!("查看设备 2 · 已登记\n{}", rows[1].device);
    let pin = filter::fingerprint(SITE, &f, &rows[1]).unwrap();
    let (mut app, net) = open(move |body| {
        assert!(!body.contains("dc1-"));
        if body == "{}" {
            return serde_json::to_string(&f).unwrap();
        }
        if body.contains("devices_after") {
            return serde_json::to_string(&Page {
                owner: f.owner.clone(),
                session_id: f.session_id.clone(),
                target: f.target.clone(),
                devices_after: String::new(),
                devices: rows.clone(),
                more: false,
            })
            .unwrap();
        }
        if body.contains("window_for") {
            return serde_json::to_string(&Info {
                owner: f.owner.clone(),
                session_id: f.session_id.clone(),
                resource: f.target.resource(SITE),
                device: rows[1].device.clone(),
                invite: rows[1].invite.clone(),
                opened: 0,
                uses: 0,
            })
            .unwrap();
        }
        let q: Lookup = serde_json::from_str(body).unwrap();
        assert_eq!(q.lookup, rows[1].invite);
        let mut selected = rows[1].clone();
        if changed {
            selected.device = rows[0].device.clone()
        }
        serde_json::to_string(&Overview {
            current: Some(selected),
            ..f.clone()
        })
        .unwrap()
    });
    app.wait_for("查看邀请登记设备").unwrap();
    app.press("查看邀请登记设备").unwrap();
    app.wait_for(&second).unwrap();
    (app, net, pin, first, second)
}

#[test]
fn local_device_filter_never_sends_a_pin_or_falls_back_to_a_different_device() {
    let (mut app, net, pin, first, second) = filter_fixture(false);
    for invalid in [
        "",
        &pin[4..],
        &format!("{pin}x"),
        &format!("dc1-{}", "Z".repeat(43)),
    ] {
        apply_filter(&mut app, invalid);
        app.wait_for("请填写以 dc1- 开头的完整客户端指纹。")
            .unwrap();
        assert!(!app.shows(&first) && !app.shows(&second));
        app.press("取消指纹筛选").unwrap();
        app.wait_for(&first).unwrap();
    }
    let mut other = fixture();
    other.target.gateway = "another.example.org".into();
    let mismatched = filter::fingerprint(SITE, &other, &device(2, now() - 1000)).unwrap();
    apply_filter(&mut app, &mismatched);
    app.wait_for("刷新并回到最新").unwrap();
    assert!(app.screen().texts().join("").contains("本页没有匹配"));
    assert!(!app.shows(&first) && !app.shows(&second));
    app.press("取消指纹筛选").unwrap();
    app.wait_for(&first).unwrap();
    apply_filter(&mut app, &pin);
    app.wait_for(&second).unwrap();
    assert!(!app.shows(&first) && !app.shows("查看环境授权"));
    assert_eq!(net.requests().len(), 2);
    app.press(&second).unwrap();
    app.wait_for("查看环境授权").unwrap();
    assert!(app.screen().texts().join("").contains(&pin));
    assert!(!app.shows("创建一次性登记码"));
    app.press("查看环境授权").unwrap();
    app.wait_for("允许此设备使用五分钟").unwrap();
    app.press("允许此设备使用五分钟").unwrap();
    app.wait_for("确认签名开启五分钟授权").unwrap();
    assert!(app.screen().texts().join("").contains("已匹配原指纹"));
    app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
        .unwrap();
    app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
        .unwrap();
    app.wait_for("邀请新客户端").unwrap();
    assert!(!app.shows("确认签名开启五分钟授权"));
    assert!(!app.screen().texts().join("").contains(&pin));
    assert_eq!(net.requests().len(), 4);
    assert!(app.screen().clipboard().is_none());
}

#[test]
fn filtered_device_rechecks_the_selected_record_and_refuses_a_swapped_device() {
    let (mut app, net, pin, first, second) = filter_fixture(true);
    apply_filter(&mut app, &pin);
    app.wait_for(&second).unwrap();
    assert!(!app.shows(&first));
    app.press(&second).unwrap();
    app.wait_for("未确认邀请状态。请核对站点授权，再打开邀请查询。不会自动重试。")
        .unwrap();
    assert!(!app.shows("查看环境授权") && !app.shows("撤销此登记设备"));
    assert!(!app.screen().texts().join("").contains(&pin));
    assert_eq!(net.requests().len(), 3);
}
