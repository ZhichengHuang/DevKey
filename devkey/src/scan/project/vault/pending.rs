//! A durable marker for one uncertain vault write. Never store the value
//! or a fingerprint of it. Only a verified readback may remove the marker.
use super::*;
use serde::Deserialize;
use std::path::Path;
const PENDING: &str = "Invalid or changed pending vault receipt";

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) binding: String,
    pub(super) previous: String,
}

impl Record {
    pub(super) fn read(path: &Path) -> Result<Self> {
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let m = f.metadata()?;
        ensure!(
            m.is_file()
                && m.uid() == crate::uid()
                && m.mode() & 0o7777 == 0o600
                && m.nlink() == 1
                && m.len() <= 256,
            PENDING
        );
        let mut bytes = Vec::new();
        f.take(257).read_to_end(&mut bytes)?;
        let record: Self = serde_json::from_slice(&bytes)?;
        ensure!(serde_json::to_vec(&record)? == bytes, PENDING);
        Ok(record)
    }
    pub(super) fn arm(&self, dir: &File, path: &Path) -> Result<()> {
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        serde_json::to_writer(&mut f, self)?;
        f.sync_all()?;
        dir.sync_all()?;
        ensure!(Self::read(path)? == *self, PENDING);
        Ok(())
    }
    pub(super) fn finish(&self, dir: &File, path: &Path) -> Result<()> {
        ensure!(Self::read(path)? == *self, PENDING);
        fs::remove_file(path)?;
        dir.sync_all()?;
        Ok(())
    }
}
