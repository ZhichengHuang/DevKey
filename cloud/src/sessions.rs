//! Public session labels are independent of authentication material. They
//! only select a row after the Worker verifies a live session of its owner.
use super::*;

pub const OTHER_LIMIT: usize = 6;

pub fn session_id(origin: &str, hash: &str) -> Option<String> {
    let commitment = URL_SAFE_NO_PAD.decode(hash).ok()?;
    if commitment.len() != 32 {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"devkey.session.label.v1\0");
    h.update(origin);
    h.update([0]);
    h.update(commitment);
    Some(URL_SAFE_NO_PAD.encode(&h.finalize()[..16]))
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 22
        && URL_SAFE_NO_PAD
            .decode(id)
            .is_ok_and(|bytes| bytes.len() == 16)
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub session_id: String,
    pub issued: u64,
    pub expires: u64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Inventory {
    pub account_id: String,
    pub active_sessions: u64,
    pub current: Entry,
    pub others: Vec<Entry>,
}

// A continuation carries public labels, never a session hash or token.
// It selects a live page only after authenticating the current session.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub current: String,
    pub after: String,
    pub offset: u32,
    pub total: u32,
}
impl Cursor {
    pub fn valid(&self) -> bool {
        self.offset > 0
            && self.offset.is_multiple_of(OTHER_LIMIT as u32)
            && self.total.saturating_sub(self.offset) > 1
            && valid_id(&self.current)
            && valid_id(&self.after)
            && self.current[..8] != self.after[..8]
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Older {
    pub cursor: Cursor,
    pub inventory: Inventory,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeOlder {
    pub session_id: String,
    pub cursor: Cursor,
}

/// An older target could be absent from the first page even before
/// revocation. A fresh first page alone cannot acknowledge the selection.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Removed {
    pub removed: RevokeOlder,
    pub inventory: Inventory,
}

impl Inventory {
    /// The phone checks the exact local account, session, receipt and lifetime.
    pub fn valid_for(&self, account: &str, current: &str, expires: u64, now: u64) -> bool {
        self.valid_page(account, current, expires, now, None)
    }

    pub fn valid_page(
        &self,
        account: &str,
        current: &str,
        expires: u64,
        now: u64,
        cursor: Option<&Cursor>,
    ) -> bool {
        let mut seen = std::collections::BTreeSet::new();
        let offset = if let Some(c) = cursor {
            if !c.valid() || c.current != current || u64::from(c.total) != self.active_sessions {
                return false;
            }
            seen.insert(&c.after[..8]);
            u64::from(c.offset)
        } else {
            0
        };
        self.account_id == account
            && self.current.session_id == current
            && self.current.expires == expires
            && self.active_sessions > 0
            && self.others.len() as u64
                == (self.active_sessions - 1 - offset).min(OTHER_LIMIT as u64)
            && self
                .others
                .windows(2)
                .all(|rows| rows[0].issued >= rows[1].issued)
            && std::iter::once(&self.current).chain(&self.others).all(|s| {
                valid_id(&s.session_id)
                    // A collision in the visible phone label would be ambiguous.
                    && seen.insert(&s.session_id[..8])
                    && s.issued <= now.saturating_add(90)
                    && s.expires > now
                    && s.expires > s.issued
                    && s.expires - s.issued <= SESSION_SECONDS
            })
    }

    pub fn next_cursor(&self, prior: Option<&Cursor>) -> Option<Cursor> {
        if self.others.len() != OTHER_LIMIT {
            return None;
        }
        let next = Cursor {
            current: self.current.session_id.clone(),
            after: self.others.last()?.session_id.clone(),
            offset: prior
                .map_or(0, |c| c.offset)
                .checked_add(OTHER_LIMIT as u32)?,
            total: self.active_sessions.try_into().ok()?,
        };
        next.valid().then_some(next)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revoke {
    pub session_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_pages_require_boundaries_counts_and_a_distinct_visible_label() {
        let row = |n| Entry {
            session_id: URL_SAFE_NO_PAD.encode([n; 16]),
            issued: 100,
            expires: 1000,
        };
        let mut result = Inventory {
            account_id: "owner".into(),
            active_sessions: 14,
            current: row(0),
            others: (1..=6).map(row).collect(),
        };
        let id = result.current.session_id.clone();
        let valid =
            |page: &Inventory, c: &Cursor| page.valid_page("owner", &id, 1000, 101, Some(c));
        let first = result.next_cursor(None).unwrap();
        assert_eq!(first.offset, 6);
        assert!(!valid(&result, &first));
        result.others = (7..=12).map(row).collect();
        assert!(valid(&result, &first));
        for (offset, total) in [(0, 14), (7, 14), (6, 7), (u32::MAX, u32::MAX), (6, 15)] {
            let mut bad = first.clone();
            bad.offset = offset;
            bad.total = total;
            assert!(!valid(&result, &bad));
        }
        let mut wrong = first.clone();
        wrong.current = row(20).session_id;
        assert!(!valid(&result, &wrong));
        let mut conflict = [6; 16];
        conflict[15] = 0;
        result.others[0].session_id = URL_SAFE_NO_PAD.encode(conflict);
        assert!(!valid(&result, &first));
        result.others[0] = row(7);
        result.others[2].issued += 1;
        assert!(!valid(&result, &first));
        result.others[2] = row(9);
        let last = result.next_cursor(Some(&first)).unwrap();
        assert_eq!(last.offset, 12);
        result.others = vec![row(13)];
        assert!(valid(&result, &last));
        assert!(result.next_cursor(Some(&last)).is_none());
        assert!(!valid(&result, &first));
        assert!(!result.valid_for("owner", &id, 1000, 101));
        result.others.clear();
        assert!(!valid(&result, &last));
    }
    #[test]
    fn labels_depend_on_origin_and_cannot_authenticate() {
        let origin = "https://test.example";
        let hash = session_hash(origin, &URL_SAFE_NO_PAD.encode([1; 32])).unwrap();
        let id = session_id(origin, &hash).unwrap();
        assert!(valid_id(&id));
        assert!(session_hash(origin, &id).is_none());
        assert!(!valid_id(&hash));
        assert_ne!(id, session_id("https://other.example", &hash).unwrap());
        assert!(session_id(origin, &id).is_none());
    }
    #[test]
    fn inventory_checks_identity_lifetimes_counts_and_distinct_sessions() {
        let row = |n| Entry {
            session_id: URL_SAFE_NO_PAD.encode([n; 16]),
            issued: 100,
            expires: 1000,
        };
        let id = row(0).session_id;
        let mut list = Inventory {
            account_id: "owner".into(),
            active_sessions: 9,
            current: row(0),
            others: (1..=6).map(row).collect(),
        };
        let valid = |list: &Inventory| list.valid_for("owner", &id, 1000, 101);
        assert!(valid(&list));
        assert!(!list.valid_for("other", &id, 1000, 101));
        assert!(!list.valid_for("owner", &row(1).session_id, 1000, 101));
        assert!(!list.valid_for("owner", &id, 1001, 101));
        assert!(!list.valid_for("owner", &id, 1000, 1000));
        list.others.push(row(7));
        assert!(!valid(&list));
        list.others.pop();
        list.active_sessions = 5;
        assert!(!valid(&list));
        list.active_sessions = 7;
        list.others[1] = row(0);
        assert!(!valid(&list));
        list.others[1] = row(1);
        assert!(!valid(&list));
        let mut collision = [1; 16];
        collision[15] = 2;
        list.others[1].session_id = URL_SAFE_NO_PAD.encode(collision);
        assert!(!valid(&list));
        list.others[1] = row(7);
        list.others[1].expires = 1001;
        assert!(!valid(&list));
    }
}
