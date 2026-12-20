//! Receiving a locator can only stage a local draft in an idle account.
//! Never use a URL component as a destination or as a signing input.
use super::*;

const WRONG: &str = "链接无效、已过期或不属于当前站点和账号。未发起查询。";

impl Panel {
    pub(crate) fn receive_catalog(self, link: CatalogLink) {
        if lifecycle() != Lifecycle::Active
            || self.busy.get()
            || self.lookup.with(Option::is_some)
            || self.grant.with(Option::is_some)
            || self.invitation.with(Option::is_some)
            || self.last_review.with(Option::is_some)
            || self.unclaimed.with(Option::is_some)
            || self.confirm.with(Option::is_some)
            || self.inventory.with(Option::is_some)
            || !self.saved.with(Saved::empty)
        {
            return;
        }
        let Some(s) = self.current.get() else { return };
        let at = now();
        if s.expires <= at || !link.for_account(&s.origin, &s.id, at) {
            self.info.set(WRONG.into());
            return;
        }
        self.review_grant(s, Action::OpenLookup(Kind::Link));
        self.lookup.update(|v| {
            if let Some(form) = v
                && form.kind == Kind::Link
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
            let Some(input) = self.lookup.get().filter(|v| v.kind == Kind::Link) else {
                return String::new();
            };
            if input.ticket.is_empty() {
                return "请粘贴原客户端生成的完整链接，不要输入密码或密钥。".to_owned();
            }
            match CatalogLink::parse(&input.ticket) {
                Some(link) if link.for_account(&s.origin, &s.id, now()) => {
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

    pub(super) fn find_catalog(self, s: Rc<Session>, raw: &str) {
        let Some(link) = CatalogLink::parse(raw).filter(|l| l.for_account(&s.origin, &s.id, now()))
        else {
            self.info.set(WRONG.into());
            return;
        };
        self.fetch_review(s, false, Source::Link(link));
    }
}
