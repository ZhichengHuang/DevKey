//! Opt-in foreground receipts. No claim, prompt, signature, bearer token or
//! withdrawal intent goes into a slot. Opening a slot is always offline.
use super::*;

const LIMIT: usize = 8;
#[derive(Clone, Default, PartialEq)]
pub(in crate::account) struct Saved([Option<Tracked>; LIMIT]);

impl Tracked {
    pub(super) fn fresh(&self, at: u64) -> bool {
        let clock = nsh_core::time::now();
        !self.query.withdraw
            && self.query.current(at)
            && at >= self.seen
            && clock >= self.opened
            && self.query.current(
                self.seen
                    .saturating_add(clock.duration_since(self.opened).as_secs()),
            )
    }
    pub(super) fn valid_for(&self, session: &Session) -> bool {
        let at = now();
        session.expires > at
            && session.id == self.owner
            && self.fresh(at)
            && session_hash(&session.origin, &session.secret)
                .and_then(|hash| session_id(&session.origin, &hash))
                .as_ref()
                == Some(&self.session)
    }
    fn title(&self) -> String {
        let kind = if self.paid {
            "计费生成"
        } else {
            "模型列表"
        };
        match &self.code {
            Some(code) => format!("{kind} · {code}"),
            None => format!("{kind} · 编号 {}", self.query.ticket),
        }
    }
}

impl Saved {
    pub(super) fn contains(&self, entry: &Tracked) -> bool {
        self.0.iter().flatten().any(|saved| saved == entry)
    }

    // Prefer an exact existing receipt. Never use a ticket alone to select
    // a saved device or copy a withdrawal intent from a previous screen.
    pub(super) fn recover(&self, entry: Tracked) -> Option<Tracked> {
        match self
            .0
            .iter()
            .flatten()
            .find(|r| r.paid == entry.paid && r.query.ticket == entry.query.ticket)
        {
            None => Some(entry),
            Some(r)
                if r.owner == entry.owner
                    && r.session == entry.session
                    && r.query == entry.query
                    && (r.code == entry.code || (entry.paid && entry.code.is_none())) =>
            {
                Some(r.clone())
            }
            _ => None,
        }
    }

    pub(in crate::account) fn empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }
    // Never shift slots underneath a button. Never silently replace an
    // earlier reply with a different scope, even for the same ticket.
    fn keep(&mut self, entry: Tracked) -> Result<(), &'static str> {
        if let Some(old) = self
            .0
            .iter()
            .flatten()
            .find(|old| old.paid == entry.paid && old.query.ticket == entry.query.ticket)
        {
            return if old == &entry {
                Ok(())
            } else {
                Err("编号与暂存回执冲突，请核对原申请。")
            };
        }
        let free = self
            .0
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or("已暂存 8 笔。请先核对当前回执，不会覆盖旧回执。")?;
        *free = Some(entry);
        Ok(())
    }
    pub(super) fn remove(&mut self, entry: &Tracked) {
        for slot in &mut self.0 {
            if slot.as_ref() == Some(entry) {
                *slot = None;
            }
        }
    }
}

impl Panel {
    pub(in crate::account) fn expire_reviews(self) {
        let at = now();
        self.declarations.expire(at);
        if self
            .saved
            .with(|saved| saved.0.iter().flatten().any(|r| !r.fresh(at)))
        {
            self.saved.update(|saved| {
                for slot in &mut saved.0 {
                    if slot.as_ref().is_some_and(|r| !r.fresh(at)) {
                        *slot = None;
                    }
                }
            });
        }
        if self
            .last_review
            .with(|r| r.as_ref().is_some_and(|r| !r.fresh(at)))
        {
            self.close_review();
            self.info.set("本机回执已过期，请在发起端核查。".into());
        }
    }

    pub(in crate::account) fn file_review(self, epoch: u64, keep: bool) {
        if self.epoch.get() != epoch || self.busy.get() || lifecycle() != Lifecycle::Active {
            return;
        }
        let Some(entry) = self.last_review.get() else {
            return;
        };
        self.confirm.set(None);
        self.expire_reviews();
        if !self
            .current
            .with(|s| s.as_ref().is_some_and(|s| entry.valid_for(s)))
        {
            return;
        }
        if keep {
            let mut next = self.saved.get();
            if let Err(note) = next.keep(entry) {
                self.info.set(note.into());
                return;
            }
            self.saved.set(next);
        } else {
            self.saved.update(|s| s.remove(&entry));
        }
        self.close_review();
        self.info.set(
            if keep {
                "已暂存回执。仅在当前账号页有效。"
            } else {
                "已移除本机回执，未改变云端批准状态。"
            }
            .into(),
        );
    }

    pub(in crate::account) fn show_saved(self) -> bool {
        !self.saved.with(Saved::empty)
            && self.unclaimed.with(Option::is_none)
            && self.last_review.with(Option::is_none)
            && self.lookup.with(Option::is_none)
            && self.grant.with(Option::is_none)
            && self.invitation.with(Option::is_none)
    }

    fn reopen(self, index: usize, entry: &Tracked) {
        if self.busy.get()
            || lifecycle() != Lifecycle::Active
            || !self.show_saved()
            || !self
                .saved
                .with(|s| s.0.get(index).and_then(Option::as_ref) == Some(entry))
            || !self
                .current
                .with(|s| s.as_ref().is_some_and(|s| entry.valid_for(s)))
        {
            return;
        }
        self.close_review();
        self.confirm.set(None);
        self.last_review.set(Some(entry.clone()));
        self.info
            .set("已打开暂存回执，尚未查询云端。请核对完整编号。".into());
    }

    pub(in crate::account) fn saved_panel(self) -> impl IntoElement {
        let mut rows = view()
            .gap_2()
            .child(text("本页暂存回执").text_size(px(17.)))
            .child(text(
                "仅在前台保留。打开后可查询或撤回，申请发出 3 分钟后失效。",
            ));
        for i in 0..LIMIT {
            rows = rows.child(when(
                move || self.saved.with(|s| s.0[i].is_some()),
                move || {
                    // Bind the displayed entry and the button to one snapshot.
                    let entry = self.saved.with(|s| s.0[i].clone());
                    let label = entry
                        .as_ref()
                        .map(|e| format!("打开回执 {} · {}", i + 1, e.title()))
                        .unwrap_or_default();
                    button()
                        .p_3()
                        .rounded(px(10.))
                        .bg(move || theme().background)
                        .disabled(move || self.busy.get() || lifecycle() != Lifecycle::Active)
                        .on_press(move || {
                            if let Some(ref entry) = entry {
                                self.reopen(i, entry);
                            }
                        })
                        .child(text(label))
                },
            ));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_slots_reject_session_owner_scope_and_time_changes() {
        let mut s = Session {
            id: "account".into(),
            origin: "https://accounts.example.org".into(),
            secret: Zeroizing::new(URL_SAFE_NO_PAD.encode([41; 32])),
            expires: now() + 600,
        };
        let at = now();
        let make = |n| Tracked {
            query: ReviewStatus {
                ticket: URL_SAFE_NO_PAD.encode([n; 32]),
                device: URL_SAFE_NO_PAD.encode([21; 32]),
                issued: at - 2,
                withdraw: false,
            },
            owner: s.id.clone(),
            session: session_id(&s.origin, &session_hash(&s.origin, &s.secret).unwrap()).unwrap(),
            seen: at,
            opened: nsh_core::time::now(),
            acknowledged: true,
            paid: false,
            code: Some("0123-4567".into()),
        };
        let mut receipts = Saved::default();
        let catalog = make(1);
        receipts.keep(catalog.clone()).unwrap();
        let mut paid = catalog.clone();
        paid.paid = true;
        let mut recovered = paid.clone();
        recovered.code = None;
        assert!(receipts.recover(recovered.clone()) == Some(recovered.clone()));
        receipts.keep(paid.clone()).unwrap();
        assert!(receipts.recover(recovered.clone()) == Some(paid));
        recovered.query.issued -= 1;
        assert!(receipts.recover(recovered).is_none());
        let mut saved = Saved::default();
        for i in 0..LIMIT {
            saved.keep(make(i as u8)).unwrap();
        }
        let old = saved.clone();
        assert!(saved.keep(make(50)).is_err());
        let first = old.0[0].clone().unwrap();
        saved.keep(first.clone()).unwrap();
        let mut collision = first.clone();
        collision.query.device = URL_SAFE_NO_PAD.encode([33; 32]);
        assert!(saved.keep(collision.clone()).is_err());
        saved.remove(&collision);
        assert!(old == saved);
        saved.remove(&first);
        saved.keep(make(50)).unwrap();
        saved.remove(&first);
        assert!(saved.0[0].is_some() && saved.0[0] != Some(first.clone()));
        assert!(first.valid_for(&s));
        assert!(!first.fresh(at - 1) && !first.fresh(first.query.issued + REVIEW));
        let mut changed = first.clone();
        changed.query.withdraw = true;
        assert!(!changed.valid_for(&s));
        changed.query.withdraw = false;
        changed.owner = "another".into();
        assert!(!changed.valid_for(&s));
        s.origin = "https://another.example.org".into();
        assert!(!first.valid_for(&s));
        s.origin = "https://accounts.example.org".into();
        s.secret = Zeroizing::new(URL_SAFE_NO_PAD.encode([42; 32]));
        assert!(!first.valid_for(&s));
        s.secret = Zeroizing::new(URL_SAFE_NO_PAD.encode([41; 32]));
        s.expires = at;
        assert!(!first.valid_for(&s));
    }
}
