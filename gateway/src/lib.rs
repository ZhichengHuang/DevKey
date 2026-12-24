//! Strict subset of ShipKey's sk1 format. One instance trusts one issuer
//! (possibly rotating its keys) and one corresponding revocation feed.
//! Policy and store bytes MUST come from the gateway, never from a request.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;

mod request;
pub use request::{Request, RequestGateway};
pub mod status;

pub const MAX_TOKEN: usize = 8192;
pub const MAX_POLICY: usize = 65536;
pub const MAX_STORE: usize = 1024 * 1024;
const MAX_AGE_MS: u64 = 120_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Configuration,
    Denied,
    RevocationsUnavailable,
    /// A valid signed response confirms this test token is inactive.
    Inactive,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pool {
    Prod,
    Test,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Rule {
    key: String,
    audience: String,
    gid_prefix: String,
    max_seconds: u64,
    providers: Vec<String>,
    environments: Vec<String>,
    origin: Pool,
}
pub struct Gateway(Vec<(VerifyingKey, Rule)>);

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}
impl Audience {
    fn matches(&self, wanted: &str) -> bool {
        match self {
            Self::One(value) => value == wanted,
            Self::Many(values) => values.iter().any(|v| v == wanted),
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    v: u8,
    gid: String,
    env: String,
    iat: u64,
    exp: u64,
    p: Vec<String>,
    aud: Audience,
    // Informational only. Never use a token-supplied key ID to select a rule.
    #[serde(rename = "kid")]
    _kid: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revocations {
    at: u64,
    revoked: Vec<String>,
    #[serde(default)]
    environments: Vec<String>,
}

fn name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
fn valid_list(list: &[String]) -> bool {
    !list.is_empty() && list.iter().all(|n| name(n))
}

impl Gateway {
    pub fn from_policy(bytes: &[u8]) -> Result<Self, Error> {
        use Error::Configuration;
        if bytes.len() > MAX_POLICY {
            return Err(Configuration);
        }
        let rules: Vec<Rule> = serde_json::from_slice(bytes).map_err(|_| Configuration)?;
        Self::from_rules(rules)
    }

    fn from_rules(rules: Vec<Rule>) -> Result<Self, Error> {
        use Error::Configuration;
        if !(1..=8).contains(&rules.len()) {
            return Err(Configuration);
        }
        let mut keys = Vec::new();
        for rule in rules {
            let raw: [u8; 32] = B64
                .decode(&rule.key)
                .ok()
                .and_then(|s| s.try_into().ok())
                .ok_or(Configuration)?;
            let key = VerifyingKey::from_bytes(&raw).map_err(|_| Configuration)?;
            if key.is_weak()
                || keys.iter().any(|(used, _)| used == &key)
                || !name(&rule.gid_prefix)
                || !valid_list(&rule.environments)
                || !valid_list(&rule.providers)
                || !(1..=86400).contains(&rule.max_seconds)
                || rule.audience.is_empty()
                || !rule.audience.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(Configuration);
            }
            keys.push((key, rule));
        }
        Ok(Self(keys))
    }

    /// Check one provider call only. The caller supplies its configured target
    /// environment, the actual routed provider, a trusted store and clock.
    /// No affirmative result may be cached across requests.
    pub fn authorize(
        &self,
        token: &str,
        environment: &str,
        provider: &str,
        store: Option<&[u8]>,
        now_ms: u64,
    ) -> Result<Pool, Error> {
        let (rule, claims, _) = self.verified(token, environment, provider, now_ms)?;
        Self::check_store(&claims, store, now_ms)?;
        Ok(rule.origin)
    }

    fn check_store(claims: &Claims, store: Option<&[u8]>, now_ms: u64) -> Result<(), Error> {
        use Error::{Denied, RevocationsUnavailable};
        let bytes = store
            .filter(|s| s.len() <= MAX_STORE)
            .ok_or(RevocationsUnavailable)?;
        let list: Revocations =
            serde_json::from_slice(bytes).map_err(|_| RevocationsUnavailable)?;
        if now_ms
            .checked_sub(list.at)
            .is_none_or(|age| age > MAX_AGE_MS)
            || !list
                .revoked
                .iter()
                .chain(&list.environments)
                .all(|s| name(s))
        {
            return Err(RevocationsUnavailable);
        }
        if list.revoked.contains(&claims.gid) || list.environments.contains(&claims.env) {
            return Err(Denied);
        }
        Ok(())
    }

    /// Verify against a live issuer record instead of a published snapshot.
    /// The gateway obtains this decision from its own trusted store. An
    /// unavailable record source must never be treated as authorization.
    pub fn authorize_live(
        &self,
        token: &str,
        environment: &str,
        provider: &str,
        now_ms: u64,
        is_active: impl FnOnce(&str) -> Option<bool>,
    ) -> Result<Pool, Error> {
        let (rule, claims, _) = self.verified(token, environment, provider, now_ms)?;
        match is_active(&claims.gid) {
            Some(true) => Ok(rule.origin),
            Some(false) => Err(Error::Denied),
            None => Err(Error::RevocationsUnavailable),
        }
    }

    fn verified(
        &self,
        token: &str,
        environment: &str,
        provider: &str,
        now_ms: u64,
    ) -> Result<(&Rule, Claims, &VerifyingKey), Error> {
        use Error::Denied;
        if token.len() > MAX_TOKEN {
            return Err(Denied);
        }
        let (signed, signature) = token.rsplit_once('.').ok_or(Denied)?;
        let body = signed.strip_prefix("sk1.").ok_or(Denied)?;
        let signature = Signature::from_slice(&B64.decode(signature).map_err(|_| Denied)?)
            .map_err(|_| Denied)?;
        let (key, rule) = self
            .0
            .iter()
            .find(|(k, _)| k.verify_strict(signed.as_bytes(), &signature).is_ok())
            .ok_or(Denied)?;
        let claims: Claims =
            serde_json::from_slice(&B64.decode(body).map_err(|_| Denied)?).map_err(|_| Denied)?;
        let now = now_ms / 1000;
        if claims.v != 1
            || !name(&claims.gid)
            || !claims.gid.starts_with(&rule.gid_prefix)
            || claims.gid.len() <= rule.gid_prefix.len()
            || !claims.aud.matches(&rule.audience)
            || claims.iat > now
            || now >= claims.exp
            || claims.exp - claims.iat > rule.max_seconds
            || environment != claims.env
            || !rule.environments.iter().any(|e| e == environment)
            || !rule.providers.iter().any(|p| p == provider)
            || !claims.p.iter().any(|p| p == provider)
        {
            return Err(Denied);
        }
        Ok((rule, claims, key))
    }
}
