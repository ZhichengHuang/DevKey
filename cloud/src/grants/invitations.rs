//! Phone administration of a single account's catalog invitations. Only the
//! invitation public key goes to the server. Registration still requires a
//! separate device proof and grants still require their own approval.
use super::{B64, Engine, Target, enrollment::WINDOW, id, signed};
use crate::{enrollment_id, sessions};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};

pub mod history;

pub fn allowed(list: &str, owner: &str) -> bool {
    let mut found = false;
    for (n, account) in list.split(',').enumerate() {
        if n >= 32 || !id(account) {
            return false;
        }
        found |= account == owner;
    }
    found
}

fn invite_key(value: &str) -> bool {
    id(value)
        && B64
            .decode(value)
            .ok()
            .and_then(|v| VerifyingKey::from_bytes(&v.try_into().ok()?).ok())
            .is_some_and(|k| !k.is_weak())
}

/// A per-query tag commits to the distinct active device IDs. The IDs
/// themselves never leave D1 and the account Worker during this check.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceReview {
    pub active: u32,
    pub nonce: String,
    pub snapshot: String,
}

pub const MAX_REVIEW: u32 = 1024;

impl DeviceReview {
    pub fn valid(&self) -> bool {
        self.active <= MAX_REVIEW && id(&self.nonce) && id(&self.snapshot)
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn from_members(
        owner: &str,
        session: &str,
        resource: &str,
        nonce: &str,
        members: &str,
    ) -> Option<Self> {
        let ids: Vec<String> = serde_json::from_str(members).ok()?;
        if ids.len() > MAX_REVIEW as usize
            || !id(nonce)
            || ids.iter().any(|key| !id(key))
            || ids.windows(2).any(|w| w[0] >= w[1])
        {
            return None;
        }
        Some(Self {
            active: ids.len() as u32,
            nonce: nonce.to_owned(),
            snapshot: super::digest(
                "devkey.catalog.invitation.device-set.v1",
                &[owner, session, resource, nonce, members],
            ),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectDevices {
    pub review_for: String,
    pub nonce: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceSet {
    pub owner: String,
    pub session_id: String,
    pub resource: String,
    pub review: DeviceReview,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    // Legacy signed requests are still understood by upgraded servers.
    Create,
    #[serde(rename = "create_checked")]
    CreateChecked(u32),
    #[serde(rename = "create_reviewed")]
    CreateReviewed(DeviceReview),
    Cancel,
    Revoke,
    Open,
    Stop(u64),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub change: Change,
    pub owner: String,
    pub session_id: String,
    pub resource: String,
    pub invite: String,
    pub device: String,
    pub issued: u64,
    pub signature: String,
}
impl Command {
    pub fn message(&self, site: &str) -> String {
        let scoped;
        let verb = match self.change {
            Change::Create => "create",
            Change::CreateChecked(count) => {
                scoped = format!("create-after-active-count-v1-{count}");
                &scoped
            }
            Change::CreateReviewed(ref review) => {
                scoped = format!(
                    "create-after-device-set-v1-{}-{}-{}",
                    review.active, review.nonce, review.snapshot
                );
                &scoped
            }
            Change::Cancel => "cancel",
            Change::Revoke => "revoke",
            Change::Open => "open-catalog-only-300-seconds-two-issues-v1",
            Change::Stop(opened) => {
                scoped = format!("stop-catalog-only-v1-{opened}");
                &scoped
            }
        };
        format!(
            "devkey.catalog.invitation.admin.v1\n{verb}\n{site}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.owner, self.session_id, self.resource, self.invite, self.device, self.issued
        )
    }
    pub fn ready(&self, site: &str, public: &str, now: u64) -> bool {
        super::site(site)
            && enrollment_id(site, public).as_ref() == Some(&self.owner)
            && sessions::valid_id(&self.session_id)
            && invite_key(&self.invite)
            && id(&self.resource)
            && self.issued > 0
            && self.issued <= now
            && now - self.issued <= 30
            && match self.change {
                Change::CreateReviewed(ref review) => review.valid() && self.device.is_empty(),
                Change::Revoke | Change::Open => id(&self.device),
                Change::Stop(at) => {
                    id(&self.device)
                        && at > 0
                        && at <= self.issued
                        && self.issued - at < super::windows::DURATION
                }
                _ => self.device.is_empty(),
            }
    }
    pub fn valid(&self, site: &str, public: &str, session: &str, resource: &str, now: u64) -> bool {
        self.session_id == session
            && self.resource == resource
            && self.ready(site, public, now)
            && signed(site, public, &self.signature, &self.message(site))
    }
}

/// Read only the number of live invitation enrollments for one catalog target.
/// Worker and phone bind the result to the requested resource and session.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectActive {
    pub active_for: String,
    pub nonce: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveCount {
    pub owner: String,
    pub session_id: String,
    pub resource: String,
    pub nonce: String,
    pub active: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    pub lookup: String,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Pending,
    Used,
    Expired,
    Cancelled,
    Revoked,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub invite: String,
    pub issued: u64,
    pub expires: u64,
    pub state: State,
    pub device: String,
}
impl Record {
    pub fn valid(&self, now: u64) -> bool {
        invite_key(&self.invite)
            && self.issued > 0
            && self.issued <= now
            && self.issued.checked_add(WINDOW) == Some(self.expires)
            && match self.state {
                State::Used | State::Revoked => id(&self.device),
                State::Pending => self.device.is_empty() && self.expires > now,
                State::Expired => self.device.is_empty() && self.expires <= now,
                State::Cancelled => self.device.is_empty(),
            }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overview {
    pub owner: String,
    pub session_id: String,
    pub target: Target,
    pub current: Option<Record>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};

    #[test]
    fn one_invalid_inviter_disables_the_whole_list() {
        let a = B64.encode([1; 32]);
        let b = B64.encode([2; 32]);
        assert!(allowed(&format!("{a},{b}"), &b));
        assert!(allowed(&vec![a.as_str(); 32].join(","), &a));
        for bad in [
            "".into(),
            b.clone(),
            format!("{a}, {b}"),
            format!("{a},"),
            format!("{a},*"),
            vec![a.as_str(); 33].join(","),
        ] {
            assert!(!allowed(&bad, &a));
        }
    }
    #[test]
    fn device_set_is_ordered_bounded_and_scoped_to_one_review() {
        let nonce = B64.encode([1; 32]);
        let id_a = B64.encode([2; 32]);
        let id_b = B64.encode([3; 32]);
        let array = |ids: &[&str]| serde_json::to_string(ids).unwrap();
        let bind = |text: &str| DeviceReview::from_members("a", "s", "r", &nonce, text);
        let a = array(&[&id_a]);
        let b = array(&[&id_b]);
        let review = bind(&a).unwrap();
        assert!(review.valid() && review.active == 1);
        assert_eq!(bind("[]").unwrap().active, 0);
        assert_ne!(review.snapshot, bind(&b).unwrap().snapshot);
        let next = B64.encode([4; 32]);
        for (owner, session, resource, salt) in [
            ("b", "s", "r", &nonce),
            ("a", "t", "r", &nonce),
            ("a", "s", "z", &nonce),
            ("a", "s", "r", &next),
        ] {
            assert_ne!(
                review.snapshot,
                DeviceReview::from_members(owner, session, resource, salt, &a)
                    .unwrap()
                    .snapshot
            );
        }
        for invalid in [
            "null",
            "[1]",
            r#"["bad"]"#,
            &array(&[&id_a, &id_a]),
            &array(&[&id_b, &id_a]),
        ] {
            assert!(bind(invalid).is_none());
        }
        let mut ids = (0..=MAX_REVIEW)
            .map(|n| super::super::digest("test", &[&n.to_string()]))
            .collect::<Vec<_>>();
        ids.sort();
        assert!(bind(&serde_json::to_string(&ids).unwrap()).is_none());
        ids.pop();
        assert_eq!(
            bind(&serde_json::to_string(&ids).unwrap()).unwrap().active,
            MAX_REVIEW
        );
    }

    #[test]
    fn invitation_signature_covers_device_session_scope_and_deadline() {
        let site = "https://accounts.example.org";
        let key = SigningKey::from_slice(&[2; 32]).unwrap();
        let public = STANDARD.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        let session = B64.encode([3; 16]);
        let resource = B64.encode([4; 32]);
        let mut c = Command {
            change: Change::Revoke,
            owner: enrollment_id(site, &public).unwrap(),
            session_id: session.clone(),
            resource: resource.clone(),
            invite: B64.encode(
                ed25519_dalek::SigningKey::from_bytes(&[5; 32])
                    .verifying_key()
                    .as_bytes(),
            ),
            device: B64.encode([6; 32]),
            issued: 1000,
            signature: String::new(),
        };
        let sig: Signature = key.sign(c.message(site).as_bytes());
        c.signature = STANDARD.encode(sig.to_der());
        let valid = |c: &Command, at| c.valid(site, &public, &session, &resource, at);
        assert!(valid(&c, 1030));
        assert!(!valid(&c, 1031) && !valid(&c, 999));
        assert!(!c.valid(site, &public, &B64.encode([7; 16]), &resource, 1000));
        assert!(!c.valid(site, &public, &session, &B64.encode([8; 32]), 1000));
        assert!(!c.valid(
            "https://other.example.org",
            &public,
            &session,
            &resource,
            1000
        ));
        c.device = B64.encode([9; 32]);
        assert!(!valid(&c, 1000));
        c.change = Change::Cancel;
        assert!(!c.ready(site, &public, 1000));
        c.device.clear();
        assert!(c.ready(site, &public, 1000) && !valid(&c, 1000));
        c.change = Change::CreateChecked(2);
        let sig: Signature = key.sign(c.message(site).as_bytes());
        c.signature = STANDARD.encode(sig.to_der());
        assert!(valid(&c, 1000));
        c.change = Change::Create;
        assert!(!valid(&c, 1000));
        c.change = Change::CreateChecked(1);
        assert!(!valid(&c, 1000));
        let review =
            DeviceReview::from_members(&c.owner, &session, &resource, &B64.encode([8; 32]), "[]")
                .unwrap();
        c.change = Change::CreateReviewed(review.clone());
        let sig: Signature = key.sign(c.message(site).as_bytes());
        c.signature = STANDARD.encode(sig.to_der());
        assert!(valid(&c, 1000));
        for change in [
            Change::Create,
            Change::CreateChecked(0),
            Change::CreateReviewed(DeviceReview {
                active: 1,
                ..review.clone()
            }),
            Change::CreateReviewed(DeviceReview {
                nonce: B64.encode([7; 32]),
                ..review.clone()
            }),
            Change::CreateReviewed(DeviceReview {
                snapshot: B64.encode([7; 32]),
                ..review.clone()
            }),
        ] {
            c.change = change;
            assert!(!valid(&c, 1000));
        }
        c.change = Change::CreateReviewed(review);
        c.invite = B64.encode([0; 32]);
        assert!(!c.ready(site, &public, 1000));
    }
}
