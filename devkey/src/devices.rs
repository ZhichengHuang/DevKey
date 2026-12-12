//! Local revocation registry. Only the server lock holder can change it.
//! The system service has no API to add or replace a trusted phone.
use crate::{Config, check_owner, random, server_lock, uid};
use anyhow::{Context, Result, ensure};
use devkey_protocol::phone_keys;
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const STORE: &str = "revoked-keys.json";
const MAX: u64 = 256 * 1024;
type Denied = BTreeSet<String>;

fn read(home: &Path) -> Result<Denied> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join(STORE))
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Denied::new()),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.mode() & 0o077 == 0,
        "unsafe revocation file"
    );
    let mut data = Vec::new();
    file.take(MAX + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= MAX, "revocation file too large");
    let keys: Denied = serde_json::from_slice(&data)?;
    ensure!(
        keys.len() >= 2
            && keys.iter().all(|id| id.len() == 64
                && id
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))),
        "invalid revocation registry"
    );
    Ok(keys)
}

fn write(home: &Path, name: &str, data: &[u8]) -> Result<()> {
    ensure!(data.len() as u64 <= MAX, "registry capacity exceeded");
    let tmp = home.join(format!(".{}.tmp", random()));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        fs::rename(&tmp, home.join(name))?;
        File::open(home)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn blocked(home: &Path, config: &Config) -> Result<bool> {
    let denied = read(home)?;
    let (pair, _) = phone_keys(&config.reader, &config.approver)?;
    Ok(pair.iter().any(|key| denied.contains(key)))
}

pub fn revoke(home: &Path, config: &Config) -> Result<()> {
    let mut denied = read(home)?;
    let (pair, _) = phone_keys(&config.reader, &config.approver)?;
    denied.extend(pair);
    write(home, STORE, &serde_json::to_vec(&denied)?)?;
    ensure!(read(home)? == denied, "could not confirm revocation");
    Ok(())
}

/// This is only called offline in the unprivileged preview directory. A new
/// pair must never inherit an old approval, Mac ID or unverified network state.
pub fn replace_preview(home: &Path, expected: &str, pair: &str) -> Result<String> {
    let _lock = server_lock(home, false)?;
    match fs::symlink_metadata(home.join("pending-network.json")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        _ => anyhow::bail!("network recovery must be verified first"),
    }
    let path = home.join("config.json");
    check_owner(&path)?;
    ensure!(
        fs::symlink_metadata(&path)?.is_file(),
        "invalid config file"
    );
    let mut c: Config = serde_json::from_slice(&fs::read(&path)?)?;
    c.validate(false)?;
    ensure!(c.uid == uid(), "preview owner mismatch");
    let (_, old) = phone_keys(&c.reader, &c.approver)?;
    ensure!(
        old == expected && blocked(home, &c)?,
        "revoke current phone before replacement"
    );
    let (reader, approver) = pair.split_once('.').context("paste both public keys")?;
    c.reader = reader.into();
    c.approver = approver.into();
    c.mac = random();
    c.validate(false)?;
    ensure!(!blocked(home, &c)?, "retired phone key");
    let (_, id) = phone_keys(&c.reader, &c.approver)?;
    write(home, "config.json", &serde_json::to_vec(&c)?)?;
    Ok(id)
}
