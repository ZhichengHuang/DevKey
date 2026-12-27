//! Explicit, short-lived readback after the original Codex connection closes.
use crate::services::Lookup;
use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use std::{
    sync::mpsc,
    time::{Duration, SystemTime},
};

const INVALID: &str = "请填写完整的小写申请编号和最新核对码，例如 ABCD-1234。";
const INVALID_ROUND: &str = "请选择网络类型并填写最后一次启用的完整轮次编号。";
const STALE: &str = "核对结果已过期。需要时请再次核对。";
const AGE: Duration = Duration::from_secs(30);

fn applies(open: bool, active: Option<&Lookup>, generation: u64, sent: &Lookup, turn: u64) -> bool {
    open && generation == turn && active == Some(sent)
}

#[derive(Clone, Copy)]
pub(crate) struct Panel {
    pub(crate) open: Signal<bool>,
    id: Signal<String>,
    code: Signal<String>,
    round: Signal<bool>,
    operation: Signal<&'static str>,
    pin: Signal<String>,
    turn: Signal<u64>,
    message: Signal<String>,
    sampled: Signal<Option<SystemTime>>,
}

impl Panel {
    pub(crate) fn new() -> Self {
        Self {
            open: signal(false),
            id: signal(String::new()),
            code: signal(String::new()),
            round: signal(false),
            operation: signal(""),
            pin: signal(String::new()),
            turn: signal(0),
            message: signal(String::new()),
            sampled: signal(None),
        }
    }

    fn invalidate(self) {
        self.turn.set(self.turn.get().wrapping_add(1));
        self.sampled.set(None);
        self.message.set(String::new());
    }
    fn set_round(self, enabled: bool) {
        self.invalidate();
        self.round.set(enabled);
        self.operation.set("");
        self.pin.set(String::new());
    }

    fn choice(self, op: &'static str, label: &'static str) -> impl IntoElement {
        let selected = move || self.operation.get() == op;
        button()
            .p_2()
            .rounded(px(8.))
            .bg(move || {
                if selected() {
                    theme().primary
                } else {
                    theme().secondary
                }
            })
            .on_press(move || {
                if !selected() {
                    self.invalidate();
                    self.operation.set(op);
                    self.pin.set(String::new());
                }
            })
            .child(text(label).text_color(move || {
                if selected() {
                    theme().primary_foreground
                } else {
                    theme().foreground
                }
            }))
    }

    pub(crate) fn close(self) {
        self.set_round(false);
        self.open.set(false);
        self.id.set(String::new());
        self.code.set(String::new());
    }
    pub(crate) fn form(
        self,
        system: Signal<bool>,
        check: fn(&Lookup) -> Result<String, &'static str>,
    ) -> impl IntoElement {
        let busy = signal(false);
        let (tx, rx) = mpsc::channel::<(u64, Lookup, SystemTime, String)>();
        let request = move || Lookup::new(system.get(), &self.id.get(), &self.code.get());
        let current = move || {
            let query = request()?;
            if self.round.get() {
                query.for_round(self.operation.get(), &self.pin.get())
            } else {
                Some(query)
            }
        };
        set_interval(Duration::from_millis(150), move || {
            while let Ok((turn, query, started, msg)) = rx.try_recv() {
                busy.set(false);
                if applies(
                    self.open.get(),
                    current().as_ref(),
                    self.turn.get(),
                    &query,
                    turn,
                ) {
                    self.message.set(msg);
                    self.sampled.set(Some(started));
                }
            }
            if self
                .sampled
                .get()
                .is_some_and(|t| !matches!(t.elapsed(), Ok(age) if age < AGE))
            {
                self.sampled.set(None);
                self.message.set(STALE.into());
            }
        });
        let field = move |value: Signal<String>, hint: &'static str, limit: usize| {
            input()
                .value(move || value.get())
                .placeholder(hint)
                .on_change(move |text: &str| {
                    self.invalidate();
                    value.set(
                        if text.len() <= limit
                            && text.is_ascii()
                            && !text.chars().any(char::is_control)
                        {
                            text.into()
                        } else {
                            String::new()
                        },
                    );
                })
                .px_3()
                .py_2()
                .rounded(px(8.))
                .border_1()
                .border_color(move || theme().input)
                .text_color(move || theme().foreground)
        };
        let submit = move || {
            if busy.get() || !self.open.get() {
                return;
            }
            self.invalidate();
            let Some(query) = current() else {
                self.message.set(
                    if request().is_none() {
                        INVALID
                    } else {
                        INVALID_ROUND
                    }
                    .into(),
                );
                return;
            };
            let turn = self.turn.get();
            busy.set(true);
            self.message.set("正在核对本机记录和当前设置…".into());
            let out = tx.clone();
            let started = SystemTime::now();
            std::thread::spawn(move || {
                let msg = check(&query).unwrap_or_else(str::to_owned);
                let _ = out.send((turn, query, started, msg));
            });
        };
        scroll().flex_1().child(
            view()
                .gap_3()
                .child(text("仅查询这次网络申请。不会批准、重发或延长授权。"))
                .child(field(self.id, "完整申请编号", 36))
                .child(field(self.code, "最新申请核对码", 9))
                .child(
                    button()
                        .p_2()
                        .rounded(px(8.))
                        .bg(move || theme().secondary)
                        .on_press(move || self.set_round(!self.round.get()))
                        .child(text(move || {
                            if self.round.get() {
                                "改为只查申请"
                            } else {
                                "指定最后一轮"
                            }
                        })),
                )
                .child(when(
                    move || self.round.get(),
                    move || {
                        view()
                            .gap_2()
                            .child(text("选择网络类型并填写 roundCheck。仅核对最后一次尝试。"))
                            .child(
                                view()
                                    .flex_row()
                                    .gap_1()
                                    .child(self.choice("network.dns", "DNS"))
                                    .child(self.choice("network.http", "HTTP"))
                                    .child(self.choice("network.https", "HTTPS"))
                                    .child(self.choice("network.socks", "SOCKS"))
                                    .child(self.choice("network.vpn", "VPN")),
                            )
                            .child(field(self.pin, "轮次编号 nr1-…", 40))
                    },
                ))
                .child(
                    button()
                        .p_3()
                        .items_center()
                        .rounded(px(9.))
                        .bg(move || theme().secondary)
                        .disabled(move || busy.get())
                        .on_press(submit)
                        .child(text(move || match (system.get(), self.round.get()) {
                            (true, true) => "核对系统轮次",
                            (false, true) => "核对模拟轮次",
                            (true, false) => "核对系统恢复",
                            (false, false) => "核对模拟恢复",
                        })),
                )
                .child(text(move || self.message.get()))
                .child(
                    text("结果仅反映核对时的状态。请勿输入密码或密钥。")
                        .text_color(move || theme().muted_foreground),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "69be73ee-3509-46ba-8241-5d02af05870d";
    const PIN: &str = "nr1-20a9f240-9f73-4d94-b32e-006d608624ca";
    const CODE: &str = "78FC-9A12";

    #[test]
    fn lookup_discards_late_results_even_after_restoring_the_original_input() {
        let query = Lookup::new(false, ID, CODE).unwrap();
        let bound = query.clone().for_round("network.https", PIN).unwrap();
        for other in [
            Some(query.clone()),
            query.clone().for_round("network.http", PIN),
            query
                .clone()
                .for_round("network.https", &format!("nr1-{ID}")),
        ] {
            assert!(!applies(true, other.as_ref(), 1, &bound, 1));
        }
        assert!(!applies(true, Some(&bound), 3, &bound, 1));
        assert!(applies(true, Some(&query), 1, &query, 1));
        assert!(!applies(true, Some(&query), 3, &query, 1));
        assert!(!applies(false, Some(&query), 1, &query, 1));
        for other in [
            Lookup::new(true, ID, CODE),
            Lookup::new(false, ID, "0000-0000"),
            Lookup::new(false, "20a9f240-9f73-4d94-b32e-006d608624ca", CODE),
            None,
        ] {
            assert!(!applies(true, other.as_ref(), 1, &query, 1));
        }
    }

    fn fake(q: &Lookup) -> Result<String, &'static str> {
        let query = Lookup::new(false, ID, CODE).unwrap();
        if query.clone().for_round("network.https", PIN).as_ref() == Some(q) {
            return Ok("模拟轮次已匹配".into());
        }
        assert!(query == *q);
        Ok("模拟核对完成".into())
    }
    #[component]
    fn Sample() -> impl IntoElement {
        let panel = Panel::new();
        panel.open.set(true);
        let system = signal(false);
        nsh_core::element::desktop::window()
            .id("query")
            .content(move || {
                view().flex_1().child(panel.form(system, fake)).child(
                    button()
                        .on_press(move || panel.sampled.set(Some(SystemTime::UNIX_EPOCH)))
                        .child(text("模拟过期")),
                )
            })
    }

    #[test]
    fn desktop_lookup_requires_input_and_clears_a_stale_result() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<Sample>(),
        ))
        .unwrap();
        h.wait_for("核对模拟恢复").unwrap();
        h.press("核对模拟恢复").unwrap();
        h.wait_for(INVALID).unwrap();
        h.type_text("text:完整申请编号", ID).unwrap();
        h.type_text("text:最新申请核对码", CODE).unwrap();
        h.press("核对模拟恢复").unwrap();
        h.wait_for("模拟核对完成").unwrap();
        h.press("模拟过期").unwrap();
        h.wait_for(STALE).unwrap();
        h.wait_for_gone("模拟核对完成", Duration::from_secs(1))
            .unwrap();
    }

    #[test]
    fn desktop_lookup_requires_explicit_round_and_resets_on_selection() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<Sample>(),
        ))
        .unwrap();
        h.wait_for("指定最后一轮").unwrap();
        h.type_text("text:完整申请编号", ID).unwrap();
        h.type_text("text:最新申请核对码", CODE).unwrap();
        h.press("指定最后一轮").unwrap();
        h.wait_for("核对模拟轮次").unwrap();
        h.press("核对模拟轮次").unwrap();
        h.wait_for(INVALID_ROUND).unwrap();
        h.press("HTTPS").unwrap();
        h.type_text("text:轮次编号 nr1-…", PIN).unwrap();
        h.press("核对模拟轮次").unwrap();
        h.wait_for("模拟轮次已匹配").unwrap();
        h.press("VPN").unwrap();
        h.wait_for_gone("模拟轮次已匹配", Duration::from_secs(1))
            .unwrap();
        h.press("核对模拟轮次").unwrap();
        h.wait_for(INVALID_ROUND).unwrap();
        h.press("改为只查申请").unwrap();
        h.press("核对模拟恢复").unwrap();
        h.wait_for("模拟核对完成").unwrap();
    }

    #[test]
    fn overview_lookup_forgets_inputs_on_mode_change_and_preserves_emergency_stop() {
        let mut h = nsh_testing::Headless::start(nsh_engine::EngineConfig::new(
            nsh_testing::windowed_root::<crate::App>(),
        ))
        .unwrap();
        h.wait_for("核对网络恢复").unwrap();
        h.press("核对网络恢复").unwrap();
        h.wait_for("核对模拟恢复").unwrap();
        h.type_text("text:完整申请编号", ID).unwrap();
        h.type_text("text:最新申请核对码", CODE).unwrap();
        h.press("指定最后一轮").unwrap();
        h.press("VPN").unwrap();
        h.type_text("text:轮次编号 nr1-…", PIN).unwrap();
        h.press("切到系统服务").unwrap();
        h.press("核对网络恢复").unwrap();
        h.wait_for("核对系统恢复").unwrap();
        h.press("核对系统恢复").unwrap();
        h.wait_for(INVALID).unwrap();
        h.press("紧急停止").unwrap();
        h.wait_for("再次点击确认停止").unwrap();
        h.wait_for("核对网络恢复").unwrap();
        h.press("核对网络恢复").unwrap();
        h.wait_for("紧急停止").unwrap();
        h.press("返回授权").unwrap();
        h.wait_for("本机授权").unwrap();
    }
}
