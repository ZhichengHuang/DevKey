//! Local navigation only. A list is never passed to the signer.
use super::{Review, fingerprint, now, wrap};
use anyhow::{Result, ensure};
use devkey_protocol::deployment::inbox;
use nsh_base::{button, theme};
use nsh_core::prelude::*;

#[derive(Clone, PartialEq)]
pub(super) struct List(Vec<Review>);

impl List {
    pub fn load(text: &str) -> Result<Self> {
        let seen = now();
        let opened = nsh_core::time::now();
        let items = inbox::parse(text, seen)?;
        let key = fingerprint(false)?.1;
        let mut rows = Vec::new();
        for (request, stage) in items {
            ensure!(request.rule.reviewer == key, "different reviewer");
            rows.push(Review {
                request,
                stage,
                seen,
                opened,
            });
        }
        Ok(Self(rows))
    }

    pub fn left(&self) -> u64 {
        let at = now();
        self.0.iter().map(|v| v.remaining(at)).min().unwrap_or(0)
    }

    pub fn current(&self) -> bool {
        self.left() > 0
            && fingerprint(false)
                .is_ok_and(|(_, key)| self.0.iter().all(|r| r.request.rule.reviewer == key))
    }

    pub fn panel(
        &self,
        remaining: Signal<u64>,
        select: impl Fn(Review) + Copy + 'static,
    ) -> impl IntoElement {
        let sites = self
            .0
            .iter()
            .map(|v| &v.request.rule.host)
            .collect::<std::collections::HashSet<_>>()
            .len();
        let stages = self.0.iter().filter(|v| v.stage.is_some()).count();
        let mut body = view()
            .gap_2()
            .child(
                text(format!(
                    "离线待审 · {sites} 个站点 · {} 条申请",
                    self.0.len()
                ))
                .font_weight(FontWeight::SEMIBOLD),
            )
            .child(text(format!(
                "仅导出 ZIP {} 条 · 上传候选版本 {stages} 条",
                self.0.len() - stages
            )))
            .child(text(move || {
                format!(
                    "清单最早到期还剩 {} 分 {} 秒",
                    remaining.get() / 60,
                    remaining.get() % 60
                )
            }))
            .child(
                text("来源和当前状态需另行核实。选择一条查看完整内容，签名后清空清单。")
                    .text_color(move || theme().muted_foreground),
            );
        for review in &self.0 {
            let r = &review.request;
            let kind = if review.stage.is_some() {
                "上传候选版本"
            } else {
                "仅导出 ZIP"
            };
            let label = format!(
                "{kind} · {}\n{}\n运行 {} · 第 {} 次\n{}",
                wrap(&r.rule.worker),
                wrap(&r.rule.host),
                r.run,
                r.attempt,
                wrap(&r.id)
            );
            let expected = review.clone();
            body = body.child(
                button()
                    .p_3()
                    .rounded(px(10.))
                    .bg(move || theme().secondary)
                    .on_press(move || select(expected.clone()))
                    .child(text(label)),
            );
        }
        body
    }
}
