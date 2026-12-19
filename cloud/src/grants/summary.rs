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
