//! Mutually exclusive routes. Model reads and paid text streams require separate authority.
use devkey_gateway::{Gateway, Pool};
pub use devkey_pool_rules::Pinned;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Openai,
    Anthropic,
}
impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
        }
    }
    pub fn endpoint(self) -> &'static str {
        match self {
            Self::Openai => "https://api.openai.com/v1/models",
            Self::Anthropic => "https://api.anthropic.com/v1/models",
        }
    }
    pub fn secret(self) -> &'static str {
        match self {
            Self::Openai => "OPENAI_API_KEY",
            Self::Anthropic => "ANTHROPIC_API_KEY",
        }
    }
    pub fn credential<'a>(self, auth: Option<&'a str>, api: Option<&'a str>) -> Option<&'a str> {
        let token = match (self, auth, api) {
            (_, Some(v), None) => v.strip_prefix("Bearer ")?,
            (Self::Anthropic, None, Some(v)) => v,
            _ => return None,
        };
        (token.len() <= devkey_gateway::MAX_TOKEN
            && token.starts_with("sk1.")
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        .then_some(token)
    }
}

pub struct Route {
    provider: Provider,
    path: String,
    environment: String,
    gateway: Gateway,
    expected: Pool,
}
impl Route {
    /// The trusted audience is never derived from a request header.
    pub fn new(host: &str, environment: &str, provider: &str, issuer: &str) -> Option<Self> {
        Self::catalog(host, environment, provider, issuer, None)
    }
    pub fn pooled(
        host: &str,
        environment: &str,
        provider: &str,
        issuer: &str,
        origin: Pool,
    ) -> Option<Self> {
        Self::catalog(host, environment, provider, issuer, Some(origin))
    }
    fn catalog(
        host: &str,
        environment: &str,
        provider: &str,
        issuer: &str,
        origin: Option<Pool>,
    ) -> Option<Self> {
        if host.len() > 253
            || !host.contains('.')
            || host.split('.').any(|label| {
                !(1..=63).contains(&label.len())
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
        {
            return None;
        }
        let provider = match provider {
            "openai" => Provider::Openai,
            "anthropic" => Provider::Anthropic,
            _ => return None,
        };
        let audience = format!("https://{host}");
        let path = format!("{audience}/{}/v1/models", provider.name());
        let expected = origin.unwrap_or(Pool::Prod);
        let audience = if origin.is_some() { &path } else { &audience };
        let rules = json!([{"key":issuer,"gidPrefix":"cg-","audience":audience,
            "providers":[provider],"environments":[environment],"maxSeconds":300,"origin":match expected{Pool::Prod=>"prod",Pool::Test=>"test"}}]);
        let gateway = Gateway::from_policy(&serde_json::to_vec(&rules).ok()?).ok()?;
        Some(Self {
            provider,
            environment: environment.to_owned(),
            gateway,
            path,
            expected,
        })
    }
    pub fn provider(&self) -> Provider {
        self.provider
    }
    /// Use only an edge-supplied address. Group mapped IPv4 and IPv6 privacy addresses.
    pub fn ingress_key(&self, address: &str) -> Option<String> {
        ingress_key(&self.path, address)
    }
    pub fn matches(&self, url: &str) -> bool {
        self.path == url
    }
    pub fn check(
        &self,
        token: &str,
        snapshot: Option<&[u8]>,
        now: u64,
    ) -> Result<(), devkey_gateway::Error> {
        match self.gateway.authorize(
            token,
            &self.environment,
            self.provider.name(),
            snapshot,
            now,
        )? {
            actual if actual == self.expected => Ok(()),
            _ => Err(devkey_gateway::Error::Denied),
        }
    }
}

pub const MAX_BODY: usize = 512 * 1024;

#[derive(Deserialize, Serialize)]
pub struct Page {
    data: Vec<Model>,
}
#[derive(Deserialize, Serialize)]
struct Model {
    id: String,
}
pub fn valid_key(key: &str) -> bool {
    (16..=512).contains(&key.len())
        && !key.starts_with("sk1.")
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
/// Never return a provider header, raw body, error message or pagination link.
pub fn filter(bytes: &[u8], key: &str) -> Option<Page> {
    if bytes.len() > MAX_BODY || !valid_key(key) {
        return None;
    }
    let page: Page = serde_json::from_slice(bytes).ok()?;
    if page.data.len() > 512
        || page.data.iter().any(|m| {
            let id = &m.id;
            id.is_empty()
                || id.len() > 128
                || !id.as_bytes()[0].is_ascii_alphanumeric()
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
                || id.contains(key)
                || id.starts_with("sk-")
                || id.starts_with("sk1.")
        })
    {
        return None;
    }
    Some(page)
}

#[cfg(target_arch = "wasm32")]
mod api;

pub mod phone;
fn ingress_key(path: &str, address: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::net::IpAddr;
    let ip = address.parse::<IpAddr>().ok()?.to_canonical();
    let mut digest = Sha256::new();
    digest.update(b"devkey.edge.ingress.v1");
    digest.update(path.as_bytes());
    digest.update([0]);
    match ip {
        IpAddr::V4(v) => digest.update(v.octets()),
        IpAddr::V6(v) => digest.update(&v.octets()[..8]),
    }
    Some(format!("{:x}", digest.finalize()))
}

pub mod chat;
pub mod cooldown;

pub mod realtime;

#[cfg(any(test, target_arch = "wasm32"))]
mod live;
