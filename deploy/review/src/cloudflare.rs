//! One narrowly scoped accounts version. This module deliberately has no
//! deployment, settings, traffic, DNS, secrets or general HTTP interface.
use crate::{github, now, package, state::Build};
use anyhow::{Context, Result, ensure};
use devkey_protocol::deployment::{Rule, Stage, digest, valid_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Cursor, Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use zeroize::Zeroizing;
use zip::ZipArchive;

pub(super) mod recovery;
const GROUP: &str = "Individual Workers Editor";
fn credential(v: &str) -> bool {
    (20..=256).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn hex(v: &str) -> bool {
    v.len() == 32
        && v.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && v.bytes().any(|b| b != b'0')
}
fn version_id(v: &str) -> bool {
    v.len() == 36
        && [8, 13, 18, 23].iter().all(|&i| v.as_bytes()[i] == b'-')
        && hex(&v.replace('-', ""))
}
fn timestamp(t: u64) -> Result<String> {
    Ok(OffsetDateTime::from_unix_timestamp(t.try_into()?)?.format(&Rfc3339)?)
}
pub(super) enum Call<'a> {
    Groups,
    List(u8),
    Details(&'a str),
    Issue(&'a [u8]),
    Delete(&'a str),
    Read(&'a str, &'a str),
    Upload(&'a str, &'a str, &'a str, &'a [u8]),
}
pub(super) trait Api {
    fn clock(&self) -> Result<u64> {
        now()
    }
    fn call(&mut self, op: Call<'_>) -> Result<Value>;
}
pub(super) struct Client {
    root: String,
    issuer: Zeroizing<String>,
}
impl Client {
    fn new(scope: &Stage, token: &str) -> Result<Self> {
        scope.validate()?;
        ensure!(credential(token), "invalid issuer");
        Ok(Self {
            root: format!(
                "https://api.cloudflare.com/client/v4/accounts/{}",
                scope.account
            ),
            issuer: Zeroizing::new(token.into()),
        })
    }
    pub fn connect(scope: &Stage) -> Result<Self> {
        use std::os::unix::fs::FileTypeExt;
        scope.validate()?;
        let stdin = io::stdin();
        use std::os::fd::AsFd;
        let file = File::from(stdin.as_fd().try_clone_to_owned()?);
        ensure!(
            file.metadata()?.file_type().is_fifo(),
            "issuer requires a private pipe"
        );
        let mut bytes = Zeroizing::new(Vec::with_capacity(258));
        file.take(258).read_to_end(&mut bytes)?;
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        let token = std::str::from_utf8(&bytes)?;
        Self::new(scope, token)
    }
}
impl Client {
    fn request<'a>(&self, op: Call<'a>) -> Result<ureq::http::Request<&'a [u8]>> {
        use ureq::http::{HeaderValue, Request};
        let mut builder = Request::builder()
            .header("User-Agent", "DevKey-review/0.1")
            .header("Accept", "application/json")
            .header("Accept-Encoding", "identity")
            .header("Cache-Control", "no-cache, no-store");
        let issuer = self.issuer.as_str();
        let (method, path, key, body) = match op {
            Call::Groups => ("GET", "tokens/permission_groups".into(), issuer, &[][..]),
            Call::List(page) => (
                "GET",
                format!("tokens?per_page=50&page={page}"),
                issuer,
                &[][..],
            ),
            Call::Details(id) => ("GET", format!("tokens/{id}"), issuer, &[][..]),
            Call::Issue(bytes) => {
                builder = builder.header("Content-Type", "application/json");
                ("POST", "tokens".into(), issuer, bytes)
            }
            Call::Delete(id) => ("DELETE", format!("tokens/{id}"), issuer, &[][..]),
            Call::Read(key, path) => ("GET", format!("workers/{path}"), key, &[][..]),
            Call::Upload(key, worker, boundary, bytes) => {
                builder = builder.header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                );
                (
                    "POST",
                    format!("workers/scripts/{worker}/versions?bindings_inherit=strict"),
                    key,
                    bytes,
                )
            }
        };
        let token = Zeroizing::new(format!("Bearer {key}"));
        let mut auth = HeaderValue::from_str(&token)?;
        auth.set_sensitive(true);
        Ok(builder
            .method(method)
            .uri(format!("{}/{path}", self.root))
            .header("Authorization", auth)
            .body(body)?)
    }
}
impl Api for Client {
    fn call(&mut self, op: Call<'_>) -> Result<Value> {
        let deleting = matches!(op, Call::Delete(_));
        let check_time = matches!(op, Call::Groups | Call::List(_) | Call::Details(_));
        let listing = matches!(op, Call::List(_));
        let mut res = github::api_client(false).run(self.request(op)?)?;
        // Check the provider clock before issuing. Never let a missing or
        // stale Date header on a mint response suppress child cleanup.
        if check_time {
            let date = httpdate::parse_http_date(
                res.headers()
                    .get("date")
                    .context("missing date")?
                    .to_str()?,
            )?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
            ensure!(date.abs_diff(now()?) <= 10, "provider clock drift");
        }
        ensure!(
            res.body().mime_type() == Some("application/json")
                && res
                    .headers()
                    .get("content-encoding")
                    .is_none_or(|v| v == "identity"),
            "unexpected API response"
        );
        let raw = Zeroizing::new(
            res.body_mut()
                .with_config()
                .limit(256 * 1024)
                .read_to_vec()?,
        );
        let mut reply: Value = serde_json::from_slice(&raw)?;
        if deleting && res.status().as_u16() == 404 && reply["success"] == false {
            return Ok(Value::Null);
        }
        ensure!(
            res.status().is_success() && reply["success"] == true && !reply["result"].is_null(),
            "provider refused"
        );
        if listing {
            return Ok(reply);
        }
        Ok(reply["result"].take())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Report {
    token_name: String,
    token_id: Option<String>,
    expires_on: String,
    version: Option<String>,
    upload: Upload,
    cleanup: Cleanup,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovered_at: Option<u64>,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Upload {
    NotAttempted,
    Unknown,
    Verified,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Cleanup {
    Unknown,
    Confirmed,
    Absent,
}
impl Report {
    fn save(&self, dir: &Path, id: &str, first: bool) -> Result<()> {
        let path = dir.join(format!("{id}.stage.json"));
        let mut f = NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut f, self)?;
        f.as_file().sync_all()?;
        if first {
            f.persist_noclobber(path)?;
        } else {
            f.persist(path)?;
        }
        File::open(dir)?.sync_all()?;
        Ok(())
    }
}
pub(super) fn status(dir: &Path, id: &str) -> Result<Value> {
    Ok(serde_json::to_value(read_report(dir, id)?)?)
}
fn read_report(dir: &Path, id: &str) -> Result<Option<Report>> {
    ensure!(valid_id(id), "bad id");
    let path = dir.join(format!("{id}.stage.json"));
    if !path.try_exists()? {
        return Ok(None);
    }
    let r: Report = serde_json::from_slice(&crate::read(&path, true)?)?;
    ensure!(
        r.token_name == format!("devkey-stage-{id}")
            && r.token_id.as_deref().is_none_or(hex)
            && r.version.as_deref().is_none_or(version_id)
            && OffsetDateTime::parse(&r.expires_on, &Rfc3339).is_ok(),
        "invalid report"
    );
    Ok(Some(r))
}

fn editor(api: &mut impl Api) -> Result<String> {
    let groups = api.call(Call::Groups)?;
    let mut matches = groups
        .as_array()
        .context("groups")?
        .iter()
        .filter(|g| g["name"] == GROUP);
    let group = matches
        .next()
        .and_then(|g| g["id"].as_str())
        .filter(|id| hex(id))
        .context("missing individual role")?;
    ensure!(matches.next().is_none(), "ambiguous role");
    Ok(group.to_owned())
}
fn resource(scope: &Stage) -> Value {
    json!({(format!("com.cloudflare.api.account.{}",scope.account)):{
        (format!("com.cloudflare.edge.worker.script.{}",scope.script)):"*"
    }})
}
fn exact_policy(policies: &Value, group: &str, resources: &Value) -> bool {
    let p = &policies[0];
    policies.as_array().is_some_and(|a| a.len() == 1)
        && p["effect"] == "allow"
        && p["permission_groups"]
            .as_array()
            .is_some_and(|a| a.len() == 1 && a[0]["id"] == group)
        && p["resources"] == *resources
}

pub(super) struct Plan<'a> {
    scope: &'a Stage,
    worker: &'a str,
    id: &'a str,
    boundary: String,
    form: Vec<u8>,
}
impl<'a> Plan<'a> {
    pub fn new(
        rule: &'a Rule,
        scope: &'a Stage,
        id: &'a str,
        b: &Build,
        data: &[u8],
    ) -> Result<Self> {
        rule.validate()?;
        scope.validate()?;
        ensure!(
            valid_id(id) && b.attempt == 1 && digest(data) == b.artifact,
            "different build"
        );
        package::check(data, &b.sha)?;
        let mut zip = ZipArchive::new(Cursor::new(data))?;
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).map_err(|_| anyhow::anyhow!("no entropy"))?;
        let boundary = format!("dk{:032x}", u128::from_be_bytes(random));
        let meta = json!({"main_module":"index.js","compatibility_date":"2026-03-01",
            "bindings":[
                {"type":"plain_text","name":"AUDIENCE","text":format!("https://{}",rule.host)},
                {"type":"plain_text","name":"REGISTRATION","text":"closed"},
                {"type":"d1","name":"DB","database_id":scope.database},
                {"type":"ratelimit","name":"AUTH_LIMIT","namespace_id":scope.namespace,"simple":{"limit":30,"period":60}}
            ],"annotations":{"workers/message":format!("DevKey {id} {}",b.sha)}});
        let mut form = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"metadata\"\r\n\r\n{meta}\r\n"
        )
        .into_bytes();
        for (name, kind) in [
            ("index.js", "application/javascript+module"),
            ("index_bg.wasm", "application/wasm"),
        ] {
            write!(
                form,
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{name}\"\r\nContent-Type: {kind}\r\n\r\n"
            )?;
            let mut entry = zip.by_name(&format!("build/{name}"))?;
            let start = form.len();
            let n = entry.read_to_end(&mut form)?;
            ensure!(
                n as u64 == entry.size()
                    && !form[start..]
                        .windows(boundary.len())
                        .any(|w| w == boundary.as_bytes()),
                "bad part"
            );
            form.extend_from_slice(b"\r\n");
        }
        write!(form, "--{boundary}--\r\n")?;
        Ok(Self {
            scope,
            worker: &rule.worker,
            id,
            boundary,
            form,
        })
    }
    pub fn upload(
        self,
        dir: &Path,
        mut api: impl Api,
        started: u64,
        deadline: u64,
    ) -> Result<Report> {
        let group = editor(&mut api)?;
        let resources = resource(self.scope);
        let id = self.id;
        let start = api.clock()?;
        let until = deadline.min(start + 120);
        ensure!(start >= started && until >= start + 45, "short window");
        let mut report = Report {
            token_name: format!("devkey-stage-{id}"),
            token_id: None,
            expires_on: timestamp(until)?,
            version: None,
            upload: Upload::NotAttempted,
            cleanup: Cleanup::Unknown,
            recovered_at: None,
        };
        let body = serde_json::to_vec(
            &json!({"name":report.token_name,"expires_on":report.expires_on,
            "policies":[{"effect":"allow","permission_groups":[{"id":group}],"resources":resources}]}),
        )?;
        // A failed/ambiguous POST must never be retried. Record the name and
        // deadline even if the connection dies before returning a child ID.
        report.save(dir, id, true)?;
        live(&api, start, until)?;
        let mut issued = api.call(Call::Issue(&body))?;
        let key = match issued.get_mut("value").map(Value::take) {
            Some(Value::String(key)) => Zeroizing::new(key),
            _ => Zeroizing::default(),
        };
        let child = issued["id"]
            .as_str()
            .filter(|s| hex(s))
            .context("unknown token")?;
        report.token_id = Some(child.into());
        // From here on every failure, including a failed checkpoint, must
        // still attempt deletion. Never use the issuer for Worker requests.
        let result = (|| -> Result<()> {
            report.save(dir, id, false)?;
            ensure!(credential(&key), "missing child");
            if let Some(policies) = issued.get("policies") {
                ensure!(
                    exact_policy(policies, &group, &resources),
                    "issued scope mismatch"
                );
            }
            if let Some(v) = issued.get("expires_on") {
                ensure!(
                    OffsetDateTime::parse(v.as_str().context("expiry")?, &Rfc3339)?
                        == OffsetDateTime::from_unix_timestamp(until.try_into()?)?,
                    "wrong expiry"
                );
            }
            ensure!(
                issued.get("name").is_none_or(|n| n == &report.token_name),
                "wrong name"
            );
            let worker = self.worker;
            live(&api, start, until)?;
            let svc = api.call(Call::Read(&key, &format!("services/{worker}")))?;
            ensure!(
                svc["default_environment"]["script"]["tag"] == self.scope.script,
                "wrong script"
            );
            live(&api, start, until)?;
            let sub = api.call(Call::Read(&key, &format!("scripts/{worker}/subdomain")))?;
            ensure!(
                sub["enabled"] == false && sub["previews_enabled"] == false,
                "public preview possible"
            );
            report.upload = Upload::Unknown;
            report.save(dir, id, false)?;
            live(&api, start, until)?;
            let version = api.call(Call::Upload(&key, worker, &self.boundary, &self.form))?;
            let v = version["id"]
                .as_str()
                .filter(|v| version_id(v))
                .context("unknown version")?;
            report.version = Some(v.into());
            report.save(dir, id, false)?;
            live(&api, start, until)?;
            let check = api.call(Call::Read(&key, &format!("scripts/{worker}/versions/{v}")))?;
            ensure!(check["id"] == v, "version mismatch");
            report.upload = Upload::Verified;
            Ok(())
        })();
        drop(key);
        let cleanup = api.call(Call::Delete(child));
        report.cleanup = match cleanup {
            Ok(value) if value["id"] == child => Cleanup::Confirmed,
            Ok(Value::Null) => Cleanup::Absent,
            _ => Cleanup::Unknown,
        };
        report.save(dir, id, false)?;
        result?;
        ensure!(
            matches!(report.cleanup, Cleanup::Confirmed),
            "cleanup unconfirmed"
        );
        Ok(report)
    }
}
fn live(api: &impl Api, start: u64, end: u64) -> Result<()> {
    let at = api.clock()?;
    ensure!(
        at >= start && at + 12 < end,
        "expired, rollback or insufficient time"
    );
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
