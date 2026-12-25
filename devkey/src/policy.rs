//! Offline review of a private staging directory, before administrator install.
//! The working directory stays pinned. Never open the live service directory,
//! acquire its lock, attempt recovery, or forward untrusted JSON error text.
use crate::{MAX, storage, uid};
use anyhow::{Result, anyhow, ensure};
use devkey::{Config, system_capabilities};
use devkey_protocol::{Network, phone_keys};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, os::unix::fs::MetadataExt, path::Path};

fn input(home: &Path, name: &str) -> Result<Vec<u8>> {
    let path = home.join(name);
    // Avoid even attempting to open known non-regular entries. The bounded
    // reader also checks ownership, mode, links and type on the open handle.
    ensure!(
        fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()),
        "expected {name} as a regular file"
    );
    storage::private_file(&path, MAX)
        .ok()
        .flatten()
        .filter(|data| !data.is_empty())
        .ok_or_else(|| {
            anyhow!("check {name}: expected one private 0600 regular file, 1..=16384 bytes")
        })
}

pub fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub(crate) struct Candidate {
    pub config: Vec<u8>,
    pub network: Option<Vec<u8>>,
}

pub fn stage() -> Result<Candidate> {
    stage_at(Path::new("."))
}

pub(crate) fn stage_at(home: &Path) -> Result<Candidate> {
    let dir = fs::symlink_metadata(home)?;
    ensure!(
        dir.is_dir() && dir.uid() == uid() && dir.mode() & 0o7777 == 0o700,
        "use a private 0700 staging directory owned by the intended user"
    );
    let mut has_network = false;
    for entry in fs::read_dir(home)? {
        match entry?.file_name().to_str() {
            Some("config.json") => (),
            Some("network.json") => has_network = true,
            _ => anyhow::bail!("stage only config.json and optional network.json"),
        }
    }

    let candidate = Candidate {
        config: input(home, "config.json")?,
        network: has_network
            .then(|| input(home, "network.json"))
            .transpose()?,
    };
    Ok(candidate)
}

impl Candidate {
    pub fn report(&self, owner: u32) -> Result<Value> {
        Ok(self.report_and_targets(owner)?.0)
    }

    pub(crate) fn report_and_targets(&self, owner: u32) -> Result<(Value, Vec<Network>)> {
        let data = &self.config;
        let config: Config =
            serde_json::from_slice(data).map_err(|_| anyhow!("invalid config.json layout"))?;
        config.validate(true).map_err(|_| {
            anyhow!("check config.json: Mac ID, project, system service and distinct phone keys")
        })?;
        ensure!(
            config.uid == owner,
            "config.json UID must match the intended user"
        );
        let (_, phone_id) = phone_keys(&config.reader, &config.approver)?;
        let mut hashes = json!({"config.json":digest(data)});
        let network: Vec<Network> = if let Some(bytes) = &self.network {
            hashes["network.json"] = json!(digest(bytes));
            serde_json::from_slice(bytes).map_err(|_| anyhow!("invalid network.json layout"))?
        } else {
            vec![]
        };
        let capabilities = system_capabilities(&config, &network)?;
        ensure!(
        !network.iter().any(
            |n| matches!(n, Network::Vpn { uuid } if uuid=="00000000-0000-4000-8000-000000000001")
        ),
        "replace the preview VPN placeholder in network.json or remove that target"
    );
        let report = json!({
            "scope":"systemCandidate", "offline":true,
            "uid":config.uid, "project":config.project, "mac":config.mac,
            "phoneId":phone_id, "sha256":hashes, "capabilities":capabilities
        });
        Ok((report, network))
    }
}

pub fn review() -> Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(&stage()?.report(uid())?)?
    );
    Ok(())
}
