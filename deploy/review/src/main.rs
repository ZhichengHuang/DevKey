//! Single-operator accounts review. Only a v4 stage-worker gate can
//! request an expiring Worker credential. Never execute archive contents.
mod cloudflare;
use cloudflare::recovery;
mod compare;
mod github;
mod oidc;
mod package;
mod provisioned;
mod site_package;
mod state;
use anyhow::{Context, Result, bail, ensure};
use devkey_protocol::deployment::{Request, Stage, digest};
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
devkey-review init-stage DIR OWNER/REPO REPO_ID HOST WORKER RECEIVER ACCOUNT SCRIPT_TAG DB_UUID NAMESPACE < public-key
devkey-review stage-worker DIR ID RUN ACTIONS_ZIP < private-pipe
devkey-review stage-status DIR ID
devkey-review stage-pending DIR
devkey-review stage-audit DIR ID < private-pipe
devkey-review stage-revoke DIR ID TOKEN_ID < private-pipe
devkey-review check-oidc-keys
devkey-review shipkey-rules PUBLIC_KEY_FILE [PREVIOUS_ENVELOPE] CURRENT_ENVELOPE
devkey-review revise-accounts OLD_REV OLD_SHA OLD_ZIP REV SHA256 ZIP NEW_DIRECTORY --next-registration closed|approved ZONE CURRENT_DIRECTORY --accounts WORKER DATABASE D1_UUID LIMIT_NAMESPACE [current devkey-site options]
devkey-review prepare-accounts|check-accounts REV SHA256 ZIP ZONE DIRECTORY --accounts WORKER DATABASE D1_UUID LIMIT_NAMESPACE [other devkey-site options]
devkey-review compare-accounts OLD_REV OLD_SHA256 OLD_ZIP NEW_REV NEW_SHA256 NEW_ZIP
devkey-review export-oidc DIR ID RUN ACTIONS_ZIP
devkey-review check-github|request-github DIR RUN ACTIONS_ZIP
devkey-review export-github DIR ID RUN ACTIONS_ZIP
devkey-review request DIR SHA RUN ATTEMPT ZIP
devkey-review record DIR < decision
devkey-review open DIR
devkey-review inbox DIR [DIR ...]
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
    stage: Option<Stage>,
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
    if let Some(scope) = stage {
        gate = gate.require_stage(scope)?;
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
fn check_path(dir: &Path) -> Result<()> {
    ensure!(
        dir.is_absolute()
            && dir.parent().is_some()
            && dir
                .components()
                .all(|part| !matches!(part, std::path::Component::ParentDir)),
        "expected absolute gate path"
    );
    Ok(())
}

fn gate_lock(dir: &Path) -> Result<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("lock"))?;
    private(&lock.metadata()?, false)?;
    Ok(lock)
}

// Never contact a provider or emit a receipt. Take the same locks as record
// without blocking another operator, then build one complete clipboard value.
fn pending_list(roots: &[String]) -> Result<String> {
    use devkey_protocol::deployment::inbox;
    use std::collections::HashSet;
    ensure!((1..=inbox::MAX).contains(&roots.len()), "gate count");
    let mut locks = Vec::new();
    let mut gates = Vec::new();
    let mut sites = HashSet::new();
    let mut reviewer = None;
    for root in roots {
        let dir = Path::new(root);
        check_path(dir)?;
        ensure!(dir.canonicalize()? == dir, "canonical path required");
        private(&fs::symlink_metadata(dir)?, true)?;
        let lock = gate_lock(dir)?;
        lock.try_lock()?;
        locks.push(lock);
        let gate = load(dir)?;
        let rule = gate.rule();
        ensure!(
            sites.insert(rule.host)
                && reviewer.get_or_insert(rule.reviewer.clone()) == &rule.reviewer,
            "duplicate site or mixed reviewers"
        );
        gates.push((dir, gate));
    }
    let at = now()?;
    let mut lines = Vec::new();
    for (dir, mut gate) in gates {
        ensure!(gate.last <= at, "clock rollback");
        if gate.last < at {
            gate.last = at;
            save(dir, &gate)?;
        }
        for view in gate.open_reviews()? {
            if view["status"] == "pending" {
                lines.push(
                    view["request"]
                        .as_str()
                        .context("missing request")?
                        .to_owned(),
                );
            }
        }
    }
    let end = now()?;
    ensure!(end >= at, "clock rollback");
    inbox::encode(&lines, end)
}

fn arguments() -> Result<Vec<String>> {
    env::args_os()
        .skip(1)
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("invalid arguments"))
        })
        .collect()
}
fn execute(
    args: &[String],
    verify: impl FnOnce(&devkey_protocol::deployment::Rule, u64, u64, &[u8]) -> Result<(Build, Vec<u8>)>,
    wait: impl FnOnce(oidc::Target) -> Result<oidc::Exchange>,
) -> Result<()> {
    execute_with(args, verify, wait, cloudflare::Client::connect)
}
fn execute_with<C: cloudflare::Api>(
    args: &[String],
    verify: impl FnOnce(&devkey_protocol::deployment::Rule, u64, u64, &[u8]) -> Result<(Build, Vec<u8>)>,
    wait: impl FnOnce(oidc::Target) -> Result<oidc::Exchange>,
    connect: impl FnOnce(&Stage) -> Result<C>,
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
    if action == "inbox" {
        println!("{}", pending_list(&args[1..]).context(InboxFailure)?);
        return Ok(());
    }
    check_path(dir)?;
    if let ("init", [repo, host, worker]) = (action.as_str(), rest) {
        return init(dir, repo, host, worker, None, None, None);
    }
    if let ("init-github", [repo, id, host, worker]) = (action.as_str(), rest) {
        return init(dir, repo, host, worker, Some(number(id)?), None, None);
    }
    if let ("init-oidc", [repo, id, host, worker, receiver]) = (action.as_str(), rest) {
        return init(
            dir,
            repo,
            host,
            worker,
            Some(number(id)?),
            Some(receiver),
            None,
        );
    }
    if let (
        "init-stage",
        [
            repo,
            id,
            host,
            worker,
            receiver,
            account,
            script,
            database,
            namespace,
        ],
    ) = (action.as_str(), rest)
    {
        let scope = Stage {
            account: account.clone(),
            script: script.clone(),
            database: database.clone(),
            namespace: namespace.clone(),
        };
        return init(
            dir,
            repo,
            host,
            worker,
            Some(number(id)?),
            Some(receiver),
            Some(scope),
        );
    }
    ensure!(dir.canonicalize()? == dir, "use the canonical gate path");
    private(&fs::symlink_metadata(dir)?, true)?;
    // Never wait for stdin or hash an untrusted artifact holding the lock.
    let receipt = if action == "record" {
        Some(input()?)
    } else {
        None
    };
    let mut connector = Some(connect);
    let mut connect = |scope: &Stage| connector.take().context("client already opened")?(scope);
    let mut verified_rule = None;
    let mut client = None;
    let staging = action == "stage-worker";
    let mut exchange = None;
    let package = match (action.as_str(), rest) {
        ("check-github" | "request-github", [run, path])
        | ("export-github" | "export-oidc" | "stage-worker", [_, run, path]) => {
            // Snapshot trusted settings before contacting GitHub, then
            // recheck them under the lock. No network I/O inside the lock.
            let mut snapshot = load(dir)?;
            let repo_id = snapshot
                .github_repository_id
                .context("requires a GitHub gate")?;
            let rule = snapshot.rule();
            let archive = read(Path::new(path), false)?;
            let run = number(run)?;
            if action == "export-oidc" || staging {
                ensure!(staging == snapshot.stage().is_some(), "wrong action");
                let at = now()?;
                ensure!(at >= snapshot.last, "clock rollback");
                snapshot.last = at;
                let target = snapshot.target(&rest[0], run, &digest(&archive))?;
                if let Some(scope) = snapshot.stage() {
                    client = Some(connect(scope)?);
                }
                exchange = Some(wait(target)?);
            } else if action == "export-github" {
                ensure!(!snapshot.oidc(), "OIDC required");
            }
            let verified = verify(&rule, repo_id, run, &archive).context(GithubFailure)?;
            verified_rule = Some((rule, snapshot.stage().cloned()));
            Some(verified)
        }
        ("request", args) | ("export", [_, args @ ..]) => Some(build(args)?),
        _ => None,
    };
    let lock = gate_lock(dir)?;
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
                && verified_rule.as_ref().is_none_or(
                    |(rule, stage)| rule == &gate.rule() && stage.as_ref() == gate.stage()
                ),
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
    if let ("stage-pending", []) = (action.as_str(), rest) {
        let reviews = gate.staged()?;
        drop(lock);
        println!("{}", recovery::pending(dir, reviews)?);
        return Ok(());
    }
    if matches!(action.as_str(), "stage-audit" | "stage-revoke") {
        let (id, token) = match (action.as_str(), rest) {
            ("stage-audit", [id]) => (id, None),
            ("stage-revoke", [id, token]) => (id, Some(token.as_str())),
            _ => bail!(HELP),
        };
        let scope = gate.stage().context("wrong gate")?;
        let spent = gate.spent(id)?;
        let _guard = recovery::lock(dir, id)?;
        drop(lock);
        let result = recovery::inspect(dir, scope, &spent, token, || connect(scope))
            .context(RecoveryFailure)?;
        println!("{result}");
        return Ok(());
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
        ("stage-status", [id], None, None) => {
            let mut view = gate.view(id)?;
            ensure!(gate.stage().is_some(), "wrong gate");
            view["result"] = cloudflare::status(dir, id)?;
            println!("{view}");
            return Ok(());
        }
        ("stage-worker", [id, _, _], None, Some((b, bytes))) => {
            let session = exchange.context("no proof")?;
            let scope = gate.stage().context("wrong gate")?.clone();
            let api = client.context("missing client")?;
            let rule = gate.rule();
            let plan = cloudflare::Plan::new(&rule, &scope, id, &b, &bytes)?;
            gate.last = now()?;
            let deadline = session.proof.deadline();
            ensure!(
                gate.last >= at && deadline >= gate.last + 45,
                "insufficient time"
            );
            gate.consume_with(id, &b, Some(&session.proof))?;
            let _guard = recovery::lock(dir, id)?;
            save(dir, &gate)?;
            drop(lock);
            // No provider request, even a read, until the burn is durable.
            let result = plan
                .upload(dir, api, gate.last, deadline)
                .context(StageFailure)?;
            session.complete();
            println!("{}", serde_json::to_string(&result)?);
            return Ok(());
        }
        ("export" | "export-github" | "export-oidc", [id, ..], None, Some((b, bytes))) => {
            ensure!(gate.stage().is_none(), "stage approvals cannot export");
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
struct InboxFailure;
impl std::fmt::Display for InboxFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Review failed. No complete inbox. Use open on each gate and check for 1 to 8 pending requests, distinct sites, the same reviewer and no busy gates.")
    }
}
#[derive(Debug)]
struct RecoveryFailure;
impl std::fmt::Display for RecoveryFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cleanup not confirmed. Check stage-status and provider audit logs. Verify the exact token identity, expiry, role and permissions. Do not retry the upload.")
    }
}
#[derive(Debug)]
struct StageFailure;
impl std::fmt::Display for StageFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Approval spent. Inspect stage-status and Cloudflare audit records. Check the named token and versions before starting a new review.")
    }
}
#[derive(Debug)]
struct GithubFailure;
impl std::fmt::Display for GithubFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Review failed. GitHub verification did not complete. Check the public run, first attempt, original Actions ZIP, expiry, network and clock.")
    }
}
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    // These offline operations never open gate state or a provider connection.
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("shipkey-rules")) {
        return arguments().and_then(|args| provisioned::run(&args[1..])).unwrap_or_else(|_| {
            eprintln!("Offline ShipKey review failed. Check the pinned public key, original signed files, supported rule format, order and clock. No deployment authorized.");
            ExitCode::FAILURE
        });
    }
    if let Some(action @ ("prepare-accounts" | "check-accounts" | "revise-accounts")) =
        env::args_os().nth(1).as_ref().and_then(|s| s.to_str())
    {
        return match arguments().and_then(|args| site_package::run(action, &args[1..])) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => {
                eprintln!(
                    "Offline accounts verification failed. Check the original package, revision, digest, plan options and directory. Preparation needs a new path. Do not deploy an unverified directory."
                );
                ExitCode::FAILURE
            }
        };
    }
    // Comparisons have no gate state, even on failure.
    if env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("compare-accounts")) {
        return arguments().and_then(|args| compare::run(&args[1..])).unwrap_or_else(|_| {
            eprintln!("Comparison failed. Verify both revisions, SHA-256 values and original inner accounts ZIP files.");
            ExitCode::FAILURE
        });
    }
    if let Err(error) =
        arguments().and_then(|args| execute(&args, github::verify, oidc::Exchange::wait))
    {
        // Never echo untrusted input, signatures or local paths.
        if error.to_string() == HELP {
            eprintln!("{HELP}");
        } else if error.is::<InboxFailure>() {
            eprintln!("{InboxFailure}");
        } else if error.is::<RecoveryFailure>() {
            eprintln!("{RecoveryFailure}");
        } else if error.is::<StageFailure>() {
            eprintln!("{StageFailure}");
        } else if error.is::<GithubFailure>() {
            eprintln!("{GithubFailure}");
        } else {
            eprintln!(
                "Review failed. Check the rule, time, files and status before continuing. An export may already be spent."
            );
        }
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
