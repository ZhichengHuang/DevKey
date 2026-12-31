//! Optional, read-only decision log. No action takes a truncated ticket
//! or turns a historical approval into an executable grant.
use super::*;
use crate::wait;
use devkey_cloud::grants::{
    history::{Decision, Page},
    summary::Queue,
};
use nsh_core::time::{Instant, now as instant};

#[derive(Clone, PartialEq)]
struct Window {
    reader: Reader,
    expires: Instant,
}

#[derive(Clone, Copy)]
pub(super) struct History {
    owner: Owner,
    window: Signal<Option<Window>>,
    message: Signal<String>,
    page: Signal<Option<Page>>,
    pending: Signal<bool>,
    request: Stored<Option<Spawned<()>>>,
    timer: Stored<Option<Spawned<()>>>,
}

impl History {
    pub(super) fn new() -> Self {
        Self {
            owner: Owner::current(),
            window: signal(None),
            message: signal(String::new()),
            page: signal(None),
            pending: signal(false),
            request: stored(None),
            timer: stored(None),
        }
    }

    pub(super) fn open(self) -> bool {
        self.window.with(Option::is_some)
    }

    pub(super) fn current(self, panel: Panel) -> bool {
        self.window.with(|w| {
            w.as_ref().is_some_and(|w| {
                instant() < w.expires && w.reader.current(panel) && wait::interruption().is_none()
            })
        })
    }

    fn reset(self) {
        if let Some(task) = self.request.replace(None) {
            task.cancel();
        }
        self.window.set(None);
        self.pending.set(false);
        self.page.set(None);
        self.message.set(String::new());
    }

    pub(super) fn close(self) {
        if let Some(timer) = self.timer.replace(None) {
            timer.cancel();
        }
        self.reset();
    }

    pub(super) fn start(self, panel: Panel) {
        let Some(reader) = panel.queue_reader() else {
            return;
        };
        if self.open() || !panel.idle_for_browsing() || panel.inbox_open() {
            return;
        }
        if wait::interruption().is_some() {
            panel
                .info
                .set("请在前台联网并关闭低数据模式后查看历史。".into());
            return;
        }
        self.close();
        let expires = instant() + reader.remaining().min(Duration::from_secs(60));
        self.window.set(Some(Window { reader, expires }));
        let timer = self.owner.run(|| {
            spawn(async move {
                timer_until(expires).await;
                self.reset();
            })
        });
        self.timer.replace(Some(timer));
    }

    fn load(self, panel: Panel, queue: Queue, before: u64) {
        let Some(window) = self.window.get() else {
            return;
        };
        if self.pending.get() || !self.current(panel) {
            return;
        }
        if before != 0
            && !self.page.with(|p| {
                p.as_ref().is_some_and(|p| {
                    p.queue == queue && p.more && p.entries.last().is_some_and(|e| e.seq == before)
                })
            })
        {
            return;
        }
        self.pending.set(true);
        self.page.set(None);
        self.message.set("正在读取本站审批历史…".into());
        let until = (instant() + Duration::from_secs(5)).min(window.expires);
        let task = self.owner.run(|| {
            spawn(async move {
                let result = wait::bounded(window.reader.history(queue, before), until).await;
                if !self.current(panel) || self.window.with(|w| w.as_ref() != Some(&window)) {
                    return;
                }
                self.pending.set(false);
                let Some(Ok(page)) = result.filter(|_| instant() < until) else {
                    self.message
                        .set("未能核实历史。请检查站点是否已开启此类记录、登录和网络状态。".into());
                    return;
                };
                self.message.set(describe(&page));
                self.page.set(Some(page));
            })
        });
        self.request.replace(Some(task));
    }

    pub(super) fn view(self, panel: Panel) -> impl IntoElement {
        let site = self
            .window
            .with(|w| w.as_ref().and_then(|w| w.reader.site().ok()))
            .unwrap_or_default();
        let description = "仅显示本站本账号在启用记录后作出的批准或拒绝。每类最多 48 笔，限近 7 天。短编号只供对照，不能证明已领取、执行或扣费。离开前台或 1 分钟后清除本页。";
        let read = move |label: &'static str, queue| {
            button()
                .p_3()
                .rounded(px(10.))
                .bg(move || theme().background)
                .disabled(move || self.pending.get())
                .on_press(move || self.load(panel, queue, 0))
                .child(text(label))
        };
        view()
            .gap_2()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .child(text(format!("本站审批历史 · {site}")).font_weight(FontWeight::SEMIBOLD))
            .child(text(description))
            .child(
                button()
                    .p_3()
                    .on_press(move || self.close())
                    .child(text("关闭本站审批历史")),
            )
            .child(read("查看模型列表决定", Queue::Catalog))
            .child(read("查看计费生成决定", Queue::Paid))
            .child(text(move || self.message.get()))
            .child(when(
                move || self.page.with(|p| p.as_ref().is_some_and(|p| p.more)),
                move || {
                    let target = self.page.with(|p| {
                        let p = p.as_ref()?;
                        Some((p.queue, p.entries.last()?.seq))
                    });
                    button()
                        .p_3()
                        .bg(move || theme().background)
                        .on_press(move || {
                            if let Some((queue, seq)) = target {
                                self.load(panel, queue, seq)
                            }
                        })
                        .child(text("查看更早的决定"))
                },
            ))
    }
}

fn describe(page: &Page) -> String {
    use std::fmt::Write;
    let kind = match page.queue {
        Queue::Catalog => "模型列表",
        Queue::Paid => "计费生成",
    };
    if page.entries.is_empty() {
        return format!("{kind} · 当前范围内没有记录。");
    }
    let mut lines = format!("{kind} · 本页 {} 笔", page.entries.len());
    for entry in &page.entries {
        let Some(at) = i64::try_from(entry.recorded)
            .ok()
            .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
        else {
            return "未能核实记录时间。".into();
        };
        let action = match entry.decision {
            Decision::Approved => "批准",
            Decision::Denied => "拒绝",
        };
        let _ = write!(
            lines,
            "\n\n{} · {action}\n申请 {}… · 客户端 {}…",
            at.format("%Y-%m-%d %H:%M:%S UTC"),
            entry.ticket_prefix,
            entry.device_prefix
        );
    }
    lines
}
