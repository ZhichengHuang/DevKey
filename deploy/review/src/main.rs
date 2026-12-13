//! Single-operator accounts artifact review. Does not deploy,
//! execute archive contents or issue credentials. Only export-oidc listens
//! for a single loopback callback after verifying local approval.
mod github;
mod oidc;
mod package;
mod state;
use anyhow::{Context, Result, bail, ensure};
use devkey_protocol::deployment::{Request, digest};
use state::{Build, Gate};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

const HELP: &str = "devkey-review init DIR OWNER/REPO HOST WORKER < public-key
devkey-review init-github DIR OWNER/REPO REPO_ID HOST WORKER < public-key
devkey-review init-oidc DIR OWNER/REPO REPO_ID HOST WORKER RECEIVER < public-key
devkey-review check-oidc-keys
devkey-review export-oidc DIR ID RUN ACTIONS_ZIP
devkey-review check-github|request-github DIR RUN ACTIONS_ZIP
devkey-review export-github DIR ID RUN ACTIONS_ZIP
devkey-review request DIR SHA RUN ATTEMPT ZIP
devkey-review record DIR < decision
devkey-review open DIR
devkey-review status|cancel DIR ID
devkey-review export DIR ID SHA RUN ATTEMPT ZIP";
const LIMIT: u64 = 8 * 1024 * 1024;
fn input() -> Result<String> {
    let mut line = String::new();
    io::stdin().lock().take(258).read_to_string(&mut line)?;
    if line.ends_with('\n') {
        line.pop();
    }
    ensure!(
        line.len() <= 256 && !line.chars().any(char::is_control),
        "expected one line"
    );
    Ok(line)
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn private(meta: &fs::Metadata, dir: bool) -> Result<()> {
    // SAFETY: geteuid has no input or memory preconditions.
    ensure!(
        meta.uid() == unsafe { libc::geteuid() }
            && if dir {
                meta.is_dir() && meta.mode() & 0o7777 == 0o700
            } else {
                meta.is_file() && meta.mode() & 0o7777 == 0o600 && meta.nlink() == 1
            },
        "expected private state"
    );
    Ok(())
}
fn read(path: &Path, secret: bool) -> Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if secret {
        private(&meta, false)?;
    }
    ensure!(
        meta.is_file() && (1..=LIMIT).contains(&meta.len()),
        "expected bounded regular file"
    );
    let mut data = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == meta.len(), "file size changed");
    Ok(data)
}
fn save(dir: &Path, gate: &Gate) -> Result<()> {
    let data = serde_json::to_vec(gate)?;
    ensure!(data.len() as u64 <= LIMIT, "state limit");
    let mut f = NamedTempFile::new_in(dir)?;
    f.write_all(&data)?;
    f.as_file().sync_all()?;
    f.persist(dir.join("state.json"))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}
fn init(
    dir: &Path,
    repo: &str,
    host: &str,
    worker: &str,
    github: Option<u64>,
    receiver: Option<&str>,
) -> Result<()> {
    ensure!(
        dir.parent().context("parent")?.canonicalize()? == dir.parent().context("parent")?,
        "use canonical parent"
    );
    let mut gate = Gate::new(repo, host, worker, input()?, now()?)?;
    if let Some(id) = github {
        gate = gate.require_github(id)?;
    }
    if let Some(host) = receiver {
        gate = gate.require_oidc(host)?;
    }
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    private(&fs::symlink_metadata(dir)?, true)?;
    let lock = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(dir.join("lock"))?;
    lock.lock()?;
    save(dir, &gate)?;
    File::open(dir.parent().context("parent")?)?.sync_all()?;
    println!("{}", gate.rule().reviewer);
    Ok(())
}

fn build(args: &[String]) -> Result<(Build, Vec<u8>)> {
    let [sha, run, attempt, path] = args else {
        bail!(HELP)
    };
    let bytes = read(Path::new(path), false)?;
    package::check(&bytes, sha)?;
    let result = Build {
        sha: sha.clone(),
        run: run.parse()?,
        attempt: attempt.parse()?,
        artifact: digest(&bytes),
        origin: None,
    };
    ensure!(
        result.run.to_string() == *run && result.attempt.to_string() == *attempt,
        "noncanonical run"
    );
    Ok((result, bytes))
}
fn number(value: &str) -> Result<u64> {
    let id: u64 = value.parse()?;
    ensure!(id > 0 && id.to_string() == value, "expected a positive ID");
    Ok(id)
}
fn load(dir: &Path) -> Result<Gate> {
    let gate: Gate = serde_json::from_slice(&read(&dir.join("state.json"), true)?)?;
    gate.validate(now()?)?;
    Ok(gate)
}
fn run() -> Result<()> {
    let args = env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("invalid arguments"))
        })
        .collect::<Result<Vec<_>>>()?;
    execute(&args, github::verify, oidc::Exchange::wait)
}
fn execute(
    args: &[String],
    verify: impl FnOnce(&devkey_protocol::deployment::Rule, u64, u64, &[u8]) -> Result<(Build, Vec<u8>)>,
    wait: impl FnOnce(oidc::Target) -> Result<oidc::Exchange>,
) -> Result<()> {
    if args == ["check-oidc-keys"] {
        let count = oidc::probe().context(GithubFailure)?;
        println!("Verified GitHub Actions JWKS transport and {count} supported public keys.");
        return Ok(());
    }
    let [action, root, rest @ ..] = args else {
        bail!(HELP)
    };
    let dir = Path::new(root);
    ensure!(
        dir.is_absolute()
            && dir.parent().is_some()
            && dir
                .components()
                .all(|part| !matches!(part, std::path::Component::ParentDir)),
        "expected absolute gate path"
    );
    if let ("init", [repo, host, worker]) = (action.as_str(), rest) {
        return init(dir, repo, host, worker, None, None);
    }
    if let ("init-github", [repo, id, host, worker]) = (action.as_str(), rest) {
        return init(dir, repo, host, worker, Some(number(id)?), None);
    }
    if let ("init-oidc", [repo, id, host, worker, receiver]) = (action.as_str(), rest) {
        return init(dir, repo, host, worker, Some(number(id)?), Some(receiver));
    }
    ensure!(dir.canonicalize()? == dir, "use the canonical gate path");
    private(&fs::symlink_metadata(dir)?, true)?;
    // Never wait for stdin or hash an untrusted artifact holding the lock.
    let receipt = if action == "record" {
        Some(input()?)
    } else {
        None
    };
    let mut verified_rule = None;
    let mut exchange = None;
    let package = match (action.as_str(), rest) {
        ("check-github" | "request-github", [run, path])
        | ("export-github" | "export-oidc", [_, run, path]) => {
            // Snapshot trusted settings before contacting GitHub, then
            // recheck them under the lock. No network I/O inside the lock.
            let mut snapshot = load(dir)?;
            let repo_id = snapshot
                .github_repository_id
                .context("requires a GitHub gate")?;
            let rule = snapshot.rule();
            let archive = read(Path::new(path), false)?;
            let run = number(run)?;
            if action == "export-oidc" {
                let at = now()?;
                ensure!(at >= snapshot.last, "clock rollback");
                snapshot.last = at;
                let target = snapshot.target(&rest[0], run, &digest(&archive))?;
                exchange = Some(wait(target)?);
            } else if action == "export-github" {
                ensure!(!snapshot.oidc(), "OIDC required");
            }
            let verified = verify(&rule, repo_id, run, &archive).context(GithubFailure)?;
            verified_rule = Some(rule);
            Some(verified)
        }
        ("request", args) | ("export", [_, args @ ..]) => Some(build(args)?),
        _ => None,
    };
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("lock"))?;
    private(&lock.metadata()?, false)?;
    if verified_rule.is_some() {
        // A blocked writer must not allow an old remote check to be used later.
        lock.try_lock()?;
    } else {
        lock.lock()?;
    }
    let mut gate = load(dir)?;
    if let Some((b, _)) = &package {
        ensure!(
            gate.github_repository_id == b.origin.as_ref().map(|v| v.repository_id)
                && verified_rule
                    .as_ref()
                    .is_none_or(|rule| rule == &gate.rule()),
            "gate changed"
        );
        if action == "check-github" {
            println!(
                "{}",
                serde_json::json!({"repository":gate.rule().repository,"sha":b.sha,
                "run":b.run,"attempt":b.attempt,"artifactSha256":b.artifact,"github":b.origin})
            );
            return Ok(());
        }
    }
    let at = now()?;
    ensure!(at >= gate.last, "clock rollback");
    // Persist the observed clock even if an expired operation is rejected.
    if at > gate.last {
        gate.last = at;
        save(dir, &gate)?;
    }
    let id = match (action.as_str(), rest, receipt, package) {
        ("request" | "request-github", _, None, Some((b, _))) => {
            let mut nonce = [0u8; 16];
            getrandom::getrandom(&mut nonce[4..])
                .map_err(|_| anyhow::anyhow!("random ID unavailable"))?;
            let id = format!("ca-{:024x}", u128::from_be_bytes(nonce));
            let req = Request {
                rule: gate.rule(),
                id: id.clone(),
                sha: b.sha,
                run: b.run,
                attempt: b.attempt,
                artifact: b.artifact,
                created: gate.last,
            };
            let value = gate.add(req, b.origin)?;
            save(dir, &gate)?;
            eprintln!("{}", gate.view(&id)?);
            println!("{value}");
            return Ok(());
        }
        ("record", [], Some(value), None) => gate.record(value)?,
        ("cancel", [id], None, None) => {
            gate.cancel(id)?;
            id.clone()
        }
        ("open", [], None, None) => {
            println!("{}", serde_json::to_string(&gate.open_reviews()?)?);
            return Ok(());
        }
        ("status", [id], None, None) => {
            println!("{}", gate.view(id)?);
            return Ok(());
        }
        ("export" | "export-github" | "export-oidc", [id, ..], None, Some((b, bytes))) => {
            // The destination is derived only after matching a canonical ID.
            // Burn the approval durably BEFORE publishing any artifact. An
            // I/O failure may lose an export but cannot authorize a retry.
            gate.last = now()?;
            ensure!(gate.last >= at, "clock rollback");
            if let Some(session) = &exchange {
                gate.consume_with(id, &b, Some(&session.proof))?;
            } else {
                gate.consume(id, &b)?;
            }
            let target = dir.join(format!("{id}.zip"));
            ensure!(!target.try_exists()?, "output already exists");
            save(dir, &gate)?;
            let publish = || -> Result<()> {
                let mut file = NamedTempFile::new_in(dir)?;
                file.write_all(&bytes)?;
                file.as_file().sync_all()?;
                file.persist_noclobber(target)?;
                File::open(dir)?.sync_all()?;
                Ok(())
            };
            publish().context("approval spent, verify output manually")?;
            drop(lock);
            if let Some(session) = exchange {
                session.complete();
            }
            println!("{}", gate.view(id)?);
            return Ok(());
        }
        _ => bail!(HELP),
    };
    save(dir, &gate)?;
    println!("{}", gate.view(&id)?);
    Ok(())
}
#[derive(Debug)]
struct GithubFailure;
impl std::fmt::Display for GithubFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Review failed. GitHub verification did not complete. Check the public run, first attempt, original Actions ZIP, expiry, network and clock.")
    }
}
fn main() {
    if let Err(error) = run() {
        // Never echo untrusted input, signatures or local paths.
        if error.to_string() == HELP {
            eprintln!("{HELP}");
        } else if error.is::<GithubFailure>() {
            eprintln!("{GithubFailure}");
        } else {
            eprintln!(
                "Review failed. Check the rule, time, files and status before continuing. An export may already be spent."
            );
        }
        std::process::exit(1);
    }
}
