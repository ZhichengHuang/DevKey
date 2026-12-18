//! Separate opt-in proof for a catalog-only environment window. Normal
//! catalog and generation requests cannot use this authority.
use super::{Request, device, signed};
use serde::{Deserialize, Serialize};

pub const DURATION: u64 = 300;
pub const MAX_USES: u8 = 2;
pub const SCHEMA: &str = "CREATE TABLE catalog_windows(
    owner TEXT NOT NULL,
    device TEXT NOT NULL,
    resource TEXT NOT NULL,
    invite TEXT NOT NULL,
    approval_session TEXT NOT NULL,
    opened INTEGER NOT NULL CHECK(opened>0),
    closed INTEGER NOT NULL DEFAULT 0 CHECK(closed=0 OR closed>=opened),
    uses INTEGER NOT NULL DEFAULT 0 CHECK(uses BETWEEN 0 AND 2),
    ticket TEXT,
    marker TEXT,
    PRIMARY KEY(owner,device,resource),
    FOREIGN KEY(owner,device) REFERENCES devices(owner,device) ON DELETE CASCADE
);";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspect {
    pub window_for: String,
    pub device: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub owner: String,
    pub session_id: String,
    pub resource: String,
    pub invite: String,
    pub device: String,
    pub opened: u64,
    pub uses: u8,
}
impl Info {
    pub fn valid_at(&self, now: u64) -> bool {
        if self.opened == 0 {
            return self.uses == 0;
        }
        self.uses <= MAX_USES && self.opened <= now && now - self.opened < DURATION
    }
}
pub fn message(origin: &str, c: &super::Claim) -> String {
    format!("devkey.catalog.environment.read.v1\n{}", c.message(origin))
}
pub fn valid(origin: &str, r: &Request, now: u64) -> bool {
    let c = &r.claim;
    c.generation.is_none()
        && c.valid(origin, now)
        && now - c.issued <= 30
        && device(origin, &r.public_key).as_ref() == Some(&c.device)
        && signed(origin, &r.public_key, &r.signature, &message(origin, c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grants::{Claim, Target};
    use base64::{
        Engine,
        engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
    };
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};
    const SITE: &str = "https://accounts.example.org";

    #[test]
    fn normal_approval_and_window_proofs_are_not_interchangeable() {
        let key = SigningKey::from_slice(&[14; 32]).unwrap();
        let public_key = STANDARD.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        let issuer = ed25519_dalek::SigningKey::from_bytes(&[19; 32]);
        let mut r = Request {
            claim: Claim {
                owner: B64.encode([1; 32]),
                device: device(SITE, &public_key).unwrap(),
                ticket: B64.encode([2; 32]),
                issued: 1000,
                generation: None,
                target: Target {
                    gateway: "catalog.example.org".into(),
                    environment: "stage".into(),
                    provider: "openai".into(),
                    issuer: B64.encode(issuer.verifying_key().as_bytes()),
                },
            },
            public_key,
            signature: String::new(),
        };
        let sign = |s: &str| {
            let sig: Signature = key.sign(s.as_bytes());
            STANDARD.encode(sig.to_der())
        };
        r.signature = sign(&r.claim.message(SITE));
        assert!(r.valid(SITE, 1001) && !valid(SITE, &r, 1001));
        r.signature = sign(&message(SITE, &r.claim));
        assert!(!r.valid(SITE, 1001) && valid(SITE, &r, 1030));
        assert!(!valid(SITE, &r, 1031) && !valid(SITE, &r, 999));
        r.claim.target.environment = "production".into();
        assert!(!valid(SITE, &r, 1001));
        r.claim.generation = Some(crate::grants::Generation {
            model: "example-text".into(),
            text: "test".into(),
            max_tokens: 4,
        });
        r.signature = sign(&message(SITE, &r.claim));
        assert!(!valid(SITE, &r, 1001));
    }

    #[test]
    fn signed_window_times_and_quota_are_bounded() {
        let mut info = Info {
            owner: String::new(),
            session_id: String::new(),
            resource: String::new(),
            invite: String::new(),
            device: String::new(),
            opened: 1000,
            uses: 2,
        };
        assert!(info.valid_at(1299));
        assert!(!info.valid_at(1300) && !info.valid_at(999));
        info.uses = 3;
        assert!(!info.valid_at(1000));
        info.opened = 0;
        assert!(!info.valid_at(1000));
        info.uses = 0;
        assert!(info.valid_at(1000));
    }
}
