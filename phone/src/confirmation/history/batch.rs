//! One explicit foreground pass over a frozen set of pending decisions.
//! Only reader signatures leave the phone. Never re-submit the decision.
use super::{Book, History, Last, Site};
use crate::{connection, send, wait};
use nsh_base::{button, theme};
use nsh_core::{prelude::*, time::now};
use std::time::Duration;

const STOP: &str = "已停止核实。未重发任何决定，请在 Mac 检查未确认项。";
const CHANGED: &str = "无法核实配对，已清空查询入口。请在 Mac 核对原决定，勿重复提交。";

#[derive(Clone, Copy)]
pub(super) struct Batch {
    owner: Owner,
    task: Stored<Option<Spawned<()>>>,
    running: Signal<bool>,
    busy: Signal<bool>,
    status: Signal<String>,
    book: Signal<Book>,
}

impl Batch {
    pub(super) fn new(busy: Signal<bool>, status: Signal<String>, book: Signal<Book>) -> Self {
        let this = Self {
            owner: Owner::current(),
            task: stored(None),
            running: signal(false),
            busy,
            status,
            book,
        };
        effect(move || {
            if wait::interruption().is_some() {
                untracked(move || this.cancel());
            }
        });
        this
    }

    fn finish(self, note: String) {
        self.running.set(false);
        self.busy.set(false);
        self.status.set(note);
    }

    fn cancel(self) {
        if !self.running.get() {
            return;
        }
        if let Some(task) = self.task.replace(None) {
            task.cancel();
        }
        self.finish(STOP.into());
    }

    fn toggle(self, history: History, selected: impl Fn() -> Option<Site> + Copy + 'static) {
        if self.running.get() {
            self.cancel();
            return;
        }
        if self.busy.get() || !history.browsing() || history.focused.with(Option::is_some) {
            return;
        }
        if wait::interruption().is_some() {
            self.status
                .set("请保持应用在前台，联网并关闭低数据模式后核实。".into());
            return;
        }
        let pending = history.entries.with(|e| {
            e.records
                .iter()
                .filter(|r| !r.received)
                .map(|r| r.decision.clone())
                .collect::<Vec<_>>()
        });
        let Some(site) = selected() else {
            history.clear();
            self.status.set(CHANGED.into());
            return;
        };
        if !(2..=super::CAPACITY).contains(&pending.len()) {
            return;
        }
        let original = self.book.get();
        if !site.verified_mode()
            || !original.all().contains(&site)
            || pending.iter().any(|r| r.site != site)
        {
            history.clear();
            self.status.set(CHANGED.into());
            return;
        }
        self.running.set(true);
        self.busy.set(true);
        let task = self.owner.run(|| {
            spawn(async move {
                let bound = || {
                    selected().as_ref() == Some(&site)
                        && self.book.with(|b| b == &original)
                        && Book::load().is_ok_and(|b| b == original)
                };
                let result = self.verify(history, &site, pending, bound).await;
                if self.running.get() {
                    self.finish(result);
                }
            })
        });
        self.task.replace(Some(task));
    }

    async fn verify(
        self,
        history: History,
        site: &Site,
        pending: Vec<Last>,
        bound: impl Fn() -> bool,
    ) -> String {
        let total = pending.len();
        let deadline = now() + Duration::from_secs(40);
        for (index, decision) in pending.iter().enumerate() {
            let valid = || {
                self.running.get()
                    && self.busy.get()
                    && history.browsing()
                    && wait::interruption().is_none()
                    && history.contains(decision)
                    && now() < deadline
            };
            if !bound() {
                history.clear();
                return CHANGED.into();
            }
            if !valid() {
                return STOP.into();
            }
            self.status
                .set(format!("正在核实送达 · {}/{total}", index + 1));
            let until = deadline.min(now() + Duration::from_secs(5));
            let read = async {
                let (url, _, pin) = connection(&site.host, &site.code)?;
                let query = decision.query(site, crate::now())?;
                anyhow::ensure!(matches!(
                    query.action.as_str(),
                    devkey_protocol::receipt::QUERY
                        | devkey_protocol::receipt::NETWORK_QUERY
                        | devkey_protocol::receipt::RESTART_QUERY
                ));
                anyhow::ensure!(valid() && now() < until && bound());
                send(url, &pin, &query).await
            };
            let reply = wait::bounded(read, until).await;
            if !bound() {
                history.clear();
                return CHANGED.into();
            }
            if !valid() {
                return STOP.into();
            }
            let Some(checked) = reply
                .filter(|_| now() < until)
                .and_then(Result::ok)
                .and_then(|body| decision.checked(&body).ok())
            else {
                return format!(
                    "已核实送达 {index}/{total} 条。遇到未确认项，已停止。请在 Mac 核对，勿重复提交。"
                );
            };
            if !valid() || now() >= until {
                return STOP.into();
            }
            history.confirm(decision);
            if !history.entries.with(|e| {
                e.records
                    .iter()
                    .any(|r| r.received && &r.decision == decision)
            }) {
                return STOP.into();
            }
            if checked.warning {
                let text = checked.note;
                return format!(
                    "已核实送达 {}/{total} 条。请先在 Mac 核查。\n{text}",
                    index + 1
                );
            }
        }
        format!("已核实送达 {total}/{total} 条。仅确认 Mac 收到决定，执行和恢复结果请单独核对。")
    }

    pub(super) fn panel(
        self,
        history: History,
        selected: impl Fn() -> Option<Site> + Copy + 'static,
    ) -> impl IntoElement {
        when(
            move || {
                self.running.get()
                    || (history.focused.with(Option::is_none)
                        && history.entries.with(|e| e.unconfirmed() >= 2))
            },
            move || {
                view()
                    .gap_1()
                    .child(
                        button()
                            .p_3()
                            .rounded(px(12.))
                            .bg(move || theme().secondary)
                            .disabled(move || self.busy.get() && !self.running.get())
                            .on_press(move || self.toggle(history, selected))
                            .child(text(move || {
                                if self.running.get() {
                                    "停止核实"
                                } else {
                                    "核实全部未确认决定"
                                }
                            })),
                    )
                    .child(
                        text("仅查询当前 Mac，每条一次。遇到异常就停止，不重发审批。")
                            .text_color(move || theme().muted_foreground),
                    )
            },
        )
    }
}
