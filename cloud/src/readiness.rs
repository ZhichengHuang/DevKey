//! Proof of control for a read-only registration check. Never issue a session
//! or consume an approval in response to this domain.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub public_key: String,
    pub timestamp: u64,
    pub readiness_nonce: String,
    pub signature: String,
}

impl Query {
    pub fn message(&self, origin: &str) -> String {
        format!(
            "devkey.registration.check.v1\n{origin}\n{}\n{}\n{}",
            self.public_key, self.readiness_nonce, self.timestamp
        )
    }

    pub fn account_id(&self, origin: &str, now: u64) -> Option<String> {
        if !sessions::valid_id(&self.readiness_nonce) {
            return None;
        }
        verified_id(
            origin,
            &self.public_key,
            &self.signature,
            self.timestamp,
            now,
            &self.message(origin),
        )
    }
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields, tag = "state")]
pub enum State {
    Registered {},
    Disabled {},
    Closed {},
    Open {},
    Missing {},
    Future {},
    Expired {},
    Approved { expires: u64 },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub account_id: String,
    pub readiness_nonce: String,
    pub observed: u64,
    pub registration: State,
}

impl Snapshot {
    pub fn matches(&self, owner: &str, query: &Query, now: u64) -> bool {
        self.account_id == owner
            && self.readiness_nonce == query.readiness_nonce
            && self.observed.abs_diff(now) <= 90
            && self.observed.abs_diff(query.timestamp) <= 90
            && match self.registration {
                State::Approved { expires } => {
                    (1..=86400).contains(&expires.saturating_sub(self.observed))
                }
                _ => true,
            }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Deserialize)]
pub(crate) struct Row {
    pub observed: u64,
    disabled: Option<u8>,
    approved_at: Option<u64>,
    expires: Option<u64>,
}

#[cfg(any(test, target_arch = "wasm32"))]
impl Row {
    pub fn state(&self, policy: &str) -> Option<State> {
        match self.disabled {
            Some(0) => return Some(State::Registered {}),
            Some(1) => return Some(State::Disabled {}),
            Some(_) => return None,
            None => (),
        }
        Some(match policy {
            "open" => State::Open {},
            "approved" => match (self.approved_at, self.expires) {
                (None, None) => State::Missing {},
                (Some(start), Some(end)) if (1..=86400).contains(&end.saturating_sub(start)) => {
                    if start > self.observed {
                        State::Future {}
                    } else if self.observed >= end {
                        State::Expired {}
                    } else {
                        State::Approved { expires: end }
                    }
                }
                _ => return None,
            },
            _ => State::Closed {},
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{SigningKey, signature::Signer};

    #[test]
    fn check_cannot_register_login_or_switch_site() {
        let origin = "https://alpha.example";
        let key = SigningKey::from_slice(&[1; 32]).unwrap();
        let mut query = Query {
            public_key: STANDARD.encode(key.verifying_key().to_encoded_point(false).as_bytes()),
            timestamp: 200,
            readiness_nonce: URL_SAFE_NO_PAD.encode([3; 16]),
            signature: String::new(),
        };
        let sig: Signature = key.sign(query.message(origin).as_bytes());
        query.signature = STANDARD.encode(sig.to_der());
        let owner = query.account_id(origin, 200).unwrap();
        assert_eq!(query.account_id("https://beta.example", 200), None);
        assert_eq!(query.account_id(origin, 291), None);
        let raw = serde_json::to_vec(&query).unwrap();
        assert!(serde_json::from_slice::<Registration>(&raw).is_err());
        assert!(serde_json::from_slice::<Login>(&raw).is_err());
        let reg = Registration {
            public_key: query.public_key.clone(),
            timestamp: 200,
            signature: query.signature.clone(),
        };
        assert_eq!(reg.account_id(origin, 200), None);
        let login = Login {
            public_key: reg.public_key,
            timestamp: 200,
            enroll: true,
            session_hash: URL_SAFE_NO_PAD.encode([1; 32]),
            signature: reg.signature,
        };
        assert_eq!(login.account_id(origin, 200), None);
        let mut reply = Snapshot {
            account_id: owner.clone(),
            readiness_nonce: query.readiness_nonce.clone(),
            observed: 200,
            registration: State::Approved { expires: 201 },
        };
        assert!(reply.matches(&owner, &query, 200));
        assert!(!reply.matches("other", &query, 200));
        assert!(!reply.matches(&owner, &query, 291));
        for expires in [200, 86601] {
            reply.registration = State::Approved { expires };
            assert!(!reply.matches(&owner, &query, 200));
        }
        query.readiness_nonce = URL_SAFE_NO_PAD.encode([4; 16]);
        assert!(!reply.matches(&owner, &query, 200));
        assert_eq!(query.account_id(origin, 200), None);
    }

    #[test]
    fn only_active_windows_apply_to_unregistered_users_under_approved_policy() {
        let mut row = Row {
            observed: 100,
            disabled: None,
            approved_at: Some(101),
            expires: Some(102),
        };
        assert_eq!(row.state("approved"), Some(State::Future {}));
        row.observed = 101;
        assert_eq!(
            row.state("approved"),
            Some(State::Approved { expires: 102 })
        );
        row.observed = 102;
        assert_eq!(row.state("approved"), Some(State::Expired {}));
        row.expires = None;
        assert_eq!(row.state("approved"), None);
        row.approved_at = None;
        assert_eq!(row.state("approved"), Some(State::Missing {}));
        assert_eq!(row.state("open"), Some(State::Open {}));
        assert_eq!(row.state("other"), Some(State::Closed {}));
        row.disabled = Some(1);
        assert_eq!(row.state("open"), Some(State::Disabled {}));
        row.disabled = Some(0);
        assert_eq!(row.state("closed"), Some(State::Registered {}));
    }
}
