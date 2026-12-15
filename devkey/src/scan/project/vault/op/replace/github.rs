//! Single repository Actions destination. ShipKey 5f0f7d6 sync.ts and
//! targets/github.ts (MIT, Copyright (c) 2026 chekusu, Inc.). No bulk mode,
//! optional endpoints, environment-based tokens, or automatic retries.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const BEFORE: &str = "GitHub sync stopped before submission. Check the selected 1Password item, mapping, gh checksum, signed-in owner, private repository ID, secret state and confirmations.";
const AFTER: &str = "GitHub sync outcome uncertain. Inspect the Actions secret and repository history before any retry. No rollback attempted.";

struct Request<'a> {
    action: &'a str,
    repo: &'a str,
    repo_id: u64,
    name: &'a str,
    item_id: &'a str,
    target: super::super::Target<'a>,
    sha: &'a str,
}

impl<'a> Request<'a> {
    fn new(config: &'a Value, args: &'a [String]) -> Result<Self> {
        let [
            action,
            env,
            repo,
            repo_id,
            name,
            field,
            account,
            vault,
            item_id,
            sha,
        ] = args
        else {
            bail!(BEFORE)
        };
        ensure!(
            matches!(action.as_str(), "check" | "create" | "replace")
                && valid_id(item_id)
                && sha.len() == 64
                && sha
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            BEFORE
        );
        let id = repo_id.parse::<u64>()?;
        ensure!(id > 0 && id.to_string() == *repo_id, BEFORE);
        destination::github_mapping(config, env, repo, name, field)?;
        let target =
            super::super::Target::from_config(config, Backend::Op, env, field, account, vault)?;
        Ok(Self {
            action,
            repo,
            repo_id: id,
            name,
            item_id,
            target,
            sha,
        })
    }
}

trait GitHub {
    fn call(&self, args: &[&str], input: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>>;
}

struct Gh<'a> {
    home: PathBuf,
    binary: PathBuf,
    sha: &'a str,
    #[cfg(test)]
    fixture: Option<(String, PathBuf)>,
}

fn pinned(path: &Path, expected: &str) -> Result<()> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    ensure!(
        m.is_file()
            && (m.uid() == 0 || m.uid() == crate::uid())
            && m.mode() & 0o6022 == 0
            && m.mode() & 0o111 != 0
            && (1..=128 * 1024 * 1024).contains(&m.len()),
        BEFORE
    );
    let mut h = Sha256::new();
    let n = std::io::copy(&mut (&mut file).take(m.len() + 1), &mut h)?;
    ensure!(
        n == m.len() && format!("{:x}", h.finalize()) == expected,
        BEFORE
    );
    Ok(())
}

#[cfg(target_os = "macos")]
impl<'a> Gh<'a> {
    fn local(sha: &'a str) -> Result<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").context(BEFORE)?);
        let m = fs::symlink_metadata(&home)?;
        ensure!(
            home.is_absolute() && m.is_dir() && m.uid() == crate::uid() && m.mode() & 0o022 == 0,
            BEFORE
        );
        let binary = Path::new("/opt/homebrew/bin/gh").canonicalize()?;
        ensure!(
            binary.starts_with("/opt/homebrew/Cellar/gh") && binary.ends_with("bin/gh"),
            BEFORE
        );
        for dir in binary.ancestors().skip(1) {
            let m = fs::symlink_metadata(dir)?;
            ensure!(
                m.is_dir() && (m.uid() == 0 || m.uid() == crate::uid()) && m.mode() & 0o002 == 0,
                BEFORE
            );
        }
        Ok(Self {
            home,
            binary,
            sha,
            #[cfg(test)]
            fixture: None,
        })
    }
}

impl GitHub for Gh<'_> {
    fn call(&self, args: &[&str], input: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>> {
        pinned(&self.binary, self.sha)?;
        let mut cmd = Command::new(&self.binary);
        cmd.env_clear()
            .current_dir("/")
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("GH_HOST", "github.com")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
            .env("GH_PAGER", "cat");
        #[cfg(test)]
        {
            let (host, cert) = self.fixture.as_ref().context(BEFORE)?;
            ensure!(
                host.parse::<std::net::SocketAddr>()?.ip().is_loopback(),
                BEFORE
            );
            cmd.env("GH_HOST", host)
                .env("GH_ENTERPRISE_TOKEN", "fixture-only-no-access")
                .env("SSL_CERT_FILE", cert);
            // gh api rejects a port in --hostname but accepts one in GH_HOST.
            match args {
                ["api", "--hostname", "github.com", route] => cmd.args(["api", *route]),
                [
                    "secret",
                    "set",
                    "ALIAS",
                    "--repo",
                    "github.com/owner/repository",
                    "--app",
                    "actions",
                ] => cmd.args(args.iter().map(|a| a.replace("github.com", host))),
                _ => bail!(BEFORE),
            };
        }
        #[cfg(not(test))]
        cmd.args(args);
        client::transport(cmd, input, input.is_none(), Duration::from_secs(45))
    }
}

#[derive(PartialEq)]
struct Observed {
    owner_id: u64,
    updated: Option<OffsetDateTime>,
}

fn observe(gh: &impl GitHub, r: &Request) -> Result<Observed> {
    let get = |route: &str| -> Result<Value> {
        let body = gh.call(&["api", "--hostname", "github.com", route], None)?;
        ensure!(body.len() <= LIMIT, BEFORE);
        draft::unique_json(&body)
    };
    let who = get("user")?;
    let owner_id = who["id"].as_u64().filter(|v| *v > 0).context(BEFORE)?;
    let owner = r.repo.split_once('/').context(BEFORE)?.0;
    ensure!(who["login"] == owner && who["type"] == "User", BEFORE);
    let repo = get(&format!("repos/{}", r.repo))?;
    ensure!(
        repo["id"] == r.repo_id
            && repo["full_name"] == r.repo
            && repo["owner"]["id"] == owner_id
            && repo["owner"]["login"] == owner
            && repo["private"] == true
            && repo["visibility"] == "private"
            && repo["permissions"]["admin"] == true
            && repo["fork"] == false
            && repo["archived"] == false
            && repo["disabled"] == false,
        BEFORE
    );
    let list = get(&format!("repos/{}/actions/secrets?per_page=100", r.repo))?;
    let rows = list["secrets"].as_array().context(BEFORE)?;
    ensure!(
        rows.len() <= 100 && list["total_count"] == rows.len(),
        BEFORE
    );
    let mut seen = BTreeSet::new();
    let mut updated = None;
    for row in rows {
        let field = row["name"].as_str().context(BEFORE)?;
        ensure!(
            field_name(field) && seen.insert(field.to_ascii_uppercase()),
            BEFORE
        );
        if field.eq_ignore_ascii_case(r.name) {
            ensure!(field == r.name, BEFORE);
            updated = Some(OffsetDateTime::parse(
                row["updated_at"].as_str().context(BEFORE)?,
                &Rfc3339,
            )?);
        }
    }
    Ok(Observed { owner_id, updated })
}

fn execute(
    r: &Request,
    op: &impl Editor,
    gh: &impl GitHub,
    mut unchanged: impl FnMut() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let mut prepare = || -> Result<_> {
        let t = &r.target;
        ensure!(unchanged(), BEFORE);
        let before = observe(gh, r)?;
        let identity = locate(op, t, r.item_id)?;
        ensure!(unchanged(), BEFORE);
        if r.action == "check" {
            return Ok((before, identity.version, None));
        }
        let action = if before.updated.is_some() {
            "replace"
        } else {
            "create"
        };
        ensure!(action == r.action, BEFORE);
        let suffix = &r.item_id[20..];
        let read = format!("REVIEW {suffix} {}", identity.version);
        let label = format!(
            "github.com/{} (repository ID {}) / Actions / {}",
            r.repo, r.repo_id, r.name
        );
        let answer = prompt(&format!(
            "1Password account {} / vault {} ({}) / {} ({}) v{} / {} / {}\nRequested {action} at {label}. Read the entire dedicated test item twice. Type {read} (hidden): ",
            t.account, t.vault, t.vault_id, t.item, r.item_id, identity.version, t.section, t.field
        ))?;
        ensure!(answer.as_slice() == read.as_bytes() && unchanged(), BEFORE);
        let (first, index) = snapshot(op, t, r.item_id, &identity)?;
        let confirm = format!(
            "{} {} {} {}",
            action.to_ascii_uppercase(),
            r.repo,
            r.repo_id,
            r.name
        );
        let state = before
            .updated
            .map_or_else(|| "absent".into(), |d| format!("last updated {d}"));
        let answer = prompt(&format!(
            "Destination {state}. Send one long-lived secret to {label}. Trusted workflows can use it. GitHub may overwrite a concurrent edit. No automatic rollback. Type {confirm} (hidden): "
        ))?;
        ensure!(
            answer.as_slice() == confirm.as_bytes() && unchanged(),
            BEFORE
        );
        let lock = File::open(".")?;
        lock.try_lock()?;
        let (last, _) = snapshot(op, t, r.item_id, &identity)?;
        ensure!(
            first == last && observe(gh, r)? == before && unchanged(),
            BEFORE
        );
        let secret = first.fields[index].value.as_ref().context(BEFORE)?;
        ensure!(valid_secret(secret.0.as_bytes()), BEFORE);
        Ok((before, identity.version, Some((lock, first, index))))
    };
    let (before, version, write) = prepare().map_err(|_| anyhow::anyhow!(BEFORE))?;
    let Some((_lock, source, index)) = write else {
        return Ok(
            json!({"target":"github","private":true,"itemVersion":version,
            "exists":before.updated.is_some(),"valuesRead":false,"valuesVerified":false,"submitted":false}),
        );
    };
    let value = source.fields[index].value.as_ref().context(BEFORE)?;
    let repo = format!("github.com/{}", r.repo);
    gh.call(
        &["secret", "set", r.name, "--repo", &repo, "--app", "actions"],
        Some(value.0.as_bytes()),
    )
    .map_err(|_| anyhow::anyhow!(AFTER))?;
    drop(source);
    let after = observe(gh, r).map_err(|_| anyhow::anyhow!(AFTER))?;
    ensure!(
        after.owner_id == before.owner_id && after.updated > before.updated && unchanged(),
        AFTER
    );
    Ok(
        json!({"target":"github","private":true,"itemVersion":version,"submitted":true,
        "previouslyPresent":before.updated.is_some(),"metadataConfirmed":true,"valuesVerified":false,
        "valuesRead":true,"vaultChanged":false}),
    )
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(args: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(BEFORE))?;
    let r = Request::new(&config, args).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let gh = Gh::local(r.sha).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let op = client::Op::local(r.target.account).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let report = execute(
        &r,
        &op,
        &gh,
        || active().is_ok_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests;
