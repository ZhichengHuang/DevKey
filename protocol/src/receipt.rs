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

// Separate read signature and response shape preserve the original receipt
// protocol, including its strict unknown-field rejection on older phones.
pub const NETWORK_QUERY: &str = "network-receipt";

pub fn network_message(mac: &str, query_id: &str) -> String {
    format!("devkey.network-receipt.v1\n{mac}\n{query_id}")
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Recovery {
    NoRecord,
    Pending,
    Restored,
    RestoredWithoutLog,
    NeedsRecovery,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Progress {
    // Number of the last attempted activation, not a count of successes.
    pub attempt: u8,
    pub recovery: Recovery,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkConfirmation {
    pub decision: Confirmation,
    pub preview: bool,
    pub progress: Progress,
}

// Separate from network and legacy receipts. Only a summary of completed
// reservations is returned, never a service label, step identifier or log.
pub const RESTART_QUERY: &str = "restart-receipt";
pub const MAX_RESTART_USES: u8 = 10;

pub fn restart_message(mac: &str, query_id: &str) -> String {
    format!("devkey.restart-receipt.v1\n{mac}\n{query_id}")
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestartProgress {
    pub attempts: u8,
    pub succeeded: u8,
    pub audit_missing: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestartConfirmation {
    pub decision: Confirmation,
    pub preview: bool,
    pub progress: RestartProgress,
}

// An explicit read of the original network target. Ordinary receipts, batch
// reads and tracking never request this observation.
pub const BASELINE_QUERY: &str = "network-baseline";

pub fn baseline_message(mac: &str, query_id: &str) -> String {
    format!("devkey.network-baseline.v1\n{mac}\n{query_id}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Baseline {
    NotChecked,
    Ready,
    AlreadyActive,
    Unknown,
    Busy,
    Cooldown,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BaselineConfirmation {
    pub receipt: NetworkConfirmation,
    pub baseline: Baseline,
}

pub fn restored(state: &str, progress: Progress, stopped: bool, recovery_required: bool) -> bool {
    matches!(state, "finished" | "expired" | "revoked" | "spent")
        && (1..=crate::MAX_NETWORK_ROUNDS).contains(&progress.attempt)
        && progress.recovery == Recovery::Restored
        && !stopped
        && !recovery_required
}

impl NetworkConfirmation {
    pub fn can_recheck(&self) -> bool {
        let d = &self.decision;
        matches!(d.action.as_str(), "once" | crate::NETWORK_ROUNDS | "revoke")
            && restored(&d.state, self.progress, d.stopped, d.recovery_required)
    }
}
