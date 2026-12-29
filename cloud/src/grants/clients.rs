//! Account-wide registration management, independent of invitation history.
//! The catalog resource pins the site configuration, not the scope of revocation.
use super::{id, signed, site};
use crate::{enrollment_id, sessions};
use serde::{Deserialize, Serialize};

pub const PAGE: usize = 4;

#[derive(Deserialize, Serialize)]
#[serde(tag = "client_action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    List { after: String, nonce: String },
    Inspect { device: String, nonce: String },
    Revoke(Revocation),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Revocation {
    pub owner: String,
    pub session_id: String,
    pub resource: String,
    pub device: String,
    pub nonce: String,
    pub issued: u64,
    pub signature: String,
}

impl Request {
    pub fn parse(body: &[u8]) -> Option<Self> {
        // Serde also accepts positional structs. Only accept a named operation.
        if body.first() != Some(&b'{') {
            return None;
        }
        serde_json::from_slice(body).ok()
    }
}

impl Revocation {
    pub fn message(&self, origin: &str) -> String {
        format!(
            "devkey.cloud.client.revoke-all-routes.v1\n{origin}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.owner, self.session_id, self.resource, self.device, self.nonce, self.issued
        )
    }
    pub fn ready(&self, origin: &str, public: &str, now: u64) -> bool {
        site(origin)
            && enrollment_id(origin, public).as_ref() == Some(&self.owner)
            && sessions::valid_id(&self.session_id)
            && id(&self.resource)
            && id(&self.device)
            && id(&self.nonce)
            && self.issued > 0
            && self.issued <= now
            && now - self.issued <= 30
    }
    pub fn valid(&self, origin: &str, public: &str, now: u64) -> bool {
        self.ready(origin, public, now)
            && signed(origin, public, &self.signature, &self.message(origin))
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub device: String,
    pub revoked: bool,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    List,
    Inspect,
    Revoked,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub owner: String,
    pub session_id: String,
    pub resource: String,
    pub nonce: String,
    pub kind: Kind,
    pub after: String,
    pub clients: Vec<Client>,
    pub more: bool,
}

impl Reply {
    pub fn matches(&self, request: &Request, owner: &str, session: &str) -> bool {
        if self.owner != owner
            || self.session_id != session
            || !id(owner)
            || !sessions::valid_id(session)
            || !id(&self.resource)
            || !id(&self.nonce)
            || self.clients.iter().any(|r| !id(&r.device))
        {
            return false;
        }
        match request {
            Request::List { after, nonce } => {
                self.kind == Kind::List
                    && self.nonce == *nonce
                    && self.after == *after
                    && self.clients.len() <= PAGE
                    && (!self.more || self.clients.len() == PAGE)
                    && (after.is_empty() || (id(after) && !self.clients.is_empty()))
                    && self.clients.iter().all(|c| c.device > *after)
                    && self.clients.windows(2).all(|w| w[0].device < w[1].device)
            }
            Request::Inspect { device, nonce } => {
                self.kind == Kind::Inspect
                    && self.nonce == *nonce
                    && self.after.is_empty()
                    && !self.more
                    && self.clients.len() == 1
                    && self.clients[0].device == *device
            }
            Request::Revoke(r) => {
                self.kind == Kind::Revoked
                    && self.nonce == r.nonce
                    && self.resource == r.resource
                    && self.owner == r.owner
                    && self.session_id == r.session_id
                    && self.after.is_empty()
                    && !self.more
                    && self.clients.len() == 1
                    && self.clients[0].device == r.device
                    && self.clients[0].revoked
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use serde_json::json;

    fn value(n: u8) -> String {
        B64.encode([n; 32])
    }

    #[test]
    fn only_typed_commands_are_accepted() {
        let base = json!({"client_action":"list","after":"","nonce":value(1)});
        assert!(Request::parse(base.to_string().as_bytes()).is_some());
        for field in ["owner", "device", "change", "invite"] {
            let mut changed = base.clone();
            changed[field] = json!(value(2));
            assert!(Request::parse(changed.to_string().as_bytes()).is_none());
        }
        for bad in [
            json!({}),
            json!(["list", "", "nonce"]),
            json!({"client_action":"revoke","device":value(1)}),
        ] {
            assert!(Request::parse(bad.to_string().as_bytes()).is_none());
        }
    }

    #[test]
    fn pages_are_bound_to_session_nonce_and_strict_cursor_order() {
        let owner = value(1);
        let session = B64.encode([9; 16]);
        let q = Request::List {
            after: value(3),
            nonce: value(4),
        };
        let page = Reply {
            owner: owner.clone(),
            session_id: session.clone(),
            resource: value(5),
            nonce: value(4),
            kind: Kind::List,
            after: value(3),
            more: true,
            clients: (4..8)
                .map(|n| Client {
                    device: value(n),
                    revoked: n == 6,
                })
                .collect(),
        };
        let valid = |r: &Reply| r.matches(&q, &owner, &session);
        assert!(valid(&page));
        assert!(!page.matches(&q, &owner, &B64.encode([8; 16])));
        assert!(!page.matches(&q, &value(2), &session));
        let mut r = page.clone();
        r.clients.swap(0, 1);
        assert!(!valid(&r));
        r = page.clone();
        r.clients[0].device = value(3);
        assert!(!valid(&r));
        r.clients[0].device = value(5);
        assert!(!valid(&r));
        r = page.clone();
        r.clients.pop();
        assert!(!valid(&r));
        r.more = false;
        assert!(valid(&r));
        r.nonce = value(9);
        assert!(!valid(&r));
        r = page.clone();
        r.after = String::new();
        assert!(!valid(&r));
        r = page;
        r.clients.clear();
        r.more = false;
        assert!(!valid(&r));
    }
}
