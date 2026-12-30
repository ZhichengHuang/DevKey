//! Account-wide registration management, independent of invitation history.
//! The catalog resource pins the site configuration, not the scope of revocation.
use super::{id, signed, site};
use crate::{enrollment_id, sessions};
use serde::{Deserialize, Serialize};

pub const PAGE: usize = 4;

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Registration,
    PaidText,
}

impl Scope {
    pub fn path(self) -> &'static str {
        match self {
            Self::Registration => "/v1/grants/clients",
            Self::PaidText => "/v1/streams/clients",
        }
    }
    fn registration(&self) -> bool {
        *self == Self::Registration
    }
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAccess {
    NotGranted,
    Enabled,
    Disabled,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "client_action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    List { after: String, nonce: String },
    Inspect { device: String, nonce: String },
    Revoke(Revocation),
    DisableText(Revocation),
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
    pub fn message(&self, origin: &str, scope: Scope) -> String {
        let domain = match scope {
            Scope::Registration => "devkey.cloud.client.revoke-all-routes.v1",
            Scope::PaidText => "devkey.cloud.client.disable-paid-text.v1",
        };
        format!(
            "{domain}\n{origin}\n{}\n{}\n{}\n{}\n{}\n{}",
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
    pub fn valid(&self, origin: &str, public: &str, now: u64, scope: Scope) -> bool {
        self.ready(origin, public, now)
            && signed(
                origin,
                public,
                &self.signature,
                &self.message(origin, scope),
            )
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    pub device: String,
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_access: Option<TextAccess>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    List,
    Inspect,
    Revoked,
    TextDisabled,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Scope::registration")]
    pub scope: Scope,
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
    pub fn matches(&self, request: &Request, owner: &str, session: &str, scope: Scope) -> bool {
        if self.scope != scope
            || self
                .clients
                .iter()
                .any(|c| c.text_access.is_some() != (scope == Scope::PaidText))
            || self.owner != owner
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
            Request::Revoke(r) | Request::DisableText(r) => {
                if self.clients.len() != 1 {
                    return false;
                }
                let client = &self.clients[0];
                let expected = match request {
                    Request::Revoke(_) => {
                        scope == Scope::Registration && self.kind == Kind::Revoked && client.revoked
                    }
                    Request::DisableText(_) => {
                        scope == Scope::PaidText
                            && self.kind == Kind::TextDisabled
                            && !client.revoked
                            && client.text_access == Some(TextAccess::Disabled)
                    }
                    _ => false,
                };
                expected
                    && self.nonce == r.nonce
                    && self.resource == r.resource
                    && self.owner == r.owner
                    && self.session_id == r.session_id
                    && self.after.is_empty()
                    && !self.more
                    && client.device == r.device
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
    fn paid_scope_requires_explicit_flags_and_cannot_confirm_registration_revocation() {
        let owner = value(1);
        let session = B64.encode([9; 16]);
        let device = value(2);
        let resource = value(3);
        let nonce = value(4);
        let inspect = Request::Inspect {
            device: device.clone(),
            nonce: nonce.clone(),
        };
        let mut reply = Reply {
            owner: owner.clone(),
            session_id: session.clone(),
            scope: Scope::Registration,
            resource: resource.clone(),
            nonce: nonce.clone(),
            kind: Kind::Inspect,
            after: String::new(),
            clients: vec![Client {
                device: device.clone(),
                revoked: false,
                text_access: None,
            }],
            more: false,
        };
        let check = |r: &Reply, req: &Request, scope| r.matches(req, &owner, &session, scope);
        let legacy = serde_json::to_value(&reply).unwrap();
        assert!(legacy.get("scope").is_none() && legacy["clients"][0].get("text_access").is_none());
        assert!(check(&reply, &inspect, Scope::Registration));
        assert!(!check(&reply, &inspect, Scope::PaidText));
        reply.scope = Scope::PaidText;
        assert!(!check(&reply, &inspect, Scope::PaidText));
        reply.clients[0].text_access = Some(TextAccess::Enabled);
        assert!(check(&reply, &inspect, Scope::PaidText));
        assert!(!check(&reply, &inspect, Scope::Registration));
        let cmd = || Revocation {
            owner: owner.clone(),
            session_id: session.clone(),
            device: device.clone(),
            nonce: nonce.clone(),
            resource: resource.clone(),
            signature: String::new(),
            issued: 123,
        };
        let stop = Request::DisableText(cmd());
        reply.kind = Kind::TextDisabled;
        assert!(!check(&reply, &stop, Scope::PaidText));
        reply.clients[0].text_access = Some(TextAccess::Disabled);
        assert!(check(&reply, &stop, Scope::PaidText));
        assert!(!check(&reply, &Request::Revoke(cmd()), Scope::PaidText));
        reply.clients[0].revoked = true;
        assert!(!check(&reply, &stop, Scope::PaidText));
        assert_ne!(
            cmd().message("https://example.org", Scope::Registration),
            cmd().message("https://example.org", Scope::PaidText)
        );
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
            scope: Scope::Registration,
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
                    text_access: None,
                })
                .collect(),
        };
        let valid = |r: &Reply| r.matches(&q, &owner, &session, Scope::Registration);
        assert!(valid(&page));
        assert!(!page.matches(&q, &owner, &B64.encode([8; 16]), Scope::Registration));
        assert!(!page.matches(&q, &value(2), &session, Scope::Registration));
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
