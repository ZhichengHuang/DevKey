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
        out.status = 200;
        out.body = handler(body).into_bytes();
        reply.send(out);
    }));
    let network = Arc::new(
        StubNetwork::new([(format!("POST {SITE}/v1/grants/invite"), route)])
            .with_clock(cfg.clock.clone()),
    );
    cfg.network = Some(network.clone());
    let mut app = Headless::start(cfg).unwrap();
    app.first_render().unwrap();
    app.pause_clock().unwrap();
    app.press("邀请新客户端").unwrap();
    (app, network)
}

fn confirm(app: &mut Headless, net: &StubNetwork, start: &str, finish: &str) {
    app.wait_for(start).unwrap();
    let n = net.requests().len();
    app.press(start).unwrap();
    app.wait_for(finish).unwrap();
    assert_eq!(net.requests().len(), n);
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

fn setup(swapped: bool) -> (Headless, Arc<StubNetwork>) {
    let state = std::sync::Mutex::new(fixture());
    open(move |body| {
        let mut o = state.lock().unwrap();
        if let Ok(c) = serde_json::from_str::<Command>(body) {
            assert!(c.change == Change::Create);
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
        code: None,
    };
    let s = session();
    let c = sign(&s, &original, Step::Create, Some(&secret().unwrap())).unwrap();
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
            assert!(app.screen().texts().join("").contains(&device));
            confirm(&mut app, &net, "撤销此登记设备", "确认签名撤销设备");
            app.wait_for("请核对本站邀请和设备状态。").unwrap();
            assert!(app.screen().texts().join("").contains("设备已撤销。"));
            assert!(!app.shows("撤销此登记设备"));
        }
        _ => panic!(),
    }
}
