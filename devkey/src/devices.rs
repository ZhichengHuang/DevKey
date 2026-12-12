//! Local revocation registry. Only the server lock holder can change it.
//! The system service has no API to add or replace a trusted phone.
use crate::{Config, SYSTEM, random, server_lock, uid};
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
const MIRROR: &str = "revoked-keys.mirror.json";
const FLOOR: &str = "revocation-floor.json";
const MAX: u64 = 256 * 1024;
type Denied = BTreeSet<String>;

fn private_file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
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

pub fn config(home: &Path, system: bool) -> Result<Config> {
    let data = private_file(&home.join("config.json"), crate::MAX)?.context("missing config")?;
    let c: Config = serde_json::from_slice(&data)?;
    c.validate(system)?;
    ensure!(system || c.uid == uid(), "preview owner mismatch");
    Ok(c)
}

fn read(home: &Path, name: &str) -> Result<Option<Denied>> {
    let Some(data) = private_file(&home.join(name), MAX)? else {
        return Ok(None);
    };
    let keys: Denied = serde_json::from_slice(&data)?;
    ensure!(
        keys.len() >= 2
            && keys.iter().all(|id| id.len() == 64
                && id
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))),
        "invalid revocation registry"
    );
    Ok(Some(keys))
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

fn floor_count(home: &Path) -> Result<Option<usize>> {
    Ok(private_file(&home.join(FLOOR), 16)?
        .map(|bytes| serde_json::from_slice::<usize>(&bytes))
        .transpose()?)
}

// An older installation may have only STORE. Never let the shorter copy
// erase history. Reject malformed files even when the other copy is valid.
fn registry(home: &Path, additions: &[String]) -> Result<Denied> {
    let primary = read(home, STORE)?;
    let mirror = read(home, MIRROR)?;
    // Distinguish a fresh install from loss of both registries and refuse
    // rollback to a smaller history. This is not a hardware monotonic counter.
    let floor = floor_count(home)?;
    let mut denied: Denied = primary
        .iter()
        .flatten()
        .chain(mirror.iter().flatten())
        .cloned()
        .collect();
    if let Some(minimum) = floor {
        ensure!(
            minimum >= 2 && denied.len() >= minimum,
            "incomplete revocation history"
        );
    }
    denied.extend(additions.iter().cloned());
    if denied.is_empty() {
        return Ok(denied);
    }
    let data = serde_json::to_vec(&denied)?;
    // Commit the legacy file first. A crash between renames is repaired on
    // the next locked startup, before the first request can be accepted.
    for (name, copy) in [(STORE, primary), (MIRROR, mirror)] {
        if copy.as_ref() != Some(&denied) {
            write(home, name, &data)?;
        }
    }
    let count = serde_json::to_vec(&denied.len())?;
    if floor != Some(denied.len()) {
        write(home, FLOOR, &count)?;
    }
    if !additions.is_empty() {
        File::open(home)?.sync_all()?;
    }
    for name in [STORE, MIRROR] {
        ensure!(
            read(home, name)?.as_ref() == Some(&denied),
            "could not confirm revocation"
        );
    }
    ensure!(
        floor_count(home)? == Some(denied.len()),
        "could not confirm revocation count"
    );
    Ok(denied)
}

pub enum Revocation {
    Active,
    Partial,
    Complete,
}

pub fn status(home: &Path, config: &Config) -> Result<Revocation> {
    let denied = registry(home, &[])?;
    let (pair, _) = phone_keys(&config.reader, &config.approver)?;
    Ok(match pair.map(|key| denied.contains(&key)) {
        [true, true] => Revocation::Complete,
        [false, false] => Revocation::Active,
        _ => Revocation::Partial,
    })
}

pub fn revoke(home: &Path, config: &Config) -> Result<()> {
    let (pair, _) = phone_keys(&config.reader, &config.approver)?;
    registry(home, &pair)?;
    Ok(())
}

pub fn replace_preview(home: &Path, expected: &str, pair: &str) -> Result<String> {
    replace_offline(home, expected, pair, None)
}

pub fn replace_system(old: &str, new: &str) -> Result<String> {
    ensure!(
        cfg!(target_os = "macos") && uid() == 0,
        "system replacement requires a macOS administrator"
    );
    eprintln!("请粘贴新 iPhone 的两把配对公钥 READER.APPROVER 并回车。请勿输入密码。");
    let pair = public_input(std::io::stdin().lock())?;
    replace_offline(Path::new(SYSTEM), old, &pair, Some(new))
}

fn public_input(input: impl std::io::BufRead) -> Result<String> {
    let mut line = String::new();
    std::io::BufRead::read_line(&mut input.take(257), &mut line)?;
    ensure!(
        !line.is_empty() && line.len() <= 256,
        "expected one public key pair"
    );
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

// The system path always requires an independently verified new fingerprint.
// There is no online request, configurable path or new policy input.
fn replace_offline(
    home: &Path,
    expected: &str,
    pair: &str,
    new_id: Option<&str>,
) -> Result<String> {
    let system = new_id.is_some();
    let _lock = server_lock(home, system)?;
    match fs::symlink_metadata(home.join("pending-network.json")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        _ => anyhow::bail!("network recovery must be verified first"),
    }
    let mut c = config(home, system)?;
    let denied = registry(home, &[])?;
    let (old_keys, old) = phone_keys(&c.reader, &c.approver)?;
    ensure!(old == expected, "current phone fingerprint changed");
    ensure!(
        old_keys.iter().all(|key| denied.contains(key)),
        "revoke both current phone keys before replacement"
    );
    let (reader, approver) = pair.split_once('.').context("paste both public keys")?;
    c.reader = reader.into();
    c.approver = approver.into();
    c.mac = random();
    c.validate(system)?;
    let (next, id) = phone_keys(&c.reader, &c.approver)?;
    ensure!(
        new_id.is_none_or(|expected| expected == id),
        "new phone fingerprint mismatch"
    );
    ensure!(
        !next.iter().any(|key| denied.contains(key)),
        "retired phone key"
    );
    let data = serde_json::to_vec(&c)?;
    write(home, "config.json", &data)?;
    ensure!(
        private_file(&home.join("config.json"), crate::MAX)?.as_ref() == Some(&data),
        "could not verify new config"
    );
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD as B64};
    use p256::ecdsa::SigningKey;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;

    struct Home(PathBuf);
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn home() -> Home {
        let path = std::env::temp_dir().join(random());
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Home(path)
    }

    fn key(n: u8) -> String {
        let signer = SigningKey::from_slice(&[n; 32]).unwrap();
        B64.encode(signer.verifying_key().to_encoded_point(false).as_bytes())
    }

    #[test]
    fn system_offline_replacement_preserves_policy_and_requires_verified_fingerprints() -> Result<()>
    {
        for service in ["network-only", "devkey.test.tunnel"] {
            let h = home();
            let path = &h.0;
            let c = Config {
                mac: random(),
                uid: 501,
                project: "network".into(),
                service: service.into(),
                reader: key(1),
                approver: key(2),
            };
            let old = phone_keys(&c.reader, &c.approver)?.1;
            let new = phone_keys(&key(3), &key(4))?.1;
            let pair = format!("{}.{}", key(3), key(4));
            let previous = serde_json::to_vec(&c)?;
            write(path, "config.json", &previous)?;
            write(path, "network.json", b"[]")?;
            write(path, "bridge.key", &[17; 32])?;
            let attempt = || replace_offline(path, &old, &pair, Some(&new));
            assert!(attempt().is_err());
            revoke(path, &c)?;
            let lock = server_lock(path, true)?;
            assert!(attempt().is_err());
            drop(lock);
            let journal = path.join("pending-network.json");
            symlink("absent", &journal)?;
            assert!(attempt().is_err());
            fs::remove_file(journal)?;
            assert!(replace_offline(path, "stale", &pair, Some(&new)).is_err());
            assert!(replace_offline(path, &old, &pair, Some(&old)).is_err());
            let mixed = format!("{}.{}", key(3), key(1));
            assert!(
                replace_offline(path, &old, &mixed, Some(&phone_keys(&key(3), &key(1))?.1))
                    .is_err()
            );
            let legacy = path.join("config.json");
            fs::set_permissions(&legacy, fs::Permissions::from_mode(0o644))?;
            assert!(attempt().is_err());
            fs::set_permissions(&legacy, fs::Permissions::from_mode(0o600))?;
            assert_eq!(fs::read(&legacy)?, previous);
            assert_eq!(attempt()?, new);
            let installed = config(path, true)?;
            assert_eq!(installed.uid, 501);
            assert_eq!(installed.project, c.project);
            assert_eq!(installed.service, service);
            assert_ne!(installed.mac, c.mac);
            assert_eq!(installed.reader, key(3));
            assert_eq!(installed.approver, key(4));
            assert_eq!(fs::read(path.join("network.json"))?, b"[]");
            assert_eq!(fs::read(path.join("bridge.key"))?, [17; 32]);
            assert!(matches!(status(path, &c)?, Revocation::Complete));
            assert!(attempt().is_err());
        }
        Ok(())
    }

    #[test]
    fn registry_reconciles_divergent_copies_then_rejects_missing_history() -> Result<()> {
        let h = home();
        let path = &h.0;
        let first = phone_keys(&key(1), &key(2))?.0;
        let second = phone_keys(&key(3), &key(4))?.0;
        let before = serde_json::to_vec(&first)?;
        write(path, STORE, &before)?;
        write(path, MIRROR, &serde_json::to_vec(&second)?)?;
        let all = registry(path, &[])?;
        assert_eq!(all.len(), 4);
        for name in [STORE, MIRROR] {
            write(path, name, &before)?;
            assert_eq!(registry(path, &[])?, all);
            assert_eq!(read(path, name)?.as_ref(), Some(&all));
        }
        write(path, MIRROR, &before)?;
        write(path, STORE, &before)?;
        assert!(registry(path, &second).is_err());
        fs::remove_file(path.join(STORE))?;
        fs::remove_file(path.join(MIRROR))?;
        assert!(registry(path, &[]).is_err());
        Ok(())
    }

    #[test]
    fn registry_rejects_links_bad_permissions_and_corrupt_copies() -> Result<()> {
        let h = home();
        let path = &h.0;
        let keys = phone_keys(&key(1), &key(2))?.0;
        registry(path, &keys)?;
        let good = fs::read(path.join(STORE))?;
        let mirror = path.join(MIRROR);
        fs::remove_file(&mirror)?;
        fs::hard_link(path.join(STORE), &mirror)?;
        assert!(registry(path, &[]).is_err());
        fs::remove_file(&mirror)?;
        symlink("not-present", &mirror)?;
        assert!(registry(path, &[]).is_err());
        fs::remove_file(&mirror)?;
        write(path, MIRROR, b"[]")?;
        assert!(registry(path, &[]).is_err());
        write(path, MIRROR, &good)?;
        fs::set_permissions(&mirror, fs::Permissions::from_mode(0o644))?;
        assert!(registry(path, &[]).is_err());
        fs::set_permissions(&mirror, fs::Permissions::from_mode(0o600))?;
        write(path, FLOOR, b"null")?;
        assert!(registry(path, &[]).is_err());
        assert_eq!(fs::read(path.join(STORE))?, good);
        Ok(())
    }

    #[test]
    fn public_key_input_is_bounded_and_reads_only_one_line() {
        assert_eq!(public_input(&b"a.b\r\nc.d\n"[..]).unwrap(), "a.b");
        assert!(public_input(&b""[..]).is_err());
        assert!(public_input(&[b'x'; 257][..]).is_err());
        assert!(public_input(&[0xff; 5][..]).is_err());
    }
}
