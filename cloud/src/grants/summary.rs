//! Foreground queue counts only. No device, ticket, prompt or decision.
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
}
