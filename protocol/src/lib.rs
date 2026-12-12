use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub mac: String,
    pub id: String,
    pub session: String,
    pub uid: u32,
    pub project: String,
    pub operation: String,
    pub resource: String,
    pub reason: String,
    pub deadline: u64,
}
impl Scope {
    // Only ASCII labels, decimal integers, base64 and random UUIDs. No JSON reserialization.
    pub fn message(&self, decision: &str) -> String {
        format!(
            "devkey.mac.v1\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            decision,
            self.mac,
            self.id,
            self.session,
            self.uid,
            self.project,
            self.operation,
            self.resource,
            B64.encode(&self.reason),
            self.deadline
        )
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Phone {
    pub action: String,
    pub id: String,
    pub signature: String,
}
