//! Narrow, opt-in sk1 route. Neither model-list authority can request generation.
use crate::{Provider, Route};
use devkey_gateway::Gateway;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub const PATH: &str = "/openai/v1/chat/completions";
pub const ORIGIN: &str = "https://api.openai.com/v1/chat/completions";
pub const MAX_INPUT: usize = 8192;
pub use devkey_catalog_routes::stream::{MAX_STREAM, answer, model_part as valid_model};
const MAX_LINE: usize = 16384;
const MAX_EVENTS: u16 = 128;

/// Every paid mode has its own fixed endpoint and dedicated secret. The request
/// and the grant cannot select the target. Retain chat-stream for older deployments.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Target {
    #[default]
    Openai,
    Xai,
    Deepseek,
    Openrouter,
}
impl Target {
    pub fn from_mode(mode: &str) -> Option<Self> {
        match mode {
            "chat-stream" => Some(Self::Openai),
            "chat-xai" => Some(Self::Xai),
            "chat-deepseek" => Some(Self::Deepseek),
            "chat-openrouter" => Some(Self::Openrouter),
            _ => None,
        }
    }
    fn provider(self) -> Provider {
        match self {
            Self::Openai => Provider::Openai,
            Self::Xai => Provider::Xai,
            Self::Deepseek => Provider::Deepseek,
            Self::Openrouter => Provider::Openrouter,
        }
    }
    pub fn endpoint(self) -> &'static str {
        match self {
            Self::Openai => ORIGIN,
            Self::Xai => "https://api.x.ai/v1/chat/completions",
            Self::Deepseek => "https://api.deepseek.com/v1/chat/completions",
            Self::Openrouter => "https://openrouter.ai/api/v1/chat/completions",
        }
    }
    pub fn secret(self) -> &'static str {
        match self {
            Self::Openai => "STREAM_OPENAI_API_KEY",
            Self::Xai => "STREAM_XAI_API_KEY",
            Self::Deepseek => "STREAM_DEEPSEEK_API_KEY",
            Self::Openrouter => "STREAM_OPENROUTER_API_KEY",
        }
    }
    pub fn route(self, host: &str, environment: &str, issuer: &str) -> Option<Route> {
        let provider = self.provider();
        let path = format!("/{}/v1/chat/completions", provider.name());
        paid_route(host, environment, issuer, provider, &path)
    }
    pub fn valid_model(self, model: &str) -> bool {
        devkey_catalog_routes::stream::model_valid(self.provider(), model)
    }
    pub fn reviewed(self, host: &str, environment: &str, issuer: &str) -> Option<Route> {
        let provider = self.provider();
        let path = format!("/{}/v1/chat/completions", provider.name());
        scoped_route(host, environment, issuer, provider, &path, "rg-")
    }
}

pub fn route(host: &str, environment: &str, issuer: &str) -> Option<Route> {
    Target::Openai.route(host, environment, issuer)
}
pub(crate) fn paid_route(
    host: &str,
    environment: &str,
    issuer: &str,
    provider: Provider,
    path: &str,
) -> Option<Route> {
    scoped_route(host, environment, issuer, provider, path, "cg-")
}
fn scoped_route(
    host: &str,
    environment: &str,
    issuer: &str,
    provider: Provider,
    path: &str,
    prefix: &str,
) -> Option<Route> {
    if !devkey_protocol::grant::valid_host(host) || !devkey_protocol::grant::name(environment) {
        return None;
    }
    // Audience must explicitly include the paid operation, not just the site.
    let path = format!("https://{host}{path}");
    let rules = json!([{"key":issuer,"gidPrefix":prefix,"audience":path,
        "providers":[provider],"environments":[environment],"maxSeconds":if prefix=="rg-"{60}else{120},"origin":"prod"}]);
    Some(Route {
        expected: devkey_gateway::Pool::Prod,
        provider,
        environment: environment.into(),
        path,
        gateway: Gateway::from_policy(&serde_json::to_vec(&rules).ok()?).ok()?,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Chat {
    model: String,
    stream: bool,
    #[serde(alias = "max_tokens")]
    max_completion_tokens: u8,
    messages: [Message; 1],
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: String,
    content: String,
}

pub fn request(bytes: &[u8], model: &str) -> Option<String> {
    request_for(Target::Openai, bytes, model)
}
pub fn request_for(target: Target, bytes: &[u8], model: &str) -> Option<String> {
    if bytes.len() > MAX_INPUT || !target.valid_model(model) {
        return None;
    }
    // serde also supports positional struct arrays. Only allow JSON objects.
    let shape: Value = serde_json::from_slice(bytes).ok()?;
    if !shape.is_object() || !shape.get("messages")?.as_array()?.first()?.is_object() {
        return None;
    }
    let limit_field = if target == Target::Openai {
        "max_completion_tokens"
    } else {
        "max_tokens"
    };
    shape.get(limit_field)?;
    let chat: Chat = serde_json::from_slice(bytes).ok()?;
    let msg = &chat.messages[0];
    if chat.model != model
        || !chat.stream
        || !(1..=64).contains(&chat.max_completion_tokens)
        || msg.role != "user"
        || msg.content.trim().is_empty()
        || msg.content.len() > 4096
        || msg.content.contains('\0')
    {
        return None;
    }
    // Rebuild from validated fields. No routing preferences or tools can be forwarded.
    Some(
        json!({"model":model,"stream":true,(limit_field):chat.max_completion_tokens,
        "messages":chat.messages})
        .to_string(),
    )
}

#[derive(Deserialize)]
struct Chunk {
    error: Option<Value>,
    choices: Vec<Choice>,
    usage: Option<Value>,
}
#[derive(Deserialize)]
struct Choice {
    index: u32,
    delta: Delta,
    finish_reason: Option<String>,
}
#[derive(Deserialize)]
struct Delta {
    content: Option<String>,
    role: Option<String>,
    tool_calls: Option<Value>,
    function_call: Option<Value>,
    refusal: Option<Value>,
}

/// Only complete, text-only events are reconstructed. Preserve the final
/// finish_reason until [DONE] to distinguish a broken connection from success.
#[derive(Default)]
pub struct Decoder {
    target: Target,
    usage_seen: bool,
    line: Vec<u8>,
    data: Option<Vec<u8>>,
    guard: TextGuard,
    total: usize,
    events: u16,
    finish: Option<String>,
    done: bool,
}
fn emit(out: &mut String, model: &str, delta: Value, finish: Option<&str>) {
    let value = json!({"object":"chat.completion.chunk","model":model,
        "choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
    out.push_str("data: ");
    out.push_str(&value.to_string());
    out.push_str("\n\n");
}
impl Decoder {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            ..Self::default()
        }
    }
    pub fn done(&self) -> bool {
        self.done
    }
    fn event(&mut self, data: &[u8], key: &str, model: &str, out: &mut String) -> Option<()> {
        self.events += 1;
        if self.events > MAX_EVENTS {
            return None;
        }
        if data == b"[DONE]" {
            let end = self.finish.as_deref()?;
            if !self.guard.suffix.is_empty() {
                emit(out, model, json!({"content":self.guard.suffix}), None);
                self.guard.suffix.clear();
            }
            emit(out, model, json!({}), Some(end));
            out.push_str("data: [DONE]\n\n");
            self.done = true;
            return Some(());
        }
        let shape: Value = serde_json::from_slice(data).ok()?;
        let choices = shape.get("choices")?.as_array()?;
        if choices.len() > 1 {
            return None;
        }
        let chunk: Chunk = serde_json::from_slice(data).ok()?;
        if chunk.error.is_some() {
            return None;
        }
        if self.finish.is_some() {
            // Some providers add one usage-only chunk before [DONE]. Drop it,
            // but never accept more output, missing choices, or a second trailer.
            if self.target == Target::Openai
                || self.usage_seen
                || !choices.is_empty()
                || !chunk.usage.as_ref().is_some_and(Value::is_object)
            {
                return None;
            }
            self.usage_seen = true;
            return Some(());
        }
        if !choices.first()?.get("delta")?.is_object() {
            return None;
        }
        let choice = chunk.choices.into_iter().next()?;
        let delta = choice.delta;
        if choice.index != 0
            || delta.tool_calls.is_some()
            || delta.function_call.is_some()
            || delta.refusal.is_some()
        {
            return None;
        }
        if let Some(role) = delta.role {
            if role != "assistant" || self.events != 1 {
                return None;
            }
            emit(out, model, json!({"role":"assistant"}), None);
        }
        if let Some(value) = delta.content {
            let safe = self.guard.text(&value, key)?;
            if !safe.is_empty() {
                emit(out, model, json!({"content":safe}), None)
            }
        }
        if let Some(reason) = choice.finish_reason {
            if !matches!(reason.as_str(), "stop" | "length") {
                return None;
            }
            self.finish = Some(reason)
        }
        Some(())
    }

    pub fn feed(&mut self, bytes: &[u8], key: &str, model: &str) -> Option<Vec<u8>> {
        self.total = self.total.checked_add(bytes.len())?;
        if self.total > MAX_STREAM
            || !crate::valid_key(key)
            || !self.target.valid_model(model)
            || model.contains(key)
        {
            return None;
        }
        let mut out = String::new();
        for &b in bytes {
            if self.done {
                return None;
            }
            if b != b'\n' {
                if self.line.len() >= MAX_LINE {
                    return None;
                }
                self.line.push(b);
                continue;
            }
            let mut line = std::mem::take(&mut self.line);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.contains(&b'\r') || line.contains(&0) {
                return None;
            }
            if line.is_empty() {
                if let Some(data) = self.data.take() {
                    self.event(&data, key, model, &mut out)?;
                }
            } else if !line.starts_with(b":") {
                if self.data.is_some() {
                    return None;
                }
                let data = line.strip_prefix(b"data:")?;
                self.data = Some(data.strip_prefix(b" ").unwrap_or(data).to_vec())
            }
        }
        Some(out.into_bytes())
    }
}

#[derive(Default)]
pub(crate) struct TextGuard {
    pub(crate) suffix: String,
}
impl TextGuard {
    // Hold any suffix that could be the start of a reflected credential.
    // Scan decoded content across SSE boundaries, not raw JSON or TCP chunks.
    pub(crate) fn text(&mut self, content: &str, key: &str) -> Option<String> {
        self.suffix.push_str(content);
        let mut hold = 0;
        for needle in [key, "sk-", "sk1."] {
            if self.suffix.contains(needle) {
                return None;
            }
            let n = self.suffix.len().min(needle.len().saturating_sub(1));
            if let Some(k) = (1..=n)
                .rev()
                .find(|&k| self.suffix.as_bytes().ends_with(&needle.as_bytes()[..k]))
            {
                hold = hold.max(k);
            }
        }
        let tail = self.suffix.split_off(self.suffix.len() - hold);
        Some(std::mem::replace(&mut self.suffix, tail))
    }
}

/// Call only after Lease has verified the token and selected the reviewed
/// route. A broad credential cannot be used for a reviewed request.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn reviewed_ticket(token: &str, body: &str) -> Option<(String, u64)> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    #[derive(Deserialize)]
    struct Scope {
        gid: String,
        exp: u64,
        p: [String; 1],
        aud: String,
    }
    let raw = B64.decode(token.split('.').nth(1)?).ok()?;
    let s: Scope = serde_json::from_slice(&raw).ok()?;
    if s.p[0].is_empty() || s.aud.is_empty() {
        return None;
    }
    let (ticket, _) = s.gid.strip_prefix("rg-")?.split_once('.')?;
    (devkey_catalog_routes::stream::grant_id(ticket, body)? == s.gid)
        .then(|| (ticket.to_string(), s.exp))
}

#[test]
fn reviewed_ticket_requires_the_exact_canonical_body() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    let ticket = B64.encode([7; 32]);
    for (target, model) in [
        (Target::Openai, "sample"),
        (Target::Deepseek, "sample"),
        (Target::Xai, "sample"),
        (Target::Openrouter, "org/sample"),
    ] {
        let g = devkey_catalog_routes::stream::Generation {
            model: model.into(),
            text: "只回复 OK".into(),
            max_tokens: 24,
        };
        let raw = g.wire(target.provider()).unwrap();
        let canonical = request_for(target, raw.as_bytes(), model).unwrap();
        assert_eq!(raw, canonical);
        let gid = devkey_catalog_routes::stream::grant_id(&ticket, &raw).unwrap();
        let payload = json!({"gid":gid,"exp":110,"aud":"example","p":[target.provider().name()]});
        let token = format!("sk1.{}.test", B64.encode(payload.to_string()));
        assert_eq!(
            reviewed_ticket(&token, &canonical),
            Some((ticket.clone(), 110))
        );
        assert!(reviewed_ticket(&token, &canonical.replace("OK", "NO")).is_none());
        assert!(reviewed_ticket(&token, &canonical.replace("24", "25")).is_none());
    }
}
