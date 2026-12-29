//! Fixed catalog routes shared by the account issuer, phone, CLI and gateway.
//! A provider name never supplies an arbitrary path, hostname or secret binding.
// Use the same declaration format as local approvals without pulling
// the Mac pairing and transport dependencies into the grant client.
#[path = "../../../protocol/src/details.rs"]
pub mod details;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Openai,
    Anthropic,
    Xai,
    Deepseek,
    Openrouter,
    Gemini,
    Elevenlabs,
    Ark,
    Fish,
}

pub const MAX_TOKEN: usize = 8192;

impl Provider {
    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Openai,
            Self::Anthropic,
            Self::Xai,
            Self::Deepseek,
            Self::Openrouter,
            Self::Gemini,
            Self::Elevenlabs,
            Self::Ark,
            Self::Fish,
        ]
        .into_iter()
        .find(|p| p.name() == value)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Xai => "xai",
            Self::Deepseek => "deepseek",
            Self::Openrouter => "openrouter",
            Self::Gemini => "gemini",
            Self::Elevenlabs => "elevenlabs",
            Self::Ark => "ark",
            Self::Fish => "fish",
        }
    }
    pub fn audience(self, host: &str) -> String {
        let path = match self {
            Self::Gemini => "v1beta/models",
            Self::Ark => "api/v3/models",
            Self::Fish => "model",
            _ => "v1/models",
        };
        format!("https://{host}/{}/{path}", self.name())
    }
    pub fn endpoint(self) -> &'static str {
        match self {
            Self::Openai => "https://api.openai.com/v1/models",
            Self::Anthropic => "https://api.anthropic.com/v1/models",
            Self::Xai => "https://api.x.ai/v1/models",
            Self::Deepseek => "https://api.deepseek.com/v1/models",
            Self::Openrouter => "https://openrouter.ai/api/v1/models",
            Self::Elevenlabs => "https://api.elevenlabs.io/v1/models",
            Self::Fish => "https://api.fish.audio/model",
            Self::Ark => "https://ark.cn-beijing.volces.com/api/v3/models",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta/models",
        }
    }
    pub fn secret(self) -> &'static str {
        match self {
            Self::Openai => "OPENAI_API_KEY",
            Self::Anthropic => "ANTHROPIC_API_KEY",
            Self::Xai => "XAI_API_KEY",
            Self::Deepseek => "DEEPSEEK_API_KEY",
            Self::Openrouter => "OPENROUTER_API_KEY",
            Self::Gemini => "GEMINI_API_KEY",
            Self::Elevenlabs => "ELEVENLABS_API_KEY",
            Self::Ark => "ARK_API_KEY",
            Self::Fish => "FISH_AUDIO_KEY",
        }
    }
    pub fn model_limit(self) -> usize {
        if self == Self::Openrouter { 2048 } else { 512 }
    }
    pub fn valid_model(self, id: &str) -> bool {
        fn segment(s: &str) -> bool {
            s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && !s.starts_with("sk-")
                && !s.starts_with("sk1.")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
        }
        id.len() <= 128
            && match self {
                Self::Openrouter => id
                    .split_once('/')
                    .is_some_and(|(org, model)| segment(org) && segment(model)),
                Self::Gemini => id.strip_prefix("models/").is_some_and(segment),
                _ => segment(id),
            }
    }
    pub fn credential<'a>(self, auth: Option<&'a str>, api: Option<&'a str>) -> Option<&'a str> {
        self.catalog_credential(auth, api, None)
    }
    /// SDK-specific headers may carry a grant only on their own catalog route.
    pub fn catalog_credential<'a>(
        self,
        auth: Option<&'a str>,
        api: Option<&'a str>,
        xi: Option<&'a str>,
    ) -> Option<&'a str> {
        let token = match (self, auth, api, xi) {
            (_, Some(v), None, None) => v.strip_prefix("Bearer ")?,
            (Self::Anthropic, None, Some(v), None) => v,
            (Self::Elevenlabs, None, None, Some(v)) => v,
            _ => return None,
        };
        (token.len() <= MAX_TOKEN
            && token.starts_with("sk1.")
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        .then_some(token)
    }
}
pub mod stream;
