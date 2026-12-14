//! Optional login-user check before installation. No server connection,
//! policy discovery, command input, output from system tools or writes.
use crate::{first_install, uid};
use anyhow::{Result, ensure};
use devkey_protocol::Network;
use serde_json::{Value, json};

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

fn inspect(
    targets: &[Network],
    mut observe: impl FnMut(&Network) -> Result<bool>,
) -> (Value, bool) {
    let mut ready = !targets.is_empty();
    let mut results = Vec::with_capacity(targets.len());
    for target in targets {
        let state = match observe(target) {
            Ok(false) => "baseline",
            Ok(true) => "active",
            Err(_) => "unknown",
        };
        ready &= state == "baseline";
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
