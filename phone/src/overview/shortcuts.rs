//! A shortcut transfers only a request digest into the existing manual
//! lookup. No approval or transport action is available on this screen.
use super::*;
use devkey_protocol::{Scope, pairing::ReviewLink};
use nsh_core::time::Instant;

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
        if rows.len() < 3 {
            rows.push(hint);
        }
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
    fn checked(self, site: &Site, hint: &Hint, expires: Instant) -> bool {
        let Some(snapshot) = self.snapshot.get() else {
            return false;
        };
        !self.running.get()
            && expires == snapshot.expires
            && wait::interruption().is_none()
            && snapshot.reader.as_ref().map_or_else(
                || self.multiple.get(),
                |reader| self.combined.get() && reader.current(self.account),
            )
            && self.book.with(|book| *book == snapshot.original)
            && self.rows.with(|rows| {
                rows.iter().any(|(s, row)| {
                    s == site && matches!(row, Summary::Counts {codes, ..} if codes.contains(hint))
                })
            })
            && Book::load().is_ok_and(|book| book == snapshot.original)
            && snapshot.fresh(hint.deadline, now(), crate::now())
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
                    Summary::Counts { codes, .. } if s == &site => Some(codes.clone()),
                    _ => None,
                })
            });
            for hint in hints.unwrap_or_default() {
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
                            if !self.checked(&target, &hint, expires) {
                                if !self
                                    .snapshot
                                    .with(|s| s.as_ref().is_some_and(|s| s.expires == expires))
                                {
                                    return;
                                }
                                self.clear();
                                self.message
                                    .set("申请已过期或连接有变化，请重新汇总。".into());
                                return;
                            }
                            stage(target.clone(), link.clone(), &hint.code);
                        })
                        .child(text(label)),
                );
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
        assert_eq!(rows.len(), 3);
        assert!(rows[0].link.is_none());
        assert!(rows[1].link.is_some() && rows[2].link.is_some());
    }
}
