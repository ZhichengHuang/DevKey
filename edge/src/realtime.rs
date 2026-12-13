//! A single, text-only Realtime turn on a separately authorized WebSocket.
//! No session updates, tools, audio, secrets in the URL or arbitrary frames.
use crate::{Route, chat};
use serde::Deserialize;
use serde_json::{Value, json};
pub const MAX_FRAME: usize = 16 * 1024;
pub fn route(host: &str, env: &str, issuer: &str, model: &str) -> Option<Route> {
    if !chat::valid_model(model) {
        return None;
    }
    chat::paid_route(
        host,
        env,
        issuer,
        crate::Provider::Openai,
        &format!("/openai/v1/realtime?model={model}"),
    )
}
pub fn origin(model: &str) -> Option<String> {
    chat::valid_model(model).then(|| format!("https://api.openai.com/v1/realtime?model={model}"))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    #[serde(rename = "type")]
    kind: String,
    response: Response,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    output_modalities: [String; 1],
    max_output_tokens: u8,
    input: [Item; 1],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    #[serde(rename = "type")]
    kind: String,
    role: String,
    content: [Content; 1],
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    #[serde(rename = "type")]
    kind: String,
    text: String,
}
fn request(input: &str) -> Option<String> {
    if input.len() > chat::MAX_INPUT {
        return None;
    }
    let shape: Value = serde_json::from_str(input).ok()?;
    if !shape["response"]["input"][0]["content"][0].is_object() {
        return None;
    }
    let event: Create = serde_json::from_str(input).ok()?;
    let r = event.response;
    let [item] = r.input;
    let [content] = item.content;
    if event.kind != "response.create"
        || r.output_modalities != ["text"]
        || !(1..=64).contains(&r.max_output_tokens)
        || item.kind != "message"
        || item.role != "user"
        || content.kind != "input_text"
        || content.text.trim().is_empty()
        || content.text.len() > 4096
        || content.text.contains('\0')
    {
        return None;
    }
    Some(json!({"type":"response.create","response":{
        "conversation":"none","output_modalities":["text"],"max_output_tokens":r.max_output_tokens,
        "tools":[],"tool_choice":"none","input":[{"type":"message","role":"user",
            "content":[{"type":"input_text","text":content.text}]}]
    }}).to_string())
}
#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Hello,
    Ready,
    Sent,
    Active,
    TextDone,
    Closed,
}
#[derive(Default)]
pub struct Turn {
    phase: Phase,
    frames: u16,
    bytes: usize,
    id: String,
    text: String,
    guard: chat::TextGuard,
}
impl Turn {
    pub fn complete(&self) -> bool {
        self.phase == Phase::Closed
    }
    pub fn submit(&mut self, frame: &str) -> Option<String> {
        if self.phase != Phase::Ready {
            return None;
        }
        let out = request(frame)?;
        self.phase = Phase::Sent;
        Some(out)
    }
    /// None means close both peers. An empty vector consumes validated
    /// lifecycle metadata without exposing provider IDs or credentials.
    pub fn receive(&mut self, frame: &str, model: &str, key: &str) -> Option<Vec<String>> {
        self.frames = self.frames.checked_add(1)?;
        self.bytes = self.bytes.checked_add(frame.len())?;
        if self.frames > 128
            || self.bytes > chat::MAX_STREAM
            || frame.len() > MAX_FRAME
            || !chat::valid_model(model)
            || !crate::valid_key(key)
            || model.contains(key)
        {
            return None;
        }
        let event: Value = serde_json::from_str(frame).ok()?;
        let name = event["type"].as_str()?;
        let mut out = Vec::new();
        let delta = |s: &str| json!({"type":"response.output_text.delta","delta":s}).to_string();
        match (&self.phase, name) {
            (Phase::Hello, "session.created") => {
                if event["session"]["model"] != model {
                    return None;
                }
                self.phase = Phase::Ready;
                out.push(json!({"type":"session.created","session":{"model":model}}).to_string());
            }
            (Phase::Sent, "response.created") => {
                let id = event["response"]["id"].as_str()?;
                if !(1..=128).contains(&id.len()) || event["response"]["status"] != "in_progress" {
                    return None;
                }
                self.id = id.into();
                self.phase = Phase::Active;
                out.push(json!({"type":"response.created"}).to_string());
            }
            (Phase::Active, "response.output_text.delta") => {
                if event["response_id"] != self.id {
                    return None;
                }
                let value = event["delta"].as_str()?;
                if self.text.len() + value.len() > 8192 {
                    return None;
                }
                self.text.push_str(value);
                let safe = self.guard.text(value, key)?;
                if !safe.is_empty() {
                    out.push(delta(&safe))
                }
            }
            (Phase::Active, "response.output_text.done") => {
                if event["response_id"] != self.id
                    || event["text"] != self.text
                    || self.text.is_empty()
                {
                    return None;
                }
                self.phase = Phase::TextDone;
            }
            (Phase::TextDone, "response.done") => {
                if event["response"]["id"] != self.id || event["response"]["status"] != "completed"
                {
                    return None;
                }
                if !self.guard.suffix.is_empty() {
                    out.push(delta(&self.guard.suffix))
                }
                out.push(
                    json!({"type":"response.done","response":{"status":"completed"}}).to_string(),
                );
                self.phase = Phase::Closed;
            }
            (
                Phase::Active | Phase::TextDone,
                "response.output_item.added" | "response.output_item.done",
            ) => {
                if event["response_id"] != self.id || event["item"]["type"] != "message" {
                    return None;
                }
            }
            (
                Phase::Active | Phase::TextDone,
                "response.content_part.added" | "response.content_part.done",
            ) => {
                if event["response_id"] != self.id || event["part"]["type"] != "text" {
                    return None;
                }
            }
            (_, "rate_limits.updated") if self.phase != Phase::Closed => {}
            _ => return None,
        }
        Some(out)
    }
}
