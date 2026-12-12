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
