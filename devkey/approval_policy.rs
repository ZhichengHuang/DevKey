//! Keep authority decisions and the desktop's read-only plan validation in sync.
use devkey_protocol::{
    LEASE_SECONDS, MAX_NETWORK_ROUNDS, NETWORK_ROUNDS, catalog as models, receipt::MAX_RESTART_USES,
};
use serde::Serialize;
use serde_json::{Value, json};
pub const DECISION_SECONDS: u64 = 120;

// Use the same limits when explaining a possible approval to Codex and
// when consuming a signed decision. Only the phone chooses an option.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ApprovalOption {
    pub(super) action: &'static str,
    pub(super) max_uses: u8,
    pub(super) valid_seconds: u64,
}

pub(super) fn approval_options(operation: &str) -> &'static [ApprovalOption] {
    const ONCE: ApprovalOption = ApprovalOption {
        action: "once",
        max_uses: 1,
        valid_seconds: 60,
    };
    match operation {
        "service.restart" => &[
            ONCE,
            ApprovalOption {
                action: "session",
                max_uses: MAX_RESTART_USES,
                valid_seconds: 1800,
            },
        ],
        "network.dns" | "network.socks" | "network.http" | "network.https" | "network.vpn" => &[
            ONCE,
            ApprovalOption {
                action: NETWORK_ROUNDS,
                max_uses: MAX_NETWORK_ROUNDS,
                valid_seconds: LEASE_SECONDS,
            },
        ],
        models::ASC_OPERATION => &[ApprovalOption {
            action: models::ASC_ACTION,
            max_uses: 1,
            valid_seconds: models::SECONDS,
        }],
        models::OPERATION => &[ApprovalOption {
            action: models::ACTION,
            max_uses: 1,
            valid_seconds: models::SECONDS,
        }],
        _ => &[],
    }
}

/// Shared description of an already registered operation. No authority or grant.
pub fn operation_policy(operation: &str, resource: &str, preview: bool) -> Value {
    let mut policy = json!({"options":approval_options(operation)});
    let effect = match operation {
        models::ASC_OPERATION => {
            // Also pin the complete target in Manager::codex_binding.
            policy["resource"] = json!(resource);
            policy["deadlineFromRequestSeconds"] = json!(models::SECONDS);
            "phoneAppIdentity"
        }
        models::OPERATION if models::cloud(resource).is_some() => {
            policy["deadlineFromRequestSeconds"] = json!(models::SECONDS);
            "phoneGatewayRead"
        }
        models::OPERATION => "externalHttpsRead",
        "service.restart" => {
            if preview {
                "simulation"
            } else {
                "serviceRestart"
            }
        }
        _ => {
            policy["restoreAfterSeconds"] = json!(LEASE_SECONDS);
            policy["roundsShareDeadline"] = json!(true);
            policy["restoreTool"] = json!("mac_restore_network");
            if preview {
                "simulation"
            } else {
                "networkChange"
            }
        }
    };
    policy["effect"] = json!(effect);
    policy
}
