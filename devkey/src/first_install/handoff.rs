//! Read-only comparison of the desktop export. A match establishes consistency
//! only. The operator must independently trust the intended phone and targets.
use super::{LIMIT, decode};
use crate::{
    network_form::{Handoff, NetworkState, Receipt},
    policy, policy_network, storage, uid,
};
use anyhow::{Context, Result, ensure};
use devkey::Config;
use devkey_protocol::{Network, phone_keys};
use std::{fs, os::unix::fs::MetadataExt, path::Path};

pub(crate) fn run(args: &[String], probe: bool) -> Result<()> {
    let expected = if probe {
        ensure!(
            cfg!(target_os = "macos") && args.len() == 3,
            "check-handoff-network UID CONFIG_SHA NETWORK_SHA requires macOS"
        );
        Some((args[1].as_str(), args[2].as_str()))
    } else {
        ensure!(args.len() == 1, "review-handoff UID");
        None
    };
    let id = args[0]
        .parse::<u32>()
        .ok()
        .filter(|id| *id > 0 && *id < u32::MAX && id.to_string() == args[0])
        .context("invalid UID")?;
    let result =
        review(Path::new("."), id, expected, devkey::network::observe_macos).map_err(|_| {
            anyhow::anyhow!(
                "check private handoff folder, target UID, original files and reviewed digests"
            )
        })?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    ensure!(
        result
            .observations
            .is_none_or(|states| states.iter().all(|s| *s == NetworkState::Baseline)),
        "network baseline not confirmed"
    );
    Ok(())
}

fn compare(parent: &Path, owner: u32) -> Result<Handoff> {
    let meta = fs::symlink_metadata(parent)?;
    ensure!(
        meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o7777 == 0o700,
        "unsafe handoff folder"
    );
    for item in fs::read_dir(parent)? {
        let item = item?;
        // Finder may write a display preference when the operator chooses
        // the folder. Never open that file, and never accept links.
        if item.file_name() == ".DS_Store" {
            let m = fs::symlink_metadata(item.path())?;
            ensure!(
                m.is_file() && m.uid() == uid() && m.nlink() == 1,
                "unexpected Finder metadata"
            );
            continue;
        }
        ensure!(
            matches!(item.file_name().to_str(), Some("stage" | "DevKey.policy")),
            "unexpected handoff entry"
        );
    }
    let path = parent.join("DevKey.policy");
    ensure!(
        fs::symlink_metadata(&path)?.is_file(),
        "expected a private package"
    );
    let raw = storage::private_file(&path, LIMIT)?.context("missing package")?;
    let original = policy::stage_at(&parent.join("stage"))?;
    let config_sha256 = policy::digest(&original.config);
    let network_sha256 = original
        .network
        .as_deref()
        .map(policy::digest)
        .unwrap_or_else(|| "none".to_owned());
    let checked = decode(
        &raw,
        &[
            owner.to_string(),
            config_sha256.clone(),
            network_sha256.clone(),
        ],
    )?;
    ensure!(
        checked.candidate.config == original.config
            && checked.candidate.network == original.network,
        "package mismatch"
    );
    let config: Config = serde_json::from_slice(&original.config)?;
    Ok(Handoff {
        service: config.service,
        candidate: Receipt {
            version: 1,
            uid: owner,
            project: config.project,
            mac: config.mac,
            phone_id: phone_keys(&config.reader, &config.approver)?.1,
            targets: checked.targets,
            config_sha256,
            network_sha256,
        },
        observations: None,
    })
}

fn review(
    parent: &Path,
    owner: u32,
    expected: Option<(&str, &str)>,
    mut observe: impl FnMut(&Network) -> Result<bool>,
) -> Result<Handoff> {
    let mut result = compare(parent, owner)?;
    let states = if let Some((config, network)) = expected {
        let c = &result.candidate;
        ensure!(
            uid() == owner
                && !c.targets.is_empty()
                && config == c.config_sha256
                && network == c.network_sha256,
            "check intended user and reviewed network targets"
        );
        Some(
            c.targets
                .iter()
                .map(|t| policy_network::state(observe(t)))
                .collect(),
        )
    } else {
        None
    };
    ensure!(
        compare(parent, owner)? == result,
        "handoff changed during review"
    );
    result.observations = states;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use p256::ecdsa::SigningKey;
    use std::{
        fs::OpenOptions,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink},
        path::PathBuf,
    };

    struct Lab(PathBuf);
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    impl Lab {
        fn new(owner: u32) -> Self {
            let folder = std::env::temp_dir().join(crate::random());
            let stage = folder.join("stage");
            fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(&stage)
                .unwrap();
            let key = |n| {
                STANDARD.encode(
                    SigningKey::from_slice(&[n; 32])
                        .unwrap()
                        .verifying_key()
                        .to_encoded_point(false),
                )
            };
            let config = Config {
                reader: key(1),
                approver: key(2),
                mac: crate::random(),
                project: "demo".into(),
                service: "devkey.test.build".into(),
                uid: owner,
            };
            storage::write(&stage, "config.json", &serde_json::to_vec(&config).unwrap()).unwrap();
            let bytes = include_str!("../../macos/network.example.json")
                .replace("00000000-0000-4000-8000-000000000001", &crate::random());
            storage::write(&stage, "network.json", bytes.as_bytes()).unwrap();
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(folder.join("DevKey.policy"))
                .unwrap();
            super::super::write_package(&policy::stage_at(&stage).unwrap(), &mut file).unwrap();
            Self(folder)
        }
    }

    #[test]
    fn offline_comparison_never_probes_other_users_or_unreviewed_targets() {
        let other = uid() + 1;
        for id in [other, uid()] {
            let lab = Lab::new(id);
            let report = review(&lab.0, id, None, |_| panic!()).unwrap();
            assert!(report.observations.is_none());
            assert_eq!(report.service, "devkey.test.build");
            let c = &report.candidate;
            assert_eq!(c.uid, id);
            assert_eq!(c.targets.len(), 5);
            let config = c.config_sha256.as_str();
            let network = c.network_sha256.as_str();
            for wrong in [(network, config), (config, "none"), ("invalid", network)] {
                assert!(review(&lab.0, id, Some(wrong), |_| panic!()).is_err());
            }
            assert!(review(&lab.0, id + 1, None, |_| panic!()).is_err());
            let expected = Some((config, network));
            if id == other {
                assert!(review(&lab.0, id, expected, |_| panic!()).is_err());
                continue;
            }
            let mut index = 0;
            let live = review(&lab.0, id, expected, |t| {
                assert_eq!(t, &c.targets[index]);
                index += 1;
                match index {
                    2 => Ok(true),
                    4 => anyhow::bail!("private details CANARY"),
                    _ => Ok(false),
                }
            })
            .unwrap();
            let value = serde_json::to_value(&live).unwrap();
            assert_eq!(
                value["observations"],
                serde_json::json!(["baseline", "active", "baseline", "unknown", "baseline"])
            );
            assert!(!value.to_string().contains("CANARY"));
            let path = lab.0.join("stage/config.json");
            let mut bytes = fs::read(&path).unwrap();
            assert!(
                review(&lab.0, id, expected, |_| {
                    bytes.push(b' ');
                    fs::write(&path, &bytes)?;
                    Ok(false)
                })
                .is_err()
            );
        }
    }

    #[test]
    fn handoff_refuses_changed_package_links_and_unsafe_directories() {
        let lab = Lab::new(uid());
        let check = || review(&lab.0, uid(), None, |_| panic!());
        let file = lab.0.join("DevKey.policy");
        let data = fs::read(&file).unwrap();
        let extra = lab.0.join(".DS_Store");
        fs::write(&extra, b"ignore").unwrap();
        assert!(check().is_ok());
        fs::remove_file(&extra).unwrap();
        symlink(&file, &extra).unwrap();
        assert!(check().is_err());
        fs::remove_file(&extra).unwrap();
        let pending = lab.0.join("pending-network.json");
        fs::write(&pending, b"pending").unwrap();
        assert!(check().is_err());
        assert_eq!(fs::read(&pending).unwrap(), b"pending");
        fs::remove_file(pending).unwrap();
        fs::set_permissions(&lab.0, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(check().is_err());
        fs::set_permissions(&lab.0, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&file, &data[..data.len() - 1]).unwrap();
        assert!(check().is_err());
        fs::write(&file, &data).unwrap();
        let copy = lab.0.with_extension("copy");
        fs::hard_link(&file, &copy).unwrap();
        assert!(check().is_err());
        fs::remove_file(&file).unwrap();
        symlink(&copy, &file).unwrap();
        assert!(check().is_err());
        assert_eq!(fs::read(&copy).unwrap(), data);
        fs::remove_file(copy).unwrap();
    }
}
