//! Offline hints for migrating existing Mac test scripts. Script bytes never
//! become shell commands, tool arguments, paths, policy entries or approvals.
use crate::{codex_config, policy, uid};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::json;
use std::io::{self, IsTerminal};

const USAGE: &str = "review-script [--reviewed CONFIG_SHA256 NETWORK_SHA256_OR_none] < script";

use shared::Policy;
#[path = "../script_review.rs"]
pub(crate) mod shared;

impl Policy {
    fn load(config: &str, network: &str) -> Result<Self> {
        ensure!(
            codex_config::valid(config) && (network == "none" || codex_config::valid(network)),
            USAGE
        );
        let stage = policy::stage()?;
        ensure!(
            policy::digest(&stage.config) == config
                && stage
                    .network
                    .as_deref()
                    .map(policy::digest)
                    .as_deref()
                    .unwrap_or("none")
                    == network,
            "reviewed policy digests do not match"
        );
        let (report, targets) = stage.report_and_targets(uid())?;
        let restart = report["capabilities"].as_array().and_then(|caps| {
            caps.iter()
                .find(|cap| cap["operation"] == "service.restart")
                .and_then(|cap| cap["resource"].as_str())
                .map(str::to_owned)
        });
        Ok(Self { restart, targets })
    }
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let policy = match args {
        [] => None,
        [flag, config, network] if flag == "--reviewed" => {
            Some(Policy::load(config, network).map_err(|_| {
                anyhow!("cannot verify private candidate policy and reviewed digests")
            })?)
        }
        _ => bail!(USAGE),
    };
    let stdin = io::stdin();
    ensure!(!stdin.is_terminal(), USAGE);
    let report = shared::inspect(stdin.lock(), policy.as_ref()).map_err(anyhow::Error::msg)?;
    println!(
        "{}",
        json!({"version":1,"scope":"scriptReview","offline":true,"policyCompared":policy.is_some(),
        "approvalGranted":false,"executionAllowed":false,"literalAnalysisLimited":report.limited,
        "findings":report.findings})
    );
    Ok(())
}
