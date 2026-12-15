//! Single-use, route-bound authorization to register a catalog client.
//! The invite signing seed never crosses the Worker boundary.
use super::{B64, Engine, device, digest, id, signed};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

pub const WINDOW: u64 = 600;

pub fn binding(owner: &str, resource: &str, invite: &str) -> String {
    digest("devkey.invitation.v1", &[owner, resource, invite])
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Join,
    Check,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub action: Action,
    pub owner: String,
    pub device: String,
    pub public_key: String,
    pub resource: String,
    pub issued: u64,
    pub nonce: String,
    pub invite: String,
    pub authorization: String,
    pub signature: String,
}

impl Proof {
    pub fn message(&self) -> String {
        let action = match self.action {
            Action::Join => "join",
            Action::Check => "check",
        };
        // The resource and device digests both include the account origin.
        format!(
            "devkey.catalog.enrollment.v1\n{action}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.owner, self.resource, self.device, self.issued, self.nonce, self.invite
        )
    }
    pub fn valid(&self, site: &str, resource: &str, now: u64) -> bool {
        if self.resource != resource
            || !id(resource)
            || !id(&self.owner)
            || !id(&self.nonce)
            || self.issued == 0
            || self.issued > now
            || now - self.issued > 30
            || device(site, &self.public_key).as_ref() != Some(&self.device)
            || crate::enrollment_id(site, &self.public_key).as_ref() == Some(&self.owner)
        {
            return false;
        }
        let message = self.message();
        match self.action {
            Action::Join => {
                let Ok(bytes) = B64.decode(&self.invite) else {
                    return false;
                };
                let Ok(bytes) = <[u8; 32]>::try_from(bytes) else {
                    return false;
                };
                let Ok(key) = VerifyingKey::from_bytes(&bytes) else {
                    return false;
                };
                let Ok(sig) = B64.decode(&self.authorization) else {
                    return false;
                };
                let Ok(sig) = Signature::from_slice(&sig) else {
                    return false;
                };
                if key.is_weak() || key.verify_strict(message.as_bytes(), &sig).is_err() {
                    return false;
                }
            }
            Action::Check if !self.invite.is_empty() || !self.authorization.is_empty() => {
                return false;
            }
            Action::Check => {}
        }
        signed(site, &self.public_key, &self.signature, &message)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    pub device: String,
    pub nonce: String,
    pub state: String,
}
