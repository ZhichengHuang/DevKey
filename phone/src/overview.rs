//! One user-initiated pass over previously verified Mac connections.
//! A summary never becomes an approval target or a saved inbox.
use super::{Book, Inbox, sites::Site, wait};
use anyhow::{Result, ensure};
use nsh_base::{button, theme};
use nsh_core::{prelude::*, time::now};
use std::{collections::HashSet, time::Duration};

const PER_SITE: Duration = Duration::from_secs(5);
const LIFETIME: Duration = Duration::from_secs(60);
const CHANGED: &str = "无法核实已保存的连接，请重新打开应用核对。";

#[derive(Clone, PartialEq)]
enum Summary {
    Counts {
        waiting: usize,
        active: usize,
        codes: Vec<String>,
        paused: bool,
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
    ensure!(inbox.grants.len() <= 32);
    let mut ids = HashSet::new();
    let (mut waiting, mut active) = (0, 0);
    let mut codes = Vec::new();
    for entry in &inbox.grants {
        ensure!(ids.insert(&entry.scope.id));
        match entry.state.as_str() {
            "waiting" => {
                ensure!(entry.valid_deadline(at));
                waiting += 1;
                if codes.len() < 3 {
                    codes.push(entry.scope.check_code());
                }
            }
            "active" | "applied" => active += 1,
            "denied" | "expired" | "revoked" | "spent" | "verified" | "failed" => (),
            _ => anyhow::bail!("unknown state"),
        }
    }
    Ok(Summary::Counts {
        waiting,
        active,
        codes,
        paused: !inbox.paused.is_empty(),
    })
}

impl Summary {
    fn label(&self) -> String {
        match self {
            Self::Unavailable => "未能核实，请单独刷新".into(),
            Self::Warning(note) => note.to_string(),
            Self::Counts {
                waiting,
                active,
                codes,
                paused,
            } => {
                let mut line = format!("待审批 {waiting} · 已批准或执行中 {active}");
                if !codes.is_empty() {
                    line.push_str(if *waiting > codes.len() {
                        "\n前 3 个核对码 "
                    } else {
                        "\n核对码 "
                    });
                    line.push_str(&codes.join("、"));
                }
                if *paused {
                    line.push_str("\n有暂停的环境，请在 Mac 核对");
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
    visible: Signal<bool>,
    running: Signal<bool>,
    rows: Signal<Vec<(Site, Summary)>>,
    message: Signal<String>,
    task: Stored<Option<Spawned<()>>>,
}

impl Overview {
    pub fn new(book: Signal<Book>, allowed: impl Fn() -> bool + 'static) -> Self {
        let view = Self {
            owner: Owner::current(),
            book,
            visible: signal(false),
            running: signal(false),
            rows: signal(Vec::new()),
            message: signal(String::new()),
            task: stored(None),
        };
        effect(move || {
            let visible = allowed()
                && book.with(|b| b.all().iter().filter(|s| s.verified_mode()).count() > 1);
            let interrupted = wait::interruption().is_some();
            untracked(|| {
                view.visible.set(visible);
                if !visible || interrupted {
                    view.clear();
                }
            });
        });
        view
    }

    pub fn clear(self) {
        if let Some(task) = self.task.replace(None) {
            task.cancel();
        }
        self.running.set(false);
        self.rows.set(Vec::new());
        self.message.set(String::new());
    }

    fn current(self, original: &Book) -> bool {
        self.visible.get()
            && self.running.get()
            && wait::interruption().is_none()
            && self.book.with(|b| b == original)
            && Book::load().is_ok_and(|b| &b == original)
    }

    async fn collect(self, original: Book) -> Result<()> {
        let sites = original
            .all()
            .iter()
            .filter(|s| s.verified_mode())
            .collect::<Vec<_>>();
        ensure!((2..=super::sites::LIMIT).contains(&sites.len()));
        let expires = now() + LIFETIME;
        let (mut pending, mut checked) = (0, 0);
        for (index, site) in sites.iter().copied().enumerate() {
            ensure!(self.current(&original) && now() < expires);
            self.message
                .set(format!("正在汇总 · {}/{}", index + 1, sites.len()));
            let until = (now() + PER_SITE).min(expires);
            let reply = wait::bounded(wait::read(site.clone()), until).await;
            ensure!(self.current(&original) && now() < expires);
            let summary = reply
                .filter(|_| now() < until)
                .and_then(Result::ok)
                .and_then(|inbox| summarize(&original, site, inbox, super::now()).ok())
                .unwrap_or(Summary::Unavailable);
            if let Summary::Counts { waiting, .. } = &summary {
                pending += waiting;
                checked += 1;
            }
            self.rows.update(|rows| rows.push((site.clone(), summary)));
        }
        self.message.set(if checked == 0 {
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
        });
        self.running.set(false);
        timer_until(expires).await;
        self.rows.set(Vec::new());
        self.message.set("快照已过期，请重新汇总".into());
        Ok(())
    }

    fn toggle(self) {
        if self.running.get() {
            self.clear();
            return;
        }
        if !self.visible.get() {
            return;
        }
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
                if self.collect(original).await.is_err() {
                    self.running.set(false);
                    self.rows.set(Vec::new());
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

    pub fn panel(self) -> impl IntoElement {
        when(
            move || self.visible.get(),
            move || {
                view()
                    .gap_2()
                    .child(
                        button()
                            .p_3()
                            .rounded(px(10.))
                            .bg(move || theme().secondary)
                            .on_press(move || self.toggle())
                            .child(text(move || {
                                if self.running.get() {
                                    "停止汇总"
                                } else {
                                    "汇总全部申请"
                                }
                            })),
                    )
                    .child(when(
                        move || !self.message.with(String::is_empty),
                        move || text(move || self.message.get()).font_weight(FontWeight::SEMIBOLD),
                    ))
                    .child(
                        text("只读查询已验证的连接。快照最多保留 1 分钟，点选连接后请刷新申请。")
                            .text_color(move || theme().muted_foreground),
                    )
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
            r.grants.push(next);
        }
        let expected = r
            .grants
            .iter()
            .take(3)
            .map(|e| e.scope.check_code())
            .collect::<Vec<_>>();
        let summary = check(r)?;
        assert!(!summary.label().contains("CANARY"));
        assert!(
            summary
                == Summary::Counts {
                    waiting: 4,
                    active: 1,
                    codes: expected,
                    paused: false
                }
        );
        Ok(())
    }
}
