//! A foreground, account-only queue. No Mac pairing, query or saved inbox.
use super::*;
use crate::{
    overview::listing::{self, Host, Listing},
    wait,
};
use nsh_core::time::now as instant;

#[derive(Clone, Copy)]
pub(super) struct Inbox {
    active: Signal<bool>,
    message: Signal<String>,
    listing: Listing,
    task: Stored<Option<Spawned<()>>>,
}
impl Inbox {
    pub(super) fn new() -> Self {
        Self {
            active: signal(false),
            message: signal(String::new()),
            listing: Listing::new(),
            task: stored(None),
        }
    }
}

impl Panel {
    pub(crate) fn inbox_open(self) -> bool {
        self.inbox.active.get()
    }
    pub(crate) fn close_inbox(self) {
        if !self.inbox_open() {
            return;
        }
        if let Some(task) = self.inbox.task.replace(None) {
            task.cancel();
        }
        self.inbox.listing.reset();
        self.inbox.message.set(String::new());
        self.inbox.active.set(false);
    }
    fn start_inbox(self, reader: Reader) {
        if self.inbox_open() || !reader.current(self) || !self.idle_for_browsing() {
            return;
        }
        if wait::interruption().is_some() {
            self.info
                .set("请在前台联网并关闭低数据模式后打开收件箱。".into());
            return;
        }
        let epoch = self.epoch.get();
        let inbox = self.inbox;
        let expires = instant() + reader.remaining().min(Duration::from_secs(60));
        inbox.active.set(true);
        let task = self.owner.run(|| {
            spawn(async move {
                let current = || {
                    self.inbox_open()
                        && self.epoch.get() == epoch
                        && reader.current(self)
                        && wait::interruption().is_none()
                };
                let result = listing::counts(&reader, expires, inbox.message, current).await;
                if !current() {
                    return;
                }
                if let Ok((summary, available)) = result
                    && instant() < expires
                {
                    inbox.listing.bind(reader, None, expires, available);
                    inbox.message.set(summary);
                    timer_until(expires).await;
                }
                inbox.listing.reset();
                inbox.message.set("收件箱已过期，请关闭后重新查看。".into());
            })
        });
        inbox.task.replace(Some(task));
    }
    pub(super) fn inbox_button(self) -> impl IntoElement {
        let reader = self.queue_reader();
        button()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().primary)
            .on_press(move || {
                if let Some(reader) = reader.clone() {
                    self.start_inbox(reader);
                }
            })
            .child(text("查看本站待审收件箱").text_color(move || theme().primary_foreground))
    }
    pub(super) fn inbox_card(self) -> impl IntoElement {
        let hint =
            "仅查询当前账号，不连接 Mac。快照最多保留 1 分钟。先按编号选一笔，再核对完整申请。";
        let close = button()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().background)
            .on_press(move || self.close_inbox())
            .child(text("关闭本站收件箱"));
        view()
            .gap_2()
            .child(text("本站待审收件箱").font_weight(FontWeight::SEMIBOLD))
            .child(text(move || self.inbox.message.get()))
            .child(text(hint).text_color(move || theme().muted_foreground))
            .child(close)
            .child(self.inbox.listing.view(Host::Account(self)))
    }
}
