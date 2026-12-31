//! Read-only owner decision history. Prefixes are display hints, not locators.
use super::{id, summary::Queue};
use serde::{Deserialize, Serialize};

pub const SIZE: usize = 8;
pub const MAX_AGE: u64 = 7 * 86400;
const MAX_SEQ: u64 = (1 << 53) - 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub history_nonce: String,
    // Zero starts at the newest record. Later requests use the last seen sequence.
    pub before: u64,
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
        id(&self.history_nonce) && self.before <= MAX_SEQ
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Approved,
    Denied,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub seq: u64,
    pub recorded: u64,
    pub ticket_prefix: String,
    pub device_prefix: String,
    pub decision: Decision,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub owner: String,
    pub session_id: String,
    pub queue: Queue,
    pub history_nonce: String,
    pub before: u64,
    pub observed: u64,
    pub more: bool,
    pub entries: Vec<Entry>,
}

impl Page {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 2048 || bytes.first() != Some(&b'{') {
            return None;
        }
        let p: Self = serde_json::from_slice(bytes).ok()?;
        let shape: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        shape["entries"]
            .as_array()?
            .iter()
            .all(|v| v.is_object())
            .then_some(p)
    }

    pub fn matches(
        &self,
        query: &Query,
        queue: Queue,
        owner: &str,
        session: &str,
        now: u64,
    ) -> bool {
        let prefix = |s: &str| {
            s.len() == 12
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        };
        let mut upper = if query.before == 0 {
            MAX_SEQ + 1
        } else {
            query.before
        };
        query.valid()
            && self.owner == owner
            && id(owner)
            && self.session_id == session
            && crate::sessions::valid_id(session)
            && self.queue == queue
            && self.history_nonce == query.history_nonce
            && self.before == query.before
            && self.observed.abs_diff(now) <= 90
            && self.entries.len() <= SIZE
            && (!self.more
                || (self.entries.len() == SIZE && self.entries.last().is_some_and(|e| e.seq > 1)))
            && self.entries.iter().all(|e| {
                let ok = e.seq > 0
                    && e.seq < upper
                    && e.recorded > 0
                    && e.recorded <= self.observed
                    && self.observed - e.recorded < MAX_AGE
                    && prefix(&e.ticket_prefix)
                    && prefix(&e.device_prefix);
                upper = e.seq;
                ok
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn history_pages_bind_origin_session_queue_nonce_and_order() {
        let owner = "A".repeat(43);
        let session = "A".repeat(22);
        let now = 1_800_000_000u64;
        let query = json!({"history_nonce": owner, "before": 9});
        let q = Query::parse(query.to_string().as_bytes()).unwrap();
        for invalid in [
            json!([owner, 9]),
            json!({"history_nonce":owner,"before":MAX_SEQ+1}),
            json!({"history_nonce":owner,"before":9,"owner":owner}),
            json!({"history_nonce":"short","before":0}),
        ] {
            assert!(Query::parse(invalid.to_string().as_bytes()).is_none());
        }
        let entry = |seq| json!({"seq":seq,"recorded":now,"ticket_prefix":"abcdefgh1234","device_prefix":"abcd-56789_X","decision":"approved"});
        let page = json!({"owner":owner,"session_id":session,"queue":"catalog","history_nonce":owner,
            "before":9,"observed":now,"more":false,"entries":[entry(8),entry(7)]});
        let valid = |p: &Value| {
            Page::parse(p.to_string().as_bytes())
                .is_some_and(|p| p.matches(&q, Queue::Catalog, &owner, &session, now))
        };
        assert!(valid(&page));
        for (path, value) in [
            ("/owner", json!("B".repeat(42) + "A")),
            ("/session_id", json!("B".repeat(21) + "A")),
            ("/queue", json!("paid")),
            ("/history_nonce", json!("C".repeat(42) + "A")),
            ("/before", json!(0)),
            ("/observed", json!(now + 91)),
            ("/more", json!(true)),
            ("/entries/0/seq", json!(9)),
            ("/entries/1/seq", json!(8)),
            ("/entries/1/seq", json!(0)),
            ("/entries/0/recorded", json!(now - MAX_AGE)),
            ("/entries/0/recorded", json!(now + 1)),
            ("/entries/0/device_prefix", json!("abcd!56789_X")),
            ("/entries/0/ticket_prefix", json!(owner)),
            ("/entries/1/decision", json!("collected")),
            (
                "/entries/0",
                json!([8, now, "abcdefgh1234", "abcd-56789_X", "approved"]),
            ),
        ] {
            let mut bad = page.clone();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(!valid(&bad), "{path}");
        }
        let mut bad = page.clone();
        bad["entries"][0]["prompt"] = json!("private");
        assert!(!valid(&bad));
        let mut padded = page.to_string();
        padded.push_str(&" ".repeat(2049));
        assert!(Page::parse(padded.as_bytes()).is_none());
    }
}
