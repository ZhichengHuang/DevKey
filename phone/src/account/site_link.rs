//! An address hint has no authority. Reviewing it must never create a key,
//! change a session, contact a service, or modify Mac pairing.
use super::*;
use crate::scan::AccountLink;
use devkey_cloud::site_link::AccountSite;
use nsh_core::platform::Lifecycle;

#[derive(Clone, PartialEq)]
pub(super) struct Draft {
    expires: nsh_core::time::Instant,
    step: Step,
}
#[derive(Clone, PartialEq)]
enum Step {
    Paste(String),
    Review(AccountSite),
}

fn choice(label: &'static str, press: impl Fn() + 'static) -> impl IntoElement {
    button()
        .p_3()
        .bg(move || theme().primary)
        .rounded(px(10.))
        .on_press(press)
        .child(text(label).text_color(move || theme().primary_foreground))
}

impl Panel {
    pub(crate) fn receive_link(self, link: AccountLink) {
        if self.inbox_open() || self.site_draft.with(Option::is_some) {
            return;
        }
        match link {
            AccountLink::Finance(link) => self.receive_finance(link),
            AccountLink::Lookup(link) => self.receive_lookup(link),
            AccountLink::Site(site) => self.start_site(Step::Review(site)),
        }
    }

    fn can_fill(self) -> bool {
        lifecycle() == Lifecycle::Active
            && !self.busy.get()
            && self.current.with(Option::is_none)
            && self.domain.with(String::is_empty)
    }

    fn start_site(self, step: Step) {
        if self.can_fill() && self.site_draft.with(Option::is_none) {
            self.epoch.update(|n| *n = n.wrapping_add(1));
            self.site_draft.set(Some(Draft {
                expires: nsh_core::time::now() + Duration::from_secs(120),
                step,
            }));
            self.info
                .set("本机核对 · 两分钟内有效，未连接站点。".into());
        }
    }

    pub(super) fn cancel_site(self) {
        if self.site_draft.with(Option::is_some) {
            self.site_draft.set(None);
            self.info.set("已清除链接，未填入账号域名。".into());
        }
    }

    pub(super) fn expire_site(self) {
        if self.site_draft.with(|d| {
            d.as_ref()
                .is_some_and(|d| nsh_core::time::now() >= d.expires)
        }) {
            self.cancel_site();
        }
    }

    fn editing_site(self, epoch: u64) -> bool {
        self.epoch.get() == epoch
            && self.can_fill()
            && self.site_draft.with(|d| {
                d.as_ref()
                    .is_some_and(|d| nsh_core::time::now() < d.expires)
            })
    }

    pub(super) fn site_entry(self) -> impl IntoElement {
        view()
            .gap_2()
            .child(text(
                "可手输域名，或在此页用系统相机扫描管理员的账号站点二维码。",
            ))
            .child(choice("粘贴账号站点链接", move || {
                self.start_site(Step::Paste(String::new()))
            }))
    }

    fn check_site(self, epoch: u64) {
        if !self.editing_site(epoch) {
            return;
        }
        let Some(mut draft) = self.site_draft.get() else {
            return;
        };
        let Step::Paste(value) = &draft.step else {
            return;
        };
        let Some(site) = AccountSite::parse(value) else {
            self.info
                .set("链接无效，请只粘贴完整的账号站点链接。".into());
            return;
        };
        draft.step = Step::Review(site);
        self.site_draft.set(Some(draft));
        self.info.set("本机核对 · 未连接站点。".into());
    }

    fn site_input(self, epoch: u64) -> impl IntoElement {
        let field = input()
            .placeholder("DevKey 账号站点链接")
            .value(move || {
                self.site_draft.with(|d| match d.as_ref().map(|d| &d.step) {
                    Some(Step::Paste(s)) => s.clone(),
                    _ => String::new(),
                })
            })
            .on_change(move |s: &str| {
                if self.editing_site(epoch) {
                    self.site_draft.update(|d| {
                        if let Some(Draft {
                            step: Step::Paste(value),
                            ..
                        }) = d
                        {
                            *value = if s.len() <= 300 {
                                s.to_owned()
                            } else {
                                String::new()
                            };
                        }
                    });
                }
            })
            .p_3()
            .border_1()
            .border_color(move || theme().input)
            .text_color(move || theme().foreground)
            .rounded(px(10.));
        view()
            .gap_2()
            .child(field)
            .child(choice("核对站点链接", move || self.check_site(epoch)))
    }

    fn reviewed_site(self) -> Option<AccountSite> {
        self.site_draft.with(|d| match &d.as_ref()?.step {
            Step::Review(site) => Some(site.clone()),
            Step::Paste(_) => None,
        })
    }

    fn site_preview(self, epoch: u64) -> impl IntoElement {
        let site = self.reviewed_site();
        let label = site
            .as_ref()
            .map(|s| format!("{}\n站点核对码 · {}", s.origin(), s.code()))
            .unwrap_or_default();
        view().gap_2()
            .child(text(label))
            .child(text("任何人都能制作链接。请通过另一条可信渠道向管理员核对完整域名和核对码。填入后仍需手动注册或登录。"))
            .child(choice("仅填入账号域名",move || {
                let Some(site) = &site else { return };
                if self.editing_site(epoch) && self.reviewed_site().as_ref() == Some(site) {
                    self.domain.set(site.host().into());
                    self.site_draft.set(None);
                    self.info.set(format!("已填入 {}，尚未连接。",site.origin()));
                }
            }))
    }

    pub(super) fn site_card(self) -> impl IntoElement {
        let epoch = self.epoch.get();
        view()
            .gap_2()
            .child(
                when(
                    move || self.reviewed_site().is_some(),
                    move || self.site_preview(epoch),
                )
                .otherwise(move || self.site_input(epoch)),
            )
            .child(choice("取消站点核对", move || {
                if self.epoch.get() == epoch {
                    self.cancel_site()
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::{Headless, StubNetwork, StubRoute};
    use std::sync::Arc;

    const LINK: &str = "devkey-pair://accounts/v1/devkey-accounts.example.org";
    const OTHER: &str = "devkey-pair://accounts/v1/other.example.org";
    const DISPLAY: &str = "text:https://devkey-accounts.example.org\n站点核对码 · F343-7C88-0253";
    const OPEN: &str = "独立部署账号设置";
    const PASTE: &str = "粘贴账号站点链接";
    const FILL: &str = "仅填入账号域名";
    const CHECK: &str = "核对站点链接";

    fn start() -> (Headless, Arc<StubNetwork>) {
        let mut config = EngineConfig::new(
            Root::of::<crate::App>().url_schemes([devkey_protocol::pairing::SCHEME]),
        );
        config.clock = nsh_core::time::Clock::manual(std::time::UNIX_EPOCH);
        let network = Arc::new(StubNetwork::new::<StubRoute>([]).with_clock(config.clock.clone()));
        config.network = Some(network.clone());
        let mut app = Headless::start(config).unwrap();
        app.wait_for(OPEN).unwrap();
        app.pause_clock().unwrap();
        (app, network)
    }

    #[test]
    fn only_an_idle_empty_panel_can_preview_a_site_and_fill_never_connects() {
        let (mut app, network) = start();
        app.send_url_scheme(LINK);
        app.run_for(Duration::from_millis(60)).unwrap();
        assert!(!app.shows(FILL));
        app.press(OPEN).unwrap();
        app.wait_for(PASTE).unwrap();
        app.send_url_scheme(&format!("{LINK}?approve=1"));
        app.run_for(Duration::from_millis(60)).unwrap();
        assert!(app.shows(PASTE) && !app.shows(FILL));
        app.send_url_scheme(LINK);
        app.wait_for(DISPLAY).unwrap();
        assert!(!app.shows("注册并登录") && !app.shows("复制本站账号 ID"));
        app.send_url_scheme(OTHER);
        app.run_for(Duration::from_millis(60)).unwrap();
        app.press(FILL).unwrap();
        app.wait_for("已填入 https://devkey-accounts.example.org，尚未连接。")
            .unwrap();
        app.send_url_scheme(OTHER);
        app.run_for(Duration::from_millis(60)).unwrap();
        app.wait_for("登录已有账号").unwrap();
        assert!(!app.shows(PASTE) && !app.shows(FILL));
        assert!(network.requests().is_empty() && app.screen().clipboard().is_none());
        app.press("复制本站账号 ID").unwrap();
        let site = "https://devkey-accounts.example.org";
        let id = enclave::enrollment_id(site).unwrap();
        app.wait_for(&format!(
            "text:{site}\n{id}\n账号 ID 已复制，仅交给可信管理员。"
        ))
        .unwrap();
        assert_eq!(app.screen().clipboard(), Some(id.as_str()));
        assert!(network.requests().is_empty());
    }

    #[test]
    fn site_paste_requires_exact_input_and_clears_on_dismissal() {
        let (mut app, network) = start();
        app.press(OPEN).unwrap();
        for value in [format!("{LINK}#login"), LINK.into()] {
            app.press(PASTE).unwrap();
            app.wait_for(CHECK).unwrap();
            app.type_text("text:DevKey 账号站点链接", &value).unwrap();
            app.send_url_scheme(OTHER);
            app.run_for(Duration::from_millis(60)).unwrap();
            app.press(CHECK).unwrap();
            if value == LINK {
                app.wait_for(DISPLAY).unwrap();
            } else {
                app.wait_for("链接无效，请只粘贴完整的账号站点链接。")
                    .unwrap();
                assert!(!app.shows(FILL));
            }
            app.press("取消站点核对").unwrap();
            app.wait_for(PASTE).unwrap();
        }
        app.send_url_scheme(LINK);
        app.wait_for(DISPLAY).unwrap();
        app.fast_forward(Duration::from_secs(121)).unwrap();
        app.wait_for(PASTE).unwrap();
        for background in [true, false] {
            app.send_url_scheme(LINK);
            app.wait_for(DISPLAY).unwrap();
            if background {
                app.set_environment("leave", |env| env.lifecycle = Lifecycle::Background)
                    .unwrap();
                app.set_environment("return", |env| env.lifecycle = Lifecycle::Active)
                    .unwrap();
            } else {
                app.press("收起账号设置").unwrap();
                app.press(OPEN).unwrap();
            }
            app.wait_for(PASTE).unwrap();
            assert!(!app.shows(FILL));
        }
        assert!(network.requests().is_empty() && app.screen().clipboard().is_none());
    }
}
