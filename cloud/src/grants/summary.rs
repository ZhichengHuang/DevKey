//! Foreground queue counts and separately requested metadata. No prompts or decisions.
use super::id;
use serde::{Deserialize, Serialize};

pub const LIMIT: u32 = 100;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Queue {
    Catalog,
    Paid,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CountRequest {
    pub count_nonce: String,
}
impl CountRequest {
    pub fn parse(body: &[u8]) -> Option<Self> {
        if body.first() != Some(&b'{') {
            return None;
        }
        let value: Self = serde_json::from_slice(body).ok()?;
        id(&value.count_nonce).then_some(value)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub owner: String,
    pub session_id: String,
    pub queue: Queue,
    pub count_nonce: String,
    pub waiting: u32,
}
impl Snapshot {
    pub fn matches(
        &self,
        owner: &str,
        session: &str,
        queue: Queue,
        request: &CountRequest,
    ) -> bool {
        self.owner == owner
            && self.session_id == session
            && self.queue == queue
            && self.count_nonce == request.count_nonce
            && id(&self.count_nonce)
            && self.waiting <= LIMIT
    }
}

// An explicit second tap requests metadata. Never add generation details
// or approval material to this response. Keep it within the phone's 2 KiB.
pub const PAGE_SIZE: usize = 8;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListRequest {
    pub list_nonce: String,
    #[serde(default, skip_serializing_if = "Position::legacy")]
    pub position: Position,
}
impl ListRequest {
    pub fn parse(body: &[u8]) -> Option<Self> {
        if body.first() != Some(&b'{') {
            return None;
        }
        let value: Self = serde_json::from_slice(body).ok()?;
        (id(&value.list_nonce) && value.position.valid()).then_some(value)
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub ticket: String,
    pub device: String,
    pub issued: u64,
}
impl Entry {
    pub fn current(&self, at: u64) -> bool {
        id(&self.ticket)
            && id(&self.device)
            && self.issued > 0
            && self.issued < 9007199254740991
            && self.issued <= at
            && at - self.issued < super::REVIEW
    }
    pub fn matches(&self, claim: &super::Claim) -> bool {
        self.ticket == claim.ticket && self.device == claim.device && self.issued == claim.issued
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub owner: String,
    pub session_id: String,
    pub queue: Queue,
    pub list_nonce: String,
    pub entries: Vec<Entry>,
}
impl Page {
    pub fn valid(&self, at: u64) -> bool {
        id(&self.owner)
            && crate::sessions::valid_id(&self.session_id)
            && id(&self.list_nonce)
            && (1..=PAGE_SIZE).contains(&self.entries.len())
            && self.entries.iter().enumerate().all(|(i, entry)| {
                entry.current(at)
                    && self.entries[..i].iter().all(|prior| {
                        prior.ticket != entry.ticket
                            && prior.device != entry.device
                            && (prior.issued, &prior.device) < (entry.issued, &entry.device)
                    })
            })
    }
}

/// Strict ordering by issue time and device within a single owner.
/// The boundary need no longer exist. It has no effect on authorization.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "direction", rename_all = "snake_case", deny_unknown_fields)]
pub enum Position {
    #[default]
    #[serde(skip)]
    Legacy,
    First {},
    After {
        issued: u64,
        device: String,
    },
    Before {
        issued: u64,
        device: String,
    },
}
impl Position {
    pub fn legacy(&self) -> bool {
        matches!(self, Self::Legacy)
    }
    pub fn valid(&self) -> bool {
        match self {
            Self::Legacy | Self::First {} => true,
            Self::After { issued, device } | Self::Before { issued, device } => {
                *issued > 0 && *issued < 9007199254740991 && id(device)
            }
        }
    }
    pub fn allows(&self, e: &Entry) -> bool {
        let key = (e.issued, &e.device);
        match self {
            Self::Legacy | Self::First {} => true,
            Self::After { issued, device } => key > (*issued, device),
            Self::Before { issued, device } => key < (*issued, device),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    pub page: Page,
    pub position: Position,
    // At least one further row in the requested direction at query time.
    pub more: bool,
}
impl Window {
    pub fn matches(
        &self,
        query: &ListRequest,
        owner: &str,
        label: &str,
        queue: Queue,
        at: u64,
    ) -> bool {
        let p = &self.page;
        !query.position.legacy()
            && query.position.valid()
            && self.position == query.position
            && p.valid(at)
            && p.owner == owner
            && p.session_id == label
            && p.queue == queue
            && p.list_nonce == query.list_nonce
            && (!self.more || p.entries.len() == PAGE_SIZE)
            && p.entries.iter().all(|e| query.position.allows(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_require_a_single_nonce_and_an_exact_reply() {
        let nonce = "A".repeat(43);
        let request = json!({"count_nonce":nonce}).to_string();
        let read = CountRequest::parse(request.as_bytes()).unwrap();
        for wrong in [
            json!([nonce]).to_string(),
            json!({"count_nonce":nonce,"ticket":nonce}).to_string(),
            json!({"count_nonce":nonce,"owner":"other"}).to_string(),
            json!({"count_nonce":format!("{nonce}=")}).to_string(),
            format!(r#"{{"count_nonce":"{nonce}","count_nonce":"{nonce}"}}"#),
            "{}".into(),
        ] {
            assert!(CountRequest::parse(wrong.as_bytes()).is_none());
        }

        let mut reply = json!({"owner":"a","session_id":"s","queue":"paid","count_nonce":nonce,"waiting":LIMIT});
        let valid = |value| {
            serde_json::from_value::<Snapshot>(value)
                .is_ok_and(|snapshot| snapshot.matches("a", "s", Queue::Paid, &read))
        };
        assert!(valid(reply.clone()));
        for invalid in [json!(-1), json!(LIMIT + 1), json!("0"), json!(null)] {
            reply["waiting"] = invalid;
            assert!(!valid(reply.clone()));
        }
        reply["waiting"] = json!(0);
        assert!(valid(reply.clone()));
        reply["details"] = json!("extra");
        assert!(!valid(reply));
    }

    #[test]
    fn page_is_bounded_ordered_and_unambiguous() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let id = |b: u8| B64.encode([b; 32]);
        let query = ListRequest {
            list_nonce: id(0),
            position: Position::Legacy,
        };
        assert!(ListRequest::parse(&serde_json::to_vec(&query).unwrap()).is_some());
        for bad in [
            json!([id(0)]),
            json!({"list_nonce":id(0),"ticket":id(1)}),
            json!({"list_nonce":id(0),"count_nonce":id(1)}),
            json!({"list_nonce":""}),
        ] {
            assert!(ListRequest::parse(&serde_json::to_vec(&bad).unwrap()).is_none());
        }
        let at = 1800000000;
        let mut page = Page {
            owner: id(11),
            session_id: B64.encode([5; 16]),
            list_nonce: query.list_nonce,
            queue: Queue::Catalog,
            entries: (0..PAGE_SIZE as u8)
                .map(|i| Entry {
                    ticket: id(i),
                    device: id(i + 10),
                    issued: at - 10 + u64::from(i),
                })
                .collect(),
        };
        assert!(page.valid(at));
        assert!(serde_json::to_vec(&page).unwrap().len() <= 2048);
        assert!(!page.valid(at + super::super::REVIEW - 10));
        assert!(!page.valid(at - 4));
        page.entries.push(Entry {
            ticket: id(23),
            device: id(29),
            issued: at,
        });
        assert!(!page.valid(at));
        page.entries.pop();
        page.entries.swap(0, 1);
        assert!(!page.valid(at));
        page.entries.swap(0, 1);
        page.entries[0].device = page.entries[1].device.clone();
        assert!(!page.valid(at));
        page.entries.clear();
        assert!(!page.valid(at));
    }

    #[test]
    fn paged_reads_bind_direction_and_preserve_legacy_first_page() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let id = |b: u8| B64.encode([b; 32]);
        let at = 1800000000;
        let owner = id(30);
        let label = B64.encode([42; 16]);
        let legacy = json!({"list_nonce":id(9)});
        let old = ListRequest::parse(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(old.position.legacy());
        assert_eq!(serde_json::to_value(&old).unwrap(), legacy);
        for position in [
            json!({"direction":"legacy"}),
            json!(null),
            json!({"direction":"first","device":id(3)}),
            json!({"direction":"before","issued":9007199254740991u64,"device":id(3)}),
            json!({"direction":"after","issued":1,"device":""}),
        ] {
            let query = json!({"list_nonce":id(9),"position":position});
            assert!(ListRequest::parse(&serde_json::to_vec(&query).unwrap()).is_none());
        }
        let query = ListRequest {
            list_nonce: id(9),
            position: Position::After {
                issued: at - 8,
                device: id(0),
            },
        };
        let mut reply = Window {
            page: Page {
                owner: owner.clone(),
                session_id: label.clone(),
                list_nonce: id(9),
                queue: Queue::Catalog,
                entries: (1..=PAGE_SIZE as u8)
                    .map(|i| Entry {
                        ticket: id(i + 10),
                        device: id(i),
                        issued: at - 8 + u64::from(i),
                    })
                    .collect(),
            },
            position: query.position.clone(),
            more: true,
        };
        let matches =
            |w: &Window, q: &ListRequest| w.matches(q, &owner, &label, Queue::Catalog, at);
        assert!(matches(&reply, &query));
        assert!(serde_json::to_vec(&reply).unwrap().len() <= 2048);
        assert!(!matches(&reply, &old));
        reply.page.entries[0].issued = at - 8;
        assert!(matches(&reply, &query)); // same second, strictly greater device
        reply.page.entries[0].device = id(0);
        assert!(!matches(&reply, &query));
        let before = ListRequest {
            list_nonce: id(9),
            position: Position::Before {
                issued: at,
                device: id(8),
            },
        };
        reply.position = before.position.clone();
        assert!(!matches(&reply, &before));
        reply.page.entries.pop();
        assert!(!matches(&reply, &before)); // cannot signal more on a short page
        reply.more = false;
        assert!(matches(&reply, &before));
        assert!(!matches(&reply, &query));
    }
}
