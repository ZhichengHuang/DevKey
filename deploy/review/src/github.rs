//! Public GitHub.com metadata only. The archive stays on the operator's
//! machine. Never send credentials or follow redirects.
use crate::{LIMIT, now, package, state::Build};
use anyhow::{Context, Result, ensure};
use devkey_protocol::deployment::{Rule, WORKFLOW, digest};
use serde::{Deserialize, Serialize};
use std::{
    io::{Cursor, Read},
    time::{Duration, UNIX_EPOCH},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Origin {
    pub repository_id: u64,
    workflow_id: u64,
    artifact_id: u64,
    pub archive_sha256: String,
    pub expires: u64,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Repository {
    id: u64,
    full_name: String,
    private: bool,
}
#[derive(Deserialize, PartialEq, Eq)]
struct Run {
    id: u64,
    workflow_id: u64,
    event: String,
    path: String,
    status: String,
    conclusion: String,
    head_branch: String,
    head_sha: String,
    run_attempt: u32,
    repository: Repository,
    head_repository: Repository,
    run_started_at: String,
    updated_at: String,
}
#[derive(Deserialize)]
struct Owner {
    id: u64,
    repository_id: u64,
    head_repository_id: u64,
    head_branch: String,
    head_sha: String,
}
#[derive(Deserialize)]
struct Artifact {
    id: u64,
    name: String,
    expired: bool,
    digest: String,
    created_at: String,
    expires_at: String,
    size_in_bytes: u64,
    workflow_run: Owner,
}
#[derive(Deserialize)]
struct Inventory {
    total_count: u32,
    artifacts: Vec<Artifact>,
}

fn stamp(text: &str) -> Result<u64> {
    ensure!(text.ends_with('Z'), "expected UTC");
    Ok(OffsetDateTime::parse(text, &Rfc3339)?
        .unix_timestamp()
        .try_into()?)
}

fn validate_run(run: &Run, repo: &str, repo_id: u64, id: u64, at: u64) -> Result<()> {
    // The artifact metadata binds a run ID, but not the attempt. Never
    // attribute a retained artifact from an earlier attempt to a rerun.
    ensure!(
        run.id == id
            && id > 0
            && run.workflow_id > 0
            && run.run_attempt == 1
            && run.repository == run.head_repository
            && run.repository.id == repo_id
            && repo_id > 0
            && run.repository.full_name == repo
            && !run.repository.private
            && run.path == WORKFLOW
            && matches!(run.event.as_str(), "push" | "workflow_dispatch")
            && run.head_branch == "main"
            && run.status == "completed"
            && run.conclusion == "success"
            && run.head_sha.len() == 40
            && run
                .head_sha
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            && run.head_sha != "0".repeat(40)
            && stamp(&run.updated_at)? <= at + 60,
        "run does not match the configured rule"
    );
    Ok(())
}
fn validate_artifact(run: &Run, inventory: Inventory, archive: &[u8], at: u64) -> Result<Origin> {
    let [item]: [Artifact; 1] = inventory
        .artifacts
        .try_into()
        .map_err(|_| anyhow::anyhow!("ambiguous artifact"))?;
    let repo = run.repository.id;
    let owner = item.workflow_run;
    let expires = stamp(&item.expires_at)?;
    let created = stamp(&item.created_at)?;
    let archive_sha256 = digest(archive);
    ensure!(
        inventory.total_count == 1
            && item.id > 0
            && !item.expired
            && owner.id == run.id
            && owner.head_sha == run.head_sha
            && owner.head_branch == run.head_branch
            && owner.repository_id == repo
            && owner.head_repository_id == repo
            && item.name == format!("DevKey-accounts-{}", run.head_sha)
            && item.size_in_bytes == archive.len() as u64
            && item.digest == format!("sha256:{archive_sha256}")
            && created >= stamp(&run.run_started_at)?
            && created <= stamp(&run.updated_at)?
            && created < expires
            && at < expires,
        "artifact mismatch or expired"
    );
    Ok(Origin {
        repository_id: repo,
        workflow_id: run.workflow_id,
        artifact_id: item.id,
        archive_sha256,
        expires,
    })
}
impl Origin {
    pub fn valid_at(&self, at: u64) -> bool {
        at < self.expires
    }
}

// Verify GitHub's digest over the original, unmodified outer ZIP before
// parsing it. The phone signs the digest of the exact inner package.
fn unpack(archive: &[u8], sha: &str) -> Result<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
    ensure!(
        zip.len() == 2 && zip.offset() == 0,
        "unexpected artifact contents"
    );
    let mut read = |name: &str, max: u64| -> Result<Vec<u8>> {
        let entry = zip.by_name(name)?;
        let size = entry.size();
        ensure!(
            entry.name_raw() == name.as_bytes()
                && entry.is_file()
                && !entry.encrypted()
                && size > 0
                && size <= max,
            "invalid entry"
        );
        let mut data = Vec::new();
        entry.take(size + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 == size, "invalid size");
        Ok(data)
    };
    let data = read("DevKey-accounts.zip", LIMIT)?;
    ensure!(
        read("SHA256SUMS", 128)? == format!("{}  DevKey-accounts.zip\n", digest(&data)).as_bytes(),
        "bad manifest"
    );
    package::check(&data, sha)?;
    Ok(data)
}
fn fetch(agent: &Agent, url: &str) -> Result<Vec<u8>> {
    let mut response = agent
        .get(url)
        .header(
            "accept",
            if url == JWKS {
                "application/json"
            } else {
                "application/vnd.github+json"
            },
        )
        .header("user-agent", "DevKey-review/0.1")
        .header("cache-control", "no-cache, no-store")
        .header("accept-encoding", "identity")
        .call()?;
    let headers = response.headers();
    let date = httpdate::parse_http_date(headers.get("date").context("no date")?.to_str()?)?
        .duration_since(UNIX_EPOCH)?
        .as_secs();
    ensure!(
        date.abs_diff(now()?) <= 60
            && response.status() == 200
            && !headers.contains_key("content-encoding")
            && headers
                .get("content-type")
                .context("missing media type")?
                .to_str()?
                .split(';')
                .next()
                == Some("application/json"),
        "stale or invalid response"
    );
    Ok(response
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_vec()?)
}

const JWKS: &str = "https://token.actions.githubusercontent.com/.well-known/jwks";

pub fn keys() -> Result<Vec<u8>> {
    fetch(&client(), JWKS)
}

fn client() -> Agent {
    api_client(true)
}
pub(crate) fn api_client(status_error: bool) -> Agent {
    #[cfg(target_os = "macos")]
    let provider = ureq::tls::TlsProvider::NativeTls;
    #[cfg(not(target_os = "macos"))]
    let provider = ureq::tls::TlsProvider::Rustls;
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(provider)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .http_status_as_error(status_error)
        .https_only(true)
        .max_redirects(0)
        .max_response_header_size(32768)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .new_agent()
}

pub fn verify(rule: &Rule, repo_id: u64, id: u64, raw: &[u8]) -> Result<(Build, Vec<u8>)> {
    let agent = client();
    from_api(rule, repo_id, id, raw, |url| fetch(&agent, url))
}

fn from_api(
    rule: &Rule,
    repo_id: u64,
    id: u64,
    raw: &[u8],
    mut get: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<(Build, Vec<u8>)> {
    rule.validate()?;
    ensure!(
        id > 0 && repo_id > 0 && !raw.is_empty() && raw.len() as u64 <= LIMIT,
        "bad input"
    );
    let base = format!(
        "https://api.github.com/repos/{}/actions/runs/{id}",
        rule.repository
    );
    let run: Run = serde_json::from_slice(&get(&base)?)?;
    validate_run(&run, &rule.repository, repo_id, id, now()?)?;
    let inventory = serde_json::from_slice(&get(&format!("{base}/artifacts"))?)?;
    let origin = validate_artifact(&run, inventory, raw, now()?)?;
    let bytes = unpack(raw, &run.head_sha)?;
    let latest: Run = serde_json::from_slice(&get(&base)?)?;
    ensure!(
        latest == run && origin.valid_at(now()?),
        "run changed during check"
    );
    let build = Build {
        sha: run.head_sha,
        run: run.id,
        attempt: run.run_attempt,
        artifact: digest(&bytes),
        origin: Some(origin),
    };
    Ok((build, bytes))
}

#[cfg(test)]
mod tests;
