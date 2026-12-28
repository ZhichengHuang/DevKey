//! Change only the installed network target list, never the identity or
//! restart authority. No daemon API, user-supplied paths or network calls.
use crate::{
    MAX, SYSTEM, codex_config, devices,
    first_install::{self, Reviewed},
    policy::{self, Candidate},
    random, storage,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

pub fn run(args: &[String], system: bool) -> Result<()> {
    let [owner, config, old, new] = args else {
        anyhow::bail!("expected UID CONFIG_SHA OLD_NETWORK_SHA_OR_none NEW_NETWORK_SHA_OR_none")
    };
    ensure!(
        (old == "none" || codex_config::valid(old)) && old != new,
        "invalid or unchanged network digest"
    );
    let proposed =
        first_install::read_package(&[owner.clone(), config.clone(), new.clone()], system)?;
    if !system {
        let report = compare(&policy::stage()?, old, &proposed)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    // read_package already required macOS, root and the installed system bundle.
    let home = Path::new(SYSTEM);
    let parent = fs::symlink_metadata(home.parent().context("missing system parent")?)?;
    ensure!(
        parent.is_dir() && parent.uid() == 0 && parent.mode() & 0o022 == 0,
        "unsafe system parent"
    );
    update(home, old, &proposed, |report| {
        first_install::ask(
            report,
            &format!("NETWORK {owner}"),
            "change only the offline network policy",
        )
    })?;
    println!("Network policy verified on disk. No service started or network setting changed.");
    Ok(())
}

fn compare(previous: &Candidate, old: &str, proposed: &Reviewed) -> Result<Value> {
    ensure!(
        previous.config == proposed.candidate.config,
        "config.json must be byte-for-byte identical"
    );
    let hash = |data: &Option<Vec<u8>>| {
        data.as_deref()
            .map(policy::digest)
            .unwrap_or_else(|| "none".into())
    };
    let new = hash(&proposed.candidate.network);
    ensure!(
        hash(&previous.network) == old && old != new,
        "previous network policy differs from review or change is empty"
    );
    let after = &proposed.report;
    let before = previous.report(after["uid"].as_u64().context("user ID")?.try_into()?)?;
    let first = before["capabilities"]
        .as_array()
        .context("old capabilities")?;
    let second = after["capabilities"]
        .as_array()
        .context("new capabilities")?;
    let removed: Vec<_> = first.iter().filter(|c| !second.contains(c)).collect();
    let added: Vec<_> = second.iter().filter(|c| !first.contains(c)).collect();
    let unchanged: Vec<_> = second.iter().filter(|c| first.contains(c)).collect();
    Ok(json!({"scope":"networkPolicyUpdate","offline":true,
        "uid":after["uid"],"project":after["project"],"mac":after["mac"],"phoneId":after["phoneId"],
        "configSha256":after["sha256"]["config.json"],"previousNetworkSha256":old,
        "nextNetworkSha256":new,"removed":removed,"added":added,"unchanged":unchanged}))
}

fn locked_state(home: &Path, lock: &File) -> Result<Candidate> {
    let info = crate::maintenance::stopped(home, true, lock)?;
    let config =
        storage::private_file(&home.join("config.json"), MAX)?.context("missing policy")?;
    let network = storage::private_file(&home.join("network.json"), MAX)?;
    ensure!(
        info.network_policy == network.is_some(),
        "network policy changed"
    );
    let parsed = serde_json::from_slice(&config).context("invalid installed config")?;
    devices::require_active_history(home, &parsed)?;
    Ok(Candidate { config, network })
}

fn update(
    home: &Path,
    old: &str,
    proposed: &Reviewed,
    confirm: impl FnOnce(&Value) -> Result<()>,
) -> Result<()> {
    let lock = crate::maintenance::acquire(home, true)?;
    let report = compare(&locked_state(home, &lock)?, old, proposed)?;
    confirm(&report)?;
    let recheck = || -> Result<()> {
        ensure!(
            compare(&locked_state(home, &lock)?, old, proposed)? == report,
            "review changed"
        );
        Ok(())
    };
    let dest = home.join("network.json");
    if let Some(bytes) = &proposed.candidate.network {
        let temp = home.join(format!(".DevKey-network-{}", random()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        let publish = (|| -> Result<()> {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(bytes)?;
            file.sync_all()?;
            ensure!(
                storage::private_file(&temp, MAX)?.as_deref() == Some(bytes),
                "policy readback failed"
            );
            recheck()?;
            if old == "none" {
                rustix::fs::renameat_with(
                    rustix::fs::CWD,
                    &temp,
                    rustix::fs::CWD,
                    &dest,
                    rustix::fs::RenameFlags::NOREPLACE,
                )?;
            } else {
                fs::rename(&temp, &dest)?;
            }
            Ok(())
        })();
        if publish.is_err() {
            let _ = fs::remove_file(&temp);
        }
        publish?;
    } else {
        // Explicitly reviewed return to an absent file, distinct from [].
        recheck()?;
        fs::remove_file(&dest)?;
    }
    (|| -> Result<()> {
        File::open(home)?.sync_all()?;
        let actual = locked_state(home, &lock)?;
        ensure!(
            actual.network == proposed.candidate.network
                && actual.config == proposed.candidate.config,
            "policy readback mismatch"
        );
        Ok(())
    })()
    .context("network policy already changed; verify on disk before restarting, do not retry")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_lock;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use p256::ecdsa::SigningKey;
    use std::{
        os::unix::fs::{DirBuilderExt, symlink},
        path::PathBuf,
    };

    const OLD: &[u8] = br#"[{"kind":"https","service":"Wi-Fi","port":8080}]"#;
    const NEXT: &[u8] =
        br#"[{"kind":"https","service":"Wi-Fi","port":8888},{"kind":"dns","service":"USB LAN"}]"#;

    struct Lab {
        home: PathBuf,
        data: Vec<u8>,
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.home);
        }
    }
    impl Lab {
        fn new(network: Option<&[u8]>) -> Self {
            let home = std::env::temp_dir().join(random());
            fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
            let key = |n| {
                STANDARD.encode(
                    SigningKey::from_slice(&[n; 32])
                        .unwrap()
                        .verifying_key()
                        .to_encoded_point(false)
                        .as_bytes(),
                )
            };
            let data = serde_json::to_vec(
                &json!({"mac":random(),"uid":501,"project":"Example","service":"devkey.test.lab",
                "reader":key(1),"approver":key(2)}),
            )
            .unwrap();
            storage::write(&home, "config.json", &data).unwrap();
            if let Some(bytes) = network {
                storage::write(&home, "network.json", bytes).unwrap();
            }
            storage::write(&home, "bridge.key", &[1; 32]).unwrap();
            storage::write(&home, "audit.jsonl", b"history").unwrap();
            // Model an already stopped service. Locking and immediately dropping
            // this file can leave a forked parallel test holding the description
            // until exec, preventing the first review from reaching confirmation.
            storage::write(&home, "server.lock", b"").unwrap();
            Self { home, data }
        }

        fn proposed(&self, network: Option<&[u8]>) -> Reviewed {
            let candidate = Candidate {
                config: self.data.clone(),
                network: network.map(Vec::from),
            };
            Reviewed::new(candidate, 501).unwrap()
        }
        fn check(&self, expected: Option<&[u8]>) {
            let read = |s| storage::private_file(&self.home.join(s), MAX).unwrap();
            assert_eq!(read("config.json").unwrap(), self.data);
            assert_eq!(read("network.json").as_deref(), expected);
            assert_eq!(read("audit.jsonl").unwrap(), b"history");
            assert_eq!(read("bridge.key").unwrap(), [1; 32]);
            assert!(!fs::read_dir(&self.home).unwrap().any(|p| {
                p.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".DevKey-network-")
            }));
        }
    }

    #[test]
    fn maintenance_system_pin_detects_history_substitution_and_network_drift() -> Result<()> {
        use crate::maintenance::{acquire, capture, stopped};
        let lab = Lab::new(Some(OLD));
        let home = &lab.home;
        // An unrelated test can fork while we hold the fixture lock. Until
        // exec, that child can keep the previous open file description alive.
        // Retry only contention between independent, stopped-state reads.
        fn stopped_read<T>(check: impl Fn() -> Result<T>) -> Result<T> {
            for _ in 0..50 {
                match check() {
                    Err(e)
                        if matches!(
                            e.downcast_ref::<std::fs::TryLockError>(),
                            Some(std::fs::TryLockError::WouldBlock)
                        ) =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                    other => return other,
                }
            }
            check()
        }
        let read = || stopped_read(|| capture(home, true));
        let original = read()?;
        assert!(stopped_read(|| capture(home, false)).is_err());
        let lock = stopped_read(|| acquire(home, true))?;
        let busy = capture(home, true).unwrap_err();
        assert!(matches!(
            busy.downcast_ref::<std::fs::TryLockError>(),
            Some(std::fs::TryLockError::WouldBlock)
        ));
        fs::rename(home.join("server.lock"), home.join("original.lock"))?;
        storage::write(home, "server.lock", b"")?;
        assert!(stopped(home, true, &lock).is_err());
        drop(lock);
        assert_eq!(read()?, original);
        storage::write(home, "network.json", NEXT)?;
        assert_ne!(read()?, original);
        storage::write(
            home,
            "network.json",
            br#"[{"kind":"https","service":"Wi-Fi","port":0}]"#,
        )?;
        assert!(read().is_err());
        storage::write(home, "network.json", OLD)?;
        assert_eq!(read()?, original);
        let registry = |a: &str, b: &str| -> Result<()> {
            let data = serde_json::to_vec(&[a, b])?;
            for name in ["revoked-keys.json", "revoked-keys.mirror.json"] {
                storage::write(home, name, &data)?;
            }
            Ok(())
        };
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        registry(&first, &second)?;
        assert!(read().is_err());
        assert!(!home.join("revocation-floor.json").exists());
        storage::write(home, "revocation-floor.json", b"2")?;
        let saved = read()?;
        registry(&first, &"c".repeat(64))?;
        assert_ne!(read()?, saved);
        let c = devices::config(home, true)?;
        let (pair, _) = devkey_protocol::phone_keys(&c.reader, &c.approver)?;
        registry(&first, &pair[0])?;
        assert!(read().is_err());
        registry(&pair[0], &pair[1])?;
        assert_ne!(read()?, saved);
        assert!(devices::require_active_history(home, &c).is_err());
        lab.check(Some(OLD));
        Ok(())
    }

    #[test]
    fn network_update_adds_replaces_and_restores_absence_without_changing_identity() {
        let lab = Lab::new(None);
        let install = lab.proposed(Some(OLD));
        update(&lab.home, "none", &install, |r| {
            assert_eq!(r["unchanged"][0]["operation"], "service.restart");
            assert_eq!(r["added"][0]["operation"], "network.https");
            assert_eq!(r["removed"], json!([]));
            Ok(())
        })
        .unwrap();
        lab.check(Some(OLD));
        let next = lab.proposed(Some(NEXT));
        update(&lab.home, &policy::digest(OLD), &next, |r| {
            assert_eq!(
                r["removed"][0]["resource"],
                "system|Wi-Fi|127.0.0.1:8080|300s"
            );
            assert_eq!(
                r["added"][0]["resource"],
                "system|Wi-Fi|127.0.0.1:8888|300s"
            );
            assert_eq!(r["added"][1]["operation"], "network.dns");
            assert_eq!(r["nextNetworkSha256"], policy::digest(NEXT));
            assert!(server_lock(&lab.home, true).is_err());
            assert!(update(&lab.home, &policy::digest(OLD), &next, |_| panic!()).is_err());
            Ok(())
        })
        .unwrap();
        lab.check(Some(NEXT));
        assert!(update(&lab.home, &policy::digest(OLD), &next, |_| panic!()).is_err());
        update(&lab.home, &policy::digest(NEXT), &install, |_| Ok(())).unwrap();
        lab.check(Some(OLD));
        update(
            &lab.home,
            &policy::digest(OLD),
            &lab.proposed(Some(b"[]")),
            |_| Ok(()),
        )
        .unwrap();
        lab.check(Some(b"[]"));
        update(
            &lab.home,
            &policy::digest(b"[]"),
            &lab.proposed(None),
            |_| Ok(()),
        )
        .unwrap();
        lab.check(None);
    }

    #[test]
    fn network_update_rejects_cancellation_stale_review_busy_service_and_identity_drift() {
        let lab = Lab::new(Some(OLD));
        let hash = policy::digest(OLD);
        let next = lab.proposed(Some(NEXT));
        assert!(update(&lab.home, &hash, &next, |_| anyhow::bail!("cancel")).is_err());
        assert!(update(&lab.home, "none", &next, |_| panic!()).is_err());
        assert!(update(&lab.home, &hash, &lab.proposed(Some(OLD)), |_| panic!()).is_err());
        let other = Lab::new(Some(OLD));
        assert!(update(&lab.home, &hash, &other.proposed(Some(NEXT)), |_| panic!()).is_err());
        let lock = server_lock(&lab.home, true).unwrap();
        assert!(update(&lab.home, &hash, &next, |_| panic!()).is_err());
        drop(lock);
        for name in [
            "control.sock",
            "pending-network.json",
            "revoked-keys.mirror.json",
            "revocation-floor.json",
        ] {
            let path = lab.home.join(name);
            symlink("missing", &path).unwrap();
            assert!(update(&lab.home, &hash, &next, |_| panic!()).is_err());
            assert!(path.is_symlink());
            fs::remove_file(path).unwrap();
        }
        let config = serde_json::from_slice(&lab.data).unwrap();
        devices::revoke(&lab.home, &config).unwrap();
        assert!(update(&lab.home, &hash, &next, |_| panic!()).is_err());
        fs::remove_file(lab.home.join("revoked-keys.mirror.json")).unwrap();
        assert!(update(&lab.home, &hash, &next, |_| panic!()).is_err());
        assert!(!lab.home.join("revoked-keys.mirror.json").exists());
        lab.check(Some(OLD));
    }

    #[test]
    fn network_update_rejects_an_inherited_busy_lock_before_confirmation() {
        let lab = Lab::new(Some(OLD));
        let proposed = lab.proposed(Some(NEXT));
        let lock = server_lock(&lab.home, true).unwrap();
        // Like fork before exec, a duplicate keeps the same file description.
        let inherited = lock.try_clone().unwrap();
        drop(lock);
        let err = update(&lab.home, &policy::digest(OLD), &proposed, |_| {
            panic!("busy")
        })
        .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<std::fs::TryLockError>(),
            Some(std::fs::TryLockError::WouldBlock)
        ));
        lab.check(Some(OLD));
        inherited.unlock().unwrap();
        update(&lab.home, &policy::digest(OLD), &proposed, |_| Ok(())).unwrap();
        lab.check(Some(NEXT));
    }

    #[test]
    fn network_update_never_creates_a_lock_or_replaces_an_unsafe_policy() {
        let lab = Lab::new(Some(OLD));
        let proposed = lab.proposed(Some(NEXT));
        let refuse =
            || assert!(update(&lab.home, &policy::digest(OLD), &proposed, |_| panic!()).is_err());
        for name in ["network.json", "server.lock"] {
            let path = lab.home.join(name);
            let other = lab.home.join("other");
            fs::hard_link(&path, &other).unwrap();
            refuse();
            fs::remove_file(&other).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            refuse();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            fs::rename(&path, &other).unwrap();
            refuse();
            assert!(fs::symlink_metadata(&path).is_err());
            symlink(&other, &path).unwrap();
            refuse();
            assert!(path.is_symlink());
            fs::remove_file(&path).unwrap();
            fs::rename(&other, &path).unwrap();
            lab.check(Some(OLD));
        }
    }

    #[test]
    fn network_update_rechecks_under_lock_after_confirmation_before_any_commit() {
        for name in [
            "pending-network.json",
            "control.sock",
            "server.lock",
            "config.json",
            "network.json",
            "revocation-floor.json",
        ] {
            for network in [Some(NEXT), None] {
                let lab = Lab::new(Some(OLD));
                let input = lab.proposed(network);
                let mut confirmed = false;
                let err = update(&lab.home, &policy::digest(OLD), &input, |_| {
                    storage::write(&lab.home, name, b"changed")?;
                    confirmed = true;
                    Ok(())
                })
                .expect_err("a changed policy must never be committed");
                assert!(confirmed, "failed before the {name} change: {err:#}");
                assert_eq!(fs::read(lab.home.join(name)).unwrap(), b"changed");
                if name != "network.json" {
                    assert_eq!(fs::read(lab.home.join("network.json")).unwrap(), OLD);
                }
                if name != "config.json" && name != "network.json" {
                    lab.check(Some(OLD));
                }
            }
        }
    }
}
