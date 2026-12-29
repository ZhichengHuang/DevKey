//! Local cancellation never approves, executes or renews a request.
use devkey_protocol::{Scope, pairing::ReviewLink};
use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde_json::{Value, json};
use std::{sync::mpsc, time::Duration};

#[derive(Clone, PartialEq)]
pub struct Card {
    pub text: String,
    target: Option<Scope>,
    lookup: Option<ReviewLink>,
}

impl Card {
    pub fn note(text: String) -> Self {
        Self {
            text,
            target: None,
            lookup: None,
        }
    }

    pub fn grant(system: bool, snapshot: &Value, grant: &Value, text: String) -> Self {
        let target = serde_json::from_value::<Scope>(grant["scope"].clone())
            .ok()
            .filter(|s| {
                matches!(
                    grant["state"].as_str(),
                    Some("waiting" | "active" | "applied")
                ) && snapshot["stopped"] == false
                    && snapshot["recoveryRequired"] == false
                    && snapshot["mac"] == s.mac
                    && snapshot["project"] == s.project
                    && snapshot["uid"] == s.uid
                    && grant["checkCode"] == s.check_code()
                    && !s.id.is_empty()
                    && s.valid_details()
                    && devkey_protocol::valid_reason(&s.reason)
            });
        let text = match target.as_ref().and_then(|s| s.details.as_ref()) {
            Some(details) => format!("{text}\n{}", details.display()),
            None => text,
        };
        let lookup = target
            .as_ref()
            .filter(|_| {
                grant["state"] == "waiting"
                    && snapshot["phoneRevoked"] == false
                    && snapshot["service"]
                        .as_str()
                        .is_some_and(|mode| crate::qr::mode_matches(system, mode))
            })
            .map(|s| ReviewLink::new(s, !system));
        Self {
            text,
            target,
            lookup,
        }
    }
}

const UNCONFIRMED: &str = "未确认撤销结果。请核对申请和网络状态，必要时使用紧急停止。";
fn outcome(system: bool, scope: &Scope, result: Option<Value>) -> &'static str {
    let Some(v) = result else { return UNCONFIRMED };
    if v["id"] != scope.id
        || v["checkCode"] != scope.check_code()
        || v["preview"] != !system
        || v["state"] != "revoked"
        || v["replayed"].as_bool().is_none()
    {
        return UNCONFIRMED;
    }
    if v["recoveryRequired"] == true {
        return "已撤销，恢复未确认。请保留恢复记录，在 Mac 核对网络设置和审计。";
    }
    let applied = match v["stateBeforeRevoke"].as_str() {
        Some("applied") => true,
        Some("waiting" | "active") => false,
        _ => return UNCONFIRMED,
    };
    if v["recoveryRequired"] != false || v["restoredOnRevoke"] != applied {
        return UNCONFIRMED;
    }
    if v["auditRecorded"] != true {
        return "已撤销，审计记录不完整。请核对本机状态。";
    }
    match (v["replayed"] == true, applied, system) {
        (true, _, _) => "已取得上次撤销回执。请核对当前状态。",
        (_, true, true) => "已撤销，当时已核实网络恢复。请复查系统设置。",
        (_, true, false) => "已撤销，模拟网络已恢复。",
        _ => "已撤销此申请。已发出的操作无法撤回。",
    }
}

#[derive(Clone, Copy)]
pub struct Controls {
    selected: Signal<Option<Scope>>,
    showing: Signal<Option<ReviewLink>>,
    message: Signal<String>,
}
impl Controls {
    pub fn new() -> Self {
        Self {
            selected: signal(None),
            showing: signal(None),
            message: signal(String::new()),
        }
    }
    pub fn reset(self) {
        self.showing.set(None);
        self.selected.set(None);
        self.message.set(String::new());
    }
    pub fn panel(
        self,
        system: Signal<bool>,
        cards: Signal<Vec<Card>>,
        running: Signal<bool>,
        stop_confirm: Signal<bool>,
        send: fn(bool, Value) -> Option<Value>,
    ) -> impl IntoElement {
        let (tx, rx) = mpsc::channel::<(bool, String)>();
        set_interval(Duration::from_millis(120), move || {
            while let Ok((mode, result)) = rx.try_recv() {
                running.set(false);
                if system.get() == mode {
                    self.message.set(result);
                }
            }
        });
        let list = dynamic(move || {
            let mut list = view().gap_2();
            for card in cards.get() {
                let mut row = view()
                    .p_3()
                    .gap_2()
                    .rounded(px(10.))
                    .bg(move || theme().secondary)
                    .child(text(card.text));
                if let Some(scope) = card.target {
                    let code = scope.check_code();
                    if let Some(link) = card.lookup {
                        let open = self.showing.get().as_ref() == Some(&link);
                        if open {
                            row = row.child(crate::qr::review(&link));
                        }
                        let label = if open {
                            "隐藏申请码".to_string()
                        } else {
                            format!("手机查找 · {code}")
                        };
                        row = row.child(
                            button()
                                .p_2()
                                .rounded(px(8.))
                                .bg(move || theme().background)
                                .disabled(move || running.get())
                                .on_press(move || {
                                    if running.get()
                                        || !cards.with(|cs| {
                                            cs.iter().any(|c| c.lookup.as_ref() == Some(&link))
                                        })
                                    {
                                        return;
                                    }
                                    self.selected.set(None);
                                    stop_confirm.set(false);
                                    self.showing
                                        .set(if open { None } else { Some(link.clone()) });
                                })
                                .child(text(label)),
                        );
                    }
                    let selected = self.selected.get().as_ref() == Some(&scope);
                    let label = if selected {
                        format!("确认撤销 · {code}")
                    } else {
                        format!("撤销申请 · {code}")
                    };
                    let reply = tx.clone();
                    if selected {
                        row = row
                            .child(text(
                                "将撤销这一项并尝试恢复其网络设置。恢复失败会停止整个服务。",
                            ))
                            .child(
                                button()
                                    .p_2()
                                    .on_press(move || self.reset())
                                    .child(text("取消撤销")),
                            );
                    }
                    let cancel = move || {
                        if running.get()
                            || !cards
                                .get()
                                .iter()
                                .any(|c| c.target.as_ref() == Some(&scope))
                        {
                            return;
                        }
                        stop_confirm.set(false);
                        self.showing.set(None);
                        if !selected || self.selected.get().as_ref() != Some(&scope) {
                            self.message.set(String::new());
                            self.selected.set(Some(scope.clone()));
                            return;
                        }
                        self.selected.set(None);
                        running.set(true);
                        self.message.set(format!("正在撤销 · {code}"));
                        let mode = system.get();
                        let scope = scope.clone();
                        let out = reply.clone();
                        std::thread::spawn(move || {
                            let body = json!({"kind":"revoke-task","id":scope.id,"checkCode":scope.check_code(),"preview":!mode});
                            let note = outcome(mode, &scope, send(mode, body));
                            let _ = out.send((mode, format!("{} · {note}", scope.check_code())));
                        });
                    };
                    row = row.child(
                        button()
                            .p_2()
                            .rounded(px(8.))
                            .bg(move || theme().background)
                            .on_press(cancel)
                            .child(text(label)),
                    );
                }
                list = list.child(row);
            }
            list
        });
        view()
            .flex_1()
            .gap_2()
            .child(when(
                move || !self.message.get().is_empty(),
                move || text(move || self.message.get()),
            ))
            .child(scroll().flex_1().child(list))
    }

    pub fn sync(self, cards: &[Card]) {
        if let Some(link) = self.showing.get()
            && !cards.iter().any(|card| card.lookup.as_ref() == Some(&link))
        {
            self.showing.set(None);
        }
        if let Some(scope) = self.selected.get()
            && !cards
                .iter()
                .any(|card| card.target.as_ref() == Some(&scope))
        {
            self.selected.set(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SENT: AtomicUsize = AtomicUsize::new(0);
    fn fixture() -> Scope {
        Scope {
            mac: "test-mac".into(),
            id: "b440b75b-c08d-473b-a13e-72597dd17284".into(),
            project: "preview-project".into(),
            session: "sample".into(),
            uid: 501,
            operation: "network.dns".into(),
            resource: "preview|Wi-Fi|127.0.0.1|300s".into(),
            reason: "local demo".into(),
            details: None,
            deadline: 100,
        }
    }
    fn snapshot() -> Value {
        let s = fixture();
        json!({"mac":s.mac,"uid":s.uid,"project":s.project,"service":"preview","stopped":false,
            "recoveryRequired":false,"grants":[{"scope":s,"checkCode":s.check_code(),"state":"applied"}]})
    }
    #[test]
    fn task_card_only_attaches_a_valid_declaration_with_a_matching_code() {
        let mut snap = snapshot();
        let mut s = fixture();
        s.details = Some(
            serde_json::from_value(json!({
                "title":"路由测试", "spend":{"limitUsd":4.75,"services":["demo"]}
            }))
            .unwrap(),
        );
        snap["grants"][0]["scope"] = json!(s);
        let card = |v: &Value| Card::grant(false, v, &v["grants"][0], "network.dns".into());
        assert!(card(&snap).target.is_none());
        assert_eq!(card(&snap).text, "network.dns");
        snap["grants"][0]["checkCode"] = json!(s.check_code());
        let current = card(&snap);
        assert!(current.target.is_some());
        assert!(current.text.contains("路由测试") && current.text.contains("USD 4.75"));
        assert!(current.text.contains("不强制限额") && current.text.contains("demo"));
    }

    #[test]
    fn grant_card_shows_declarations_only_for_local_verification() {
        use devkey_protocol::grant;
        let mut snap = snapshot();
        let mut s = fixture();
        s.operation = grant::OPERATION.into();
        s.details = Some(
            serde_json::from_value(json!({"title":"测试签发", "spend":{"limitUsd":0}})).unwrap(),
        );
        for (resource, allowed) in [
            (
                grant::verification("demo", "openai", "gateway.example.com").unwrap(),
                true,
            ),
            (
                grant::resource("demo", "openai", "gateway.example.com").unwrap(),
                false,
            ),
        ] {
            s.resource = resource;
            snap["grants"][0] = json!({"scope":s,"checkCode":s.check_code(),"state":"waiting"});
            let card = Card::grant(false, &snap, &snap["grants"][0], "本机网关".into());
            assert_eq!(card.target.is_some(), allowed);
            assert_eq!(card.text.contains("测试签发"), allowed);
            assert_eq!(card.text.contains("USD 0.00"), allowed);
        }
    }

    fn receipt() -> Value {
        let s = fixture();
        json!({"id":s.id,"state":"revoked","checkCode":s.check_code(),"preview":true,"replayed":false,
            "stateBeforeRevoke":"applied","recoveryRequired":false,"auditRecorded":true,"restoredOnRevoke":true})
    }
    fn send(system: bool, body: Value) -> Option<Value> {
        let s = fixture();
        assert!(!system);
        assert_eq!(
            body,
            json!({"kind":"revoke-task","id":s.id,"checkCode":s.check_code(),"preview":true})
        );
        SENT.fetch_add(1, Ordering::SeqCst);
        Some(receipt())
    }

    #[component]
    fn PendingControl() -> impl IntoElement {
        let controls = Controls::new();
        let mut state = snapshot();
        state["phoneRevoked"] = json!(false);
        state["grants"][0]["state"] = json!("waiting");
        assert!(
            crate::describe(true, Some(state.clone())).2[0]
                .lookup
                .is_none()
        );
        let rows = signal(crate::describe(false, Some(state)).2);
        let system = signal(false);
        let busy = signal(false);
        let confirm = signal(false);
        nsh_core::element::desktop::window()
            .id("review-code")
            .content(move || {
                controls.panel(system, rows, busy, confirm, |_, _| {
                    panic!("no local action expected")
                })
            })
    }
    #[test]
    fn pending_review_qr_toggles_locally_without_sending_a_command() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<PendingControl>(),
        ))
        .unwrap();
        let show = format!("手机查找 · {}", fixture().check_code());
        h.wait_for(&show).unwrap();
        h.press(&show).unwrap();
        h.wait_for("隐藏申请码").unwrap();
        h.press("隐藏申请码").unwrap();
        h.wait_for(&show).unwrap();
    }
    #[component]
    fn LocalControl() -> impl IntoElement {
        let controls = Controls::new();
        let mut state = snapshot();
        state["startupRecovery"] = json!({"operation":"network.https","event":"network_baseline_confirmed",
            "preview":true,"auditRecorded":true,"at":50});
        let rows = signal(crate::describe(false, Some(state)).2);
        let system = signal(false);
        let busy = signal(false);
        let confirm = signal(false);
        nsh_core::element::desktop::window()
            .id("local-control")
            .content(move || controls.panel(system, rows, busy, confirm, send))
    }
    #[test]
    fn local_revoke_requires_confirmation_and_shows_simulated_recovery() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<LocalControl>(),
        ))
        .unwrap();
        h.wait_for("本次启动 · 模拟 HTTPS 代理\n当时已是初始设置，未执行更改")
            .unwrap();
        let code = fixture().check_code();
        let button = format!("撤销申请 · {code}");
        let confirm = format!("确认撤销 · {code}");
        h.wait_for(&button).unwrap();
        h.press(&button).unwrap();
        h.wait_for(&confirm).unwrap();
        h.press("取消撤销").unwrap();
        h.wait_for(&button).unwrap();
        assert_eq!(SENT.load(Ordering::SeqCst), 0);
        h.press(&button).unwrap();
        h.wait_for(&confirm).unwrap();
        h.press(&confirm).unwrap();
        h.wait_for(&format!("{code} · 已撤销，模拟网络已恢复。"))
            .unwrap();
        assert_eq!(SENT.load(Ordering::SeqCst), 1);
    }
    #[test]
    fn local_revoke_never_claims_success_for_other_or_inconsistent_receipts() {
        let scope = fixture();
        assert_eq!(outcome(true, &scope, Some(receipt())), UNCONFIRMED);
        for field in [
            "checkCode",
            "id",
            "state",
            "replayed",
            "stateBeforeRevoke",
            "recoveryRequired",
            "restoredOnRevoke",
        ] {
            let mut r = receipt();
            r[field] = Value::Null;
            assert_eq!(outcome(false, &scope, Some(r)), UNCONFIRMED);
        }
        let mut r = receipt();
        r["auditRecorded"] = json!(false);
        assert!(outcome(false, &scope, Some(r.clone())).contains("审计记录不完整"));
        r["recoveryRequired"] = json!(true);
        r["restoredOnRevoke"] = json!(false);
        assert!(outcome(false, &scope, Some(r)).contains("恢复未确认"));
        for key in ["mac", "uid", "project", "stopped", "recoveryRequired"] {
            let mut s = snapshot();
            s[key] = Value::Null;
            assert!(crate::describe(false, Some(s)).2[0].target.is_none());
        }
        let mut s = snapshot();
        s["grants"][0]["scope"]["reason"] = json!("revised");
        assert!(crate::describe(false, Some(s)).2[0].target.is_none());
    }
}
