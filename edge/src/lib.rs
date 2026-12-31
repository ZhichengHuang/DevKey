//! Mutually exclusive routes. Model reads and paid text streams require separate authority.
use devkey_catalog_routes::stream::ReviewGrant;
use devkey_gateway::{Gateway, Pool, RequestGateway};

enum Authority {
    Standard(Gateway),
    Reviewed(RequestGateway, chat::Target, ReviewGrant),
}

pub use devkey_pool_rules::Pinned;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub use devkey_catalog_routes::Provider;
const _: () = assert!(devkey_catalog_routes::MAX_TOKEN == devkey_gateway::MAX_TOKEN);

pub mod asc;
fn valid_host(host: &str) -> bool {
    !(host.len() > 253
        || !host.contains('.')
        || host.split('.').any(|label| {
            !(1..=63).contains(&label.len())
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        }))
}

pub struct Route {
    provider: Provider,
    path: String,
    environment: String,
    gateway: Authority,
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
        if !valid_host(host) {
            return None;
        }
        let provider = Provider::parse(provider)?;
        let audience = format!("https://{host}");
        let path = provider.audience(host);
        let expected = origin.unwrap_or(Pool::Prod);
        let audience = if origin.is_some() { &path } else { &audience };
        let rules = json!([{"key":issuer,"gidPrefix":"cg-","audience":audience,
            "providers":[provider],"environments":[environment],"maxSeconds":300,"origin":match expected{Pool::Prod=>"prod",Pool::Test=>"test"}}]);
        let gateway = Gateway::from_policy(&serde_json::to_vec(&rules).ok()?).ok()?;
        Some(Self {
            provider,
            environment: environment.to_owned(),
            gateway: Authority::Standard(gateway),
            path,
            expected,
        })
    }
    pub fn audience(&self) -> &str {
        &self.path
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
        let pool = match &self.gateway {
            Authority::Standard(g) => g.authorize(
                token,
                &self.environment,
                self.provider.name(),
                snapshot,
                now,
            )?,
            Authority::Reviewed(g, target, _) => {
                let pool =
                    g.authorize(token, target.operation(&self.environment), snapshot, now)?;
                self.review_claims(token)
                    .ok_or(devkey_gateway::Error::Denied)?;
                pool
            }
        };
        match pool {
            actual if actual == self.expected => Ok(()),
            _ => Err(devkey_gateway::Error::Denied),
        }
    }
}

pub const MAX_BODY: usize = 512 * 1024;

#[derive(Serialize)]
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
    filter_for(Provider::Openai, bytes, key)
}

pub fn body_limit(provider: Provider) -> usize {
    // Router entries include pricing, architecture and other ignored metadata.
    if provider == Provider::Openrouter {
        8 * 1024 * 1024
    } else {
        MAX_BODY
    }
}

// Serde structs also accept positional arrays. Require maps on the wire and
// stop parsing overlong lists before a large JSON array can expand in Wasm.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
        struct Map<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Map<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("object")
            }
            fn visit_map<A: MapAccess<'de>>(self, a: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(a)).map(Object)
            }
        }
        d.deserialize_map(Map(std::marker::PhantomData))
    }
}
fn bounded<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    use serde::de::{Error, SeqAccess, Visitor};
    struct Items<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Items<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("bounded model list")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while let Some(Object(item)) = a.next_element::<Object<T>>()? {
                if out.len() >= Provider::Openrouter.model_limit() {
                    return Err(A::Error::custom("oversized list"));
                }
                out.push(item)
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Items(std::marker::PhantomData))
}

#[derive(Deserialize)]
struct StandardPage {
    #[serde(deserialize_with = "bounded")]
    data: Vec<Model>,
}
#[derive(Deserialize)]
struct GeminiPage {
    #[serde(deserialize_with = "bounded")]
    models: Vec<GeminiModel>,
}
#[derive(Deserialize)]
struct GeminiModel {
    name: String,
}

// GET /v1/models returns a top-level array. Never forward languages,
// capabilities, descriptions, or any other provider-supplied metadata.
#[derive(Deserialize)]
struct ElevenPage(#[serde(deserialize_with = "bounded")] Vec<ElevenModel>);
#[derive(Deserialize)]
struct ElevenModel {
    model_id: String,
}

// Fish Audio GET /model can include author details, sample links and
// non-public entries. Require explicit visibility and expose public IDs only.
#[derive(Deserialize)]
struct FishPage {
    #[serde(deserialize_with = "bounded")]
    items: Vec<FishModel>,
}
#[derive(Deserialize)]
struct FishModel {
    #[serde(rename = "_id")]
    id: String,
    visibility: Visibility,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Visibility {
    Public,
    Private,
    Unlist,
}

pub fn filter_for(provider: Provider, bytes: &[u8], key: &str) -> Option<Page> {
    if !valid_key(key) {
        return None;
    }
    filter_page(provider, bytes, Some(key))
}

fn filter_page(provider: Provider, bytes: &[u8], key: Option<&str>) -> Option<Page> {
    if bytes.len() > body_limit(provider) {
        return None;
    }
    let data = if provider == Provider::Fish {
        let Object(page): Object<FishPage> = serde_json::from_slice(bytes).ok()?;
        if page.items.len() > provider.model_limit() {
            return None;
        }
        page.items
            .into_iter()
            .filter(|m| matches!(m.visibility, Visibility::Public))
            .map(|m| Model { id: m.id })
            .collect()
    } else if provider == Provider::Elevenlabs {
        let ElevenPage(models) = serde_json::from_slice(bytes).ok()?;
        models
            .into_iter()
            .map(|m| Model { id: m.model_id })
            .collect()
    } else if provider == Provider::Gemini {
        let Object(page): Object<GeminiPage> = serde_json::from_slice(bytes).ok()?;
        page.models
            .into_iter()
            .map(|m| Model { id: m.name })
            .collect()
    } else {
        let Object(page): Object<StandardPage> = serde_json::from_slice(bytes).ok()?;
        page.data
    };
    if data.len() > provider.model_limit()
        || data.iter().any(|m| {
            !provider.valid_model(&m.id)
                || match key {
                    Some(key) => m.id.contains(key),
                    // A managed credential is opaque. Reject recognizable fragments
                    // even if embedded after a model prefix.
                    None => ["sk-", "sk1.", "eyJ"]
                        .iter()
                        .any(|prefix| m.id.contains(prefix)),
                }
        })
    {
        return None;
    }
    Some(Page { data })
}

#[cfg(test)]
#[test]
fn opaque_catalog_filters_credential_fragments_and_metadata() {
    for provider in [Provider::Openai, Provider::Anthropic] {
        for id in ["echo-sk-example", "demo.sk1.payload", "prefix-eyJhbGci"] {
            let payload = json!({"data":[{"id":"ok"},{"id":id}]}).to_string();
            assert!(filter_page(provider, payload.as_bytes(), None).is_none());
        }
        let body = br#"{"extra":"never","data":[{"id":"demo-v1","extra":"never"}]}"#;
        let page = filter_page(provider, body, None).unwrap();
        assert_eq!(
            serde_json::to_value(page).unwrap(),
            json!({"data":[{"id":"demo-v1"}]})
        );
        assert!(filter_for(provider, body, "").is_none());
    }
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
