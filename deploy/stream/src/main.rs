//! One explicit paid text request. The gateway enforces its own revocation
//! feed. Never log the bearer, input, provider diagnostics or partial output.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_edge::chat::{self, Target};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use serde_json::json;
use std::{
    env,
    io::{self, IsTerminal, Read},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use ureq::{Agent, http::HeaderValue};
use zeroize::{Zeroize, Zeroizing};

const USAGE: &str = "Use devkey-stream inspect|send-approved HOST ENV MODE MODEL ISSUER_PUBLIC_KEY. See deploy/stream/README.md.";
const DENIED: &str = "Invalid stream configuration, input or grant. Nothing sent.";
const LOST: &str = "Stream unavailable, incomplete or expired. Usage may have been billed. Do not retry automatically.";
type Result<T> = std::result::Result<T, &'static str>;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

struct Config<'a> {
    target: Target,
    provider: &'static str,
    url: String,
    model: &'a str,
    environment: &'a str,
    key: VerifyingKey,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    v: u8,
    gid: String,
    env: String,
    iat: u64,
    exp: u64,
    p: [String; 1],
    aud: String,
    #[serde(rename = "kid")]
    _kid: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Input {
    grant: String,
    text: String,
    max_tokens: u8,
}
impl Drop for Input {
    fn drop(&mut self) {
        self.grant.zeroize();
        self.text.zeroize();
    }
}
impl<'a> Config<'a> {
    fn new(
        host: &str,
        environment: &'a str,
        mode: &str,
        model: &'a str,
        issuer: &str,
    ) -> Option<Self> {
        if !host
            .rsplit('.')
            .next()?
            .bytes()
            .all(|b| b.is_ascii_lowercase())
        {
            return None;
        }
        let target = Target::from_mode(mode)?;
        let route = target.route(host, environment, issuer)?;
        let provider = route.provider().name();
        let url = format!("https://{host}/{provider}/v1/chat/completions");
        let key = VerifyingKey::from_bytes(&B64.decode(issuer).ok()?.try_into().ok()?).ok()?;
        if !route.matches(&url) || !target.valid_model(model) || key.is_weak() {
            return None;
        }
        Some(Self {
            target,
            provider,
            url,
            model,
            environment,
            key,
        })
    }
    fn inspect(&self) -> String {
        json!({"method":"POST","audience":self.url,"environment":self.environment,
            "provider":self.provider,"model":self.model,"issuer":B64.encode(self.key.as_bytes()),
            "upstream":self.target.endpoint(),"maxTokens":64,"mayBill":true})
        .to_string()
    }
    // Require a single provider and scalar audience even when a gateway
    // accepts a list. No signing, renewal or authorization cache here.
    fn verify(&self, token: &str, at: u64) -> Option<u64> {
        if token.len() > 8192 {
            return None;
        }
        let (signed, sig) = token.rsplit_once('.')?;
        let sig = Signature::from_slice(&B64.decode(sig).ok()?).ok()?;
        self.key.verify_strict(signed.as_bytes(), &sig).ok()?;
        let raw = B64.decode(signed.strip_prefix("sk1.")?).ok()?;
        let claims: Claims = serde_json::from_slice(&raw).ok()?;
        (raw.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{')
            && claims.v == 1
            && claims.gid.starts_with("cg-")
            && (4..=128).contains(&claims.gid.len())
            && claims
                .gid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && claims.env == self.environment
            && claims.p == [self.provider]
            && claims.aud == self.url
            && claims.iat <= at
            && at < claims.exp
            && claims.exp - claims.iat <= 120)
            .then_some(claims.exp)
    }
    fn body(&self, input: &Input) -> Option<Zeroizing<String>> {
        if input.text.contains(&input.grant)
            || input.text.contains("sk1.")
            || input.text.contains("sk-")
        {
            return None;
        }
        let limit = if self.target == Target::Openai {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        let raw = Zeroizing::new(
            json!({"model":self.model,"stream":true,(limit):input.max_tokens,
            "messages":[{"role":"user","content":input.text}]})
            .to_string(),
        );
        chat::request_for(self.target, raw.as_bytes(), self.model).map(Zeroizing::new)
    }
}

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
fn answer(bytes: &[u8], model: &str) -> Option<String> {
    if bytes.len() > chat::MAX_STREAM {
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

#[derive(Default)]
struct Transport {
    #[cfg(test)]
    loopback: Option<std::net::SocketAddr>,
}
impl Transport {
    fn send(&self, c: &Config, input: &Input) -> Result<String> {
        let expires = c.verify(&input.grant, now()).ok_or(DENIED)?;
        let body = c.body(input).ok_or(DENIED)?;
        let mut auth = HeaderValue::from_str(&Zeroizing::new(format!("Bearer {}", input.grant)))
            .map_err(|_| DENIED)?;
        auth.set_sensitive(true);
        let cfg = Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .max_response_header_size(16384)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(35)));
        let url = c.url.as_str();
        #[cfg(test)]
        let (url, cfg) = match self.loopback {
            Some(a) if a.ip().is_loopback() => (
                format!("http://{a}/{}", url.strip_prefix("https://").ok_or(DENIED)?),
                cfg.https_only(false),
            ),
            Some(_) => return Err(DENIED),
            None => (url.to_owned(), cfg),
        };
        let agent = Agent::new_with_config(cfg.build());
        if now() >= expires {
            return Err(DENIED);
        }
        let mut res = agent
            .post(url)
            .header("authorization", auth)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .header("accept-encoding", "identity")
            .header("cache-control", "no-store")
            .send(body.as_bytes())
            .map_err(|_| LOST)?;
        if res.status() != 200
            || res.headers().contains_key("content-encoding")
            || res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                != Some("text/event-stream")
        {
            return Err(LOST);
        }
        let bytes = Zeroizing::new(
            res.body_mut()
                .with_config()
                .limit(chat::MAX_STREAM as u64)
                .read_to_vec()
                .map_err(|_| LOST)?,
        );
        let result = answer(&bytes, c.model).ok_or(LOST)?;
        if now() >= expires {
            return Err(LOST);
        }
        Ok(result)
    }
}

fn run() -> Result<String> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let [action, host, environment, mode, model, issuer] = args.as_slice() else {
        return Err(USAGE);
    };
    let cfg = Config::new(host, environment, mode, model, issuer).ok_or(DENIED)?;
    match action.as_str() {
        "inspect" => Ok(cfg.inspect()),
        "send-approved" if !io::stdin().is_terminal() => {
            let mut data = Zeroizing::new(Vec::new());
            io::stdin()
                .lock()
                .take(24577)
                .read_to_end(&mut data)
                .map_err(|_| DENIED)?;
            if data.len() > 24576 || data.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
                return Err(DENIED);
            }
            let input = serde_json::from_slice(&data).map_err(|_| DENIED)?;
            Transport::default().send(&cfg, &input)
        }
        _ => Err(USAGE),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
