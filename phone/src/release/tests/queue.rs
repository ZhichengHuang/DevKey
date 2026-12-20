use super::*;
use devkey_protocol::deployment::inbox;
use std::time::Duration;

const PASTE: &str = "粘贴待审清单";
const TITLE: &str = "离线待审 · 2 个站点 · 2 条申请";
const BACK: &str = "返回待审清单";
const VERIFY: &str = "已核对账号和脚本，继续";
const STAGE: &str = "签名允许上传候选版本";
const APPROVE: &str = "签名批准此构件";
const REJECT: &str = "签名拒绝此提交";

fn pair() -> (Request, Request, Stage) {
    let a = sample();
    let mut b = a.clone();
    b.id = format!("ca-{}", "bc".repeat(12));
    b.attempt = 1;
    b.rule.host = "next.example.org".into();
    let stage = Stage {
        account: "ab".repeat(16),
        script: "cd".repeat(16),
        database: "10203040-1020-3040-1020-304050607080".into(),
        namespace: "9921".into(),
    };
    (a, b, stage)
}

pub(super) fn label(r: &Request, stage: bool) -> String {
    let action = if stage {
        "上传候选版本"
    } else {
        "仅导出 ZIP"
    };
    format!(
        "{action} · {}\n{}\n运行 {} · 第 {} 次\n{}",
        wrap(&r.rule.worker),
        wrap(&r.rule.host),
        r.run,
        r.attempt,
        wrap(&r.id)
    )
}

fn phone() -> (
    nsh_testing::Headless,
    std::sync::Arc<nsh_testing::StubNetwork>,
) {
    let mut config = nsh_engine::EngineConfig::new(nsh_engine::Root::of::<crate::App>());
    config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
    let wire = std::sync::Arc::new(nsh_testing::StubNetwork::new::<nsh_testing::StubRoute>([]));
    config.network = Some(wire.clone());
    let mut app = nsh_testing::Headless::start(config).unwrap();
    app.wait_for("离线发布审批").unwrap();
    app.press("离线发布审批").unwrap();
    app.wait_for(PASTE).unwrap();
    (app, wire)
}

#[test]
fn offline_list_selection_resets_consent_and_only_signs_the_displayed_item() -> Result<()> {
    let (a, b, stage) = pair();
    let clipboard = inbox::encode(&[a.encode()?, stage.encode(&b)?], now())?;
    let (mut app, wire) = phone();
    for upload in [false, true] {
        app.set_clipboard(Some(clipboard.clone()));
        app.press(PASTE).unwrap();
        app.wait_for(TITLE).unwrap();
        app.wait_for("仅导出 ZIP 1 条 · 上传候选版本 1 条").unwrap();
        assert!(!app.shows(APPROVE) && !app.shows(REJECT) && !app.shows(STAGE));
        app.press(&label(&b, true)).unwrap();
        app.wait_for(VERIFY).unwrap();
        app.press(VERIFY).unwrap();
        app.wait_for(STAGE).unwrap();
        app.press(BACK).unwrap();
        app.wait_for(TITLE).unwrap();
        assert!(!app.shows(STAGE));
        app.press(&label(&b, true)).unwrap();
        app.wait_for(VERIFY).unwrap();
        assert!(!app.shows(STAGE));
        app.set_clipboard(Some("changed after review".into()));
        if upload {
            app.press(VERIFY).unwrap();
            app.wait_for(STAGE).unwrap();
            app.press(STAGE).unwrap();
        } else {
            app.press(BACK).unwrap();
            app.press(&label(&a, false)).unwrap();
            app.wait_for(APPROVE).unwrap();
            assert!(!app.shows(VERIFY) && !app.shows(STAGE));
            app.press(REJECT).unwrap();
        }
        let kind = if upload { "批准" } else { "拒绝" };
        app.wait_for(&format!(
            "已复制{kind}签名。请通过可信渠道交给发布端并核实状态。"
        ))
        .unwrap();
        let chosen = if upload { &b } else { &a };
        app.wait_for(&format!(
            "交回原发布目录 · {}\n{}",
            wrap(&chosen.rule.host),
            wrap(&chosen.id)
        ))
        .unwrap();
        let receipt = Receipt::parse(app.screen().clipboard().unwrap())?;
        let sig = Signature::from_der(&receipt.signature)?;
        let valid = |msg: String| key().verifying_key().verify(msg.as_bytes(), &sig).is_ok();
        assert_eq!(receipt.id, if upload { &b.id } else { &a.id }.as_str());
        assert_eq!(
            valid(stage.message(&b, Decision::Approve, receipt.at)?),
            upload
        );
        assert_eq!(valid(a.message(Decision::Reject, receipt.at)?), !upload);
        assert!(!app.shows(TITLE) && !app.shows(BACK) && !app.shows(STAGE));
        app.wait_for(PASTE).unwrap();
    }
    assert!(wire.requests().is_empty());
    Ok(())
}

#[test]
fn offline_list_invalid_expired_or_backgrounded_never_leaves_controls() -> Result<()> {
    let (mut a, b, stage) = pair();
    let (mut app, wire) = phone();
    let mut other = a.clone();
    other.rule.reviewer = "ee".repeat(32);
    let single = inbox::encode(&[a.encode()?], now())?;
    for bad in [
        a.encode()?,
        inbox::encode(&[other.encode()?], now())?,
        single.replace("test.", "evil."),
    ] {
        app.set_clipboard(Some(bad));
        app.press(PASTE).unwrap();
        app.wait_for("无法核对完整清单。请检查格式、期限与专用公钥。")
            .unwrap();
        assert!(!app.shows(APPROVE) && !app.shows("清空待审清单"));
    }
    app.set_clipboard(Some(single));
    app.press("粘贴发布申请").unwrap();
    app.wait_for("无法核对申请，请检查格式、审批公钥和两端时间。")
        .unwrap();
    for end in ["clear", "list", "selection", "expired", "back"] {
        a.created = now() - 880;
        let text = inbox::encode(&[a.encode()?, stage.encode(&b)?], now())?;
        app.set_clipboard(Some(text.clone()));
        app.press(PASTE).unwrap();
        app.wait_for(TITLE).unwrap();
        if matches!(end, "selection" | "back") {
            app.press(&label(&b, true)).unwrap();
            app.press(VERIFY).unwrap();
            app.wait_for(STAGE).unwrap();
        }
        match end {
            "clear" => app.press("清空待审清单").unwrap(),
            "expired" | "back" => {
                app.fast_forward(Duration::from_secs(22)).unwrap();
                if end == "back" {
                    app.press(BACK).unwrap();
                }
                app.wait_for("清单已到期或无法核对，请重新取得待审清单。")
                    .unwrap();
            }
            _ => {
                app.set_environment("leave", |env| env.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("return", |env| env.lifecycle = Lifecycle::Active)
                    .unwrap();
                app.wait_for("已离开前台，请重新粘贴并核对。").unwrap();
            }
        }
        app.wait_for(PASTE).unwrap();
        assert_eq!(app.screen().clipboard(), Some(text.as_str()));
        assert!(!app.shows(TITLE) && !app.shows(BACK) && !app.shows(STAGE) && !app.shows(REJECT));
    }
    assert!(wire.requests().is_empty());
    Ok(())
}
