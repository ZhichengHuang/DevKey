//! Receiving a locator can only stage a local draft in an idle account.
//! Never use a URL component as a destination or as a signing input.
use super::*;

const WRONG: &str = "链接无效、已过期或不属于当前站点和账号。未发起查询。";

impl Lookup {
    fn resolve(&self, s: &Session) -> Option<LookupLink> {
        let link = LookupLink::parse(&self.ticket)?;
        (self.kind.is_link()
            && link.paid() == (self.kind == Kind::PaidLink)
            && self.fingerprint.is_none()
            && link.for_account(&s.origin, &s.id, now()))
        .then_some(link)
    }
}

impl Panel {
    pub(super) fn idle_lookup(self) -> Option<Rc<Session>> {
        if lifecycle() != Lifecycle::Active
            || self.busy.get()
            || self.lookup.with(Option::is_some)
            || self.grant.with(Option::is_some)
            || self.clients.with(Option::is_some)
            || self.invitation.with(Option::is_some)
            || self.last_review.with(Option::is_some)
            || self.unclaimed.with(Option::is_some)
            || self.confirm.with(Option::is_some)
            || self.inventory.with(Option::is_some)
            || !self.saved.with(Saved::empty)
        {
            return None;
        }
        self.current.get()
    }

    pub(crate) fn receive_lookup(self, link: LookupLink) {
        let Some(s) = self.idle_lookup() else { return };
        let at = now();
        if s.expires <= at || !link.for_account(&s.origin, &s.id, at) {
            self.info.set(WRONG.into());
            return;
        }
        let kind = if link.paid() {
            Kind::PaidLink
        } else {
            Kind::Link
        };
        self.review_grant(s, Action::OpenLookup(kind));
        self.lookup.update(|v| {
            if let Some(form) = v
                && form.kind == kind
            {
                form.ticket = link.url();
            }
        });
    }

    pub(in crate::account) fn link_summary(self) -> impl IntoElement {
        text(move || {
            let Some(s) = self.current.get() else {
                return String::new();
            };
            let Some(input) = self.lookup.get().filter(|v| v.kind.is_link()) else {
                return String::new();
            };
            if input.ticket.is_empty() {
                return "请粘贴原客户端生成的完整链接，不要输入密码或密钥。".to_owned();
            }
            match input.resolve(&s) {
                Some(link) if link.paid() => format!(
                    "{}\n账号 {}\n待查计费申请 {}\n尚未查询或批准。",
                    s.origin,
                    s.id,
                    link.ticket()
                ),
                Some(link) => {
                    format!(
                        "{}\n账号 {}\n待查授权编号 cg-{}\n尚未查询或批准。",
                        s.origin,
                        s.id,
                        link.ticket()
                    )
                }
                _ => WRONG.into(),
            }
        })
    }

    pub(super) fn find_link(self, s: Rc<Session>, input: &Lookup) {
        let Some(link) = input.resolve(&s) else {
            self.info.set(WRONG.into());
            return;
        };
        self.fetch_review(s, link.paid(), Source::Link(link));
    }
}
