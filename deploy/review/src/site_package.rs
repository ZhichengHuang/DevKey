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

fn prepare(args: &[OsString], archive: &Archive) -> Result<()> {
    let dest = Path::new(&args[1]);
    let parent = dest.parent().context(INVALID)?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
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
    // Even an empty destination or a concurrent winner must survive.
    renameat_with(CWD, &ready, CWD, dest, RenameFlags::NOREPLACE)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

pub(super) fn run(create: bool, args: &[String]) -> Result<()> {
    let [rev, hash, zip, zone, dest, options @ ..] = args else {
        anyhow::bail!(INVALID)
    };
    let archive = compare::verified(rev, hash, zip, true)?;
    ensure!(compare::drift(&archive.hashes).is_empty(), INVALID);
    ensure!(
        archive.files["wrangler.example.toml"]
            == devkey_site::packaged_worker_template()?.as_bytes(),
        INVALID
    );
    let mut plan = vec![OsString::from(zone), OsString::from(dest)];
    plan.extend(options.iter().map(OsString::from));
    if create {
        prepare(&plan, &archive)?;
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
