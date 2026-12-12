//! A lookup key identifies one signed decision, not a scope or its short
//! display hint. A lookup requires a separate, fresh reader signature.
use crate::Phone;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const QUERY: &str = "receipt";

pub fn digest(packet: &Phone) -> String {
    let mut hash = Sha256::new();
    hash.update(b"devkey.decision.v1\0");
    for item in [&packet.id, &packet.action, &packet.signature] {
        hash.update((item.len() as u64).to_be_bytes());
        hash.update(item.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

pub fn message(mac: &str, query_id: &str) -> String {
    format!("devkey.receipt.v1\n{mac}\n{query_id}")
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Confirmation {
    pub mac: String,
    pub id: String,
    pub digest: String,
    pub action: String,
    pub state: String,
    pub stopped: bool,
    pub recovery_required: bool,
    pub pause_saved: Option<bool>,
}
