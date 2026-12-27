//! Read-only comparison of two independently pinned inner accounts archives.
//! Never open a release gate or a connection to the provider.
use super::{package, read};
use anyhow::{Result, bail, ensure};
use devkey_protocol::deployment::digest;
use serde_json::json;
use std::{collections::BTreeMap, io::Write, path::Path, process::ExitCode};

const MIGRATIONS: [(&str, &[u8]); 4] = [
    (
        "migrations/0001_accounts.sql",
        include_bytes!("../../../cloud/migrations/0001_accounts.sql"),
    ),
    (
        "migrations/0002_sessions.sql",
        include_bytes!("../../../cloud/migrations/0002_sessions.sql"),
    ),
    (
        "migrations/0003_registration_approvals.sql",
        include_bytes!("../../../cloud/migrations/0003_registration_approvals.sql"),
    ),
    (
        "migrations/0004_catalog_grants.sql",
        include_bytes!("../../../cloud/migrations/0004_catalog_grants.sql"),
    ),
];

type Members = BTreeMap<&'static str, String>;

pub(super) fn verified(
    rev: &str,
    hash: &str,
    path: &str,
    retain: bool,
) -> Result<package::Archive> {
    ensure!(
        rev.len() == 40
            && hash.len() == 64
            && rev
                .bytes()
                .chain(hash.bytes())
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "bad pin"
    );
    let data = read(Path::new(path), false)?;
    ensure!(digest(&data) == hash, "archive digest mismatch");
    package::inspect(&data, rev, retain)
}

pub(super) fn drift(files: &Members) -> Vec<&'static str> {
    MIGRATIONS
        .iter()
        .filter_map(|&(path, bytes)| (files.get(path) != Some(&digest(bytes))).then_some(path))
        .collect()
}

pub(super) fn changes(current: &Members, candidate: &Members) -> Vec<&'static str> {
    current
        .keys()
        .copied()
        .filter(|&name| current[name] != candidate[name])
        .collect()
}

pub(super) fn run(args: &[String]) -> Result<ExitCode> {
    let [old_rev, old_sha, old_zip, new_rev, new_sha, new_zip] = args else {
        bail!("expected two pinned packages")
    };
    let current = verified(old_rev, old_sha, old_zip, false)?.hashes;
    let candidate = verified(new_rev, new_sha, new_zip, false)?.hashes;
    let changed = changes(&current, &candidate);
    let conflict = old_rev == new_rev && !changed.is_empty();
    let previous_drift = drift(&current);
    let next_drift = drift(&candidate);
    let stop = conflict || !previous_drift.is_empty() || !next_drift.is_empty();
    let report = json!({
        "format":"devkey.accounts.compare.v1",
        "current":{"revision":old_rev,"sha256":old_sha,"migrationMismatches":previous_drift},
        "candidate":{"revision":new_rev,"sha256":new_sha,"migrationMismatches":next_drift},
        "changedFiles":changed,
        "workerChanged":changed.contains(&"build/index.js") || changed.contains(&"build/index_bg.wasm"),
        "buildMetadataChanged":changed.contains(&"build/package.json"),
        "templateChanged":changed.contains(&"wrangler.example.toml"),
        "migrationsChanged":changed.iter().any(|name| name.starts_with("migrations/")),
        "expectedMigration":"0004_catalog_grants.sql",
        "revisionConflict":conflict,
        "stop":stop,
        "databaseChecked":false,
        "deploymentAuthorized":false
    });
    writeln!(std::io::stdout().lock(), "{report}")?;
    Ok(if stop {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}
