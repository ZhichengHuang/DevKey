//! Offline, single-operator accounts artifact review. Does not deploy,
//! start a listener, interpret archive entries or issue credentials.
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
fn init(dir: &Path, repo: &str, host: &str, worker: &str) -> Result<()> {
    ensure!(
        dir.parent().context("parent")?.canonicalize()? == dir.parent().context("parent")?,
        "use canonical parent"
    );
    let gate = Gate::new(repo, host, worker, input()?, now()?)?;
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
    };
    ensure!(
        result.run.to_string() == *run && result.attempt.to_string() == *attempt,
        "noncanonical run"
    );
    Ok((result, bytes))
}
fn run() -> Result<()> {
    let args = env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("invalid arguments"))
        })
        .collect::<Result<Vec<_>>>()?;
    let [action, root, rest @ ..] = args.as_slice() else {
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
        return init(dir, repo, host, worker);
    }
    ensure!(dir.canonicalize()? == dir, "use the canonical gate path");
    private(&fs::symlink_metadata(dir)?, true)?;
    // Never wait for stdin or hash an untrusted artifact holding the lock.
    let receipt = if action == "record" {
        Some(input()?)
    } else {
        None
    };
    let package = match (action.as_str(), rest) {
        ("request", args) | ("export", [_, args @ ..]) => Some(build(args)?),
        _ => None,
    };
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("lock"))?;
    private(&lock.metadata()?, false)?;
    lock.lock()?;
    let mut gate: Gate = serde_json::from_slice(&read(&dir.join("state.json"), true)?)?;
    let at = now()?;
    gate.validate(at)?;
    // Persist the observed clock even if an expired operation is rejected.
    if at > gate.last {
        gate.last = at;
        save(dir, &gate)?;
    }
    let id = match (action.as_str(), rest, receipt, package) {
        ("request", _, None, Some((b, _))) => {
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
            let value = gate.request(req)?;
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
        ("export", [id, ..], None, Some((b, bytes))) => {
            // The destination is derived only after matching a canonical ID.
            // Burn the approval durably BEFORE publishing any artifact. An
            // I/O failure may lose an export but cannot authorize a retry.
            gate.last = now()?;
            ensure!(gate.last >= at, "clock rollback");
            gate.consume(id, &b)?;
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
            println!("{}", gate.view(id)?);
            return Ok(());
        }
        _ => bail!(HELP),
    };
    save(dir, &gate)?;
    println!("{}", gate.view(&id)?);
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        // Never echo untrusted input, signatures or local paths.
        if error.to_string() == HELP {
            eprintln!("{HELP}");
        } else {
            eprintln!(
                "Review failed. Check the rule, time, files and status before continuing. An export may already be spent."
            );
        }
        std::process::exit(1);
    }
}
