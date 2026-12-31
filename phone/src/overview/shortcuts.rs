//! A shortcut transfers only a request digest into the existing manual
//! lookup. No approval or transport action is available on this screen.
use super::*;
use devkey_protocol::{Scope, pairing::ReviewLink};
use nsh_core::time::Instant;

pub(super) const PAGE: usize = 3;

#[derive(Clone, PartialEq)]
pub(super) struct Hint {
    pub(super) code: String,
    link: Option<ReviewLink>,
    deadline: u64,
}

impl Hint {
    pub(super) fn new(scope: &Scope, preview: bool) -> Self {
        Self {
            code: scope.check_code(),
            link: Some(ReviewLink::new(scope, preview)),
            deadline: scope.deadline,
        }
    }

    pub(super) fn record(rows: &mut Vec<Self>, scope: &Scope, preview: bool) {
        let mut hint = Self::new(scope, preview);
        // Short codes are only display labels. Even a collision beyond the
        // first three must suppress ambiguous shortcuts for this Mac.
        for prior in rows.iter_mut().filter(|h| h.code == hint.code) {
            prior.link = None;
            hint.link = None;
        }
        // Book::check_reply bounds the entire inbox at 32 entries.
        rows.push(hint);
    }

    pub(super) fn visible(rows: &[Self], offset: usize) -> &[Self] {
        let rest = rows.get(offset..).unwrap_or_default();
        &rest[..rest.len().min(PAGE)]
    }

    pub(super) fn order(rows: &mut [Self]) {
        rows.sort_by(|a, b| {
            a.deadline
                .cmp(&b.deadline)
                .then_with(|| a.code.cmp(&b.code))
        });
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Snapshot {
    pub(super) original: Book,
    pub(super) reader: Option<account::Reader>,
    pub(super) started: Instant,
    pub(super) wall: u64,
    pub(super) expires: Instant,
}

impl Snapshot {
    fn fresh(&self, deadline: u64, time: Instant, wall: u64) -> bool {
        time >= self.started
            && time < self.expires
            && wall >= self.wall
            && wall < deadline
            && self
                .wall
                .saturating_add(time.duration_since(self.started).as_secs())
                < deadline
    }
}

impl Overview {
    // Reject stale controls even if the user has since paged the same Mac.
    // Pairing changes invalidate all rows, not just the active page.
    fn checked(self, site: &Site, offset: usize, hint: Option<&Hint>, expires: Instant) -> bool {
        let Some(snapshot) = self.snapshot.get() else {
            return false;
        };
        if self.running.get()
            || expires != snapshot.expires
            || !self.rows.with(|rows| {
                rows.iter().any(|(target, row)| {
                    let Summary::Counts {
                        codes,
                        offset: start,
                        ..
                    } = row
                    else {
                        return false;
                    };
                    target == site
                        && *start == offset
                        && hint.is_none_or(|h| Hint::visible(codes, offset).contains(h))
                })
            })
        {
            return false;
        }
        let valid = wait::interruption().is_none()
            && snapshot.reader.as_ref().map_or_else(
                || self.multiple.get(),
                |reader| self.combined.get() && reader.current(self.account.active()),
            )
            && self.book.with(|book| *book == snapshot.original)
            && Book::load().is_ok_and(|book| book == snapshot.original)
            && snapshot.fresh(hint.map_or(u64::MAX, |h| h.deadline), now(), crate::now());
        if !valid {
            self.clear();
            self.message
                .set("申请已过期或连接有变化，请重新汇总。".into());
        }
        valid
    }

    fn turn(self, site: &Site, offset: usize, expires: Instant, forward: bool) {
        if !self.checked(site, offset, None, expires) {
            return;
        }
        self.rows.update(|rows| {
            let Some((
                _,
                Summary::Counts {
                    codes,
                    offset: start,
                    ..
                },
            )) = rows.iter_mut().find(|(s, _)| s == site)
            else {
                return;
            };
            let next = if forward {
                offset.checked_add(PAGE)
            } else {
                offset.checked_sub(PAGE)
            };
            if let Some(next) = next.filter(|&v| v < codes.len()) {
                *start = next;
            }
        });
    }

    pub(crate) fn shortcuts(
        self,
        index: usize,
        stage: impl Fn(Site, ReviewLink, &str) + Copy + 'static,
    ) -> impl IntoElement {
        dynamic(move || {
            let mut panel = view().gap_2();
            let Some(expires) = self.snapshot.with(|s| s.as_ref().map(|s| s.expires)) else {
                return panel;
            };
            let Some(site) = self.book.with(|b| b.all().get(index).cloned()) else {
                return panel;
            };
            let hints = self.rows.with(|rows| {
                rows.iter().find_map(|(s, summary)| match summary {
                    Summary::Counts { codes, offset, .. } if s == &site => {
                        Some((*offset, codes.len(), Hint::visible(codes, *offset).to_vec()))
                    }
                    _ => None,
                })
            });
            let Some((offset, total, hints)) = hints else {
                return panel;
            };
            if hints.iter().any(|h| h.link.is_none()) {
                panel = panel.child(
                    text("有重复核对码。请点选此 Mac，刷新后按完整编号核对。")
                        .text_color(move || theme().muted_foreground),
                );
            }
            for hint in hints {
                let Some(link) = hint.link.clone() else {
                    continue;
                };
                let target = site.clone();
                let label = format!("定位 · {}", hint.code);
                panel = panel.child(
                    button()
                        .p_2()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .on_press(move || {
                            if self.checked(&target, offset, Some(&hint), expires) {
                                stage(target.clone(), link.clone(), &hint.code);
                            }
                        })
                        .child(text(label)),
                );
            }
            if total > PAGE {
                let mut actions = view().flex_row().gap_2();
                for (forward, label, available) in [
                    (false, "上一组核对码", offset > 0),
                    (true, "下一组核对码", offset + PAGE < total),
                ] {
                    if available {
                        let target = site.clone();
                        actions = actions.child(
                            button()
                                .p_2()
                                .rounded(px(10.))
                                .bg(move || theme().secondary)
                                .on_press(move || self.turn(&target, offset, expires, forward))
                                .child(text(label)),
                        );
                    }
                }
                panel = panel.child(actions);
            }
            panel
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_deadline_uses_both_clocks_and_original_snapshot_limit() {
        let started = Instant::now();
        let at = |seconds| started + Duration::from_secs(seconds);
        let sample = Snapshot {
            original: Book::default(),
            reader: None,
            started,
            wall: 100,
            expires: at(60),
        };
        assert!(sample.fresh(130, at(29), 129));
        assert!(!sample.fresh(130, at(30), 101));
        assert!(!sample.fresh(130, at(1), 130));
        assert!(!sample.fresh(130, at(1), 99));
        assert!(!sample.fresh(210, at(60), 105));
    }

    #[test]
    fn shortcut_pages_prioritize_expiry_and_ignore_stale_offsets() {
        let entries = [(103, "C"), (102, "D"), (102, "A"), (100, "B")];
        let mut rows = entries.map(|(deadline, code)| Hint {
            deadline,
            code: code.into(),
            link: None,
        });
        Hint::order(&mut rows);
        assert_eq!(
            Hint::visible(&rows, 0)
                .iter()
                .map(|r| r.code.as_str())
                .collect::<Vec<_>>(),
            ["B", "A", "D"]
        );
        assert_eq!(Hint::visible(&rows, PAGE)[0].code, "C");
        assert!(Hint::visible(&rows, 2 * PAGE).is_empty());
        assert!(Hint::visible(&rows, usize::MAX).is_empty());
    }

    #[test]
    fn shortcut_never_uses_an_ambiguous_label_even_beyond_the_visible_three() {
        let mut rows = Vec::new();
        let mut scope = Scope {
            mac: "first".into(),
            id: "1".into(),
            session: "demo".into(),
            uid: 501,
            project: "Demo".into(),
            operation: "service.restart".into(),
            resource: "preview".into(),
            reason: "test".into(),
            details: None,
            deadline: 120,
        };
        for i in 1..=3 {
            scope.id = i.to_string();
            Hint::record(&mut rows, &scope, true);
        }
        assert!(rows.iter().all(|r| r.link.is_some()));
        scope.id = "4".into();
        rows[0].code = scope.check_code();
        Hint::record(&mut rows, &scope, true);
        assert_eq!(rows.len(), 4);
        assert!(rows[0].link.is_none() && rows[3].link.is_none());
        assert!(rows[1].link.is_some() && rows[2].link.is_some());
    }
}
