//! Compare the authority's durable policy and trust state across a stopped
//! upgrade or rollback. No repair, secret generation or authorization API.
use crate::{codex_config, devices, install, pauses, policy, storage, uid};
use anyhow::{Context, Result, bail, ensure};
use devkey_protocol::wire::Identity;
use serde_json::json;
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use zeroize::Zeroizing;

fn lock_metadata(home: &Path) -> Result<fs::Metadata> {
    let meta =
        fs::symlink_metadata(home.join("server.lock")).context("existing service lock required")?;
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.mode() & 0o7777 == 0o600 && meta.nlink() == 1,
        "unsafe service lock"
    );
    Ok(meta)
}

// Used by both offline comparison and network policy publication. Do not
// trust an earlier check if the lock inode changed or a journal appeared.
pub(super) fn stopped(home: &Path, system: bool, lock: &File) -> Result<install::Inspection> {
    let info = install::policy(home, uid(), system, system).map_err(anyhow::Error::msg)?;
    ensure!(
        !info.recovery_record
            && matches!(fs::symlink_metadata(home.join("control.sock")),Err(e) if e.kind()==ErrorKind::NotFound),
        "stop the service cleanly and complete recovery first"
    );
    let path = lock_metadata(home)?;
    let handle = lock.metadata()?;
    ensure!(
        path.dev() == handle.dev() && path.ino() == handle.ino(),
        "unsafe service lock"
    );
    Ok(info)
}

// Only use an existing service lock. Never initialize missing state.
pub(super) fn acquire(home: &Path, system: bool) -> Result<File> {
    install::policy(home, uid(), system, system).map_err(anyhow::Error::msg)?;
    lock_metadata(home)?;
    let lock = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join("server.lock"))
        .context("existing service lock required")?;
    lock.try_lock()
        .context("service or maintenance in progress")?;
    Ok(lock)
}

// Preview-only policy can be readable by the owner group. Unlike the
// service, refuse hard links so changes via an alias never pass a pin.
fn optional(home: &Path, name: &str) -> Result<Option<String>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.join(name))
    {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let meta = file.metadata()?;
    ensure!(
        install::valid_policy_file(&meta, uid()) && meta.len() <= 4096,
        "unsafe preview policy"
    );
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len(), "preview policy changed");
    let valid = match name {
        "gateway.json" => serde_json::from_slice::<devkey::issuer::Policy>(&bytes)?.valid(),
        "model-catalog.json" => serde_json::from_slice::<devkey::catalog::Policy>(&bytes)?.valid(),
        _ => bail!("unknown preview policy"),
    };
    ensure!(valid, "invalid preview policy");
    Ok(Some(policy::digest(&bytes)))
}

fn fingerprint(home: &Path, system: bool, lock: &File) -> Result<String> {
    let info = stopped(home, system, lock)?;
    let (config, config_hash) = devices::loaded_config(home, system)?;
    let (targets, network) = storage::network_policy(home)?;
    ensure!(
        info.network_policy == network.is_some(),
        "network policy changed"
    );
    devkey::network::validate_targets(&targets)?;
    // Do not call identity(), status() or pauses::load(): all three may
    // create missing material or reconcile divergent copies on startup.
    let secret = Zeroizing::new(
        storage::private_file(&home.join("bridge.key"), 32)?.context("missing bridge identity")?,
    );
    let public = Identity::load(&secret)?.public();
    let revoked = devices::offline_history(home)?;
    let (pair, _) = devkey_protocol::phone_keys(&config.reader, &config.approver)?;
    if let Some(history) = &revoked {
        ensure!(
            history.contains(&pair[0]) == history.contains(&pair[1]),
            "partial revocation"
        );
    }
    let preview = if system {
        None
    } else {
        Some((
            pauses::offline_history(home)?,
            optional(home, "gateway.json")?,
            optional(home, "model-catalog.json")?,
        ))
    };
    // Ordered sets encode the effective records, including absent vs. empty.
    // The mirror copies and revocation floor were checked, not just counted.
    Ok(policy::digest(&serde_json::to_vec(&(
        "devkey.maintenance.v1",
        system,
        uid(),
        config_hash,
        network,
        public,
        revoked,
        preview,
    ))?))
}

pub(super) fn capture(home: &Path, system: bool) -> Result<String> {
    let lock = acquire(home, system)?;
    let pin = fingerprint(home, system, &lock)?;
    ensure!(
        fingerprint(home, system, &lock)? == pin,
        "maintenance state changed"
    );
    stopped(home, system, &lock)?;
    Ok(pin)
}

pub(super) fn run(home: &Path, system: bool, args: &[String]) -> Result<()> {
    let expected = match args {
        [cmd] if cmd == "maintenance-pin" => None,
        [cmd, pin] if cmd == "maintenance-check" && codex_config::valid(pin) => Some(pin),
        _ => bail!("expected maintenance-pin or maintenance-check SHA256"),
    };
    if system {
        ensure!(
            home == Path::new(crate::SYSTEM) && uid() == 0 && cfg!(target_os = "macos"),
            "installed system helper required"
        );
        install::bundle(true, false).map_err(anyhow::Error::msg)?;
        let parent = fs::symlink_metadata("/Library")?;
        ensure!(
            parent.is_dir() && parent.uid() == 0 && parent.mode() & 0o022 == 0,
            "unsafe system parent"
        );
    }
    // Never return paths, record contents, identifiers or a replacement pin
    // on failure. A prior, independently kept pin is the trust anchor.
    let pin = capture(home, system).map_err(|_| {
        anyhow::anyhow!("Offline check unavailable. Verify shutdown, pending recovery, policy, bridge identity and both copies of each registry. No repair attempted.")
    })?;
    let report = if let Some(expected) = expected {
        ensure!(
            expected == &pin,
            "Maintenance state differs. Keep services stopped and check the original backup and revocation history."
        );
        json!({"preview":!system,"readOnly":true,"matched":true})
    } else {
        json!({"preview":!system,"readOnly":true,"maintenanceSha256":pin})
    };
    println!("{report}");
    Ok(())
}
