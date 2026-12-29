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
const BAD_LINK: &str = "Use one ca- ID, the configured approval page link, or its waiting line.";
const FAILED: &str = "Deployment status unavailable. Check the configured issuer and repository. No approval can be inferred.";

fn tool() -> Value {
    json!({
        "name":"check_deploy",
        "description":"Check one ShipKey deployment approval for the configured GitHub or Hayabuild repository. Sends only its ID. A snapshot, never authority to deploy. Only a person can approve. Never retry automatically.",
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":true},
        "inputSchema":{"type":"object","properties":{"link":{"type":"string","minLength":27,"maxLength":2048,"description":"One ca- ID, deployment link or Waiting for a passkey approval line. No tokens or other log data."}},"required":["link"],"additionalProperties":false}
    })
}

#[derive(Clone)]
pub(super) struct Site {
    base: String,
    page: String,
    repository: String,
    source: Source,
    show_target: bool,
    #[cfg(test)]
    local: Option<std::net::SocketAddr>,
}

#[derive(Clone)]
enum Source {
    Github,
    Hayabuild { repo_url: String, workflow: String },
}

fn hayabuild_path(repository: &str) -> Option<&str> {
    // ShipKey preserves the optional source in the repository name, but
    // removes it when it builds the repository URL on the configured forge.
    let path = if let Some((source, path)) = repository.split_once(':') {
        if !source.starts_with(|c: char| c.is_ascii_lowercase())
            || source.len() > 31
            || !source
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return None;
        }
        path
    } else {
        repository
    };
    let (owner, repo) = path.split_once('/')?;
    (label(owner, 100, b"-_.") && label(repo, 100, b"-_.")).then_some(path)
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
    repo_url: Option<String>,
    sha: String,
    workflow: String,
    expires_at: String,
}

impl Site {
    pub(super) fn parse(args: &[String]) -> Result<Self> {
        let [base, repository, options @ ..] = args else {
            anyhow::bail!(
                "deploy-mcp HTTPS_ISSUER REPOSITORY [--hayabuild HTTPS_GIT_SERVER CHECK] [--approval-page HTTPS_URL] [--show-target]"
            );
        };
        ensure!(
            valid_base(base),
            "Expected a lowercase HTTPS issuer host and optional base path without a trailing slash"
        );
        let (source, rest) = match options {
            [flag, git, check, rest @ ..] if flag == "--hayabuild" => {
                let path = hayabuild_path(repository)
                    .ok_or_else(|| anyhow::anyhow!("Expected Hayabuild [source:]OWNER/REPO"))?;
                ensure!(
                    valid_base(git) && label(check, 40, b"-_."),
                    "Invalid Git server or Hayabuild check"
                );
                (
                    Source::Hayabuild {
                        repo_url: format!("{git}/{path}"),
                        workflow: format!("hayabuild.json#{check}"),
                    },
                    rest,
                )
            }
            _ => {
                ensure!(
                    repository
                        .split_once('/')
                        .is_some_and(|(owner, repo)| label(owner, 39, b"-")
                            && !owner.starts_with('-')
                            && !owner.ends_with('-')
                            && label(repo, 100, b"-_.")),
                    "Expected GitHub OWNER/REPO"
                );
                (Source::Github, options)
            }
        };
        // Explicit opt-in because even discovery can disclose internal
        // repository names and private hostnames to the MCP client.
        let (rest, show_target) = match rest {
            [args @ .., flag] if flag == "--show-target" => (args, true),
            _ => (rest, false),
        };
        // Only the issuer receives requests. The separately pinned page
        // is for matching the log line and rebuilding the operator's link.
        let page = match rest {
            [] => format!("{base}/deploy"),
            [flag, url] if flag == "--approval-page" => {
                ensure!(
                    valid_base(url.strip_suffix('/').unwrap_or(url)),
                    "Invalid HTTPS approval page"
                );
                if url["https://".len()..].contains('/') {
                    url.clone()
                } else {
                    format!("{url}/")
                }
            }
            _ => anyhow::bail!("Invalid deploy-mcp options"),
        };
        Ok(Self {
            base: base.clone(),
            page,
            repository: repository.clone(),
            source,
            show_target,
            #[cfg(test)]
            local: None,
        })
    }

    pub(super) fn tools(&self) -> Value {
        let mut tools = vec![tool()];
        if self.show_target {
            tools.push(json!({
                "name":"get_deployment",
                "description":"Inspect the locally pinned ShipKey issuer, deployment approval page and repository before sending an approval ID. No server contact. This does not verify the issuer, rule or decision.",
                "annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false},
                "inputSchema":{"type":"object","properties":{},"additionalProperties":false}
            }));
        }
        json!({"tools":tools})
    }

    // The page is a CI approval page. Do not advertise it for a grant,
    // infer an issuer display name or make claims about the remote policy.
    fn target(&self) -> Value {
        let (forge, repo_url, workflow) = match &self.source {
            Source::Github => ("github", None, None),
            Source::Hayabuild { repo_url, workflow } => {
                ("hayabuild", Some(repo_url), Some(workflow))
            }
        };
        json!({
            "scope":"externalDeployLookup", "localOnly":true, "remoteChecked":false,
            "issuer":self.base, "deployApprovalPage":self.page,
            "repository":self.repository,"forge":forge,"repoUrl":repo_url,"workflow":workflow,
            "canApprove":false,"canDeploy":false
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
                .strip_prefix(&self.page)?
                .strip_prefix('#')?
        };
        hex(id.strip_prefix("ca-")?, 24).then_some(id)
    }

    fn snapshot(&self, id: &str, body: &[u8], now: OffsetDateTime) -> Option<Value> {
        // Project only known fields. Never return provider messages, permissions,
        // actor, rule description, HTML or a server-supplied approval URL.
        let row: View = serde_json::from_slice(body).ok()?;
        match &self.source {
            Source::Github => {
                let workflow = row.workflow.strip_prefix(".github/workflows/")?;
                if row.repo_url.is_some()
                    || !self.repository.eq_ignore_ascii_case(&row.repository)
                    || !label(workflow, 255, b"-_.")
                    || !(workflow.ends_with(".yml") || workflow.ends_with(".yaml"))
                {
                    return None;
                }
            }
            Source::Hayabuild { repo_url, workflow } => {
                // ShipKey derives repoUrl from today's rule, even for an old
                // decision. Without ruleCurrent we cannot pin the old forge.
                if !row.rule_current
                    || self.repository != row.repository
                    || row.repo_url.as_ref() != Some(repo_url)
                    || &row.workflow != workflow
                {
                    return None;
                }
            }
        }
        let expiry = OffsetDateTime::parse(&row.expires_at, &Rfc3339).ok()?;
        if row.id != id
            || !hex(&row.sha, 40)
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
            "link":format!("{}#{id}",self.page)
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
        if self.show_target && params["name"] == "get_deployment" {
            if !params.as_object().is_some_and(|m| {
                m.keys()
                    .all(|k| matches!(k.as_str(), "name" | "arguments" | "_meta"))
                    && m.get("arguments").is_none_or(|args| args == &json!({}))
            }) {
                return error("Deployment inspection takes no arguments.");
            }
            let result = self.target();
            return json!({"isError":false,"content":[{"type":"text","text":result.to_string()}],"structuredContent":result});
        }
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
