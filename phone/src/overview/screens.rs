//! Explicit foreground comparison of two existing encrypted inboxes.
//! No authority to select a grant, write to a Mac or change a connection.
use super::*;
use crate::ScreenLockHint;
use nsh_core::time::Instant;
use std::{future::poll_fn, pin::pin, task::Poll};

const ROUNDS: usize = 12;
const BREAK: Duration = Duration::from_secs(5);
const ENDED: &str = "观察已结束。请重新核对两台 Mac 的原桌面。";
const LOST: &str = "已停止观察。至少一台 Mac 无法核实，请检查共享、网络和原会话。";

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
    original: Book,
    sites: Vec<Site>,
}

#[derive(Clone, Copy, PartialEq)]
enum Reading {
    Locked,
    Absent,
    Missing,
    Unavailable,
}

impl Reading {
    fn label(self, seen: bool) -> &'static str {
        match self {
            Self::Locked => "报告锁屏 · 请本人连接原桌面",
            Self::Absent if seen => "未见锁屏信号 · 本轮观察中曾锁屏",
            Self::Absent => "未见锁屏信号 · 请核对原桌面",
            Self::Missing if seen => "未收到锁屏提示 · 本轮观察中曾锁屏",
            Self::Unavailable if seen => "无法核实 · 本轮观察中曾锁屏",
            Self::Missing => "未收到锁屏提示 · 请检查限时共享",
            Self::Unavailable => "无法核实 · 请检查连接和服务",
        }
    }
    fn valid(self) -> bool {
        matches!(self, Self::Locked | Self::Absent)
    }
}

fn hint(book: &Book, site: &Site, inbox: Inbox) -> Reading {
    let hint = inbox.lock_hint;
    if !matches!(
        summarize(book, site, inbox, crate::now()),
        Ok(Summary::Counts { .. })
    ) {
        return Reading::Unavailable;
    }
    match hint {
        Some(ScreenLockHint::Locked) => Reading::Locked,
        Some(ScreenLockHint::NoLockSignal) => Reading::Absent,
        None | Some(ScreenLockHint::Unknown) => Reading::Missing,
    }
}

async fn read_one(book: &Book, site: &Site, until: Instant) -> Reading {
    // Discard all inbox fields except the verified hint before waiting for
    // the other Mac. Both peers share one deadline, never a retry budget.
    wait::bounded(wait::read(site.clone()), until)
        .await
        .filter(|_| now() < until)
        .and_then(Result::ok)
        .map_or(Reading::Unavailable, |inbox| hint(book, site, inbox))
}

async fn both(book: &Book, sites: &[Site; 2], until: Instant) -> [Reading; 2] {
    let mut a = pin!(read_one(book, &sites[0], until));
    let mut b = pin!(read_one(book, &sites[1], until));
    let (mut first, mut second) = (None, None);
    poll_fn(|cx| {
        if first.is_none()
            && let Poll::Ready(v) = a.as_mut().poll(cx)
        {
            first = Some(v);
        }
        if second.is_none()
            && let Poll::Ready(v) = b.as_mut().poll(cx)
        {
            second = Some(v);
        }
        match (first, second) {
            (Some(x), Some(y)) => Poll::Ready([x, y]),
            _ => Poll::Pending,
        }
    })
    .await
}

impl Overview {
    pub(crate) fn comparing(self) -> bool {
        self.screens.with(Option::is_some)
    }

    fn choose_screens(self) {
        if self.running.get() || self.comparing() || !self.multiple.get() {
            return;
        }
        self.clear();
        if wait::interruption().is_some() {
            self.message
                .set("请保持应用在前台，联网并关闭低数据模式后重试".into());
            return;
        }
        let original = self.book.get();
        if !Book::load().is_ok_and(|book| book == original) {
            self.message.set(CHANGED.into());
            return;
        }
        self.screens.set(Some(Selection {
            original,
            sites: Vec::new(),
        }));
    }

    fn choose_site(self, site: &Site) {
        if self.running.get() {
            return;
        }
        self.screens.update(|selection| {
            let Some(selection) = selection else { return };
            if !site.verified_mode() || !selection.original.all().contains(site) {
                return;
            }
            if let Some(index) = selection.sites.iter().position(|s| s == site) {
                selection.sites.remove(index);
            } else if selection.sites.len() < 2 {
                selection.sites.push(site.clone());
            }
        })
    }

    fn compare(self) {
        let Some(selection) = self.screens.get() else {
            return;
        };
        if self.running.get() || selection.sites.len() != 2 || !self.multiple.get() {
            return;
        }
        let Ok(sites): Result<[Site; 2], _> = selection.sites.try_into() else {
            return;
        };
        let book = selection.original;
        if sites[0] == sites[1]
            || sites
                .iter()
                .any(|s| !s.verified_mode() || !book.all().contains(s))
        {
            self.clear();
            return;
        }
        self.running.set(true);
        let task = self.owner.run(|| {
            spawn(async move {
                let result = self.observe(book, sites).await;
                self.running.set(false);
                self.screens.set(None);
                self.message.set(result.unwrap_or(CHANGED).into());
            })
        });
        self.task.replace(Some(task));
    }

    async fn observe(self, book: Book, sites: [Site; 2]) -> Result<&'static str> {
        let start = now();
        let wall = crate::now();
        let expires = start + LIFETIME;
        let mut seen = [false; 2];
        let mut previous = wall;
        let mut active = || -> Result<bool> {
            let at = crate::now();
            ensure!(
                self.comparing() && self.current(&book, None) && at >= previous && now() >= start
            );
            previous = at;
            Ok(now() < expires && at - wall < LIFETIME.as_secs())
        };
        for i in 1..=ROUNDS {
            if !active()? {
                break;
            }
            self.message
                .set(format!("正在读取两台 Mac · 第 {i}/{ROUNDS} 次"));
            let pair = both(&book, &sites, (now() + PER_SITE).min(expires)).await;
            if !active()? {
                break;
            }
            let mut lines = vec![format!("第 {i}/{ROUNDS} 次读取 · 请保持测试暂停")];
            for index in 0..2 {
                seen[index] |= pair[index] == Reading::Locked;
                lines.push(format!(
                    "{} · {}\n{}",
                    if index == 0 { "A" } else { "B" },
                    sites[index].label(),
                    pair[index].label(seen[index])
                ));
            }
            if pair.iter().any(|v| !v.valid()) {
                lines.push(LOST.into());
                self.message.set(lines.join("\n\n"));
                timer_until(expires.min(now() + Duration::from_secs(10))).await;
                return Ok(LOST);
            }
            self.message.set(lines.join("\n\n"));
            timer_until(expires.min(now() + BREAK)).await;
        }
        Ok(ENDED)
    }

    pub(super) fn open_screens(self) -> impl IntoElement {
        when(
            move || self.multiple.get(),
            move || {
                button()
                    .p_3()
                    .rounded(px(10.))
                    .bg(move || theme().secondary)
                    .on_press(move || self.choose_screens())
                    .child(text("对照两台 Mac 锁屏"))
            },
        )
    }

    pub(super) fn screen_panel(self) -> impl IntoElement {
        let picker = move || {
            let mut list = view().gap_2().child(text(
                "选择两条已验证的连接。请先在两台 Mac 上分别开启锁屏提示共享。",
            ));
            let Some(selection) = self.screens.get() else {
                return list;
            };
            for site in selection
                .original
                .all()
                .iter()
                .filter(|s| s.verified_mode())
            {
                let target = site.clone();
                let chosen = target.clone();
                list = list.child(
                    button()
                        .p_2()
                        .rounded(px(10.))
                        .bg(move || theme().secondary)
                        .disabled(move || {
                            self.screens.with(|v| {
                                v.as_ref().is_none_or(|s| {
                                    s.sites.len() == 2 && !s.sites.contains(&chosen)
                                })
                            })
                        })
                        .on_press(move || self.choose_site(&target))
                        .child(text({
                            let site = site.clone();
                            move || {
                                let index = self.screens.with(|v| {
                                    v.as_ref()
                                        .and_then(|s| s.sites.iter().position(|t| *t == site))
                                });
                                let action = match index {
                                    Some(0) => "已选 A",
                                    Some(_) => "已选 B",
                                    None => "选择",
                                };
                                format!("{action} · {}", site.label())
                            }
                        })),
                );
            }
            list.child(text("只读两台 Mac 的加密收件箱，每台最多 12 次。离开前台即停止。不会批准、解锁或恢复输入。"))
                .child(button().p_3().rounded(px(10.)).bg(move||theme().primary)
                    .disabled(move||self.screens.with(|v|v.as_ref().is_none_or(|s|s.sites.len()!=2)))
                    .on_press(move||self.compare()).child(text("开始观察 · 最多 1 分钟").text_color(move||theme().primary_foreground)))
        };
        view()
            .gap_2()
            .child(
                button()
                    .p_3()
                    .rounded(px(10.))
                    .bg(move || theme().secondary)
                    .on_press(move || self.clear())
                    .child(text(move || {
                        if self.running.get() {
                            "停止并清空锁屏观察"
                        } else {
                            "返回连接列表"
                        }
                    })),
            )
            .child(
                when(
                    move || self.running.get(),
                    move || text(move || self.message.get()).font_weight(FontWeight::SEMIBOLD),
                )
                .otherwise(picker),
            )
    }
}
