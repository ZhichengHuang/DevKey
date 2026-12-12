//! Exercise exactly one registered network operation. The isolated preview
//! supplies test decisions. The installed-system path never signs anything.
use super::client::Tool;
use anyhow::{Context, Result, ensure};
use devkey::{Scope, now, random};
use devkey_protocol::{LEASE_SECONDS, Network};
use serde_json::json;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Deny,
    Finish,
    Revoke,
}

pub struct Plan<'a> {
    pub preview: bool,
    pub mac: &'a str,
    pub uid: u32,
    pub project: &'a str,
    pub target: &'a Network,
    pub end: End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Baseline,
    Approved,
    Applied,
    Restored,
}

fn wait(
    tool: &mut Tool<'_>,
    scope: &Scope,
    from: &str,
    to: &str,
    deadline: u64,
    seq: &mut i32,
) -> Result<()> {
    let limit = Instant::now() + Duration::from_secs(if from == "waiting" { 125 } else { 60 });
    loop {
        *seq += 1;
        let state = tool(*seq, "mac_status", json!({"id":scope.id}), true);
        ensure!(state["scope"] == json!(scope), "request identity changed");
        if state["state"] == to {
            ensure!(
                state["revokedByPhone"] == (to == "revoked"),
                "unexpected revocation cause"
            );
            if to == "active" {
                ensure!(
                    state["remaining"] == 1 && state["until"].as_u64().is_some_and(|t| t > now()),
                    "not a live single-use grant"
                );
            }
            return Ok(());
        }
        ensure!(state["state"] == from, "unexpected approval state");
        ensure!(
            now() < deadline && Instant::now() < limit,
            "decision timed out"
        );
        thread::sleep(Duration::from_secs(1));
    }
}

impl Plan<'_> {
    pub fn exercise(
        &self,
        tool: &mut Tool<'_>,
        base: i32,
        mut observe: impl FnMut(Step, Option<&Scope>) -> Result<()>,
        mut prompt: impl FnMut(&Scope, &str),
    ) -> Result<()> {
        let operation = self.target.operation();
        let resource = self.target.resource(self.preview);
        ensure!(self.target.valid(), "invalid target");
        let ops = tool(base, "mac_list_operations", json!({}), true);
        ensure!(
            ops["preview"] == self.preview && ops["project"] == self.project,
            "unexpected service or project"
        );
        let mut targets = ops["network"]
            .as_array()
            .context("no network operations")?
            .iter()
            .filter(|t| t["operation"] == operation);
        let target = targets.next().context("operation not registered")?;
        ensure!(
            targets.next().is_none()
                && target["resource"] == resource
                && target["seconds"] == LEASE_SECONDS,
            "unexpected registered target"
        );
        observe(Step::Baseline, None)?;
        let mode = if self.preview {
            "模拟"
        } else {
            "真实 Mac 网络"
        };
        let end = match self.end {
            End::Deny => "仅拒绝",
            End::Finish => "执行后立即恢复",
            End::Revoke => "执行后请在手机撤销",
        };
        let reason = format!("Codex {mode}验收 · {operation} · {end}");
        let mut seq = base + 1;
        // Always attempt finish before propagating a failed observation,
        // interrupted RPC or timeout. Also verify recovery on failure.
        let attempt = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
            let proposed = tool(
                seq,
                "mac_request_network",
                json!({"operation":operation,"reason":reason}),
                true,
            );
            ensure!(
                proposed["state"] == "waiting"
                    && proposed["revokedByPhone"] == false
                    && proposed["remaining"] == 0,
                "expected a new approval"
            );
            let scope: Scope = serde_json::from_value(proposed["scope"].clone())?;
            let at = now();
            ensure!(
                !scope.id.is_empty()
                    && proposed["checkCode"] == scope.check_code()
                    && !scope.session.is_empty()
                    && scope.operation == operation
                    && scope.resource == resource
                    && scope.mac == self.mac
                    && scope.uid == self.uid
                    && scope.project == self.project
                    && scope.reason == reason
                    && scope.deadline > at
                    && scope.deadline - at <= 120,
                "unexpected approval scope"
            );
            if self.end == End::Deny {
                prompt(&scope, "deny");
                return wait(tool, &scope, "waiting", "denied", scope.deadline, &mut seq);
            }
            prompt(&scope, "once");
            wait(tool, &scope, "waiting", "active", scope.deadline, &mut seq)?;
            observe(Step::Approved, Some(&scope))?;
            let call = random();
            seq += 1;
            let receipt = tool(
                seq,
                "mac_perform",
                json!({"id":scope.id,"callId":call}),
                true,
            );
            ensure!(
                receipt["ok"] == true
                    && receipt["auditRecorded"] == true
                    && receipt["state"] == "applied"
                    && receipt["callId"] == call
                    && receipt["preview"] == self.preview
                    && receipt["remaining"] == 0,
                "network test did not return a confirmed single-use receipt"
            );
            let until = receipt["until"].as_u64().context("missing finish time")?;
            let at = now();
            ensure!(
                until > at && until - at <= LEASE_SECONDS,
                "unexpected test deadline"
            );
            seq += 1;
            let state = tool(seq, "mac_status", json!({"id":scope.id}), true);
            ensure!(
                state["scope"] == json!(scope)
                    && state["state"] == "applied"
                    && state["remaining"] == 0
                    && state["until"] == until
                    && state["revokedByPhone"] == false,
                "receipt does not match live grant"
            );
            seq += 1;
            let live = tool(seq, "mac_current_task", json!({}), true);
            ensure!(
                live["grant"] == state
                    && live["preview"] == self.preview
                    && live["receipts"][&call] == receipt
                    && live["networkConfirmed"] == true
                    && live["secondsLeft"]
                        .as_u64()
                        .is_some_and(|s| (1..=LEASE_SECONDS).contains(&s)),
                "test setting or original receipt no longer confirmed"
            );
            observe(Step::Applied, Some(&scope))?;
            if self.end == End::Revoke {
                prompt(&scope, "revoke");
                wait(tool, &scope, "applied", "revoked", until, &mut seq)?;
            }
            Ok(())
        }));
        let finish = catch_unwind(AssertUnwindSafe(|| {
            tool(base + 800, "mac_finish", json!({}), true)
        }));
        observe(Step::Restored, None)
            .context("未能独立确认网络恢复。请立即在 Mac 上核查系统设置，保留恢复记录")?;
        ensure!(
            finish.is_ok_and(|r| r["finished"] == true),
            "service did not confirm finish"
        );
        attempt.map_err(|_| anyhow::anyhow!("Codex call interrupted"))??;
        Ok(())
    }
}
