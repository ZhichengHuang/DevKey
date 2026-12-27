//! Build an offline plan from a pinned accounts release. No credentials,
//! subprocesses, approval state or provider calls. Never merge into a site.
use super::{compare, package::Archive, private, read};
use anyhow::{Context, Result, ensure};
use devkey_site::site::{self, Accounts};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde_json::json;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

const INVALID: &str = "invalid offline accounts plan";

fn install(root: &Path, archive: &Archive) -> Result<()> {
    for dir in ["build", "migrations"] {
        fs::DirBuilder::new().mode(0o700).create(root.join(dir))?;
    }
    // Keys come exclusively from package::FILES, never from member names.
    for (name, contents) in &archive.files {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join(name))?;
        file.write_all(contents)?;
        file.sync_all()?;
    }
    for dir in ["build", "migrations", ""] {
        File::open(root.join(dir))?.sync_all()?;
    }
    Ok(())
}

// Wrangler dry-run creates an empty tmp/ directory. D1 commands may also
// leave cache/cf.json. Do not read this cache, or accept redirects, local
// databases, development variables or alternate configuration files.
fn scratch(root: &Path, owner: u32, prefix: &str) -> Result<()> {
    let dir = root.join(prefix);
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir() && meta.uid() == owner && meta.mode() & 0o022 == 0,
        INVALID
    );
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = format!("{prefix}/{}", entry.file_name().to_str().context(INVALID)?);
        match path.as_str() {
            ".wrangler/tmp" | ".wrangler/cache" => scratch(root, owner, &path)?,
            ".wrangler/cache/cf.json" => {
                let m = fs::symlink_metadata(entry.path())?;
                ensure!(
                    m.is_file() && m.uid() == owner && m.nlink() == 1 && m.mode() & 0o022 == 0,
                    INVALID
                );
            }
            _ => anyhow::bail!(INVALID),
        }
    }
    Ok(())
}

fn verify(args: &[OsString], archive: &Archive) -> Result<Accounts> {
    let plan = site::verify_accounts(args).map_err(anyhow::Error::msg)?;
    let root = plan.config.parent().context(INVALID)?;
    let mut expected: BTreeSet<&str> = archive.files.keys().copied().collect();
    expected.extend(["wrangler.toml", "build", "migrations"]);
    for dir in ["", "build", "migrations"] {
        let base = root.join(dir);
        let meta = fs::symlink_metadata(&base)?;
        private(&meta, true)?;
        for entry in fs::read_dir(&base)? {
            let entry = entry?;
            if dir.is_empty() && entry.file_name() == ".wrangler" {
                scratch(root, meta.uid(), ".wrangler")?;
                continue;
            }
            let path = entry.path();
            let name = path.strip_prefix(root)?.to_str().context(INVALID)?;
            ensure!(expected.remove(name), INVALID);
            if let Some(bytes) = archive.files.get(name) {
                ensure!(read(&path, true)? == *bytes, INVALID);
            }
        }
    }
    ensure!(expected.is_empty(), INVALID);
    ensure!(
        site::verify_accounts(args).map_err(anyhow::Error::msg)? == plan,
        INVALID
    );
    Ok(plan)
}

fn parent_dir(dest: &Path) -> Result<&Path> {
    let parent = dest.parent().context(INVALID)?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    Ok(parent)
}

fn prepare(
    args: &[OsString],
    archive: &Archive,
    recheck: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let dest = Path::new(&args[1]);
    let parent = parent_dir(dest)?;
    let staging = tempfile::Builder::new()
        .prefix(".devkey-")
        .tempdir_in(parent)?;
    let ready = staging.path().join("site");
    let mut staged = args.to_vec();
    staged[1] = ready.as_os_str().to_owned();
    site::prepare_accounts(&staged).map_err(anyhow::Error::msg)?;
    install(&ready.join("accounts"), archive)?;
    verify(&staged, archive)?;
    File::open(&ready)?.sync_all()?;
    recheck()?;
    // Even an empty destination or a concurrent winner must survive.
    renameat_with(CWD, &ready, CWD, dest, RenameFlags::NOREPLACE)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn checked(rev: &str, hash: &str, zip: &str) -> Result<Archive> {
    let archive = compare::verified(rev, hash, zip, true)?;
    ensure!(compare::drift(&archive.hashes).is_empty(), INVALID);
    ensure!(
        archive.files["wrangler.example.toml"]
            == devkey_site::packaged_worker_template()?.as_bytes(),
        INVALID
    );
    Ok(archive)
}

fn revise(args: &[String]) -> Result<()> {
    let [
        old_rev,
        old_hash,
        old_zip,
        rev,
        hash,
        zip,
        dest,
        flag,
        mode,
        zone,
        current,
        options @ ..,
    ] = args
    else {
        anyhow::bail!(INVALID)
    };
    ensure!(
        flag == "--next-registration" && matches!(mode.as_str(), "closed" | "approved"),
        INVALID
    );
    ensure!(old_rev != rev || old_hash == hash, INVALID);
    let old = checked(old_rev, old_hash, old_zip)?;
    let next = checked(rev, hash, zip)?;
    let changed = compare::changes(&old.hashes, &next.hashes);
    let mut source = vec![OsString::from(zone), OsString::from(current)];
    source.extend(options.iter().map(OsString::from));
    let original = verify(&source, &old)?;
    ensure!(
        !parent_dir(Path::new(dest))?
            .canonicalize()?
            .starts_with(Path::new(current).canonicalize()?),
        INVALID
    );

    // Only the output directory and explicit enrollment policy may change.
    let mut plan = source.clone();
    plan[1] = dest.into();
    if original.approved {
        let i = plan
            .iter()
            .skip(2)
            .position(|s| s == "--registration")
            .context(INVALID)?
            + 2;
        plan.drain(i..i + 2);
    }
    if mode == "approved" {
        plan.extend(["--registration".into(), "approved".into()]);
    }
    let recheck = || {
        ensure!(verify(&source, &old)? == original, INVALID);
        Ok(())
    };
    prepare(&plan, &next, recheck)?;
    recheck()?;
    let site = verify(&plan, &next)?;
    let report = json!({
        "format":"devkey.accounts.revision.v1",
        "previousRevision":old_rev, "previousSha256":old_hash,
        "revision":rev, "sha256":hash, "host":site.host,
        "previousRegistration":if original.approved {"approved"}else{"closed"},
        "registration":mode,
        "changedFiles":changed,
        "workerChanged":changed.contains(&"build/index.js") || changed.contains(&"build/index_bg.wasm"),
        "databaseChecked":false, "deploymentAuthorized":false, "cloudChanged":false
    });
    writeln!(std::io::stdout().lock(), "{report}")?;
    Ok(())
}

pub(super) fn run(action: &str, args: &[String]) -> Result<()> {
    if action == "revise-accounts" {
        return revise(args);
    }
    let create = action == "prepare-accounts";
    let [rev, hash, zip, zone, dest, options @ ..] = args else {
        anyhow::bail!(INVALID)
    };
    let archive = checked(rev, hash, zip)?;
    let mut plan = vec![OsString::from(zone), OsString::from(dest)];
    plan.extend(options.iter().map(OsString::from));
    if create {
        prepare(&plan, &archive, || Ok(()))?;
    }
    let site = verify(&plan, &archive)?;
    let report = json!({
        "format": "devkey.accounts.plan.v1",
        "prepared": create, "revision": rev, "sha256": hash,
        "host": site.host, "registration": if site.approved {"approved"} else {"closed"},
        "packageFiles": archive.files.len(), "expectedMigration": "0004_catalog_grants.sql",
        "databaseChecked": false, "deploymentAuthorized": false, "cloudChanged": false
    });
    writeln!(std::io::stdout().lock(), "{report}")?;
    Ok(())
}
