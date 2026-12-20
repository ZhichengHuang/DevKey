//! Foreground discovery of uncollected receipts by the deciding session.
//! No generation, grant token, pickup secret, decision or withdrawal in this protocol.
use super::{
    Claim, LIFETIME, REVIEW, ReviewStatus, Target, id,
    summary::{Position, Queue},
};
use serde::{Deserialize, Serialize};

pub const SIZE: usize = 6;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub unclaimed_nonce: String,
    pub position: Position,
}

impl Query {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.first() != Some(&b'{') {
            return None;
        }
        let q: Self = serde_json::from_slice(bytes).ok()?;
        q.valid().then_some(q)
    }
    fn valid(&self) -> bool {
        id(&self.unclaimed_nonce)
            && matches!(self.position, Position::First {} | Position::After { .. })
            && self.position.valid()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub ticket: String,
    pub device: String,
    pub issued: u64,
    pub approved_until: u64,
}

impl Entry {
    pub fn status(&self) -> ReviewStatus {
        ReviewStatus {
            ticket: self.ticket.clone(),
            device: self.device.clone(),
            issued: self.issued,
            withdraw: false,
        }
    }
}

// Preserve the original catalog wire format. Paid pages must explicitly
// identify their queue. The approved prompt and original target are gone.
fn catalog() -> Queue {
    Queue::Catalog
}
fn is_catalog(q: &Queue) -> bool {
    *q == Queue::Catalog
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub owner: String,
    pub session_id: String,
    #[serde(default = "catalog", skip_serializing_if = "is_catalog")]
    pub queue: Queue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    pub unclaimed_nonce: String,
    pub position: Position,
    pub entries: Vec<Entry>,
    pub more: bool,
}

impl Page {
    pub fn claim(&self, index: usize) -> Option<Claim> {
        if self.queue != Queue::Catalog {
            return None;
        }
        let entry = self.entries.get(index)?;
        Some(Claim {
            owner: self.owner.clone(),
            target: self.target.clone()?,
            generation: None,
            ticket: entry.ticket.clone(),
            device: entry.device.clone(),
            issued: entry.issued,
        })
    }

    pub fn next(&self) -> Option<Position> {
        let e = self.entries.last().filter(|_| self.more)?;
        Some(Position::After {
            issued: e.issued,
            device: e.device.clone(),
        })
    }

    pub fn matches(
        &self,
        query: &Query,
        queue: Queue,
        origin: &str,
        owner: &str,
        session: &str,
        at: u64,
    ) -> bool {
        query.valid()
            && query.unclaimed_nonce == self.unclaimed_nonce
            && self.position == query.position
            && self.owner == owner
            && id(owner)
            && self.session_id == session
            && crate::sessions::valid_id(session)
            && self.queue == queue
            && match (&self.target, queue) {
                (Some(t), Queue::Catalog) => t.valid(origin),
                (None, Queue::Paid) => super::site(origin),
                _ => false,
            }
            && self.entries.len() <= SIZE
            && (!self.more || self.entries.len() == SIZE)
            && self.entries.iter().enumerate().all(|(i, e)| {
                e.status().current(at)
                    && e.approved_until > at
                    && e.approved_until - at <= LIFETIME
                    && e.approved_until <= e.issued + REVIEW
                    && match &query.position {
                        Position::After { issued, device } => {
                            (e.issued, &e.device) > (*issued, device)
                        }
                        _ => true,
                    }
                    && self.entries[..i].iter().all(|prior| {
                        prior.ticket != e.ticket
                            && prior.device != e.device
                            && (prior.issued, &prior.device) < (e.issued, &e.device)
                    })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

    #[test]
    fn unclaimed_page_bound_and_replay_checks() {
        let origin = "https://accounts.example.org";
        let owner = B64.encode([1; 32]);
        let session = B64.encode([2; 16]);
        let key = ed25519_dalek::SigningKey::from_bytes(&[8; 32]);
        let target = Target {
            gateway: [
                "a".repeat(63),
                "b".repeat(63),
                "c".repeat(63),
                "d".repeat(8),
            ]
            .join("."),
            provider: "openrouter".into(),
            environment: "a".repeat(48),
            issuer: B64.encode(key.verifying_key().to_bytes()),
        };
        let at = 8_000_000_000_000_000;
        let query = Query {
            unclaimed_nonce: B64.encode([3; 32]),
            position: Position::After {
                issued: at - 2,
                device: B64.encode([4; 32]),
            },
        };
        let mut page = Page {
            queue: Queue::Catalog,
            target: Some(target),
            owner: owner.clone(),
            session_id: session.clone(),
            position: query.position.clone(),
            unclaimed_nonce: query.unclaimed_nonce.clone(),
            entries: (0..SIZE as u8)
                .map(|n| Entry {
                    ticket: B64.encode([n; 32]),
                    device: B64.encode([n; 32]),
                    issued: at - 1,
                    approved_until: at + 60,
                })
                .collect(),
            more: true,
        };
        let valid = |p: &Page| p.matches(&query, Queue::Catalog, origin, &owner, &session, at);
        assert!(valid(&page));
        let mut paid = page.clone();
        paid.queue = Queue::Paid;
        let paid_valid = |p: &Page| p.matches(&query, Queue::Paid, origin, &owner, &session, at);
        assert!(!paid_valid(&page) && !paid_valid(&paid));
        paid.target = None;
        assert!(paid_valid(&paid) && !valid(&paid) && paid.claim(0).is_none());
        let bytes = serde_json::to_vec(&paid).unwrap();
        assert!(bytes.len() <= 2048);
        let mut value = serde_json::to_value(&paid).unwrap();
        assert_eq!(value["queue"], "paid");
        assert!(value.get("target").is_none());
        value.as_object_mut().unwrap().remove("queue");
        let ambiguous: Page = serde_json::from_value(value).unwrap();
        assert!(!paid_valid(&ambiguous) && !valid(&ambiguous));
        assert!(serde_json::to_vec(&page).unwrap().len() <= 2048);
        assert!(!page.matches(&query, Queue::Catalog, origin, &owner, &session, at + 60));
        let next = Query {
            unclaimed_nonce: query.unclaimed_nonce.clone(),
            position: page.next().unwrap(),
        };
        assert!(!page.matches(&next, Queue::Catalog, origin, &owner, &session, at));
        page.entries.swap(2, 3);
        assert!(!valid(&page));
        page.entries.clear();
        assert!(!valid(&page));
        page.more = false;
        assert!(valid(&page));
        page.unclaimed_nonce = B64.encode([5; 32]);
        assert!(!valid(&page));
    }
}
