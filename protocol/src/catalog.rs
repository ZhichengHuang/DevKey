//! One approved, read-only provider call. Neither side accepts a client URL.
use serde::{Deserialize, Serialize};
pub const OPERATION: &str = "gateway.models";
pub const ACTION: &str = "models";
pub const SECONDS: u64 = 60;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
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
    pub fn resource(self, environment: &str) -> String {
        format!(
            "external|{environment}|{}|GET|{}|{SECONDS}s",
            self.name(),
            self.endpoint()
        )
    }
}
pub fn parse(resource: &str) -> Option<(Provider, &str)> {
    let env = resource.split('|').nth(1)?;
    if !super::grant::name(env) {
        return None;
    }
    [Provider::Openai, Provider::Anthropic]
        .into_iter()
        .find(|p| p.resource(env) == resource)
        .map(|p| (p, env))
}

// An explicit, separate resource. Legacy phones reject it and direct
// Keychain code must continue using parse(), never parse_any().
use sha2::{Digest, Sha256};
pub const CLOUD_PATH: &str = "/v1/phone-models";
pub fn cloud_resource(env: &str, provider: Provider, host: &str) -> Option<String> {
    (super::grant::name(env) && super::grant::valid_host(host)).then(|| {
        format!(
            "cloud-v1|{env}|{}|{host}|POST|{CLOUD_PATH}|GET|{}|{SECONDS}s",
            provider.name(),
            provider.endpoint()
        )
    })
}
pub fn cloud(resource: &str) -> Option<(Provider, &str, &str)> {
    let mut parts = resource.split('|');
    if parts.next()? != "cloud-v1" {
        return None;
    }
    let env = parts.next()?;
    let provider = match parts.next()? {
        "openai" => Provider::Openai,
        "anthropic" => Provider::Anthropic,
        _ => return None,
    };
    let host = parts.next()?;
    (cloud_resource(env, provider, host)? == resource).then_some((provider, env, host))
}
pub fn parse_any(resource: &str) -> Option<(Provider, &str)> {
    parse(resource).or_else(|| cloud(resource).map(|(p, e, _)| (p, e)))
}
pub fn binding(mac: &str, uid: u32, project: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(format!(
            "devkey.catalog.binding.v1\n{mac}\n{uid}\n{project}"
        ))
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub binding: String,
    pub digest: String,
    pub id: String,
    pub deadline: u64,
}

impl Claim {
    pub fn from_scope(s: &super::Scope) -> Option<Self> {
        if s.operation != OPERATION {
            return None;
        }
        cloud(&s.resource)?;
        Some(Self {
            binding: binding(&s.mac, s.uid, &s.project),
            digest: format!("{:x}", Sha256::digest(s.local_message(ACTION))),
            id: s.id.clone(),
            deadline: s.deadline,
        })
    }
    pub fn valid_at(&self, now: u64) -> bool {
        self.deadline > now
            && self.deadline - now <= SECONDS
            && uuid::Uuid::parse_str(&self.id)
                .is_ok_and(|v| v.to_string() == self.id && v.get_version_num() == 4)
            && [&self.binding, &self.digest].iter().all(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
    }
    pub fn message(&self, resource: &str) -> String {
        format!(
            "devkey.edge.models.v1\n{}\n{}\n{}\n{}\n{}",
            self.binding, self.digest, self.id, self.deadline, resource
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub claim: Claim,
    pub signature: String,
}
