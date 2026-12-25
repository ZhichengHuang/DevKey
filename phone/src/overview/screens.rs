//! Explicit foreground comparison of two existing encrypted inboxes.
//! No authority to select a grant, write to a Mac or change a connection.
use super::*;
use crate::ScreenLockHint;
use nsh_core::time::Instant;
use std::{future::poll_fn, pin::pin, task::Poll};

const BREAK: Duration = Duration::from_secs(5);
const ENDED: &str = "观察已结束。请重新核对两台 Mac 的原桌面。";
const LOST: &str = "已停止观察。至少一台 Mac 无法核实，请检查共享、网络和原会话。";

const ROUNDS: usize = 12;
const RETURN_LIMIT: Duration = Duration::from_secs(300);
const DISPLAY: Duration = Duration::from_secs(10);
const CHECKED: &str = "单次核对已结束，读数已清空。请核对原窗口、焦点和上一步结果。";

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Once,
    Twice,
    Watch,
}

// In-memory only. Neither lock readings nor approval records survive the
// transition. The offline help page and Screens receive no pairing data.
pub(super) struct ReturnPair {
    selection: Selection,
    start: Instant,
    wall: u64,
}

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
    // Describe two sampled hints only. No inference about successful login,
    // continuity of the desktop, or the state of screen sharing.
    fn change(self, first: Self) -> &'static str {
        match (first, self) {
            (Self::Absent, Self::Locked) => "第二次报告锁屏 · 请本人连接原桌面",
            (Self::Locked, Self::Absent) => "首次报告锁屏，第二次未见信号 · 请核对原桌面",
            (Self::Locked, Self::Locked) => "两次均报告锁屏 · 请本人连接原桌面",
            (Self::Absent, Self::Absent) => "两次均未见锁屏信号 · 仍需核对原桌面",
            _ => "无法对照两次读数",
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

    pub(crate) fn has_return_pair(self) -> bool {
        self.return_pair.with(|p| p.is_some())
    }

    fn desktop_help(self) {
        let Some(selection) = self.screens.get() else {
            return;
        };
        if self.help.get() || !self.running.get() || selection.sites.len() != 2 {
            return;
        }
        if !self.current(&selection.original, None) {
            self.clear();
            self.message.set(CHANGED.into());
            return;
        }
        self.clear();
        let start = now();
        self.return_pair.replace(Some(ReturnPair {
            selection,
            start,
            wall: crate::now(),
        }));
        self.owner.run(move || {
            set_timeout(RETURN_LIMIT, move || {
                if self
                    .return_pair
                    .with(|v| v.as_ref().is_some_and(|r| r.start == start))
                {
                    self.return_pair.replace(None);
                }
            });
        });
        self.help.set(true);
    }

    // Invoked only after normal visibility and connectivity checks are
    // recomputed. Restoring a picker cannot start a network request.
    pub(super) fn restore_pair(self) {
        let Some(ReturnPair {
            selection,
            start,
            wall,
        }) = self.return_pair.replace(None)
        else {
            return;
        };
        let time = now();
        let at = crate::now();
        if !self.multiple.get()
            || self.running()
            || wait::interruption().is_some()
            || time < start
            || time >= start + RETURN_LIMIT
            || at
                .checked_sub(wall)
                .is_none_or(|v| v >= RETURN_LIMIT.as_secs())
        {
            return;
        }
        if self.book.with(|b| *b != selection.original)
            || !Book::load().is_ok_and(|b| b == selection.original)
        {
            self.message.set(CHANGED.into());
            return;
        }
        self.screens.set(Some(selection));
    }

    fn compare(self, mode: Mode) {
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
                let result = self.observe(book, sites, mode).await;
                self.running.set(false);
                self.screens.set(None);
                self.message.set(result.unwrap_or(CHANGED).into());
            })
        });
        self.task.replace(Some(task));
    }

    async fn observe(self, book: Book, sites: [Site; 2], mode: Mode) -> Result<&'static str> {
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
        let rounds = match mode {
            Mode::Once => 1,
            Mode::Twice => 2,
            Mode::Watch => ROUNDS,
        };
        let mut baseline: Option<[Reading; 2]> = None;
        let mut next_deadline = expires;
        for i in 1..=rounds {
            if !active()? {
                break;
            }
            let until = (now() + PER_SITE).min(next_deadline);
            if now() >= until {
                return Ok(LOST);
            }
            self.message.set(match mode {
                Mode::Twice => format!("正在核对两台 Mac · 第 {i}/2 次"),
                Mode::Once => "正在核对两台 Mac · 仅读取一次".into(),
                Mode::Watch => format!("正在读取两台 Mac · 第 {i}/{ROUNDS} 次"),
            });
            let pair = both(&book, &sites, until).await;
            if !active()? || now() >= until {
                // Never display one peer's earlier hint after the other timed out.
                return Ok(LOST);
            }
            let complete = pair.iter().all(|v| v.valid());
            let mut lines = vec![match mode {
                Mode::Twice if !complete => "本轮无法核实 · 请保持测试暂停".into(),
                Mode::Twice if i == 1 => "首次核对 · 5 秒后复查 · 请保持测试暂停".into(),
                Mode::Twice => "两次核对结果 · 请保持测试暂停".into(),
                Mode::Once => "单次核对 · 请保持测试暂停".into(),
                Mode::Watch => format!("第 {i}/{ROUNDS} 次读取 · 请保持测试暂停"),
            }];
            for index in 0..2 {
                seen[index] |= pair[index] == Reading::Locked;
                lines.push(format!(
                    "{} · {}\n{}",
                    if index == 0 { "A" } else { "B" },
                    sites[index].label(),
                    match baseline {
                        Some(first) if complete => pair[index].change(first[index]),
                        _ if mode == Mode::Twice && !complete && pair[index].valid() =>
                            "未能同时核实两端",
                        _ => pair[index].label(seen[index]),
                    }
                ));
            }
            if !complete {
                lines.push(LOST.into());
                self.message.set(lines.join("\n\n"));
                timer_until(expires.min(now() + DISPLAY)).await;
                return Ok(LOST);
            }
            self.message.set(lines.join("\n\n"));
            if mode != Mode::Watch && i == rounds {
                timer_until(expires.min(now() + DISPLAY)).await;
                return Ok(if mode == Mode::Twice {
                    "两次核对已结束，读数已清空。请核对原窗口、焦点和上一步结果。"
                } else {
                    CHECKED
                });
            }
            let next = expires.min(now() + BREAK);
            if mode == Mode::Twice {
                baseline = Some(pair);
                // A late wake-up may shorten the second request's time
                // budget but must never restart it.
                next_deadline = expires.min(next + PER_SITE);
            }
            timer_until(next).await;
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
            let action = move |label: &'static str, mode| {
                button()
                    .p_3()
                    .rounded(px(10.))
                    .bg(move || {
                        if mode == Mode::Once {
                            theme().primary
                        } else {
                            theme().secondary
                        }
                    })
                    .disabled(move || {
                        self.screens
                            .with(|v| v.as_ref().is_none_or(|s| s.sites.len() != 2))
                    })
                    .on_press(move || self.compare(mode))
                    .child(text(label).text_color(move || {
                        if mode == Mode::Once {
                            theme().primary_foreground
                        } else {
                            theme().foreground
                        }
                    }))
            };
            let note = "断开屏幕共享后可能重新锁屏。可间隔 5 秒核对两次，对照两端变化。单次和两次核对的最终结果最多显示 10 秒。连续观察每台最多查询 12 次。离开前台即停止，不会批准、解锁或恢复输入。";
            list.child(text(note))
                .child(action("仅核对一次", Mode::Once))
                .child(action("间隔 5 秒核对两次", Mode::Twice))
                .child(action("开始观察 · 最多 1 分钟", Mode::Watch))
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
                    move || {
                        let help = button().p_3().rounded(px(10.)).bg(move || theme().secondary)
                            .on_press(move || self.desktop_help())
                            .child(text("停止观察并查看解锁方法"));
                        let note = "清空读数，暂留两台 Mac 的选择 5 分钟。返回后请手动核对。A、B 顺序与 Screens 保存名称无关。";
                        view().gap_2()
                            .child(text(move || self.message.get()).font_weight(FontWeight::SEMIBOLD))
                            .child(help)
                            .child(text(note).text_color(move||theme().muted_foreground))
                    },
                )
                .otherwise(picker),
            )
    }
}
