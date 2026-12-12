//! Private owner-only records, read and committed under the service lock.
use crate::{random, uid};
use anyhow::{Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
pub const MAX: u64 = 256 * 1024;
pub fn private_file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.uid() == uid() && meta.mode() & 0o7777 == 0o600,
        "unsafe owner, mode or file type: {}",
        path.display()
    );
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= limit,
        "oversized file: {}",
        path.display()
    );
    Ok(Some(data))
}

pub fn write(home: &Path, name: &str, data: &[u8]) -> Result<()> {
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

// Apply the same metadata rules as the offline inspection. Validate the
// opened descriptor and bound reads even if the file grows after stat.
pub fn network_policy(home: &Path) -> Result<(Vec<devkey_protocol::Network>, Option<String>)> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join("network.json"))
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), None)),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        crate::install::valid_policy_file(&file.metadata()?, uid()),
        "unsafe network.json"
    );
    let mut data = Vec::new();
    file.take(crate::MAX + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= crate::MAX, "oversized network.json");
    let policy =
        serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!("invalid network.json"))?;
    Ok((policy, Some(crate::policy::digest(&data))))
}
