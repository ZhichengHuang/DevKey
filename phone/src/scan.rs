//! A custom URL is untrusted input, even if iOS opened the app for it.
//! Never switch, sign, contact a host, or persist a connection on delivery.
mod paste;
use super::{Book, Inbox};
use devkey_cloud::{grants::link::LookupLink, site_link::AccountSite};
use devkey_protocol::pairing::{Pairing, ReviewLink, SCHEME};
use nsh_base::{button, theme};
use nsh_core::prelude::*;

pub(crate) enum AccountLink {
    Site(AccountSite),
    Finance(devkey_cloud::grants::finance::link::Link),
    Lookup(LookupLink),
}

#[derive(Clone, Copy)]
pub(super) struct Scan {
    candidate: Signal<Option<Pairing>>,
    paste: paste::Paste,
    pub(super) find: Signal<Option<ReviewLink>>,
    confirmed: Signal<bool>,
}

impl Scan {
    pub fn listen(
        book: Signal<Book>,
        status: Signal<String>,
        available: impl Fn() -> bool + 'static,
        can_find: impl Fn() -> bool + 'static,
        account: impl Fn(AccountLink) + 'static,
    ) -> Self {
        let scan = Self {
            candidate: signal(None),
            paste: paste::Paste::new(),
            find: signal(None),
            confirmed: signal(false),
        };
        effect(move || {
            if lifecycle() == nsh_core::platform::Lifecycle::Background {
                untracked(|| {
                    if scan.finding() {
                        scan.close_lookup();
                        status.set("已离开前台，已清除申请查找码。".into());
                    }
                });
            }
        });
        spawn(async move {
            loop {
                let url = next_url_scheme_open_for(SCHEME).await;
                // Never replace the code the user is reviewing, a manual
                // draft, or a saved connection. Ignore unsolicited links.
                if scan.visible() || scan.finding() {
                    continue;
                }
                if url.starts_with("devkey-pair://accounts/") {
                    if let Some(site) = AccountSite::parse(&url) {
                        account(AccountLink::Site(site));
                    }
                    continue;
                }
                if let Some(link) = devkey_cloud::grants::finance::link::Link::parse(&url) {
                    account(AccountLink::Finance(link));
                    continue;
                }
                if let Some(link) = LookupLink::parse(&url) {
                    account(AccountLink::Lookup(link));
                    continue;
                }
                if let Some(link) = ReviewLink::parse(&url) {
                    if can_find() {
                        scan.find.set(Some(link));
                        status.set("收到申请查找码。请核对当前 Mac，尚未刷新或批准。".into());
                    } else if available() {
                        status.set("这是申请查找码。请先选择已配对的 Mac，再重新扫码。".into());
                    }
                    continue;
                }
                if !available() {
                    continue;
                }
                let Ok(pair) = Pairing::parse(&url) else {
                    status.set("配对链接无效，请从 Mac 的接入设置重新扫码".into());
                    continue;
                };
                if !book.with(|b| {
                    b.selected(pair.host(), pair.code()).is_none()
                        && b.check(pair.host(), pair.code()).is_ok()
                }) {
                    status.set("连接已存在或与现有记录冲突，请核对 Mac".into());
                    continue;
                }
                scan.candidate.set(Some(pair));
                status.set("尚未连接，请先核对 Mac 上的连接指纹".into());
            }
        });
        scan
    }
    pub fn finding(self) -> bool {
        self.editing() || self.find.with(Option::is_some)
    }
    pub fn clear(self) {
        self.close_lookup();
        self.candidate.set(None);
        self.confirmed.set(false);
    }
    pub fn visible(self) -> bool {
        self.candidate.with(Option::is_some)
    }
    pub fn reviewing(self) -> bool {
        self.visible() && !self.confirmed.get()
    }
    pub fn matches(self, host: &str, code: &str, inbox: &Inbox) -> bool {
        self.candidate.with(|p| {
            p.as_ref()
                .is_none_or(|p| self.confirmed.get() && matches_pair(p, host, code, inbox))
        })
    }
    pub fn card(
        self,
        host: Signal<String>,
        code: Signal<String>,
        busy: Signal<bool>,
        status: Signal<String>,
    ) -> impl IntoElement {
        view()
            .gap_2()
            .p_3()
            .rounded(px(12.))
            .bg(move || theme().secondary)
            .child(text("核对 Mac 连接").font_weight(FontWeight::SEMIBOLD))
            .child(text(move || {
                self.candidate
                    .with(|p| p.as_ref().map(Pairing::summary).unwrap_or_default())
            }))
            .child(text(
                "请与 Mac「接入设置」逐段核对。只使用自己生成的二维码。",
            ))
            .child(when(
                move || self.reviewing(),
                move || {
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .items_center()
                        .bg(move || theme().primary)
                        .on_press(move || {
                            if busy.get()
                                || !self.reviewing()
                                || !host.get().is_empty()
                                || !code.get().is_empty()
                            {
                                return;
                            }
                            let Some(pair) = self.candidate.get() else {
                                return;
                            };
                            host.set(pair.host().to_owned());
                            code.set(pair.code().to_owned());
                            self.confirmed.set(true);
                            status.set("已填入连接，请点「刷新申请」验证 Mac 后保存".into());
                        })
                        .child(
                            text("核对一致，填入连接")
                                .text_color(move || theme().primary_foreground),
                        )
                },
            ))
            .child(
                button()
                    .p_2()
                    .disabled(move || busy.get())
                    .on_press(move || {
                        if busy.get() {
                            return;
                        }
                        self.clear();
                        host.set(String::new());
                        code.set(String::new());
                        status.set("已取消扫码，未保存连接".into());
                    })
                    .child(text("取消扫码")),
            )
    }
}

fn matches_pair(pair: &Pairing, host: &str, code: &str, inbox: &Inbox) -> bool {
    pair.host() == host
        && pair.code() == code
        && pair.system() == (inbox.service != "preview")
        && code.split_once('.').is_some_and(|(id, _)| id == inbox.mac)
}

#[cfg(test)]
mod tests {
    use super::*;
    use devkey_protocol::wire::Identity;
    use nsh_testing::{Headless, StubNetwork, StubRoute};
    use std::sync::Arc;
    const ID: &str = "00000000-0000-4000-8000-000000000001";

    fn pair() -> Pairing {
        let pin = Identity::load(&[7; 32]).unwrap().public();
        Pairing::new("mac.example.org", &format!("{ID}.{pin}"), false).unwrap()
    }

    #[test]
    fn reject_alternate_encodings_commands_and_invalid_keys() {
        let url = pair().url();
        for bad in [
            "?approve=once",
            "#fragment",
            "/",
            "%00",
            "\n",
            "@other.example.org",
        ] {
            assert!(Pairing::parse(&format!("{url}{bad}")).is_err());
        }
        for bad in [
            "user@other.org",
            "example.org:443",
            "bad.example/extra",
            "mac%2eexample.org",
            "bad..org",
            "mac.Example.org",
            "127.0.0.1",
            "-.org",
            "localhost",
            "a。b.org",
        ] {
            assert!(Pairing::parse(&url.replace("mac.example.org", bad)).is_err());
        }
        for bad in [
            url.replace("/preview/", "/approve/"),
            url.replace("/v1/", "/v2/"),
            url.replace(SCHEME, "https"),
            url.replace(ID, "not-an-id"),
            url.replace(&pair().code()[37..], &"A".repeat(43)),
        ] {
            assert!(Pairing::parse(&bad).is_err());
        }
    }

    #[test]
    fn reject_mode_change_before_saving() {
        let p = pair();
        let mut inbox:Inbox=serde_json::from_value(serde_json::json!({"service":"preview","stopped":false,"recoveryRequired":false,"grants":[],"mac":ID})).unwrap();
        assert!(matches_pair(&p, p.host(), p.code(), &inbox));
        assert!(!matches_pair(&p, "other.example.org", p.code(), &inbox));
        inbox.service = "network-only".into();
        assert!(!matches_pair(&p, p.host(), p.code(), &inbox));
        let system = Pairing::new(p.host(), p.code(), true).unwrap();
        assert!(matches_pair(&system, p.host(), p.code(), &inbox));
        inbox.mac = uuid::Uuid::new_v4().to_string();
        assert!(!matches_pair(&system, p.host(), p.code(), &inbox));
    }

    #[test]
    fn opening_link_requires_review_and_refresh_and_never_sends_automatically() {
        let mut config = nsh_engine::EngineConfig::new(
            nsh_engine::Root::of::<crate::App>().url_schemes([SCHEME]),
        );
        let network = Arc::new(StubNetwork::new::<StubRoute>([]));
        config.network = Some(network.clone());
        let mut app = Headless::start(config).unwrap();
        app.wait_for("复制配对公钥").unwrap();
        let p = pair();
        app.send_url_scheme(&format!("{}?action=once", p.url()));
        app.wait_for("配对链接无效，请从 Mac 的接入设置重新扫码")
            .unwrap();
        app.send_url_scheme(&p.url());
        app.wait_for(&p.summary()).unwrap();
        assert!(!app.shows("刷新申请") && !app.shows("允许一次 · 60 秒内开始"));
        app.send_url_scheme(&p.url().replace("mac.example.org", "other.example.org"));
        app.press("核对一致，填入连接").unwrap();
        app.wait_for("已填入连接，请点「刷新申请」验证 Mac 后保存")
            .unwrap();
        assert!(app.shows(&p.summary()) && app.shows("刷新申请"));
        app.press("取消扫码").unwrap();
        app.wait_for("已取消扫码，未保存连接").unwrap();
        assert!(app.shows("复制配对公钥") && !app.shows("核对 Mac 连接"));
        assert!(network.requests().is_empty());
    }
}
