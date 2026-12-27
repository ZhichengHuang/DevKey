//! Short-lived, in-memory decision confirmations. They never contain the
//! signed request, its reason, provider tokens or the caller's execution log.
use super::{Grant, Handler, Manager, Network, Phone, Readiness};
use anyhow::{Context, Result, ensure};
use devkey_protocol::receipt::{self, Confirmation, NetworkConfirmation, Progress};
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, time::Instant};

pub const RECOVERY_NOT_FOUND: &str = "no matching recent network decision";
const CAPACITY: usize = 64;
const TTL: u64 = 600;

struct Decision {
    digest: String,
    id: String,
    action: String,
    pause_saved: Option<bool>,
    network: Option<Progress>,
    restart: Option<receipt::RestartProgress>,
    // A post-test comparison only. Retain neither the live roundCheck
    // nor the call ID, and never include this in either phone receipt.
    round_digest: Option<[u8; 32]>,
    // Same immutable policy target as the controller, never a client argument.
    local: Option<(String, Network)>,
    terminal: Option<&'static str>,
    created: u64,
    start: Instant,
}

#[derive(Default)]
pub(super) struct Recent {
    entries: VecDeque<Decision>,
    last_baseline: Option<Instant>,
}

// The local result table is capped at MAX_RESTART_USES. Derive the
// summary from its distinct calls, including failures and lost audit writes.
// Revocation may arrive after the original decision has already aged out.
fn restart_progress(g: &Grant) -> Option<receipt::RestartProgress> {
    (g.scope.operation == "service.restart").then(|| receipt::RestartProgress {
        attempts: g.calls.len() as u8,
        succeeded: g.calls.values().filter(|v| v["ok"] == true).count() as u8,
        audit_missing: g.calls.values().any(|v| v["auditRecorded"] != true),
    })
}

impl Recent {
    pub fn update_restart(&mut self, g: &Grant) {
        if let Some(progress) = restart_progress(g) {
            for item in &mut self.entries {
                if item.id == g.scope.id && item.restart.is_some() {
                    item.restart = Some(progress);
                }
            }
        }
    }

    pub fn expire(&mut self, at: u64) {
        self.entries.retain(|item| {
            at >= item.created && at - item.created < TTL && item.start.elapsed().as_secs() < TTL
        });
    }

    pub fn remember(
        &mut self,
        p: &Phone,
        at: u64,
        pause_saved: Option<bool>,
        grant: Option<&Grant>,
    ) {
        // A phone revocation creates a second decision for the same grant
        // after its live roundCheck has already been cleared.
        let round_digest = grant.filter(|g| g.revoked_by_phone).and_then(|g| {
            let attempt = g.progress?.attempt;
            self.entries
                .iter()
                .rev()
                .find(|d| d.id == p.id && d.network.is_some_and(|old| old.attempt == attempt))
                .and_then(|d| d.round_digest)
        });
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(Decision {
            digest: receipt::digest(p),
            id: p.id.clone(),
            action: p.action.clone(),
            pause_saved,
            network: grant.and_then(|g| g.progress),
            restart: grant.and_then(restart_progress),
            round_digest,
            local: grant.filter(|g| g.progress.is_some()).and_then(|g| {
                let (target, _) = Network::parse(&g.scope.operation, &g.scope.resource)?;
                Some((g.check_code.clone(), target))
            }),
            terminal: None,
            created: at,
            start: Instant::now(),
        });
    }

    pub fn update_network(&mut self, id: &str, progress: Progress, new_pin: Option<&str>) {
        // Only a new activation supplies a pin. Recovery updates retain
        // the association for that attempt. A failed later attempt with
        // no pin still invalidates the old one.
        let digest = new_pin.map(round_digest);
        for item in &mut self.entries {
            if item.id == id
                && let Some(old) = &mut item.network
            {
                if old.attempt != progress.attempt {
                    item.round_digest = digest;
                }
                *old = progress;
            }
        }
    }

    pub fn finish(&mut self, g: &Grant) {
        for item in &mut self.entries {
            if item.id == g.scope.id && item.terminal.is_none() {
                item.terminal = Some(match g.state {
                    "active" | "applied" | "waiting" => "finished",
                    other => other,
                });
            }
        }
    }
}

impl<H: Handler> Manager<H> {
    // Called only after verifying the domain-separated read and consuming
    // its nonce. A missing result gives no evidence about delivery.
    fn decision(&self, digest: &str) -> Result<(&Decision, Confirmation)> {
        let item = self
            .recent
            .entries
            .iter()
            .find(|item| item.digest == digest)
            .context("no confirmation")?;
        let state = item
            .terminal
            .or_else(|| self.grants.get(&item.id).map(|g| g.state))
            .context("no confirmation")?;
        let decision = Confirmation {
            mac: self.config.mac.clone(),
            id: item.id.clone(),
            digest: item.digest.clone(),
            action: item.action.clone(),
            state: state.into(),
            stopped: self.stopped,
            recovery_required: self.recovery_required(),
            pause_saved: item.pause_saved,
        };
        Ok((item, decision))
    }

    pub(super) fn baseline_confirmation(
        &mut self,
        digest: &str,
        at: u64,
    ) -> Result<serde_json::Value> {
        use receipt::Baseline;
        let (item, decision) = self.decision(digest)?;
        let receipt = NetworkConfirmation {
            decision,
            preview: self.config.service == "preview",
            progress: item.network.context("no network confirmation")?,
        };
        let baseline = if !receipt.can_recheck() {
            Baseline::NotChecked
        } else if self
            .recent
            .last_baseline
            .is_some_and(|t| t.elapsed().as_secs() < 5)
        {
            Baseline::Cooldown
        } else {
            let target = item.local.as_ref().context("no network target")?.1.clone();
            let status = self.network_readiness(&target);
            // One shared cooldown across all decisions. Do not cache the result.
            self.recent.last_baseline = Some(Instant::now());
            self.recent.expire(self.handler.wall_time().max(at));
            ensure!(
                self.recent.entries.iter().any(|d| d.digest == digest),
                "no confirmation"
            );
            match status {
                Readiness::Ready => Baseline::Ready,
                Readiness::AlreadyActive => Baseline::AlreadyActive,
                Readiness::Busy => Baseline::Busy,
                Readiness::Unknown | Readiness::RecoveryRequired | Readiness::Stopped => {
                    Baseline::Unknown
                }
            }
        };
        Ok(serde_json::to_value(receipt::BaselineConfirmation {
            receipt,
            baseline,
        })?)
    }

    pub(super) fn confirmation(&self, digest: &str, query: &str) -> Result<serde_json::Value> {
        let (item, decision) = self.decision(digest)?;
        if query == receipt::RESTART_QUERY {
            return Ok(serde_json::to_value(receipt::RestartConfirmation {
                decision,
                preview: self.config.service == "preview",
                progress: item.restart.context("no restart confirmation")?,
            })?);
        }
        if query == receipt::NETWORK_QUERY {
            return Ok(serde_json::to_value(NetworkConfirmation {
                decision,
                preview: self.config.service == "preview",
                progress: item.network.context("no network confirmation")?,
            })?);
        }
        ensure!(query == receipt::QUERY, "unknown confirmation type");
        Ok(serde_json::to_value(decision)?)
    }
}

/// Only for the local socket. Keep history and the current baseline separate.
/// Do not expose the target, signature, digest, reason or originating session.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecoveryCheck {
    pub id: String,
    pub check_code: String,
    pub preview: bool,
    pub operation: String,
    pub state: String,
    pub progress: Progress,
    pub readiness: Readiness,
    pub stopped: bool,
    pub recovery_required: bool,
}

fn round_digest(pin: &str) -> [u8; 32] {
    Sha256::digest(pin.as_bytes()).into()
}

impl RecoveryCheck {
    pub fn confirmed(&self) -> bool {
        receipt::restored(
            &self.state,
            self.progress,
            self.stopped,
            self.recovery_required,
        ) && self.readiness == Readiness::Ready
    }
}

impl<H: Handler> Manager<H> {
    /// The display code selects the signed revision. It grants no authority.
    pub fn check_network_recovery(
        &mut self,
        id: &str,
        code: &str,
        preview: bool,
        at: u64,
    ) -> Result<RecoveryCheck> {
        self.check_network_recovery_for(id, code, preview, at, None)
    }

    /// Optionally constrain the existing local readback to the final attempt
    /// that produced a caller-held roundCheck. No historical grant is revived.
    pub fn check_network_recovery_for(
        &mut self,
        id: &str,
        code: &str,
        preview: bool,
        at: u64,
        round: Option<(&str, &str)>,
    ) -> Result<RecoveryCheck> {
        self.tick(at);
        self.recovery_after_tick(id, code, preview, at, round)
    }

    // Manager::local already ran the watchdog for this request. A recovery
    // read must not run a second watchdog pass or issue any restore command.
    pub(super) fn recovery_after_tick(
        &mut self,
        id: &str,
        code: &str,
        preview: bool,
        at: u64,
        round: Option<(&str, &str)>,
    ) -> Result<RecoveryCheck> {
        ensure!(
            preview == (self.config.service == "preview"),
            RECOVERY_NOT_FOUND
        );
        let expected = round.map(|(operation, pin)| (operation, round_digest(pin)));
        let lookup = |item: &&Decision| {
            item.id == id
                && item.local.as_ref().is_some_and(|(c, target)| {
                    c == code
                        && expected.is_none_or(|(operation, digest)| {
                            target.operation() == operation && item.round_digest == Some(digest)
                        })
                })
        };
        let target = self
            .recent
            .entries
            .iter()
            .rev()
            .find(lookup)
            .and_then(|d| d.local.as_ref())
            .context(RECOVERY_NOT_FOUND)?
            .1
            .clone();
        let readiness = self.network_readiness(&target);
        // The platform getter can block past the receipt's lifetime.
        self.recent.expire(self.handler.wall_time().max(at));
        let item = self
            .recent
            .entries
            .iter()
            .rev()
            .find(lookup)
            .context(RECOVERY_NOT_FOUND)?;
        let state = item
            .terminal
            .or_else(|| self.grants.get(id).map(|g| g.state))
            .context(RECOVERY_NOT_FOUND)?;
        Ok(RecoveryCheck {
            id: id.into(),
            check_code: code.into(),
            preview,
            operation: target.operation().into(),
            state: state.into(),
            progress: item.network.context(RECOVERY_NOT_FOUND)?,
            readiness,
            stopped: self.stopped,
            recovery_required: self.recovery_required(),
        })
    }
}
