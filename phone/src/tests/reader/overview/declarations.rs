//! Native Shell, two isolated encrypted Mac services and a simulated keychain.
use super::*;

const ON: &str = "为新决定暂存任务与费用声明";
const OFF: &str = "关闭并清除各连接的任务与费用声明";
const REASON: &str = "仅供申请页面核实";

struct Request {
    id: String,
    code: String,
    session: String,
}

impl Request {
    fn send(server: &Server, title: &str) -> Result<Self> {
        let session = random();
        let ticket = server.lock().unwrap().0.local(
            &session,
            "request_capability",
            json!({"capability":"service.restart","why":REASON,"title":title,
                "spend":{"limitUsd":8,"estimateUsd":0.29,"services":["fal","runpod"]}}),
            now(),
        )?;
        Ok(Self {
            session,
            id: ticket["requestId"].as_str().unwrap().into(),
            code: ticket["checkCode"].as_str().unwrap().into(),
        })
    }

    fn deny(app: &mut Headless, server: &Server, title: &str) -> Result<Self> {
        let ticket = Self::send(server, title)?;
        app.press("刷新申请").unwrap();
        app.wait_for("拒绝").unwrap();
        app.press("拒绝").unwrap();
        app.wait_for(&format!("核实上次决定 · {}", ticket.code))
            .unwrap();
        server.lock().unwrap().0.finish(&ticket.session);
        Ok(ticket)
    }

    fn button(&self, action: &str) -> String {
        format!("查看声明 · {} · {action}\n申请 {}", self.code, self.id)
    }

    fn receipt(&self, action: &str) -> String {
        format!(
            "核实 · {} · {action}\nservice.restart\n申请 {}",
            self.code, self.id
        )
    }
}

fn declaration(title: &str) -> String {
    format!(
        "签署时的申请方声明\n任务 · {title}\n申报最高费用 · USD 8.00（不强制限额）\n预计费用 · USD 0.29\n申报服务 · fal、runpod\n仅供核对，不代表实际扣费。"
    )
}

fn hidden(app: &Headless, terms: &[&str]) {
    for text in app.screen().texts() {
        assert!(!terms.iter().any(|term| text.contains(term)), "{text}");
    }
}

#[test]
fn retained_history_declaration_opt_in_cannot_restore_earlier_records() -> Result<()> {
    let (mut app, wire, a, _) = two(0)?;
    select_mac(&mut app, false);
    let old = Request::deny(&mut app, &a, "旧任务")?;
    app.press("最近决定 · 1").unwrap();
    app.wait_for(ON).unwrap();
    hidden(&app, &["旧任务", REASON, "查看声明 · ", "USD 8.00"]);
    app.press(ON).unwrap();
    app.wait_for(OFF).unwrap();
    assert!(!app.shows(&old.button("拒绝")));
    app.press("收起最近决定").unwrap();
    let new = Request::deny(&mut app, &a, "新任务")?;
    app.press("最近决定 · 2").unwrap();
    app.wait_for(&new.button("拒绝")).unwrap();
    hidden(&app, &["旧任务", "新任务", REASON, "USD 8.00"]);
    app.press(&new.button("拒绝")).unwrap();
    app.wait_for(&declaration("新任务")).unwrap();
    hidden(&app, &["旧任务", REASON]);
    background_and_return(&mut app);
    app.wait_for(&new.button("拒绝")).unwrap();
    hidden(&app, &["新任务", REASON]);
    app.press(&new.button("拒绝")).unwrap();
    app.wait_for(&declaration("新任务")).unwrap();
    app.fast_forward(Duration::from_secs(605)).unwrap();
    hidden(
        &app,
        &["旧任务", "新任务", "查看声明 · ", "最近决定 ·", "USD 8.00"],
    );
    assert_eq!(wire.requests().len(), 4);
    Ok(())
}

#[test]
fn retained_history_declaration_is_private_to_one_row_and_purged_across_macs() -> Result<()> {
    let (mut app, wire, a, b) = two(0)?;
    app.press(KEEP).unwrap();
    app.press(ON).unwrap();
    select_mac(&mut app, false);
    let first = Request::deny(&mut app, &a, "第一台任务")?;
    app.press("连接设置").unwrap();
    select_mac(&mut app, true);
    app.fast_forward(Duration::from_secs(1)).unwrap();
    let second = Request::deny(&mut app, &b, "第二台任务")?;
    app.press("连接设置").unwrap();
    app.press(ACTIVITY).unwrap();
    app.press(TIMELINE).unwrap();
    let row = format!(
        "1 · Mac 已确认收到\n预览服务 · second.example.org\n{OTHER}\n拒绝 · {}",
        second.code
    );
    app.wait_for(&row).unwrap();
    hidden(
        &app,
        &[
            "第一台任务",
            "第二台任务",
            "查看声明 · ",
            "USD 8.00",
            REASON,
        ],
    );
    app.press(&row).unwrap();
    app.press(&second.button("拒绝")).unwrap();
    app.wait_for(&declaration("第二台任务")).unwrap();
    hidden(&app, &["第一台任务", &first.id, REASON]);
    app.press(OFF).unwrap();
    app.wait_for(ON).unwrap();
    app.press(ON).unwrap();
    app.wait_for(&second.receipt("拒绝")).unwrap();
    hidden(&app, &["第二台任务", "查看声明 · ", "USD 8.00"]);
    app.press("连接设置").unwrap();
    select_mac(&mut app, false);
    app.press("最近决定 · 1").unwrap();
    app.wait_for(&first.receipt("拒绝")).unwrap();
    hidden(
        &app,
        &["第一台任务", "第二台任务", "查看声明 · ", "USD 8.00"],
    );
    assert_eq!(wire.requests().len(), 4);
    app.press(CLEAR).unwrap();
    app.press("连接设置").unwrap();
    app.wait_for(ON).unwrap();
    Ok(())
}

#[test]
fn retained_history_declaration_survives_lost_reply_but_not_filter_or_readback() -> Result<()> {
    let (mut app, wire, a, _) = two_with_delay(0, Duration::from_secs(50))?;
    app.press(ON).unwrap();
    select_mac(&mut app, false);
    let one = Request::send(&a, "同一申请")?;
    app.press("刷新申请").unwrap();
    app.press("允许一次 · 60 秒内开始").unwrap();
    app.wait_for("处理中…").unwrap();
    app.fast_forward(Duration::from_secs(46)).unwrap();
    app.wait_for("未确认送达 · 1 条").unwrap();
    app.press("刷新申请").unwrap();
    app.wait_for("撤销现有授权").unwrap();
    app.press("撤销现有授权").unwrap();
    app.wait_for("最近决定 · 2").unwrap();
    app.press("最近决定 · 2").unwrap();
    app.press(&one.button("撤销")).unwrap();
    app.wait_for(&declaration("同一申请")).unwrap();
    app.press("只看未确认送达").unwrap();
    app.wait_for(&one.button("允许一次")).unwrap();
    hidden(&app, &["同一申请", "USD 8.00", "· 撤销"]);
    app.press(&one.button("允许一次")).unwrap();
    app.wait_for(&declaration("同一申请")).unwrap();
    assert_eq!(wire.requests().len(), 4);
    app.press(&one.receipt("允许一次")).unwrap();
    app.wait_for("最近决定 · 2").unwrap();
    app.press("最近决定 · 2").unwrap();
    app.wait_for(&one.button("允许一次")).unwrap();
    hidden(&app, &["同一申请", "USD 8.00", "未确认送达 · 1 条"]);
    assert_eq!(wire.requests().len(), 5);
    assert_eq!(
        a.lock()
            .unwrap()
            .1
            .iter()
            .filter(|id| **id == one.id)
            .count(),
        2
    );
    Ok(())
}

#[test]
fn retained_history_declaration_does_not_capture_cancelled_signatures() -> Result<()> {
    let (mut app, wire, server) =
        simulated_screen(Duration::ZERO, nsh_engine::Root::of::<CancelOnce>())?;
    let first = denied(&mut app, &server)?;
    app.press("最近决定 · 1").unwrap();
    app.press(ON).unwrap();
    app.wait_for(OFF).unwrap();
    app.press("收起最近决定").unwrap();
    let cancelled = Request::send(&server, "取消测试")?;
    app.press("刷新申请").unwrap();
    app.wait_for("允许一次 · 60 秒内开始").unwrap();
    app.press("允许一次 · 60 秒内开始").unwrap();
    app.wait_for("未发送决定。请核对申请有效期和生物识别结果。")
        .unwrap();
    app.press("最近决定 · 1").unwrap();
    app.wait_for(&lookup(&first)).unwrap();
    hidden(
        &app,
        &["查看声明 · ", "取消测试", &cancelled.id, "USD 8.00"],
    );
    assert_eq!(wire.requests().len(), 3);
    assert_eq!(
        server.lock().unwrap().0.snapshot()["grants"][0]["state"],
        "waiting"
    );
    Ok(())
}
