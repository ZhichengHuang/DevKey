//! Read the public deployment view of one independently managed ShipKey
//! issuer. This process has no local session, credentials or action routes.
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ureq::Agent;
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

const WAITING: &str = "Waiting for a passkey approval: ";
const BAD_LINK: &str =
    "Use one ca- ID, the configured issuer's deployment link, or its waiting line.";
const FAILED: &str = "Deployment status unavailable. Check the configured issuer and repository. No approval can be inferred.";

pub(super) fn tool() -> Value {
    json!({
        "name":"check_deploy",
        "description":"Check one ShipKey GitHub deployment approval on the configured issuer. Sends only its ID. A snapshot, never authority to deploy. Only a person can approve. Never retry automatically.",
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":true},
        "inputSchema":{"type":"object","properties":{"link":{"type":"string","minLength":27,"maxLength":2048,"description":"One ca- ID, deployment link or Waiting for a passkey approval line. No tokens or other log data."}},"required":["link"],"additionalProperties":false}
    })
}

#[derive(Clone)]
pub(super) struct Site {
    base: String,
    repository: String,
    #[cfg(test)]
    local: Option<std::net::SocketAddr>,
}

fn label(s: &str, max: usize, extra: &[u8]) -> bool {
    (1..=max).contains(&s.len())
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(&c))
}

fn valid_base(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("https://") else {
        return false;
    };
    let mut path = rest.split('/');
    let host = path.next().unwrap_or_default();
    base.len() <= 512
        && host.len() <= 253
        && host.contains('.')
        && host
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.starts_with(|c: char| c.is_ascii_lowercase()))
        && !host.bytes().any(|c| c.is_ascii_uppercase())
        && host
            .split('.')
            .all(|s| label(s, 63, b"-") && !s.starts_with('-') && !s.ends_with('-'))
        && path.all(|s| label(s, 128, b"-_"))
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct View {
    id: String,
    status: String,
    rule_current: bool,
    repository: String,
    sha: String,
    workflow: String,
    expires_at: String,
}

impl Site {
    pub(super) fn new(base: &str, repository: &str) -> Result<Self> {
        ensure!(
            valid_base(base),
            "Expected a lowercase HTTPS issuer host and optional base path without a trailing slash"
        );
        ensure!(
            repository
                .split_once('/')
                .is_some_and(|(owner, repo)| label(owner, 39, b"-")
                    && !owner.starts_with('-')
                    && !owner.ends_with('-')
                    && label(repo, 100, b"-_.")),
            "Expected GitHub OWNER/REPO"
        );
        Ok(Self {
            base: base.into(),
            repository: repository.into(),
            #[cfg(test)]
            local: None,
        })
    }

    fn id<'a>(&self, params: &'a Value) -> Option<&'a str> {
        if params["name"] != "check_deploy" {
            return None;
        }
        let args = params["arguments"].as_object()?;
        if args.len() != 1 {
            return None;
        }
        let input = args.get("link")?.as_str()?;
        if input.len() > 2048 || input.chars().any(char::is_control) {
            return None;
        }
        let text = input.trim_matches(' ');
        let id = if text.starts_with("ca-") {
            text
        } else {
            text.strip_prefix(WAITING)
                .unwrap_or(text)
                .strip_prefix(&self.base)?
                .strip_prefix("/deploy#")?
        };
        hex(id.strip_prefix("ca-")?, 24).then_some(id)
    }

    fn snapshot(&self, id: &str, body: &[u8], now: OffsetDateTime) -> Option<Value> {
        // Project only known fields. Never return provider messages, permissions,
        // actor, rule description, HTML or a server-supplied approval URL.
        let row: View = serde_json::from_slice(body).ok()?;
        let workflow = row.workflow.strip_prefix(".github/workflows/")?;
        let expiry = OffsetDateTime::parse(&row.expires_at, &Rfc3339).ok()?;
        if row.id != id
            || !self.repository.eq_ignore_ascii_case(&row.repository)
            || !hex(&row.sha, 40)
            || !label(workflow, 255, b"-_.")
            || !(workflow.ends_with(".yml") || workflow.ends_with(".yaml"))
            || !row.expires_at.ends_with('Z')
            || row.expires_at.len() > 30
        {
            return None;
        }
        match row.status.as_str() {
            "pending" | "approved" => {
                // Match upstream decision windows. Allow modest clock skew
                // on the upper bound, never after the reported expiration.
                let window = if row.status == "pending" { 86400 } else { 3600 };
                if !row.rule_current
                    || expiry <= now
                    || expiry - now > time::Duration::seconds(window + 90)
                {
                    return None;
                }
            }
            "used" | "rejected" | "lapsed" | "expired" => {}
            _ => return None,
        }
        Some(json!({
            "state":row.status,"id":id,"repository":row.repository,"sha":row.sha,
            "workflow":row.workflow,"expiresAt":row.expires_at,"ruleCurrent":row.rule_current,
            "link":format!("{}/deploy#{id}",self.base)
        }))
    }

    fn read(&self, id: &str) -> Option<Value> {
        let config = Agent::config_builder()
            .proxy(None)
            .https_only(true)
            .max_redirects(0)
            .max_response_header_size(16384)
            .timeout_connect(Some(Duration::from_secs(4)))
            .timeout_global(Some(Duration::from_secs(10)));
        let base = &self.base;
        #[cfg(test)]
        let (config, base) = match self.local {
            Some(addr) if addr.ip().is_loopback() => {
                (config.https_only(false), format!("http://{addr}/issuer"))
            }
            Some(_) => return None,
            None => (config, base.to_owned()),
        };
        let agent = Agent::new_with_config(config.build());
        // This exact POST with no action suffix is the upstream read API.
        let mut reply = agent
            .post(format!("{base}/ci/approvals/{id}"))
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .header("cache-control", "no-store")
            .header("accept-encoding", "identity")
            .send("{}")
            .ok()?;
        let headers = reply.headers();
        if reply.status() != 200
            || headers.contains_key("content-encoding")
            || !headers
                .get("content-type")?
                .to_str()
                .ok()?
                .split(';')
                .next()?
                .trim()
                .eq_ignore_ascii_case("application/json")
        {
            return None;
        }
        let body = Zeroizing::new(
            reply
                .body_mut()
                .with_config()
                .limit(65536)
                .read_to_vec()
                .ok()?,
        );
        self.snapshot(id, &body, OffsetDateTime::now_utc())
    }

    pub(super) async fn call(&self, params: &Value) -> Value {
        let error =
            |message: &str| json!({"isError":true,"content":[{"type":"text","text":message}]});
        let Some(id) = self.id(params) else {
            return error(BAD_LINK);
        };
        let site = self.clone();
        let id = id.to_owned();
        match tokio::task::spawn_blocking(move || site.read(&id)).await {
            Ok(Some(result)) => {
                json!({"isError":false,"content":[{"type":"text","text":result.to_string()}],"structuredContent":result})
            }
            _ => error(FAILED),
        }
    }
}
