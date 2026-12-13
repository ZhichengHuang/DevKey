//! Narrow, opt-in sk1 route. Neither model-list authority can request generation.
use crate::{Provider, Route};
use devkey_gateway::Gateway;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub const PATH: &str = "/openai/v1/chat/completions";
pub const ORIGIN: &str = "https://api.openai.com/v1/chat/completions";
pub const MAX_INPUT: usize = 8192;
pub const MAX_STREAM: usize = 256 * 1024;
const MAX_LINE: usize = 16384;
const MAX_EVENTS: u16 = 128;

pub fn route(host: &str, environment: &str, issuer: &str) -> Option<Route> {
    paid_route(host, environment, issuer, PATH)
}
pub(crate) fn paid_route(host: &str, environment: &str, issuer: &str, path: &str) -> Option<Route> {
    if !devkey_protocol::grant::valid_host(host) || !devkey_protocol::grant::name(environment) {
        return None;
    }
    // Audience must explicitly include the paid operation, not just the site.
    let path = format!("https://{host}{path}");
    let rules = json!([{"key":issuer,"gidPrefix":"cg-","audience":path,
        "providers":["openai"],"environments":[environment],"maxSeconds":120,"origin":"prod"}]);
    Some(Route {
        expected: devkey_gateway::Pool::Prod,
        provider: Provider::Openai,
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
    max_completion_tokens: u8,
    messages: [Message; 1],
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    role: String,
    content: String,
}

pub fn valid_model(model: &str) -> bool {
    (1..=80).contains(&model.len())
        && model.as_bytes()[0].is_ascii_lowercase()
        && model
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(&b))
        && !model.starts_with("sk-")
        && !model.starts_with("sk1.")
}
pub fn request(bytes: &[u8], model: &str) -> Option<String> {
    if bytes.len() > MAX_INPUT || !valid_model(model) {
        return None;
    }
    // serde also supports positional struct arrays. Only allow JSON objects.
    let shape: Value = serde_json::from_slice(bytes).ok()?;
    if !shape.is_object() || !shape.get("messages")?.as_array()?.first()?.is_object() {
        return None;
    }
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
    serde_json::to_string(&chat).ok()
}

#[derive(Deserialize)]
struct Chunk {
    error: Option<Value>,
    choices: [Choice; 1],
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
        if self.finish.is_some() {
            return None;
        }
        let Chunk {
            choices: [choice],
            error,
        } = serde_json::from_slice(data).ok()?;
        let delta = choice.delta;
        if error.is_some()
            || choice.index != 0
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
            || !valid_model(model)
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
