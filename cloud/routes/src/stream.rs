//! Single reviewed text operation. Both issuer and gateway hash the same
//! normalized provider body, never a user-selected URL or arbitrary headers.
use super::Provider;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Private issuer-to-gateway grant contract. The phone always approves the
/// same exact body and budget. A client cannot choose either grant format.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReviewGrant {
    Legacy,
    Scoped,
}

pub const REVIEW_SCOPE: &str = "devkey-reviewed-text-v1";

impl ReviewGrant {
    pub fn providers(self, provider: &str) -> Vec<&str> {
        match self {
            Self::Legacy => vec![provider],
            Self::Scoped => vec![provider, REVIEW_SCOPE],
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generation {
    pub model: String,
    pub text: String,
    pub max_tokens: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<super::details::Details>,
}
pub fn model_part(s: &str) -> bool {
    (1..=80).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(&b))
        && !s.starts_with("sk-")
        && !s.starts_with("sk1.")
}
/// Exact public/private grant path. Upstream OpenRouter has an extra /api prefix.
pub fn gateway_path(p: Provider) -> Option<String> {
    let suffix = match p {
        Provider::Ark => "api/v3/chat/completions",
        Provider::Openai | Provider::Xai | Provider::Deepseek | Provider::Openrouter => {
            "v1/chat/completions"
        }
        _ => return None,
    };
    Some(format!("/{}/{suffix}", p.name()))
}

pub fn model_valid(p: Provider, model: &str) -> bool {
    match p {
        Provider::Openai | Provider::Xai | Provider::Deepseek | Provider::Ark => model_part(model),
        Provider::Openrouter => {
            model.len() <= 128
                && model
                    .split_once('/')
                    .is_some_and(|(org, m)| org != "openrouter" && model_part(org) && model_part(m))
        }
        _ => false,
    }
}
// Fixed-size encrypted inbox block, including a two-byte length.
pub const REVIEW_BLOCK_BYTES: usize = 1024;

impl Generation {
    // Serde also accepts positional arrays for named structs. Require
    // named JSON fields and omit missing options instead of using null.
    // Parse the original bytes into the typed struct afterwards so that
    // unknown and duplicate fields are rejected as well.
    pub fn named_input(value: &serde_json::Value) -> bool {
        value.is_object()
            && value.get("details").is_none_or(|d| {
                d.is_object()
                    && d.get("title").is_none_or(|s| s.is_string())
                    && d.get("spend").is_none_or(|s| {
                        s.is_object() && s.get("estimateUsd").is_none_or(|n| n.is_number())
                    })
            })
    }

    fn valid_declaration(&self) -> bool {
        let Some(d) = &self.details else { return true };
        d.valid()
            && d.title
                .as_ref()
                .is_none_or(|s| !s.contains("sk1.") && !s.contains("sk-"))
            && serde_json::to_vec(self)
                .is_ok_and(|v| Zeroizing::new(v).len() <= REVIEW_BLOCK_BYTES - 2)
    }

    pub fn wire(&self, p: Provider) -> Option<String> {
        // A short, single visible line for review. No bidi controls or invisible
        // separators that could change how the approval screen reads.
        if !self.valid_declaration() || !model_valid(p,&self.model) || !(1..=64).contains(&self.max_tokens)
            || self.text.trim()!=self.text || self.text.is_empty() || self.text.len()>240
            || self.text.contains("sk1.") || self.text.contains("sk-")
            || !self.text.chars().all(|c|matches!(c,' '..='~'|'\u{4e00}'..='\u{9fff}'|'，'|'。'|'！'|'？'|'：'|'、'|'（'|'）')){
            return None;
        }
        let field = if p == Provider::Openai {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        Some(
            json!({"model":self.model,"stream":true,(field):self.max_tokens,
            "messages":[{"role":"user","content":self.text}]})
            .to_string(),
        )
    }
}

pub fn grant_id(ticket: &str, body: &str) -> Option<String> {
    if ticket.len() != 43 || B64.decode(ticket).ok()?.len() != 32 {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(b"devkey.reviewed.body.v1\0");
    hash.update(body.as_bytes());
    Some(format!("rg-{ticket}.{}", B64.encode(hash.finalize())))
}
pub const MAX_STREAM: usize = 256 * 1024;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chunk {
    object: String,
    model: String,
    choices: [Choice; 1],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    index: u8,
    delta: Delta,
    finish_reason: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    content: Option<String>,
    role: Option<String>,
}

// Buffer the bounded result so a revoked or broken stream never prints a
// partial answer. Parse only the normalized JSON generated by DevKey.
pub fn answer(bytes: &[u8], model: &str) -> Option<String> {
    if bytes.len() > MAX_STREAM {
        return None;
    }
    let events = std::str::from_utf8(bytes)
        .ok()?
        .strip_suffix("data: [DONE]\n\n")?
        .strip_suffix("\n\n")?;
    let mut text = Zeroizing::new(String::new());
    let mut finish = None;
    for (n, event) in events.split("\n\n").enumerate() {
        if n >= 256 || finish.is_some() {
            return None;
        }
        let raw = event.strip_prefix("data: ")?;
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        if !value.get("choices")?.get(0)?.get("delta")?.is_object() {
            return None;
        }
        let chunk: Chunk = serde_json::from_str(raw).ok()?;
        let [choice] = chunk.choices;
        if chunk.object != "chat.completion.chunk" || chunk.model != model || choice.index != 0 {
            return None;
        }
        match (
            choice.delta.role,
            choice.delta.content,
            choice.finish_reason,
        ) {
            (Some(role), None, None) if n == 0 && role == "assistant" => (),
            (None, Some(part), None) => text.push_str(&part),
            (None, None, Some(reason)) if matches!(reason.as_str(), "stop" | "length") => {
                finish = Some(reason)
            }
            _ => return None,
        }
    }
    if text.contains("sk1.") || text.contains("sk-") {
        return None;
    }
    Some(json!({"model":model,"text":text.as_str(),"finishReason":finish?}).to_string())
}
