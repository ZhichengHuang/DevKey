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

pub(super) struct Request<'a> {
    action: &'a str,
    pending_creates: usize,
    repo: &'a str,
    repo_id: u64,
    name: &'a str,
    item_id: &'a str,
    target: super::super::Target<'a>,
    sha: &'a str,
}

impl<'a> Request<'a> {
    pub(super) fn new(config: &'a Value, args: &'a [String]) -> Result<Self> {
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
        destination::sync_mapping("github", config, env, repo, name, field)?;
        let target =
            super::super::Target::from_config(config, Backend::Op, env, field, account, vault)?;
        Ok(Self {
            pending_creates: usize::from(action == "create"),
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
    count: usize,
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
    Ok(Observed {
        owner_id,
        updated,
        count: rows.len(),
    })
}

struct Actions<'a, G>(&'a Request<'a>, &'a G);

impl<G: GitHub> sync::Destination for Actions<'_, G> {
    type State = Observed;
    const BEFORE: &'static str = BEFORE;
    const AFTER: &'static str = AFTER;
    fn observe(&self) -> Result<Observed> {
        observe(self.1, self.0)
    }
    fn fingerprint(&self, state: &Observed) -> Result<String> {
        Ok(crate::policy::digest(&serde_json::to_vec(&(
            state.owner_id,
            state.updated.map(|t| t.unix_timestamp_nanos()),
        ))?))
    }
    fn exists(&self, state: &Observed) -> bool {
        state.updated.is_some()
    }
    fn has_capacity(&self, state: &Observed) -> bool {
        // This client must be able to read back the complete one-page list.
        // Do not include count in the receipt, as later aliases change it.
        state.count + self.0.pending_creates <= 100
    }
    fn label(&self) -> String {
        let r = self.0;
        format!(
            "github.com/{} (repository ID {}) / Actions / {}",
            r.repo, r.repo_id, r.name
        )
    }
    fn confirmation(&self, action: &str, state: &Observed) -> (String, String) {
        let r = self.0;
        let updated = state
            .updated
            .map_or_else(|| "absent".into(), |d| format!("last updated {d}"));
        (
            format!("Destination {updated}. Trusted workflows can use it."),
            format!(
                "{} {} {} {}",
                action.to_ascii_uppercase(),
                r.repo,
                r.repo_id,
                r.name
            ),
        )
    }
    fn submit(&self, value: &str) -> Result<()> {
        let repo = format!("github.com/{}", self.0.repo);
        self.1.call(
            &[
                "secret",
                "set",
                self.0.name,
                "--repo",
                &repo,
                "--app",
                "actions",
            ],
            Some(value.as_bytes()),
        )?;
        Ok(())
    }
    fn confirmed(&self, before: &Observed, after: &Observed) -> bool {
        after.owner_id == before.owner_id && after.updated > before.updated
    }
    fn report(&self) -> Value {
        json!({"target":"github","private":true})
    }
}

fn execute(
    r: &Request,
    op: &impl Editor,
    gh: &impl GitHub,
    tracking: batch::Tracking,
    unchanged: impl FnMut() -> bool,
    prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    sync::execute(
        &Actions(r, gh),
        r.action,
        (&r.target, r.item_id),
        op,
        tracking,
        unchanged,
        prompt,
    )
}

#[cfg(target_os = "macos")]
pub(super) fn review(config: &Value, args: &[String]) -> Result<Option<batch::Observation>> {
    let r = Request::new(config, args)?;
    let gh = Gh::local(r.sha)?;
    Ok(batch::observe(&Actions(&r, &gh)))
}

#[cfg(target_os = "macos")]
pub(super) fn visit(
    config: &Value,
    args: &[String],
    op: &impl Editor,
    journal: Option<&batch::Journal>,
    pending_creates: usize,
) -> Result<Value> {
    let mut r = Request::new(config, args)?;
    r.pending_creates = pending_creates;
    let gh = Gh::local(r.sha)?;
    batch::visit(
        &Actions(&r, &gh),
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
        batch::Tracking::parse(&config, "github", args).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let r = Request::new(&config, args).map_err(|_| anyhow::anyhow!(BEFORE))?;
    if matches!(tracking, batch::Tracking::Record(_)) {
        batch::available(None)?;
    }
    let gh = Gh::local(r.sha).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let op = client::Op::local(r.target.account).map_err(|_| anyhow::anyhow!(BEFORE))?;
    let report = execute(
        &r,
        &op,
        &gh,
        tracking,
        || active().is_ok_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests;
