//! One user-initiated pass over previously verified Mac connections.
//! A summary never becomes an approval target or a saved inbox.
mod listing;
mod screens;
mod shortcuts;
use super::{Book, Inbox, account, sites::Site, wait};
use anyhow::{Result, ensure};
use devkey_cloud::grants::summary::{LIMIT, Queue};
use nsh_base::{button, theme};
use nsh_core::{prelude::*, time::now};
use shortcuts::{Hint, PAGE, Snapshot};
use std::time::Duration;

const PER_SITE: Duration = Duration::from_secs(5);
const LIFETIME: Duration = Duration::from_secs(60);
const CHANGED: &str = "无法核实已保存的连接，请重新打开应用核对。";

#[derive(Clone, PartialEq)]
enum Summary {
    Counts {
        offset: usize,
        active: usize,
        codes: Vec<Hint>,
        paused: bool,
        desktop: Option<&'static str>,
    },
    Warning(&'static str),
    Unavailable,
}

fn summarize(book: &Book, site: &Site, inbox: Inbox, at: u64) -> Result<Summary> {
    ensure!(site.verified_mode() && book.selected(&site.host, &site.code) == Some(site));
    ensure!(book.check_reply(&site.host, &site.code, &inbox)? == *site);
    if let Some(warning) = inbox.warning() {
        return Ok(Summary::Warning(warning));
    }
    inbox.pause_notice()?;
    if inbox.paused.iter().any(|item| !item.saved) {
        return Ok(Summary::Warning(
            "暂停记录未完全保存，请在 Mac 重试，暂勿重启",
        ));
    }
    let mut active = 0;
    let mut codes = Vec::<Hint>::new();
    for entry in &inbox.grants {
        match entry.state.as_str() {
            "waiting" => {
                ensure!(entry.valid_deadline(at));
                Hint::record(&mut codes, &entry.scope, inbox.service == "preview");
            }
            "active" | "applied" => active += 1,
            "denied" | "expired" | "revoked" | "spent" | "verified" | "failed" => (),
            _ => anyhow::bail!("unknown state"),
        }
    }
    Hint::order(&mut codes);
    Ok(Summary::Counts {
        offset: 0,
        active,
        codes,
        paused: !inbox.paused.is_empty(),
        desktop: inbox.lock_hint.and_then(crate::ScreenLockHint::label),
    })
}

impl Summary {
    fn label(&self) -> String {
        match self {
            Self::Unavailable => "未能核实，请单独刷新".into(),
            Self::Warning(note) => note.to_string(),
            Self::Counts {
                offset,
                active,
                codes,
                paused,
                desktop,
            } => {
                let waiting = codes.len();
                let mut line = format!("待审批 {waiting} · 已批准或执行中 {active}");
                if !codes.is_empty() {
                    if waiting > PAGE {
                        line.push_str(&format!(
                            "\n核对码 {}–{} / {waiting} · ",
                            offset + 1,
                            (offset + PAGE).min(waiting)
                        ));
                    } else {
                        line.push_str("\n核对码 ");
                    }
                    line.push_str(
                        &Hint::visible(codes, *offset)
                            .iter()
                            .map(|h| h.code.as_str())
                            .collect::<Vec<_>>()
                            .join("、"),
                    );
                }
                if *paused {
                    line.push_str("\n有暂停的环境，请在 Mac 核对");
                }
                if let Some(hint) = desktop {
                    line.push('\n');
                    line.push_str(hint);
                }
                line
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Overview {
    owner: Owner,
    book: Signal<Book>,
    account: account::Panel,
    has_mac: Signal<bool>,
    multiple: Signal<bool>,
    combined: Signal<bool>,
    cloud: Signal<String>,
    listing: listing::Listing,
    snapshot: Signal<Option<Snapshot>>,
    running: Signal<bool>,
    screens: Signal<Option<screens::Selection>>,
    help: Signal<bool>,
    return_selection: Stored<Option<screens::ReturnSelection>>,
    rows: Signal<Vec<(Site, Summary)>>,
    message: Signal<String>,
    task: Stored<Option<Spawned<()>>>,
}

impl Overview {
    pub fn new(
        book: Signal<Book>,
        account: account::Panel,
        help: Signal<bool>,
        allowed: impl Fn() -> bool + 'static,
    ) -> Self {
        let view = Self {
            owner: Owner::current(),
            book,
            account,
            has_mac: signal(false),
            multiple: signal(false),
            combined: signal(false),
            cloud: signal(String::new()),
            listing: listing::Listing::new(),
            snapshot: signal(None),
            running: signal(false),
            screens: signal(None),
            help,
            return_selection: stored(None),
            rows: signal(Vec::new()),
            message: signal(String::new()),
            task: stored(None),
        };
        effect(move || {
            let count = if allowed() {
                book.with(|b| b.all().iter().filter(|s| s.verified_mode()).count())
            } else {
                0
            };
            let combined = count > 0 && account.queue_reader().is_some();
            let interrupted = wait::interruption().is_some();
            let in_help = help.get();
            untracked(|| {
                if count == 0
                    || interrupted
                    || view.multiple.get() != (count > 1)
                    || view.combined.get() != combined
                {
                    view.clear();
                }
                view.has_mac.set(count > 0);
                view.multiple.set(count > 1);
                view.combined.set(combined);
                if !in_help {
                    view.restore_selection();
                }
            });
        });
        view
    }

    pub fn running(self) -> bool {
        self.running.get() || self.comparing()
    }

    pub fn clear(self) {
        if let Some(task) = self.task.replace(None) {
            task.cancel();
        }
        self.running.set(false);
        self.screens.set(None);
        self.rows.set(Vec::new());
        self.snapshot.set(None);
        self.listing.reset();
        self.cloud.set(String::new());
        self.message.set(String::new());
    }

    fn current(self, original: &Book, reader: Option<&account::Reader>) -> bool {
        reader.map_or_else(
            || self.multiple.get(),
            |r| self.combined.get() && r.current(self.account),
        ) && self.active_book(original)
    }

    fn active_book(self, original: &Book) -> bool {
        self.running.get()
            && wait::interruption().is_none()
            && self.book.with(|b| b == original)
            && Book::load().is_ok_and(|b| &b == original)
    }

    async fn collect(self, original: Book, reader: Option<account::Reader>) -> Result<()> {
        let sites = original
            .all()
            .iter()
            .filter(|s| s.verified_mode())
            .collect::<Vec<_>>();
        let min = if reader.is_some() { 1 } else { 2 };
        ensure!((min..=super::sites::LIMIT).contains(&sites.len()));
        let lifetime = reader
            .as_ref()
            .map_or(LIFETIME, |r| LIFETIME.min(r.remaining()));
        let started = now();
        let wall = super::now();
        let expires = started + lifetime;
        let (mut pending, mut checked) = (0, 0);
        for (index, site) in sites.iter().copied().enumerate() {
            ensure!(self.current(&original, reader.as_ref()) && now() < expires);
            self.message
                .set(format!("正在汇总 · {}/{}", index + 1, sites.len()));
            let until = (now() + PER_SITE).min(expires);
            let reply = wait::bounded(wait::read(site.clone()), until).await;
            ensure!(self.current(&original, reader.as_ref()) && now() < expires);
            let summary = reply
                .filter(|_| now() < until)
                .and_then(Result::ok)
                .and_then(|inbox| summarize(&original, site, inbox, super::now()).ok())
                .unwrap_or(Summary::Unavailable);
            if let Summary::Counts { codes, .. } = &summary {
                pending += codes.len();
                checked += 1;
            }
            self.rows.update(|rows| rows.push((site.clone(), summary)));
        }
        if let Some(reader) = reader.as_ref() {
            let mut lines = vec![reader.site()?];
            let mut available = Vec::new();
            for (queue, label) in [
                (Queue::Catalog, "模型列表待审批"),
                (Queue::Paid, "计费生成待核对"),
            ] {
                ensure!(self.current(&original, Some(reader)) && now() < expires);
                self.message.set(format!("正在查询云端 · {label}"));
                let until = (now() + PER_SITE).min(expires);
                let reply = wait::bounded(reader.read(queue), until).await;
                ensure!(self.current(&original, Some(reader)) && now() < expires);
                let reply = reply.filter(|_| now() < until);
                if matches!(reply, Some(Ok(1..))) {
                    available.push(queue);
                }
                let value = match reply {
                    Some(Ok(LIMIT)) => format!("{LIMIT}+ 条"),
                    Some(Ok(count)) => format!("{count} 条"),
                    _ => "未核实".into(),
                };
                lines.push(format!("{label} {value}"));
            }
            self.listing
                .bind(reader.clone(), original.clone(), expires, available);
            self.cloud.set(lines.join("\n"));
        }
        let mac = if checked == 0 {
            "未取得可统计的申请，请逐项核对连接".into()
        } else if checked != sites.len() {
            format!(
                "仅统计 {checked}/{} 个连接 · 已核实待审批 {pending} 条",
                sites.len()
            )
        } else {
            format!(
                "本次快照 · 已统计 {checked}/{} 个连接 · 待审批 {pending} 条",
                sites.len()
            )
        };
        self.message.set(if reader.is_some() {
            format!("Mac · {mac}")
        } else {
            mac
        });
        self.snapshot.set(Some(Snapshot {
            original,
            reader,
            started,
            wall,
            expires,
        }));
        self.running.set(false);
        timer_until(expires).await;
        self.rows.set(Vec::new());
        self.snapshot.set(None);
        self.listing.reset();
        self.cloud.set(String::new());
        self.message.set("快照已过期，请重新汇总".into());
        Ok(())
    }

    fn toggle(self, include_cloud: bool) {
        if self.comparing() {
            return;
        }
        if self.running.get() {
            self.clear();
            return;
        }
        let reader = if include_cloud && self.combined.get() {
            let Some(reader) = self.account.queue_reader() else {
                self.clear();
                return;
            };
            Some(reader)
        } else if !include_cloud && self.multiple.get() {
            None
        } else {
            return;
        };
        self.clear();
        if wait::interruption().is_some() {
            self.message
                .set("请保持应用在前台，联网并关闭低数据模式后重试".into());
            return;
        }
        self.running.set(true);
        let original = self.book.get();
        let task = self.owner.run(|| {
            spawn(async move {
                if self.collect(original, reader).await.is_err() {
                    self.running.set(false);
                    self.rows.set(Vec::new());
                    self.snapshot.set(None);
                    self.listing.reset();
                    self.cloud.set(String::new());
                    self.message.set(CHANGED.into());
                }
            })
        });
        self.task.replace(Some(task));
    }

    pub fn label(self, site: &Site) -> String {
        let mut label = site.label();
        self.rows.with(|rows| {
            if let Some((_, summary)) = rows.iter().find(|(target, _)| target == site) {
                label.push('\n');
                label.push_str(&summary.label());
            }
        });
        label
    }

    pub fn panel(self, accounts: Signal<bool>) -> impl IntoElement {
        when(move || self.comparing(), move || self.screen_panel())
            .otherwise(move || self.normal_panel(accounts))
    }

    fn normal_panel(self, accounts: Signal<bool>) -> impl IntoElement {
        let control = move |label: &'static str, combined| {
            button()
                .p_3()
                .rounded(px(10.))
                .bg(move || theme().secondary)
                .on_press(move || self.toggle(combined))
                .child(text(label))
        };
        let start = move || {
            view()
                .gap_2()
                .child(when(
                    move || self.combined.get(),
                    move || control("汇总 Mac 与云端", true),
                ))
                .child(when(
                    move || self.multiple.get(),
                    move || {
                        when(
                            move || self.combined.get(),
                            move || control("只汇总 Mac 申请", false),
                        )
                        .otherwise(move || control("汇总全部申请", false))
                    },
                ))
                .child(self.open_screens())
        };
        let cloud = move || {
            view()
                .gap_2()
                .child(when(
                    move || !self.cloud.with(String::is_empty),
                    move || text(move || self.cloud.get()),
                ))
                .child(
                    text(
                        "仅统计当前账号。可按时间翻页，每页最多 8 笔，点选后到账号页重新核对正文。",
                    )
                    .text_color(move || theme().muted_foreground),
                )
                .child(self.listing.view(self, accounts))
        };
        when(
            move || self.has_mac.get(),
            move || {
                view()
                    .gap_2()
                    .child(
                        when(
                            move || self.running.get(),
                            move || control("停止汇总", false),
                        )
                        .otherwise(start),
                    )
                    .child(when(
                        move || !self.message.with(String::is_empty),
                        move || text(move || self.message.get()).font_weight(FontWeight::SEMIBOLD),
                    ))
                    .child(when(move || self.combined.get(), cloud))
                    .child(when(
                        move || self.multiple.get() || self.combined.get(),
                        || text("快照保留最多 1 分钟。每台 Mac 按到期时间分组显示，点「定位」后仍需刷新核对。")
                            .text_color(move || theme().muted_foreground),
                    ))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Paused, wire};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn only_bound_consistent_replies_contribute_counts_and_limited_codes() -> Result<()> {
        let id = Uuid::new_v4().to_string();
        let code = format!("{id}.{}", wire::Identity::load(&[11; 32])?.public());
        let host = "preview.example.org";
        let reply = || {
            serde_json::from_value::<Inbox>(json!({
            "mac":id,"service":"preview","stopped":false,"recoveryRequired":false,
            "grants":[{"state":"waiting","remaining":0,"scope":{
                "mac":id,"uid":501,"project":"Test","id":Uuid::new_v4().to_string(),"session":Uuid::new_v4().to_string(),
                "reason":"CANARY","operation":"service.restart","resource":"preview","deadline":120
            }}]
        })).unwrap()
        };
        let book = Book::default().verified(host, &code, &reply())?;
        let site = &book.all()[0];
        let check = |inbox| summarize(&book, site, inbox, 100);
        for fault in [
            "other-mac",
            "mixed",
            "mode",
            "duplicate",
            "state",
            "expired",
            "future",
            "hint",
            "over-limit",
        ] {
            let mut r = reply();
            match fault {
                "other-mac" => r.mac = Uuid::new_v4().to_string(),
                "mixed" => r.grants[0].scope.mac = Uuid::new_v4().to_string(),
                "mode" => r.service = "network-only".into(),
                "duplicate" => r.grants.push(r.grants[0].clone()),
                "state" => r.grants[0].state = "unknown".into(),
                "expired" => r.grants[0].scope.deadline = 100,
                "future" => r.grants[0].scope.deadline = 221,
                "hint" => r.grants[0].reported_code = Some("wrong".into()),
                "over-limit" => {
                    for _ in 0..32 {
                        r.grants.extend(reply().grants)
                    }
                }
                _ => unreachable!(),
            }
            assert!(check(r).is_err(), "{fault}");
        }
        let mut r = reply();
        r.recovery_required = true;
        assert!(check(r)?.label().contains("网络尚未恢复"));
        let mut r = reply();
        r.paused.push(Paused {
            environment: "test".into(),
            saved: false,
        });
        assert!(check(r)?.label().contains("暂勿重启"));
        let mut r = reply();
        for state in [
            "waiting", "waiting", "waiting", "active", "expired", "denied", "revoked", "spent",
        ] {
            let mut next = reply().grants.pop().unwrap();
            next.state = state.into();
            next.remaining = u8::from(state == "active");
            r.grants.push(next);
        }
        let mut expected = r
            .grants
            .iter()
            .filter(|e| e.state == "waiting")
            .map(|e| Hint::new(&e.scope, true))
            .collect::<Vec<_>>();
        Hint::order(&mut expected);
        let summary = check(r)?;
        assert!(summary.label().contains("核对码 1–3 / 4"));
        assert!(!summary.label().contains(&expected[3].code));
        assert!(!summary.label().contains("CANARY"));
        assert!(
            summary
                == Summary::Counts {
                    offset: 0,
                    active: 1,
                    codes: expected,
                    paused: false,
                    desktop: None,
                }
        );
        Ok(())
    }
}
