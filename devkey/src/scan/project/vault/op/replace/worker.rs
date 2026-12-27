//! ShipKey 5f0f7d6 src/targets/cloudflare.ts (MIT, Copyright (c) 2026
//! chekusu, Inc.). No Wrangler draft fallback or general-purpose API.
use super::*;
use std::time::Duration;
use ureq::{
    Agent,
    http::{HeaderValue, Request as HttpRequest},
};

#[cfg(test)]
mod tests;

const BEFORE: &str = "Worker sync stopped before submission. Check the account, script tag, deployment, binding, 1Password item and confirmations.";
const AFTER: &str = "Worker sync outcome uncertain. A new version may be serving traffic. Inspect Cloudflare deployment history and bindings before any retry. No rollback attempted.";

fn hex_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && id.bytes().any(|c| c != b'0')
}

pub(super) struct Request<'a> {
    action: &'a str,
    worker: &'a str,
    account: &'a str,
    tag: &'a str,
    name: &'a str,
    item_id: &'a str,
    target: Target<'a>,
}

impl<'a> Request<'a> {
    pub(super) fn new(config: &'a Value, args: &'a [String]) -> Result<Self> {
        let [
            action,
            env,
            worker,
            account,
            tag,
            name,
            field,
            op_account,
            vault,
            item_id,
        ] = args
        else {
            bail!(BEFORE)
        };
        ensure!(
            matches!(action.as_str(), "check" | "create" | "replace")
                && valid_id(item_id)
                && hex_id(account)
                && hex_id(tag)
                && account != tag,
            BEFORE
        );
        destination::sync_mapping("cloudflare", config, env, worker, name, field)?;
        let target = Target::from_config(config, Backend::Op, env, field, op_account, vault)?;
        Ok(Self {
            action,
            worker,
            account,
            tag,
            name,
            item_id,
            target,
        })
    }
}

// Production accepts neither a URL nor a command path. Tests cannot select
// the live service. Each request uses a new connection, including the PUT.
struct Worker<'a> {
    r: &'a Request<'a>,
    token: Zeroizing<Vec<u8>>,
    #[cfg(test)]
    server: Option<std::net::SocketAddr>,
}

enum Call<'a> {
    Service,
    Deployments,
    Versions,
    Version(uuid::Uuid),
    Names,
    Put(&'a str),
}

#[derive(Serialize)]
struct Payload<'a> {
    name: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

impl<'a> Worker<'a> {
    fn new(r: &'a Request<'a>, token: Zeroizing<Vec<u8>>) -> Self {
        Self {
            r,
            token,
            #[cfg(test)]
            server: None,
        }
    }

    fn call(&self, call: Call) -> Result<Value> {
        let r = self.r;
        let script = format!("scripts/{}", r.worker);
        let mut data = Zeroizing::new(Vec::with_capacity(2048));
        let (method, path) = match call {
            Call::Service => ("GET", format!("services/{}", r.worker)),
            Call::Deployments => ("GET", format!("{script}/deployments")),
            Call::Versions => ("GET", format!("{script}/versions")),
            Call::Version(id) => ("GET", format!("{script}/versions/{id}")),
            Call::Names => ("GET", format!("{script}/secrets")),
            Call::Put(value) => {
                ensure!(valid_secret(value.as_bytes()), BEFORE);
                serde_json::to_writer(
                    &mut *data,
                    &Payload {
                        name: r.name,
                        kind: "secret_text",
                        text: value,
                    },
                )?;
                ("PUT", format!("{script}/secrets"))
            }
        };
        #[cfg(not(test))]
        let host = "https://api.cloudflare.com";
        #[cfg(test)]
        let host = {
            let server = self
                .server
                .filter(|a| a.ip().is_loopback())
                .context(BEFORE)?;
            format!("http://{server}")
        };
        let config = Agent::config_builder()
            .proxy(None)
            .https_only(!cfg!(test))
            .max_redirects(0)
            .max_idle_connections(0)
            .max_response_header_size(16384)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(15)))
            .build();
        ensure!(
            (20..=256).contains(&self.token.len())
                && self
                    .token
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b)),
            BEFORE
        );
        let bearer = Zeroizing::new(format!("Bearer {}", std::str::from_utf8(&self.token)?));
        let mut auth = HeaderValue::from_str(&bearer)?;
        auth.set_sensitive(true);
        let mut builder = HttpRequest::builder()
            .method(method)
            .uri(format!(
                "{host}/client/v4/accounts/{}/workers/{path}",
                r.account
            ))
            .header("authorization", auth)
            .header("accept", "application/json")
            .header("user-agent", "DevKey-worker-sync/0.1")
            .header("cache-control", "no-store, no-cache")
            .header("accept-encoding", "identity");
        if method == "PUT" {
            builder = builder.header("content-type", "application/json");
        }
        let mut response = Agent::new_with_config(config).run(builder.body(data.as_slice())?)?;
        ensure!(
            response.status().as_u16() == 200
                && response.body().mime_type() == Some("application/json")
                && response
                    .headers()
                    .get("content-encoding")
                    .is_none_or(|v| v == "identity"),
            BEFORE
        );
        let raw = Zeroizing::new(
            response
                .body_mut()
                .with_config()
                .limit(LIMIT as u64)
                .read_to_vec()?,
        );
        let mut envelope = draft::unique_json(&raw)?;
        ensure!(
            envelope["success"] == true
                && envelope["errors"].as_array().is_some_and(Vec::is_empty)
                && !envelope["result"].is_null(),
            BEFORE
        );
        if matches!(call, Call::Names)
            && let Some(info) = envelope.get("result_info")
        {
            let count = envelope["result"].as_array().context(BEFORE)?.len();
            ensure!(
                info["total_count"] == count && info["count"] == count && info["page"] == 1,
                BEFORE
            );
        }
        Ok(envelope["result"].take())
    }
}

fn identifier(value: &Value) -> Result<uuid::Uuid> {
    let raw = value.as_str().context(BEFORE)?;
    let id = uuid::Uuid::parse_str(raw)?;
    ensure!(!id.is_nil() && raw == id.to_string(), BEFORE);
    Ok(id)
}

#[derive(PartialEq)]
struct State {
    deployment: uuid::Uuid,
    previous: Option<uuid::Uuid>,
    version: uuid::Uuid,
    number: u64,
    bindings: BTreeMap<String, String>,
}

fn binding_list(rows: &Value, secrets_only: bool) -> Result<BTreeMap<String, String>> {
    let mut bindings = BTreeMap::new();
    let mut folded = BTreeSet::new();
    for row in rows.as_array().context(BEFORE)? {
        let name = row["name"].as_str().context(BEFORE)?;
        let kind = row["type"].as_str().context(BEFORE)?;
        ensure!(
            field_name(name) && field_name(kind) && folded.insert(name.to_ascii_uppercase()),
            BEFORE
        );
        if secrets_only {
            ensure!(
                kind == "secret_text" && row.as_object().is_some_and(|m| m.len() == 2),
                BEFORE
            );
        }
        bindings.insert(name.to_owned(), kind.to_owned());
    }
    Ok(bindings)
}

impl sync::Destination for Worker<'_> {
    type State = State;
    const BEFORE: &'static str = BEFORE;
    const AFTER: &'static str = AFTER;

    fn observe(&self) -> Result<State> {
        let service = self.call(Call::Service)?;
        ensure!(
            service["id"] == self.r.worker
                && service["default_environment"]["script"]["tag"] == self.r.tag,
            BEFORE
        );
        let history = self.call(Call::Deployments)?;
        let rows = history["deployments"].as_array().context(BEFORE)?;
        let current = rows.first().context(BEFORE)?;
        let deployment = identifier(&current["id"])?;
        let previous = rows.get(1).map(|v| identifier(&v["id"])).transpose()?;
        let [split] = current["versions"].as_array().context(BEFORE)?.as_slice() else {
            bail!(BEFORE)
        };
        ensure!(
            Some(deployment) != previous
                && current["strategy"] == "percentage"
                && split["percentage"].as_f64() == Some(100.0),
            BEFORE
        );
        let version = identifier(&split["version_id"])?;
        let versions = self.call(Call::Versions)?;
        let latest = versions["items"]
            .as_array()
            .and_then(|v| v.first())
            .context(BEFORE)?;
        ensure!(identifier(&latest["id"])? == version, BEFORE);
        let number = latest["number"]
            .as_u64()
            .filter(|n| *n > 0 && *n < u64::MAX)
            .context(BEFORE)?;
        let details = self.call(Call::Version(version))?;
        ensure!(
            identifier(&details["id"])? == version && details["number"] == number,
            BEFORE
        );
        let bindings = binding_list(&details["resources"]["bindings"], false)?;
        let secrets = binding_list(&self.call(Call::Names)?, true)?;
        let expected = bindings
            .iter()
            .filter(|(_, k)| k.as_str() == "secret_text")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<BTreeMap<_, _>>();
        ensure!(
            expected == secrets
                && bindings
                    .iter()
                    .all(|(name, kind)| !name.eq_ignore_ascii_case(self.r.name)
                        || (name == self.r.name && kind == "secret_text")),
            BEFORE
        );
        Ok(State {
            deployment,
            previous,
            version,
            number,
            bindings,
        })
    }
    fn fingerprint(&self, state: &State) -> Result<String> {
        Ok(crate::policy::digest(&serde_json::to_vec(&(
            state.deployment.to_string(),
            state.previous.map(|v| v.to_string()),
            state.version.to_string(),
            state.number,
            &state.bindings,
        ))?))
    }
    fn exists(&self, state: &State) -> bool {
        state.bindings.contains_key(self.r.name)
    }
    fn label(&self) -> String {
        let r = self.r;
        format!(
            "Cloudflare account {} / Worker {} (script tag {}) / {}",
            r.account, r.worker, r.tag, r.name
        )
    }
    fn confirmation(&self, action: &str, state: &State) -> (String, String) {
        (
            format!(
                "Deployment {} / version {} (#{}). This can immediately publish a new live version using the secret.",
                state.deployment, state.version, state.number
            ),
            format!(
                "PUBLISH {} {} {} {}",
                action.to_ascii_uppercase(),
                self.r.worker,
                self.r.name,
                &self.r.tag[24..]
            ),
        )
    }
    fn submit(&self, value: &str) -> Result<()> {
        let reply = self.call(Call::Put(value))?;
        ensure!(
            reply == json!({"type":"secret_text","name":self.r.name}),
            AFTER
        );
        Ok(())
    }
    fn confirmed(&self, before: &State, after: &State) -> bool {
        let mut expected = before.bindings.clone();
        expected.insert(self.r.name.to_owned(), "secret_text".to_owned());
        after.previous == Some(before.deployment)
            && after.version != before.version
            && after.number == before.number + 1
            && after.bindings == expected
    }
    fn report(&self) -> Value {
        json!({"target":"cloudflare","singleActiveVersion":true})
    }
}

fn execute(
    worker: &Worker,
    op: &impl Editor,
    tracking: batch::Tracking,
    unchanged: impl FnMut() -> bool,
    prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let r = worker.r;
    sync::execute(
        worker,
        r.action,
        (&r.target, r.item_id),
        op,
        tracking,
        unchanged,
        prompt,
    )
}

#[cfg(target_os = "macos")]
fn credential(r: &Request, purpose: &str) -> Result<Zeroizing<Vec<u8>>> {
    let prompt = crate::model_key::hidden_prompt;
    let message = format!(
        "Cloudflare {} / Worker {} / tag {} / {} / {}. Enter a short-lived restricted Cloudflare API token for this test (hidden): ",
        r.account, r.worker, r.tag, purpose, r.name
    );
    let token = prompt(&message).map_err(|_| anyhow::anyhow!(BEFORE))?;
    Ok(token)
}

#[cfg(target_os = "macos")]
pub(super) fn review(config: &Value, args: &[String]) -> Result<Option<batch::Observation>> {
    let r = Request::new(config, args)?;
    let token = credential(&r, "review metadata only")?;
    ensure!(!token.is_empty(), BEFORE);
    Ok(batch::observe(&Worker::new(&r, token)))
}

#[cfg(target_os = "macos")]
pub(super) fn visit(
    config: &Value,
    args: &[String],
    op: &impl Editor,
    journal: Option<&batch::Journal>,
) -> Result<Value> {
    let r = Request::new(config, args)?;
    let worker = Worker::new(&r, credential(&r, r.action)?);
    batch::visit(
        &worker,
        r.action,
        (&r.target, r.item_id),
        config,
        op,
        journal,
        crate::model_key::hidden_prompt,
    )
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(args: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(BEFORE))?;
    let (args, tracking) =
        batch::Tracking::parse(&config, "cloudflare", args).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let r = Request::new(&config, args).map_err(|_| anyhow::anyhow!(BEFORE))?;
    if matches!(tracking, batch::Tracking::Record(_)) {
        batch::available(None)?;
    }
    let op = client::Op::local(r.target.account).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let prompt = crate::model_key::hidden_prompt;
    let token = credential(&r, r.action)?;
    let report = execute(
        &Worker::new(&r, token),
        &op,
        tracking,
        || active().is_ok_and(|v| v.0 == config),
        prompt,
    )?;
    println!("{report}");
    Ok(())
}
