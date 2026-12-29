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

/// A separate signed form for an interactive client acting on a particular
/// snapshot. Neither removing nor changing the preconditions yields a valid
/// ordinary window request. Older servers reject the extra fields.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundRequest {
    pub claim: super::Claim,
    pub public_key: String,
    pub signature: String,
    pub opened: u64,
    pub uses: u8,
}

impl BoundRequest {
    pub fn message(&self, origin: &str) -> String {
        format!(
            "devkey.catalog.environment.snapshot.read.v1\n{}\n{}\n{}",
            self.opened,
            self.uses,
            self.claim.message(origin)
        )
    }

    pub fn valid(&self, origin: &str, now: u64) -> bool {
        let c = &self.claim;
        self.opened > 0
            && self.opened <= c.issued
            && self.uses < MAX_USES
            && c.generation.is_none()
            && c.valid(origin, now)
            && now - self.opened < DURATION
            && now - c.issued < 15
            && device(origin, &self.public_key).as_ref() == Some(&c.device)
            && signed(
                origin,
                &self.public_key,
                &self.signature,
                &self.message(origin),
            )
    }
}

/// This device proof authorizes only a snapshot, never a grant or a
/// window change. The resource and device already bind the site.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub owner: String,
    pub device: String,
    pub public_key: String,
    pub resource: String,
    pub issued: u64,
    pub nonce: String,
    pub signature: String,
}

impl Query {
    pub fn message(&self) -> String {
        format!(
            "devkey.catalog.window.status.v1\n{}\n{}\n{}\n{}\n{}",
            self.owner, self.device, self.resource, self.issued, self.nonce
        )
    }
    pub fn binding(&self) -> String {
        super::digest("devkey.catalog.window.snapshot.v1", &[&self.message()])
    }
    pub fn valid(&self, site: &str, resource: &str, now: u64) -> bool {
        self.resource == resource
            && super::id(resource)
            && super::id(&self.owner)
            && super::id(&self.nonce)
            && self.issued > 0
            && self.issued.abs_diff(now) <= 15
            && device(site, &self.public_key).as_ref() == Some(&self.device)
            && crate::enrollment_id(site, &self.public_key).as_ref() != Some(&self.owner)
            && signed(site, &self.public_key, &self.signature, &self.message())
    }
}

/// An inactive window always omits its previous opening time and budget.
/// A device's shared catalog cooldown is independent of its window.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub binding: String,
    pub at: u64,
    pub opened: u64,
    pub uses: u8,
    pub busy_until: u64,
}

impl Snapshot {
    pub fn matches(&self, query: &Query, now: u64) -> bool {
        self.binding == query.binding()
            && self.at > 0
            && self.at < 9007199254740991
            && self.at.abs_diff(now) <= 15
            && self.at.abs_diff(query.issued) <= 15
            && (self.busy_until == 0
                || (self.busy_until > self.at && self.busy_until - self.at <= super::REVIEW))
            && (if self.opened == 0 {
                self.uses == 0
            } else {
                self.opened <= self.at && self.at - self.opened < DURATION && self.uses <= MAX_USES
            })
    }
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
        let mut fixed = BoundRequest {
            claim: r.claim.clone(),
            public_key: r.public_key.clone(),
            signature: r.signature.clone(),
            opened: 820,
            uses: 1,
        };
        assert!(!fixed.valid(SITE, 1001));
        fixed.signature = sign(&fixed.message(SITE));
        assert!(fixed.valid(SITE, 1014) && !fixed.valid(SITE, 1015));
        assert!(!fixed.valid(SITE, 999));
        assert!(serde_json::from_value::<Request>(serde_json::to_value(&fixed).unwrap()).is_err());
        r.signature = fixed.signature.clone();
        assert!(!valid(SITE, &r, 1001) && !r.valid(SITE, 1001));
        fixed.uses = 0;
        assert!(!fixed.valid(SITE, 1001));
        fixed.uses = 1;
        fixed.opened += 1;
        assert!(!fixed.valid(SITE, 1001));
        fixed.opened = 701;
        fixed.signature = sign(&fixed.message(SITE));
        assert!(!fixed.valid(SITE, 1001));
        fixed.opened = 820;
        fixed.uses = MAX_USES;
        fixed.signature = sign(&fixed.message(SITE));
        assert!(!fixed.valid(SITE, 1001));
        r.signature = sign(&message(SITE, &r.claim));
        r.claim.target.environment = "production".into();
        assert!(!valid(SITE, &r, 1001));
        r.claim.generation = Some(crate::grants::Generation {
            details: None,
            model: "example-text".into(),
            text: "test".into(),
            max_tokens: 4,
        });
        r.signature = sign(&message(SITE, &r.claim));
        assert!(!valid(SITE, &r, 1001));
    }

    #[test]
    fn snapshot_is_bound_to_a_recent_device_query_and_valid_window() {
        let key = SigningKey::from_slice(&[14; 32]).unwrap();
        let public_key = STANDARD.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        let resource = B64.encode([3; 32]);
        let mut q = Query {
            owner: B64.encode([1; 32]),
            device: device(SITE, &public_key).unwrap(),
            public_key,
            resource: resource.clone(),
            issued: 1000,
            nonce: B64.encode([2; 32]),
            signature: String::new(),
        };
        let sig: Signature = key.sign(q.message().as_bytes());
        q.signature = STANDARD.encode(sig.to_der());
        for time in [985, 1000, 1015] {
            assert!(q.valid(SITE, &resource, time));
        }
        for time in [984, 1016] {
            assert!(!q.valid(SITE, &resource, time));
        }
        assert!(!q.valid("https://another.example.org", &resource, 1000));
        assert!(!q.valid(SITE, &q.owner, 1000));
        let mut view = Snapshot {
            binding: q.binding(),
            at: 1000,
            opened: 701,
            uses: 2,
            busy_until: 1180,
        };
        assert!(view.matches(&q, 1015));
        assert!(!view.matches(&q, 1016));
        for (opened, uses, busy_until) in [
            (700, 1, 0),
            (1001, 0, 0),
            (0, 1, 0),
            (900, 3, 0),
            (900, 1, 1000),
            (900, 1, 1181),
        ] {
            let bad = Snapshot {
                binding: q.binding(),
                at: 1000,
                opened,
                uses,
                busy_until,
            };
            assert!(!bad.matches(&q, 1000));
        }
        view.opened = 0;
        view.uses = 0;
        assert!(view.matches(&q, 1000));
        q.nonce = B64.encode([4; 32]);
        assert!(!view.matches(&q, 1000));
        assert!(!q.valid(SITE, &resource, 1000));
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
