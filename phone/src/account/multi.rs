//! A small, in-memory directory. Each site keeps its own account panel,
//! credentials, review epoch and logout path. No session crosses a panel.
use super::*;
use crate::{
    overview::listing::{self, Host, Listing},
    scan::AccountLink,
    wait,
};
use nsh_core::time::now as instant;

const MAX: usize = 3;

#[derive(Clone, Copy)]
struct Slot {
    panel: Panel,
    summary: Signal<String>,
    listing: Listing,
}

#[derive(Clone, Copy)]
pub(crate) struct Accounts {
    owner: Owner,
    slots: Stored<[Slot; MAX]>,
    selected: Signal<usize>,
    history: history::History,
    open: Signal<bool>,
    message: Signal<String>,
    snapshot: Signal<Vec<(usize, Reader)>>,
    task: Stored<Option<Spawned<()>>>,
}

impl Accounts {
    pub(crate) fn new() -> Self {
        let slots: [Slot; MAX] = std::array::from_fn(|_| Slot {
            panel: Panel::new(),
            summary: signal(String::new()),
            listing: Listing::new(),
        });
        for slot in slots {
            slot.panel
                .sites
                .replace(slots.iter().map(|s| s.panel.current).collect());
        }
        let hub = Self {
            owner: Owner::current(),
            slots: stored(slots),
            selected: signal(0),
            history: history::History::new(),
            open: signal(false),
            message: signal(String::new()),
            snapshot: signal(vec![]),
            task: stored(None),
        };
        effect(move || {
            if hub.history.open() && !hub.history.current(hub.active()) {
                untracked(move || hub.history.close());
            }
            if !hub.open.get() {
                return;
            }
            if lifecycle() != nsh_core::platform::Lifecycle::Active {
                untracked(move || hub.close());
            } else if !hub.snapshot.with(Vec::is_empty) && !hub.fresh() {
                untracked(move || hub.clear("网络或登录状态已变化，请重新汇总。"));
            }
        });
        hub
    }

    fn slot(self, i: usize) -> Slot {
        self.slots.with(|sites| sites[i])
    }

    pub(crate) fn panel(self, i: usize) -> Panel {
        self.slot(i).panel
    }

    pub(crate) fn active(self) -> Panel {
        self.panel(self.selected.get())
    }

    pub(crate) fn receive_link(self, link: AccountLink) {
        if !self.open.get() && !self.history.open() {
            self.active().receive_link(link);
        }
    }

    pub(crate) fn dismiss_grant(self) {
        self.history.close();
        self.close();
        self.active().dismiss_grant();
    }

    fn ready(self) -> bool {
        let panel = self.active();
        !self.history.open()
            && !panel.busy.get()
            && !panel.inbox_open()
            && panel.site_draft.with(Option::is_none)
            && panel.idle_for_browsing()
    }

    fn readers(self) -> Vec<(usize, Reader)> {
        (0..MAX)
            .filter_map(|i| Some((i, self.panel(i).queue_reader()?)))
            .collect()
    }

    pub(crate) fn fresh(self) -> bool {
        self.open.get()
            && self.ready()
            && wait::interruption().is_none()
            && self
                .snapshot
                .with(|s| !s.is_empty() && *s == self.readers())
    }

    fn clear(self, note: &str) {
        if let Some(task) = self.task.replace(None) {
            task.cancel();
        }
        self.reset_rows();
        self.message.set(note.into());
    }

    fn reset_rows(self) {
        self.snapshot.set(vec![]);
        for slot in self.slots.get() {
            slot.listing.reset();
            slot.summary.set(String::new());
        }
    }

    pub(crate) fn close(self) {
        if self.open.get() {
            self.open.set(false);
            self.clear("");
        }
    }

    pub(crate) fn select(self, i: usize, reader: &Reader) -> bool {
        if !self.open.get() || !self.ready() || !reader.current(self.panel(i)) {
            return false;
        }
        self.close();
        self.selected.set(i);
        true
    }

    fn empty(self) -> Option<usize> {
        (0..MAX).find(|i| self.panel(*i).current.with(Option::is_none))
    }

    fn add(self) {
        if self.open.get()
            && self.ready()
            && let Some(i) = self.empty()
        {
            self.close();
            let panel = self.panel(i);
            panel.domain.set(String::new());
            panel.readiness.set(None);
            panel
                .info
                .set("请登录另一个可信站点。已登录的站点仍可在多站点收件箱中选择。".into());
            self.selected.set(i);
        }
    }

    fn refresh(self) {
        if !self.open.get() || !self.ready() {
            return;
        }
        if wait::interruption().is_some() {
            self.clear("请在前台联网并关闭低数据模式后重新汇总。");
            return;
        }
        self.clear("");
        let readers = self.readers();
        if readers.len() < 2 {
            self.message.set("请先登录至少两个站点。".into());
            return;
        }
        let ttl = readers
            .iter()
            .fold(Duration::from_secs(60), |limit, (_, r)| {
                limit.min(r.remaining())
            });
        let expires = instant() + ttl;
        self.snapshot.set(readers.clone());
        let task = self.owner.run(|| {
            spawn(async move {
                // Do not enable any row until all counts have finished.
                let mut results = Vec::new();
                for (i, reader) in readers {
                    let Ok((summary, available)) =
                        listing::counts(&reader, expires, self.message, || self.fresh()).await
                    else {
                        break;
                    };
                    results.push((i, reader, summary, available));
                }
                if self.fresh()
                    && instant() < expires
                    && self.snapshot.with(|s| s.len() == results.len())
                {
                    for (i, reader, summary, available) in results {
                        let slot = self.slot(i);
                        slot.listing.bind(reader, None, expires, available);
                        slot.summary.set(summary);
                    }
                    self.message
                        .set("按站点核对申请。点选编号后将切换到原站点并重新读取详情。".into());
                    timer_until(expires).await;
                }
                self.reset_rows();
                self.message.set("多站点快照已过期，请重新汇总。".into());
            })
        });
        self.task.replace(Some(task));
    }

    fn card(self, i: usize) -> impl IntoElement {
        let slot = self.slot(i);
        let reader = slot.panel.queue_reader();
        let name = reader
            .as_ref()
            .and_then(|r| r.site().ok())
            .unwrap_or_default();
        let title = if i == self.selected.get() {
            "当前站点"
        } else {
            "其他站点"
        };
        view()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .child(text(format!("{title} · {name}")))
            .child(
                button()
                    .p_2()
                    .bg(move || theme().background)
                    .on_press(move || {
                        if let Some(r) = &reader {
                            self.select(i, r);
                        }
                    })
                    .child(text(format!("进入站点 · {name}"))),
            )
            .child(when(
                move || !slot.summary.with(String::is_empty),
                move || {
                    view()
                        .gap_2()
                        .child(text(move || slot.summary.get()))
                        .child(slot.listing.view(Host::Multi(self, i)))
                },
            ))
    }

    fn directory(self) -> impl IntoElement {
        let about = "最多登录 3 个独立站点。登录信息只保存在内存中。切换不会退出，退出所有会话仅影响当前站点。";
        let privacy =
            "汇总只读取下方站点的两个队列数量，不访问 Mac。快照最多 1 分钟，离开前台清除。";
        let mut view = view()
            .gap_2()
            .p_3()
            .child(text("多站点收件箱").font_weight(FontWeight::SEMIBOLD))
            .child(text(about))
            .child(
                button()
                    .p_3()
                    .bg(move || theme().secondary)
                    .on_press(move || self.close())
                    .child(text("返回当前账号")),
            )
            .child(when(
                move || self.empty().is_some() && self.active().current.with(Option::is_some),
                move || {
                    button()
                        .p_3()
                        .bg(move || theme().secondary)
                        .on_press(move || self.add())
                        .child(text("登录另一个站点"))
                },
            ))
            .child(when(
                move || self.readers().len() >= 2,
                move || {
                    button()
                        .p_3()
                        .bg(move || theme().primary)
                        .on_press(move || self.refresh())
                        .child(
                            text("汇总已登录站点").text_color(move || theme().primary_foreground),
                        )
                },
            ))
            .child(text(privacy))
            .child(text(move || self.message.get()));
        for i in 0..MAX {
            view = view.child(when(
                move || self.panel(i).queue_reader().is_some(),
                move || self.card(i),
            ));
        }
        view
    }

    pub(crate) fn view(self) -> impl IntoElement {
        when(
            move || self.history.open(),
            move || self.history.view(self.active()),
        )
        .otherwise(move || self.settings())
    }

    fn settings(self) -> impl IntoElement {
        when(move || self.open.get(), move || self.directory()).otherwise(move || {
            let mut area = view().gap_2().child(when(
                move || self.ready() && !self.readers().is_empty(),
                move || {
                    button()
                        .p_3()
                        .bg(move || theme().secondary)
                        .on_press(move || {
                            if self.ready() && !self.readers().is_empty() {
                                self.open.set(true);
                            }
                        })
                        .child(text("多站点收件箱"))
                },
            ));
            area = area.child(when(
                move || self.ready() && self.active().queue_reader().is_some(),
                move || {
                    button()
                        .p_3()
                        .bg(move || theme().secondary)
                        .on_press(move || {
                            if self.ready() && !self.open.get() {
                                self.history.start(self.active());
                            }
                        })
                        .child(text("本站审批历史"))
                },
            ));
            for i in 0..MAX {
                area = area.child(when(
                    move || self.selected.get() == i,
                    move || self.panel(i).view(),
                ));
            }
            area
        })
    }
}
