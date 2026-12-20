//! Only the original, still-live login can recover a receipt. Paging and
//! selecting a row never send a decision, a withdrawal or a pickup.
use super::*;
use devkey_cloud::grants::{summary::Position, unclaimed::Page};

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

    fn list_unclaimed(self, next: Option<&Unclaimed>) {
        if lifecycle() != Lifecycle::Active || !self.can_browse_receipts() {
            return;
        }
        let (Some(reader), Some(s)) = (self.queue_reader(), self.current.get()) else {
            return;
        };
        let (position, expected) = if let Some(previous) = next {
            if !self.unclaimed.with(|v| v.as_ref() == Some(previous)) || !previous.current(&s) {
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
        self.info.set("正在核对本次登录批准的模型列表授权…".into());
        let opened = nsh_core::time::now();
        let seen = now();
        self.launch(async move {
            let result = reader.unclaimed(position).await;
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
                    self.info
                        .set("仅显示本次登录批准且查询时仍可领取的模型列表授权。".into());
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
        let (Some(s), Some(c)) = (self.current.get(), list.page.claim(index)) else {
            return;
        };
        if !list.current(&s) || !c.valid(&s.origin, now()) {
            self.expire_unclaimed();
            return;
        }
        let entry = Tracked {
            session: list.page.session_id.clone(),
            owner: c.owner.clone(),
            seen: list.seen,
            opened: list.opened,
            acknowledged: true,
            paid: false,
            code: c.code(&s.origin),
            query: ReviewStatus {
                ticket: c.ticket,
                device: c.device,
                issued: c.issued,
                withdraw: false,
            },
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
            "{}\n账号 {}\n{} · 环境 {}\n已打开回执，领取状态可能已变化。",
            s.origin,
            s.id,
            list.page.target.audience(),
            list.page.target.environment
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
                    .on_press(move || self.list_unclaimed(None))
                    .child(text("查看未领取授权").text_color(move || theme().primary_foreground)),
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
                    rows = rows.child(text(format!(
                        "站点 {site}\n{}\n环境 {} · 账号 {}\n签发公钥 {}",
                        target.audience(),
                        target.environment,
                        list.page.owner,
                        target.issuer
                    )));
                    if list.page.entries.is_empty() {
                        rows = rows.child(text("此页没有仍可领取的授权。"));
                    }
                    if list.page.more {
                        let prior = list.clone();
                        rows = rows.child(
                            button()
                                .p_2()
                                .disabled(move || self.busy.get())
                                .on_press(move || self.list_unclaimed(Some(&prior)))
                                .child(text("下一页未领取授权")),
                        );
                    }
                    for (i, e) in list.page.entries.iter().enumerate() {
                        let selected = list.clone();
                        rows = rows
                            .child(text(format!("cg-{}\n客户端 {}", e.ticket, e.device)))
                            .child(
                                button()
                                    .p_2()
                                    .rounded(px(8.))
                                    .bg(move || theme().background)
                                    .disabled(move || self.busy.get())
                                    .on_press(move || self.select_unclaimed(&selected, i))
                                    .child(text(format!("核对未领取授权 {}", i + 1))),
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
