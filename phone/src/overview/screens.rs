//! Explicit foreground checks of one or two existing encrypted inboxes.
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
pub(super) struct ReturnSelection {
    selection: Selection,
    start: Instant,
    wall: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    One,
    Pair,
}

impl Scope {
    fn size(self) -> usize {
        match self {
            Self::One => 1,
            Self::Pair => 2,
        }
    }

    fn available(self, view: Overview) -> bool {
        match self {
            Self::One => view.has_mac.get(),
            Self::Pair => view.multiple.get(),
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
    scope: Scope,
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

// Never persist these markers or compare across sites, actions or foreground
// sessions. A service without this extension still supplies point samples.
#[derive(Clone, Copy)]
struct Continuity {
    window: uuid::Uuid,
    episode: uuid::Uuid,
}

impl Continuity {
    fn parse(value: &serde_json::Value) -> Option<Self> {
        fn tag(value: &serde_json::Value) -> Option<uuid::Uuid> {
            let text = value.as_str()?;
            let id = uuid::Uuid::parse_str(text).ok()?;
            (id.get_version_num() == 4
                && id.get_variant() == uuid::Variant::RFC4122
                && id.to_string() == text)
                .then_some(id)
        }
        let fields = value.as_object()?;
        let window = tag(fields.get("window")?)?;
        let episode = tag(fields.get("episode")?)?;
        (fields.len() == 2 && window != episode).then_some(Self { window, episode })
    }
}

// Only display a known, fixed-size status paired with a valid sharing
// window and a screen sample. Never interpolate remote diagnostic text.
impl Inbox {
    fn file_label(&self) -> Option<&'static str> {
        self.lock_hint?.label()?;
        Continuity::parse(&self.lock_continuity)?;
        // Never infer which source was meant by a mixed or malformed reply.
        let (selected, value) = match (self.file_lock.is_null(), self.selected_file_lock.is_null())
        {
            (false, true) => (false, self.file_lock.as_str()?),
            (true, false) => (true, self.selected_file_lock.as_str()?),
            _ => return None,
        };
        match (selected, value) {
            (true, "L") => Some("所选钥匙串已锁定。请本人核对打包命令使用的文件。"),
            (true, "U") => Some("所选钥匙串已解锁。尚未验证签名私钥。"),
            (false, "L") => Some("默认文件钥匙串已锁定。请本人核对打包账户和钥匙串。"),
            (false, "U") => Some("默认文件钥匙串已解锁。尚未验证签名私钥。"),
            _ => None,
        }
    }

    pub(crate) fn desktop_label(&self) -> Option<String> {
        let mut message = self.lock_hint?.label()?.to_owned();
        if let Some(note) = self.file_label() {
            message.push('\n');
            message.push_str(note);
        }
        Some(message)
    }
}

#[derive(Clone, Copy)]
struct Sample {
    file: Option<&'static str>,
    reading: Reading,
    marker: Option<Continuity>,
}

impl Sample {
    fn unavailable() -> Self {
        Self {
            file: None,
            reading: Reading::Unavailable,
            marker: None,
        }
    }

    // Some(true) means there was a new lock episode. A changed window,
    // downgrade, or contradictory transition invalidates the comparison.
    fn new_lock(&self, prior: &Self) -> Option<bool> {
        match (&prior.marker, &self.marker) {
            (None, None) => Some(false),
            (Some(a), Some(b)) if a.window == b.window => {
                let changed = a.episode != b.episode;
                if !changed && prior.reading == Reading::Absent && self.reading == Reading::Locked {
                    return None;
                }
                Some(changed)
            }
            _ => None,
        }
    }
}

fn hint(book: &Book, site: &Site, mut inbox: Inbox) -> Sample {
    let file = inbox.file_label();
    let marker = inbox.lock_continuity.take();
    let hint = inbox.lock_hint;
    if !matches!(
        summarize(book, site, inbox, crate::now()),
        Ok(Summary::Counts { .. })
    ) {
        return Sample::unavailable();
    }
    let marker = if marker.is_null() {
        None
    } else if let Some(tags) = Continuity::parse(&marker) {
        Some(tags)
    } else {
        return Sample::unavailable();
    };
    let reading = match hint {
        Some(ScreenLockHint::Locked) => Reading::Locked,
        Some(ScreenLockHint::NoLockSignal) => Reading::Absent,
        None | Some(ScreenLockHint::Unknown) => Reading::Missing,
    };
    Sample {
        reading,
        marker,
        file,
    }
}

async fn read_one(book: &Book, site: &Site, until: Instant) -> Sample {
    // Discard all inbox fields except the verified hint before waiting for
    // the other Mac. Both peers share one deadline, never a retry budget.
    wait::bounded(wait::read(site.clone()), until)
        .await
        .filter(|_| now() < until)
        .and_then(Result::ok)
        .map_or_else(Sample::unavailable, |inbox| hint(book, site, inbox))
}

async fn read_selected(book: &Book, sites: &[Site], until: Instant) -> Result<Vec<Sample>> {
    let (left, right) = match sites {
        [only] => return Ok(vec![read_one(book, only, until).await]),
        [a, b] => (a, b),
        _ => anyhow::bail!("unexpected selection"),
    };
    let mut a = pin!(read_one(book, left, until));
    let mut b = pin!(read_one(book, right, until));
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
            (Some(x), Some(y)) => Poll::Ready(Ok(vec![x, y])),
            _ => Poll::Pending,
        }
    })
    .await
}

impl Overview {
    pub(crate) fn comparing(self) -> bool {
        self.screens.with(Option::is_some)
    }

    fn choose_screens(self, scope: Scope) {
        if self.running.get() || self.comparing() || !scope.available(self) {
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
            scope,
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
            } else if selection.sites.len() < selection.scope.size() {
                selection.sites.push(site.clone());
            }
        })
    }

    pub(crate) fn has_return_selection(self) -> bool {
        self.return_selection.with(|p| p.is_some())
    }

    fn desktop_help(self) {
        let Some(selection) = self.screens.get() else {
            return;
        };
        if self.help.get() || !self.running.get() || selection.sites.len() != selection.scope.size()
        {
            return;
        }
        if !selection.scope.available(self) || !self.active_book(&selection.original) {
            self.clear();
            self.message.set(CHANGED.into());
            return;
        }
        self.clear();
        let start = now();
        self.return_selection.replace(Some(ReturnSelection {
            selection,
            start,
            wall: crate::now(),
        }));
        self.owner.run(move || {
            set_timeout(RETURN_LIMIT, move || {
                if self
                    .return_selection
                    .with(|v| v.as_ref().is_some_and(|r| r.start == start))
                {
                    self.return_selection.replace(None);
                }
            });
        });
        self.help.set(true);
    }

    // Invoked only after normal visibility and connectivity checks are
    // recomputed. Restoring a picker cannot start a network request.
    pub(super) fn restore_selection(self) {
        let Some(ReturnSelection {
            selection,
            start,
            wall,
        }) = self.return_selection.replace(None)
        else {
            return;
        };
        let time = now();
        let at = crate::now();
        if !selection.scope.available(self)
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
        if self.running.get()
            || selection.sites.len() != selection.scope.size()
            || !selection.scope.available(self)
        {
            return;
        }
        let Selection {
            scope,
            original: book,
            sites,
        } = selection;
        if sites.windows(2).any(|w| w[0] == w[1])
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
                let result = self.observe(book, scope, sites, mode).await;
                self.running.set(false);
                self.screens.set(None);
                self.message.set(result.unwrap_or(CHANGED).into());
            })
        });
        self.task.replace(Some(task));
    }

    async fn observe(
        self,
        book: Book,
        scope: Scope,
        sites: Vec<Site>,
        mode: Mode,
    ) -> Result<&'static str> {
        let start = now();
        let wall = crate::now();
        let expires = start + LIFETIME;
        let mut seen = vec![false; sites.len()];
        let target = if scope == Scope::One {
            "所选 Mac"
        } else {
            "两台 Mac"
        };
        let lost = if scope == Scope::One {
            "已停止观察。无法核实所选 Mac，请检查共享、网络和原会话。"
        } else {
            LOST
        };
        let mut previous = wall;
        let mut active = || -> Result<bool> {
            let at = crate::now();
            ensure!(
                self.comparing()
                    && scope.available(self)
                    && self.active_book(&book)
                    && at >= previous
                    && now() >= start
            );
            previous = at;
            Ok(now() < expires && at - wall < LIFETIME.as_secs())
        };
        let rounds = match mode {
            Mode::Once => 1,
            Mode::Twice => 2,
            Mode::Watch => ROUNDS,
        };
        let mut prior: Option<Vec<Sample>> = None;
        let mut next_deadline = expires;
        for i in 1..=rounds {
            if !active()? {
                break;
            }
            let until = (now() + PER_SITE).min(next_deadline);
            if now() >= until {
                return Ok(lost);
            }
            self.message.set(match mode {
                Mode::Twice => format!("正在核对{target} · 第 {i}/2 次"),
                Mode::Once => format!("正在核对{target} · 仅读取一次"),
                Mode::Watch => format!("正在读取{target} · 第 {i}/{ROUNDS} 次"),
            });
            let readings = read_selected(&book, &sites, until).await?;
            if !active()? || now() >= until {
                // Never display one peer's earlier hint after the other timed out.
                return Ok(lost);
            }
            let complete = readings.iter().all(|v| v.reading.valid());
            let mut lines = vec![match mode {
                Mode::Twice if !complete => "本轮无法核实 · 请保持测试暂停".into(),
                Mode::Twice if i == 1 => "首次核对 · 5 秒后复查 · 请保持测试暂停".into(),
                Mode::Twice => "两次核对结果 · 请保持测试暂停".into(),
                Mode::Once => "单次核对 · 请保持测试暂停".into(),
                Mode::Watch => format!("第 {i}/{ROUNDS} 次读取 · 请保持测试暂停"),
            }];
            for (index, sample) in readings.iter().enumerate() {
                let reading = sample.reading;
                let first = prior.as_ref().map(|last| &last[index]);
                let new_lock = if let Some(before) = first.filter(|_| complete) {
                    let Some(changed) = sample.new_lock(before) else {
                        return Ok(
                            "无法确认是同一次锁屏共享，已清空读数。请保持测试暂停，核对后重新观察。",
                        );
                    };
                    changed
                } else {
                    false
                };
                seen[index] |= reading == Reading::Locked || new_lock;
                lines.push(format!(
                    "{} · {}\n{}{}",
                    if scope == Scope::One {
                        "所选 Mac"
                    } else if index == 0 {
                        "A"
                    } else {
                        "B"
                    },
                    sites[index].label(),
                    match first {
                        Some(_) if new_lock && reading == Reading::Absent =>
                            "两次读取间曾报告锁屏 · 现在未见信号，请核对原桌面",
                        Some(before) if new_lock && before.reading == Reading::Locked =>
                            "两次读取间再次报告锁屏 · 请本人连接原桌面",
                        Some(before) if mode == Mode::Twice && complete =>
                            reading.change(before.reading),
                        _ if mode == Mode::Twice && !complete && reading.valid() =>
                            "未能同时核实两端",
                        _ => reading.label(seen[index]),
                    },
                    if complete {
                        sample
                            .file
                            .map(|note| format!("\n{note}"))
                            .unwrap_or_default()
                    } else {
                        String::new()
                    }
                ));
            }
            if !complete {
                lines.push(lost.into());
                self.message.set(lines.join("\n\n"));
                timer_until(expires.min(now() + DISPLAY)).await;
                return Ok(lost);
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
            prior = Some(readings);
            if mode == Mode::Twice {
                // A late wake-up may shorten the second request's time
                // budget but must never restart it.
                next_deadline = expires.min(next + PER_SITE);
            }
            timer_until(next).await;
        }
        Ok(if scope == Scope::One {
            "观察已结束。请重新核对所选 Mac 的原桌面。"
        } else {
            ENDED
        })
    }

    pub(super) fn open_screens(self) -> impl IntoElement {
        let open = move |scope, label: &'static str| {
            button()
                .p_3()
                .rounded(px(10.))
                .bg(move || theme().secondary)
                .on_press(move || self.choose_screens(scope))
                .child(text(label))
        };
        view()
            .gap_2()
            .child(open(Scope::One, "观察一台 Mac 锁屏"))
            .child(when(
                move || self.multiple.get(),
                move || open(Scope::Pair, "对照两台 Mac 锁屏"),
            ))
    }

    pub(super) fn screen_panel(self) -> impl IntoElement {
        let picker = move || {
            let list = view().gap_2();
            let Some(selection) = self.screens.get() else {
                return list;
            };
            let single = selection.scope == Scope::One;
            let mut list = list.child(text(if single {
                "选择一条已验证的连接。请先在这台 Mac 上开启锁屏提示共享。"
            } else {
                "选择两条已验证的连接。请先在两台 Mac 上分别开启锁屏提示共享。"
            }));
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
                                    s.sites.len() == s.scope.size() && !s.sites.contains(&chosen)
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
                                    Some(0) if single => "已选",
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
                            .with(|v| v.as_ref().is_none_or(|s| s.sites.len() != s.scope.size()))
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
            let note = "断开共享后可间隔 5 秒核对两次。新版服务还会提示期间采到的锁屏，仍可能漏掉短暂变化。单次和两次核对的最终结果最多显示 10 秒。连续观察每台最多查询 12 次。离开前台即停止，不会批准、解锁或恢复输入。";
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
                        let note = if self.screens.with(|v| v.as_ref().is_some_and(|s| s.scope == Scope::One)) {
                            "清空读数，暂留所选 Mac 5 分钟。返回后请手动核对。请独立核对 Screens 保存名称。"
                        } else {
                            "清空读数，暂留两台 Mac 的选择 5 分钟。返回后请手动核对。A、B 顺序与 Screens 保存名称无关。"
                        };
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
