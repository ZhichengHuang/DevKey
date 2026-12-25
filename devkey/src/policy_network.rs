//! Login-user network preparation before installation. Only explicit draft
//! creation writes a candidate. No service connection or settings changes.
use crate::{create_network_file, first_install, network_form::NetworkState, policy, uid};
use anyhow::{Result, ensure};
use devkey_protocol::Network;
use serde_json::{Value, json};
use std::path::Path;

pub fn draft(args: &[String]) -> Result<()> {
    let report = draft_at(Path::new("."), || devkey::network::draft_macos(args))?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn draft_at(home: &Path, collect: impl FnOnce() -> Result<Vec<Network>>) -> Result<Value> {
    let mut candidate = policy::stage_at(home)?;
    ensure!(
        candidate.network.is_none(),
        "use a new stage without network.json"
    );
    candidate.report(uid())?;
    let targets = collect()?;
    ensure!(!targets.is_empty(), "no network targets");
    let bytes = serde_json::to_vec_pretty(&targets)?;
    candidate.network = Some(bytes.clone());
    let expected = candidate.report(uid())?;

    // macOS reads may take several seconds. Recheck the pinned directory
    // before publishing, then verify the bytes and metadata through review.
    let current = policy::stage_at(home)?;
    ensure!(
        current.config == candidate.config && current.network.is_none(),
        "stage changed during network check"
    );
    create_network_file(home, &bytes)?;
    let saved = policy::stage_at(home)?;
    ensure!(
        saved.report(uid())? == expected,
        "stage changed during draft creation"
    );
    Ok(json!({
        "scope":"networkDraft", "installed":false, "candidate":expected
    }))
}

pub fn run(args: &[String]) -> Result<()> {
    ensure!(
        cfg!(target_os = "macos"),
        "checking network settings requires macOS"
    );
    let reviewed = first_install::read_package(args, false)?;
    let targets = reviewed.network_targets(uid())?;
    let (report, ready) = inspect(targets, devkey::network::observe_macos);
    println!("{report}");
    ensure!(
        ready,
        "network baseline not confirmed; review targets on this Mac before installation"
    );
    Ok(())
}

pub(crate) fn state(read: Result<bool>) -> NetworkState {
    match read {
        Ok(false) => NetworkState::Baseline,
        Ok(true) => NetworkState::Active,
        Err(_) => NetworkState::Unknown,
    }
}

fn inspect(
    targets: &[Network],
    mut observe: impl FnMut(&Network) -> Result<bool>,
) -> (Value, bool) {
    let mut ready = !targets.is_empty();
    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        let state = state(observe(target));
        ready &= state == NetworkState::Baseline;
        results.push(json!({"operation":target.operation(),"state":state}));
    }
    (
        json!({"version":1,"scope":"candidateNetwork","readOnly":true,
        "allAtBaseline":ready,"targets":results}),
        ready,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_creates_one_reviewable_private_file_and_rejects_stage_drift() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use p256::ecdsa::SigningKey;
        use std::{
            fs,
            os::unix::fs::{DirBuilderExt, symlink},
        };
        let key = |n| {
            STANDARD.encode(
                SigningKey::from_slice(&[n; 32])
                    .unwrap()
                    .verifying_key()
                    .to_encoded_point(false)
                    .as_bytes(),
            )
        };
        let home = std::env::temp_dir().join(crate::random());
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let config = serde_json::to_vec(&json!({
            "uid":uid(),"mac":crate::random(),"project":"Lab",
            "reader":key(1),"approver":key(2),"service":"network-only"
        }))
        .unwrap();
        let path = home.join("network.json");
        let write = |bytes: &[u8]| crate::storage::write(&home, "config.json", bytes).unwrap();
        let targets = || {
            Ok(vec![Network::Https {
                service: "USB LAN".into(),
                port: 8080,
            }])
        };
        let refuse = || assert!(draft_at(&home, || panic!()).is_err());
        refuse();
        write(b"{}");
        refuse();
        write(&config);
        assert!(draft_at(&home, || anyhow::bail!("unavailable")).is_err());
        assert!(
            draft_at(&home, || {
                write(b"{}");
                targets()
            })
            .is_err()
        );
        assert!(!path.exists());
        write(&config);
        let pending = home.join("pending-network.json");
        assert!(
            draft_at(&home, || {
                fs::write(&pending, b"pending")?;
                targets()
            })
            .is_err()
        );
        assert_eq!(fs::read(&pending).unwrap(), b"pending");
        assert!(!path.exists());
        fs::remove_file(&pending).unwrap();
        assert!(
            draft_at(&home, || {
                symlink("config.json", &path)?;
                targets()
            })
            .is_err()
        );
        assert!(path.is_symlink());
        fs::remove_file(&path).unwrap();
        let report = draft_at(&home, targets).unwrap();
        let saved = policy::stage_at(&home).unwrap();
        assert_eq!(
            report,
            json!({"scope":"networkDraft","installed":false,"candidate":saved.report(uid()).unwrap()})
        );
        assert_eq!(saved.config, config);
        assert_eq!(
            saved.report_and_targets(uid()).unwrap().1,
            targets().unwrap()
        );
        refuse();
        assert!(create_network_file(&home, b"[]").is_err());
        assert_eq!(policy::stage_at(&home).unwrap().network, saved.network);
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn every_target_must_match_and_observation_details_stay_private() {
        let data = include_str!("../macos/network.example.json")
            .replace("00000000-0000-4000-8000-000000000001", &crate::random());
        let targets: Vec<Network> = serde_json::from_str(&data).unwrap();
        assert_eq!(targets.len(), 5);
        // Mix all combinations of baseline, active and unknown settings.
        for combination in 0..3_usize.pow(5) {
            let mut index = 0;
            let (report, ready) = inspect(&targets, |target| {
                assert_eq!(target, &targets[index]);
                let outcome = combination / 3_usize.pow(index as u32) % 3;
                index += 1;
                match outcome {
                    0 => Ok(false),
                    1 => Ok(true),
                    _ => anyhow::bail!("private diagnostics CANARY"),
                }
            });
            assert_eq!(index, 5);
            assert_eq!(ready, combination == 0);
            let expected: Vec<_> = targets
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let state =
                        ["baseline", "active", "unknown"][combination / 3_usize.pow(i as u32) % 3];
                    json!({"operation":t.operation(),"state":state})
                })
                .collect();
            assert_eq!(
                report,
                json!({"version":1,"scope":"candidateNetwork","readOnly":true,
                "allAtBaseline":ready,"targets":expected})
            );
        }
        let (empty, ready) = inspect(&[], |_| panic!());
        assert!(!ready);
        assert_eq!(empty["allAtBaseline"], false);
        assert_eq!(empty["targets"], json!([]));
    }
}
