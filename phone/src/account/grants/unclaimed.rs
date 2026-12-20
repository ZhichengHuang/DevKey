//! Only the original, still-live login can recover a receipt. Paging and
//! selecting a row never send a decision, a withdrawal or a pickup.
use super::*;
use devkey_cloud::grants::{
    summary::{Position, Queue},
    unclaimed::Page,
};

#[derive(Clone, PartialEq)]
pub(in crate::account) struct Unclaimed {
    page: Page,
    seen: u64,
    opened: Instant,
}

impl Unclaimed {
    fn current(&self, s: &Session) -> bool {
        let at = now();
        let clock = nsh_core::time::now();
        if at < self.seen || clock < self.opened {
            return false;
        }
        let elapsed = clock
            .duration_since(self.opened)
            .as_secs()
            .max(at - self.seen);
        let effective = self.seen.saturating_add(elapsed);
        elapsed < 60
            && effective < s.expires
            && self.page.owner == s.id
            && session_hash(&s.origin, &s.secret)
                .and_then(|hash| session_id(&s.origin, &hash))
                .as_ref()
                == Some(&self.page.session_id)
            && self
                .page
                .entries
                .iter()
                .all(|e| effective < e.approved_until)
    }
}

impl Panel {
    pub(in crate::account) fn can_browse_receipts(self) -> bool {
        self.lookup.with(Option::is_none)
            && self.invitation.with(Option::is_none)
            && self.last_review.with(Option::is_none)
            && self.grant.with(Option::is_none)
    }

    pub(in crate::account) fn expire_unclaimed(self) {
        if self.unclaimed.with(|v| {
            v.as_ref().is_some_and(|list| {
                !self
                    .current
                    .with(|s| s.as_ref().is_some_and(|s| list.current(s)))
            })
        }) {
            self.close_review();
            self.info.set("列表已过期，请重新查看未领取授权。".into());
        }
    }

    fn list_unclaimed(self, queue: Queue, next: Option<&Unclaimed>) {
        if lifecycle() != Lifecycle::Active || !self.can_browse_receipts() {
            return;
        }
        let (Some(reader), Some(s)) = (self.queue_reader(), self.current.get()) else {
            return;
        };
        let (position, expected) = if let Some(previous) = next {
            if queue != previous.page.queue
                || !self.unclaimed.with(|v| v.as_ref() == Some(previous))
                || !previous.current(&s)
            {
                self.expire_unclaimed();
                return;
            }
            let Some(position) = previous.page.next() else {
                return;
            };
            (position, Some(previous.page.target.clone()))
        } else {
            (Position::First {}, None)
        };
        self.close_review();
        self.confirm.set(None);
        self.inventory.set(None);
        let epoch = self.epoch.get();
        self.busy.set(true);
        self.info.set(
            match queue {
                Queue::Catalog => "正在核对本次登录批准的模型列表授权…",
                Queue::Paid => "正在核对本次登录批准的计费生成…",
            }
            .into(),
        );
        let opened = nsh_core::time::now();
        let seen = now();
        self.launch(async move {
            let result = reader.unclaimed(queue, position).await;
            self.busy.set(false);
            if lifecycle() != Lifecycle::Active
                || self.epoch.get() != epoch
                || !reader.current(self)
            {
                return;
            }
            if let Ok(page) = result
                && expected.is_none_or(|t| page.target == t)
            {
                let view = Unclaimed { page, opened, seen };
                if view.current(&s) {
                    self.info.set(
                        match queue {
                            Queue::Catalog => "仅显示本次登录批准且查询时仍可领取的模型列表授权。",
                            Queue::Paid => {
                                "仅显示本次登录批准且尚未领取的计费申请。请比对完整编号和客户端。"
                            }
                        }
                        .into(),
                    );
                    self.unclaimed.set(Some(view));
                    return;
                }
            }
            self.info
                .set("无法核实未领取授权。请检查会话、网络和站点版本。".into());
        });
    }

    fn select_unclaimed(self, list: &Unclaimed, index: usize) {
        if self.busy.get()
            || lifecycle() != Lifecycle::Active
            || !self.can_browse_receipts()
            || !self.unclaimed.with(|v| v.as_ref() == Some(list))
        {
            return;
        }
        let (Some(s), Some(row)) = (self.current.get(), list.page.entries.get(index)) else {
            return;
        };
        let query = row.status();
        if !list.current(&s) || !query.current(now()) {
            self.expire_unclaimed();
            return;
        }
        // Never reconstruct a paid claim or derive its check code from a
        // catalog request. Only an exact local receipt may have that code.
        let (code, description) = match list.page.queue {
            Queue::Catalog => {
                let Some(c) = list.page.claim(index).filter(|c| c.valid(&s.origin, now())) else {
                    return;
                };
                (
                    Some(c.code(&s.origin)),
                    format!("{} · 环境 {}", c.target.audience(), c.target.environment),
                )
            }
            Queue::Paid => (None, "计费生成 · 无法从回执还原原始模型和正文".to_owned()),
        };
        let entry = Tracked {
            session: list.page.session_id.clone(),
            owner: list.page.owner.clone(),
            seen: list.seen,
            opened: list.opened,
            acknowledged: true,
            paid: list.page.queue == Queue::Paid,
            code,
            query,
        };
        let Some(entry) = self
            .saved
            .with(|saved| saved.recover(entry))
            .filter(|r| r.valid_for(&s))
        else {
            self.info
                .set("与暂存回执冲突或已过期，请核对原申请。".into());
            return;
        };
        self.close_review();
        self.confirm.set(None);
        self.last_review.set(Some(entry));
        self.info.set(format!(
            "{}\n账号 {}\n{description}\n已打开回执，领取状态可能已变化。",
            s.origin, s.id
        ));
    }

    pub(in crate::account) fn receipts_panel(self) -> impl IntoElement {
        view()
            .gap_2()
            .child(
                button()
                    .p_3()
                    .rounded(px(10.))
                    .bg(move || theme().primary)
                    .disabled(move || self.busy.get())
                    .on_press(move || self.list_unclaimed(Queue::Catalog, None))
                    .child(text("查看未领取授权").text_color(move || theme().primary_foreground)),
            )
            .child(
                button()
                    .p_3()
                    .rounded(px(10.))
                    .bg(move || theme().primary)
                    .disabled(move || self.busy.get())
                    .on_press(move || self.list_unclaimed(Queue::Paid, None))
                    .child(
                        text("查看未领取计费批准").text_color(move || theme().primary_foreground),
                    ),
            )
            .child(when(
                move || self.unclaimed.with(Option::is_some),
                move || {
                    let mut rows = view().gap_2();
                    let Some(list) = self.unclaimed.get() else {
                        return rows;
                    };
                    let target = &list.page.target;
                    let site = self
                        .current
                        .with(|s| s.as_ref().map(|s| s.origin.clone()).unwrap_or_default());
                    let paid = list.page.queue == Queue::Paid;
                    rows = rows.child(text(match target {
                        Some(target) => format!(
                            "站点 {site}\n{}\n环境 {} · 账号 {}\n签发公钥 {}",
                            target.audience(),
                            target.environment,
                            list.page.owner,
                            target.issuer
                        ),
                        None => format!(
                            "计费生成 · 站点 {site}\n账号 {}\n这里只能核对或撤回，无法重新提交。",
                            list.page.owner
                        ),
                    }));
                    if list.page.entries.is_empty() {
                        rows = rows.child(text(if paid {
                            "此页没有未领取的计费批准。"
                        } else {
                            "此页没有仍可领取的授权。"
                        }));
                    }
                    if list.page.more {
                        let prior = list.clone();
                        rows = rows.child(
                            button()
                                .p_2()
                                .disabled(move || self.busy.get())
                                .on_press(move || {
                                    self.list_unclaimed(prior.page.queue, Some(&prior))
                                })
                                .child(text(if paid {
                                    "下一页未领取计费批准"
                                } else {
                                    "下一页未领取授权"
                                })),
                        );
                    }
                    for (i, e) in list.page.entries.iter().enumerate() {
                        let selected = list.clone();
                        let prefix = if paid { "计费申请 " } else { "cg-" };
                        let action = if paid {
                            "核对未领取计费批准"
                        } else {
                            "核对未领取授权"
                        };
                        rows = rows
                            .child(text(format!("{prefix}{}\n客户端 {}", e.ticket, e.device)))
                            .child(
                                button()
                                    .p_2()
                                    .rounded(px(8.))
                                    .bg(move || theme().background)
                                    .disabled(move || self.busy.get())
                                    .on_press(move || self.select_unclaimed(&selected, i))
                                    .child(text(format!("{action} {}", i + 1))),
                            );
                    }
                    rows.child(
                        button()
                            .p_2()
                            .disabled(move || self.busy.get())
                            .on_press(move || {
                                if !self.busy.get()
                                    && self.unclaimed.with(|v| v.as_ref() == Some(&list))
                                {
                                    self.close_review();
                                }
                            })
                            .child(text("关闭未领取授权列表")),
                    )
                },
            ))
    }
}
