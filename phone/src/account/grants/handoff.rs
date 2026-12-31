//! A direct, acknowledged member receipt is the only export surface.
//! No saved slots, recovery queries, auto-copy or fallback to a queue.
use super::*;

impl Panel {
    fn current_handoff(self) -> Option<(FinanceLink, u64)> {
        let link = self.handoff.get()?;
        let tracked = self.last_review.get()?;
        let session = self.current.get()?;
        if !tracked.paid
            || !tracked.acknowledged
            || tracked.query.ticket != link.ticket()
            || !tracked.valid_for(&session)
        {
            return None;
        }
        let elapsed = nsh_core::time::now()
            .duration_since(tracked.opened)
            .as_secs();
        let effective = now().max(tracked.seen.saturating_add(elapsed));
        let remaining = link.until().min(session.expires).saturating_sub(effective);
        (1..=60).contains(&remaining).then_some((link, remaining))
    }

    pub(in crate::account) fn expire_handoff(self) {
        if self.handoff.with(Option::is_some) && self.current_handoff().is_none() {
            self.handoff.set(None);
            if matches!(self.confirm.get(), Some(Action::CopyFinance(_))) {
                self.confirm.set(None);
                self.info.set("复核链接已过期。请查询原申请状态。".into());
            }
        }
    }

    pub(in crate::account) fn copy_finance(self, epoch: u64) {
        if self.epoch.get() != epoch || self.busy.get() || lifecycle() != Lifecycle::Active {
            return;
        }
        let Some((link, remaining)) = self.current_handoff() else {
            self.expire_handoff();
            return;
        };
        let action = Action::CopyFinance(epoch);
        if self.confirm.get() != Some(action) {
            self.confirm.set(Some(action));
            self.info.set("链接含申请编号和有效时间，只交给指定所有者。不会自动发送。离开应用会清除本机回执。".into());
            return;
        }
        self.confirm.set(None);
        self.export_code(Rc::new(Zeroizing::new(link.url())), remaining);
    }

    pub(crate) fn receive_finance(self, link: FinanceLink) {
        let Some(s) = self.idle_lookup() else { return };
        let at = now();
        if s.expires <= at || !link.for_account(&s.origin, &s.id, at) {
            self.info
                .set("复核链接已过期或不属于本站所有者。未发起查询。".into());
            return;
        }
        self.review_grant(s, Action::OpenLookup(Kind::Finance));
        self.lookup.update(|draft| {
            if let Some(d) = draft
                && d.kind == Kind::Finance
            {
                d.ticket = link.url()
            }
        });
    }

    pub(in crate::account) fn finance_hint(self) -> impl IntoElement {
        text(move || {
            let Some(s) = self.current.get() else {
                return String::new();
            };
            let Some(d) = self.lookup.get().filter(|d| d.kind == Kind::Finance) else {
                return String::new();
            };
            if d.ticket.is_empty() || lookup_ticket(&d.ticket, true).is_some() {
                return String::new();
            }
            match FinanceLink::parse(&d.ticket).filter(|l| l.for_account(&s.origin, &s.id, now())) {
                Some(l) => format!("待复核申请 {}\n请核对来源。尚未查询或签名。", l.ticket()),
                None => "复核链接无效、已过期或与当前账号不符。".into(),
            }
        })
    }
}
