//! Only the current, flat list of files produced by accounts.yml. Parse in
//! memory. Never use a ZIP-provided path or execute archive contents.
//! Only offline site planning retains file data for a new, offline site plan.
use anyhow::{Context, Result, ensure};
use devkey_protocol::deployment::digest;
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};
use zip::ZipArchive;
const FILES: [&str; 12] = [
    "SHA256SUMS",
    "LICENSE",
    "REVISION",
    "README.md",
    "wrangler.example.toml",
    "build/index.js",
    "build/index_bg.wasm",
    "build/package.json",
    "migrations/0001_accounts.sql",
    "migrations/0002_sessions.sql",
    "migrations/0003_registration_approvals.sql",
    "migrations/0004_catalog_grants.sql",
];

pub(super) fn check(data: &[u8], sha: &str) -> Result<()> {
    inspect(data, sha, false).map(|_| ())
}

pub(super) struct Archive {
    pub hashes: BTreeMap<&'static str, String>,
    pub files: BTreeMap<&'static str, Vec<u8>>,
}

pub(super) fn inspect(data: &[u8], sha: &str, retain: bool) -> Result<Archive> {
    let mut files = BTreeMap::new();
    let mut hashes = BTreeMap::new();
    ensure!(
        data.len() >= 22 && data.len() <= super::LIMIT as usize,
        "bad size"
    );
    // accounts.yml creates a regular ZIP without comments, extra fields,
    // descriptors or spanning. Reject duplicate entries hidden by map lookup.
    let end = data.len() - 22;
    let footer = &data[end..];
    ensure!(
        &footer[..8] == b"PK\x05\x06\0\0\0\0"
            && footer[20..] == [0, 0]
            && footer[8..10] == (FILES.len() as u16).to_le_bytes()
            && footer[10..12] == footer[8..10],
        "unexpected ZIP layout"
    );
    let mut archive = ZipArchive::new(Cursor::new(data))?;
    ensure!(
        archive.len() == FILES.len() && archive.offset() == 0,
        "unexpected ZIP entries"
    );
    let mut header = 0usize;
    let mut central = usize::try_from(archive.central_directory_start())?;
    let mut budget = 16 * 1024 * 1024;
    let mut manifest = Vec::new();
    let mut expected = String::new();
    for (i, name) in FILES.iter().enumerate() {
        let entry = archive.by_index(i)?;
        ensure!(
            entry.name_raw() == name.as_bytes()
                && entry.is_file()
                && !entry.encrypted()
                && entry
                    .unix_mode()
                    .is_some_and(|mode| mode & 0o170000 == 0o100000)
                && entry.header_start() == header as u64
                && entry.central_header_start() == central as u64
                && entry.size() > 0
                && entry.size() <= budget,
            "unexpected member"
        );
        let local = data
            .get(header..header + 30 + name.len())
            .context("invalid local header")?;
        let directory = data
            .get(central..central + 46 + name.len())
            .context("invalid directory entry")?;
        ensure!(
            &local[30..] == name.as_bytes()
                && local[6..8] == [0, 0]
                && local[28..30] == [0, 0]
                && local[4..28] == directory[6..30]
                && directory[30..36] == [0; 6]
                && entry.data_start() == header as u64 + 30 + name.len() as u64,
            "inconsistent ZIP headers"
        );
        let next = entry
            .data_start()
            .checked_add(entry.compressed_size())
            .context("member size")?;
        header = usize::try_from(next)?;
        ensure!(header <= end, "truncated member");
        central += 46 + name.len();
        let size = entry.size();
        budget -= size;
        let mut bytes = Vec::new();
        entry.take(size + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == size, "incorrect length");
        if i == 0 {
            manifest = bytes;
            continue;
        }
        if *name == "REVISION" {
            ensure!(bytes == format!("{sha}\n").as_bytes(), "wrong revision");
        }
        let hash = digest(&bytes);
        expected.push_str(&format!("{hash}  {name}\n"));
        hashes.insert(*name, hash);
        if retain {
            files.insert(*name, bytes);
        }
    }
    ensure!(
        manifest == expected.as_bytes()
            && central == end
            && header as u64 == archive.central_directory_start(),
        "package mismatch"
    );
    if retain {
        files.insert(FILES[0], manifest);
    }
    Ok(Archive { hashes, files })
}
