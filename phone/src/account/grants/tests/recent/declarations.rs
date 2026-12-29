use super::*;

const KEEP: &str = "随本次回执保留任务与费用声明";
const CANCEL: &str = "取消随回执保留声明";
const SHOW: &str = "查看签署时的任务与费用";
const HIDE: &str = "收起签署时的声明";
const CLEAR: &str = "仅清除此声明";
const APPROVE: &str = "已核对，批准一次计费生成";
const SIGN: &str = "确认签名并允许计费";
const TITLE: &str = "测试导出账单";
const PROMPT: &str = "只供生成服务使用的文本";

fn paid() -> Claim {
    let (_, mut c) = pair();
    c.generation=Some(serde_json::from_value(serde_json::json!({
        "model":"demo-model","text":PROMPT,"max_tokens":32,
        "details":{"title":TITLE,"spend":{"limitUsd":2.01,"estimateUsd":0.09,"services":["openai","ark"]}}
    })).unwrap());
    c
}

fn tap(app: &mut Headless, label: &str) {
    app.wait_for(label).unwrap();
    app.press(label).unwrap();
}

fn hidden(app: &Headless) {
    let screen = app.screen().texts().join("");
    for private in [TITLE, PROMPT, "USD 2.01", "USD 0.09", "openai、ark"] {
        assert!(!screen.contains(private));
    }
}

fn reveal(app: &mut Headless, c: &Claim) {
    hidden(app);
    tap(app, SHOW);
    app.wait_for(HIDE).unwrap();
    let screen = app.screen().texts().join("");
    let details = c.generation.as_ref().unwrap().details.as_ref().unwrap();
    assert!(screen.contains(&details.display()) && !screen.contains(PROMPT));
    assert!(screen.contains("不能证明批准已送达或实际扣费"));
}

fn opt_in(app: &mut Headless) {
    tap(app, "查看计费生成申请");
    tap(app, APPROVE);
    app.wait_for(SIGN).unwrap();
    tap(app, KEEP);
    app.wait_for(CANCEL).unwrap();
    assert!(!app.shows(SIGN));
    tap(app, APPROVE);
    tap(app, SIGN);
    app.wait_for(SHOW).unwrap();
}

#[test]
fn retention_is_per_approval_and_defaults_off() {
    let c = paid();
    for choice in ["default", "cancel", "deny"] {
        let deny = choice == "deny";
        let (mut app, net) = ready(
            &c,
            if deny { "denied" } else { "approved" },
            &c.ticket,
            "spent",
            &c.ticket,
        );
        tap(&mut app, "查看计费生成申请");
        app.wait_for(KEEP).unwrap();
        if choice != "default" {
            tap(&mut app, KEEP);
        }
        if deny {
            tap(&mut app, "拒绝申请");
            tap(&mut app, "确认签名拒绝");
            app.wait_for("已拒绝计费生成。").unwrap();
            assert!(!app.shows("暂存回执并返回"));
        } else {
            if choice == "cancel" {
                tap(&mut app, CANCEL);
            }
            tap(&mut app, APPROVE);
            tap(&mut app, SIGN);
            app.wait_for("查询领取状态").unwrap();
            assert!(!app.shows(SHOW));
            save(&mut app);
            tap(
                &mut app,
                &format!("打开回执 1 · 计费生成 · {}", c.code(SITE)),
            );
            app.wait_for("查询领取状态").unwrap();
        }
        hidden(&app);
        assert!(!app.shows(SHOW) && !app.shows(CLEAR));
        assert_eq!(net.requests().len(), 2);
    }
}

#[test]
fn only_the_matching_receipt_reveals_details_without_a_new_request() {
    let c = paid();
    let mut catalog = claim();
    catalog.ticket = c.ticket.clone();
    let mut endpoints = routes(&c, "approved", &catalog.device, "withdrawn", &c.ticket);
    endpoints.extend(routes(
        &catalog,
        "approved",
        &catalog.ticket,
        "approved",
        &catalog.ticket,
    ));
    let (mut app, net) = open_account(endpoints);
    opt_in(&mut app);
    assert!(app.screen().texts().join("").contains("提交回复未确认"));
    let requests = net.requests();
    assert_eq!(requests.len(), 2);
    let HttpBody::Bytes(bytes) = &requests[1].body else {
        panic!()
    };
    let d: Decision = serde_json::from_slice(bytes).unwrap();
    assert_eq!(d.claim, c);
    assert!(d.approve);
    reveal(&mut app, &c);
    save(&mut app);
    hidden(&app);
    approve(&mut app, false);
    assert!(!app.shows(SHOW) && !app.shows(KEEP));
    save(&mut app);
    tap(
        &mut app,
        &format!("打开回执 1 · 计费生成 · {}", c.code(SITE)),
    );
    app.wait_for(SHOW).unwrap();
    tap(&mut app, "撤回本次批准");
    app.wait_for("确认撤回这笔批准").unwrap();
    reveal(&mut app, &c);
    assert!(!app.shows("确认撤回这笔批准"));
    tap(&mut app, HIDE);
    app.wait_for(SHOW).unwrap();
    reveal(&mut app, &c);
    tap(&mut app, CLEAR);
    app.wait_for("已清除此声明，回执仍可查询。").unwrap();
    hidden(&app);
    assert!(!app.shows(SHOW));
    save(&mut app);
    tap(
        &mut app,
        &format!("打开回执 1 · 计费生成 · {}", c.code(SITE)),
    );
    app.wait_for("查询领取状态").unwrap();
    assert!(!app.shows(SHOW));
    tap(&mut app, "撤回本次批准");
    app.wait_for("确认撤回这笔批准").unwrap();
    assert_eq!(net.requests().len(), 4);
    tap(&mut app, "确认撤回这笔批准");
    app.wait_for("已撤回本次批准，客户端无法再领取。").unwrap();
    query(&net, 4, "streams", &c, true);
    assert_eq!(net.requests().len(), 5);
}

#[test]
fn declaration_hides_on_interruption_and_expires_with_its_receipt() {
    for exit in ["background", "expiry", "terminal", "remove"] {
        let c = paid();
        let (mut app, net) = ready(&c, "approved", &c.ticket, "spent", &c.ticket);
        opt_in(&mut app);
        save(&mut app);
        let row = format!("打开回执 1 · 计费生成 · {}", c.code(SITE));
        tap(&mut app, &row);
        app.wait_for(SHOW).unwrap();
        reveal(&mut app, &c);
        app.set_environment("interrupt", |env| env.lifecycle = Lifecycle::Inactive)
            .unwrap();
        app.set_environment("return", |env| env.lifecycle = Lifecycle::Active)
            .unwrap();
        app.wait_for(SHOW).unwrap();
        reveal(&mut app, &c);
        match exit {
            "background" => {
                app.set_environment("leave", |env| env.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("back", |env| env.lifecycle = Lifecycle::Active)
                    .unwrap();
            }
            "expiry" => app.fast_forward(Duration::from_secs(REVIEW + 6)).unwrap(),
            "terminal" => {
                tap(&mut app, "查询领取状态");
                app.wait_for("批准已被领取，无法撤回。请核对服务商账单。")
                    .unwrap();
                query(&net, 2, "streams", &c, false);
            }
            _ => {
                tap(&mut app, "移除本机这笔回执");
                app.wait_for("已移除本机回执，未改变云端批准状态。")
                    .unwrap();
            }
        }
        hidden(&app);
        for label in [&row[..], SHOW, HIDE, CLEAR, "本页暂存回执", "查询领取状态"] {
            assert!(!app.shows(label), "{exit}: {label}");
        }
        assert_eq!(net.requests().len(), if exit == "terminal" { 3 } else { 2 });
    }
}

#[test]
fn late_approval_after_background_does_not_restore_a_declaration() {
    let c = paid();
    let mut endpoints = routes(&c, "approved", &c.ticket, "spent", &c.ticket);
    endpoints[1].1.delay = Duration::from_secs(6);
    let (mut app, net) = open_account(endpoints);
    for button in ["查看计费生成申请", KEEP, APPROVE, SIGN] {
        tap(&mut app, button);
    }
    app.wait_for("正在提交本站签名…").unwrap();
    assert_eq!(net.requests().len(), 2);
    app.set_environment("leave", |e| e.lifecycle = Lifecycle::Background)
        .unwrap();
    app.set_environment("return", |e| e.lifecycle = Lifecycle::Active)
        .unwrap();
    app.fast_forward(Duration::from_secs(8)).unwrap();
    hidden(&app);
    assert!(!app.shows(SHOW) && !app.shows("查询领取状态") && !app.shows("本页暂存回执"));
    tap(&mut app, "查看计费生成申请");
    app.wait_for(KEEP).unwrap();
    assert!(!app.shows(CANCEL));
    assert_eq!(net.requests().len(), 3);
}
