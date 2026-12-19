//! Exercise exactly one registered network operation. The isolated preview
//! supplies test decisions. The installed-system path never signs anything.
#[path = "network_probe/recovery.rs"]
mod recovery;
use super::client::Tool;
use anyhow::{Context, Result, ensure};
use devkey::{Scope, now, random};
use devkey_protocol::{LEASE_SECONDS, MAX_NETWORK_ROUNDS, NETWORK_ROUNDS, Network};
pub use recovery::Recovery;
use serde_json::{Value, json};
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
    Rounds,
    BetweenRevoke,
}
impl End {
    pub fn multiple(self) -> bool {
        matches!(self, Self::Rounds | Self::BetweenRevoke)
    }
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
    RoundApplied(u8),
    RoundRestored(u8),
    Restored,
}

fn wait(
    tool: &mut Tool<'_>,
    scope: &Scope,
    from: &str,
    to: &str,
    deadline: u64,
    seq: &mut i32,
) -> Result<Value> {
    let limit = Instant::now() + Duration::from_secs(if from == "waiting" { 125 } else { 60 });
    loop {
        *seq += 1;
        let state = tool(*seq, "mac_status", json!({"id":scope.id}), true);
        ensure!(state["scope"] == json!(scope), "request identity changed");
        ensure!(Instant::now() < limit, "decision timed out");
        if state["state"] == to {
            ensure!(
                state["revokedByPhone"] == (to == "revoked"),
                "unexpected revocation cause"
            );
            if to == "revoked" {
                ensure!(state["remaining"] == 0, "revocation left unused authority");
            }
            return Ok(state);
        }
        ensure!(state["state"] == from, "unexpected approval state");
        ensure!(now() < deadline, "decision timed out");
        thread::sleep(Duration::from_secs(1));
    }
}

impl Plan<'_> {
    pub fn exercise(
        &self,
        tool: &mut Tool<'_>,
        base: i32,
        mut observe: impl FnMut(Step, Option<&Value>) -> Result<()>,
        mut prompt: impl FnMut(&Scope, &str),
    ) -> Result<Recovery> {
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
        let multiple = self.end.multiple();
        let uses = if multiple { MAX_NETWORK_ROUNDS } else { 1 };
        if multiple {
            let policy = &ops["approvalPolicy"]["operations"][operation];
            let option =
                json!({"action":NETWORK_ROUNDS,"maxUses":uses,"validSeconds":LEASE_SECONDS});
            ensure!(
                policy["restoreTool"] == "mac_restore_network"
                    && policy["roundsShareDeadline"] == true
                    && policy["options"]
                        .as_array()
                        .is_some_and(|options| options.contains(&option)),
                "multi-round policy missing"
            );
        }
        let check = tool(
            base + 1,
            "mac_check_network",
            json!({"operation":operation,"resource":resource}),
            true,
        );
        ensure!(
            check["scope"] == "macConnection"
                && check["project"] == self.project
                && check["preview"] == self.preview
                && check["operation"] == operation
                && check["resource"] == resource
                && check["readiness"] == "ready",
            "network preflight did not confirm this target"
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
            End::Rounds => "同一目标连续启用和恢复 3 轮",
            End::BetweenRevoke => "只执行第一轮，恢复后请在手机撤销剩余次数",
        };
        let reason = format!("Codex {mode}验收 · {operation} · {end}");
        let mut seq = base + 2;
        // Only ever finish the verified task, even when an RPC panics.
        let mut finish_id = None;
        let mut code = None;
        let mut pins = Vec::new();
        let mut last_call = None;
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
            finish_id = Some(scope.id.clone());
            code = Some(scope.check_code());
            if self.end == End::Deny {
                prompt(&scope, "deny");
                return wait(tool, &scope, "waiting", "denied", scope.deadline, &mut seq)
                    .map(|_| ());
            }
            ensure!(
                !multiple || proposed["networkRounds"] == true,
                "rounds unavailable"
            );
            prompt(&scope, if multiple { NETWORK_ROUNDS } else { "once" });
            let approval = wait(tool, &scope, "waiting", "active", scope.deadline, &mut seq)?;
            let deadline = approval["until"]
                .as_u64()
                .context("missing grant deadline")?;
            let at = now();
            ensure!(
                approval["remaining"] == uses
                    && approval["networkRounds"] == multiple
                    && deadline > at
                    && deadline - at <= if multiple { LEASE_SECONDS } else { 60 },
                "phone granted a different scope or deadline"
            );
            observe(Step::Approved, Some(&approval))?;
            let mut history = json!({});
            for round in 1..=uses {
                ensure!(now() < deadline, "grant expired during observation");
                let call = random();
                last_call = Some(call.clone());
                let args = json!({"id":scope.id,"callId":call});
                let remaining = uses - round;
                seq += 1;
                let status = tool(seq, "get_status", json!({"step":args}), true);
                ensure!(
                    status["preview"] == self.preview
                        && status["task"]["id"] == scope.id
                        && status["task"]["state"] == "active"
                        && status["step"]
                            == json!({"id":scope.id,"callId":call,"receipt":null,
                        "guardRequired":round>1,"expectedRemaining":remaining+1}),
                    "step already used or approval count changed"
                );
                let mut guarded = args.clone();
                guarded["expectedRemaining"] = status["step"]["expectedRemaining"].clone();
                seq += 1;
                let receipt = tool(seq, "mac_perform", guarded, true);
                let until = receipt["until"].as_u64().context("missing finish time")?;
                let at = now();
                ensure!(
                    receipt["ok"] == true
                        && receipt["auditRecorded"] == true
                        && receipt["state"] == "applied"
                        && receipt["callId"] == call
                        && receipt["preview"] == self.preview
                        && receipt["expectedRemaining"] == remaining + 1
                        && receipt["remaining"] == remaining
                        && until > at
                        && until - at <= LEASE_SECONDS
                        && (!multiple || until == deadline),
                    "unexpected receipt or extended deadline"
                );
                history[&call] = receipt;
                seq += 1;
                let state = tool(seq, "mac_status", json!({"id":scope.id}), true);
                ensure!(
                    state["scope"] == json!(scope)
                        && state["state"] == "applied"
                        && state["remaining"] == remaining
                        && state["networkRounds"] == multiple
                        && state["until"] == until
                        && state["revokedByPhone"] == false,
                    "receipt does not match live grant"
                );
                seq += 1;
                let live = tool(seq, "mac_current_task", json!({}), true);
                ensure!(
                    live["grant"] == state
                        && live["preview"] == self.preview
                        && live["receipts"] == history
                        && live["appliedCallId"] == call
                        && live["networkConfirmed"] == true
                        && live["secondsLeft"]
                            .as_u64()
                            .is_some_and(|s| (1..=LEASE_SECONDS).contains(&s)),
                    "test setting or original receipt no longer confirmed"
                );
                recovery::record(&mut pins, &live)?;
                observe(
                    if multiple {
                        Step::RoundApplied(round)
                    } else {
                        Step::Applied
                    },
                    Some(&state),
                )?;
                if self.end == End::Revoke {
                    prompt(&scope, "revoke");
                    wait(tool, &scope, "applied", "revoked", until, &mut seq)?;
                }
                // The final restoration deliberately exercises mac_finish.
                if remaining == 0 {
                    break;
                }
                seq += 1;
                let restored = tool(seq, "mac_restore_network", args, true);
                ensure!(
                    restored["id"] == scope.id
                        && restored["preview"] == self.preview
                        && restored["restored"] == true
                        && restored["auditRecorded"] == true
                        && restored["confirmedBeforeRestore"] == true
                        && restored["callId"] == call
                        && restored["state"] == "active"
                        && restored["remaining"] == remaining
                        && restored["until"] == deadline,
                    "round recovery not confirmed"
                );
                seq += 1;
                let between = tool(seq, "mac_current_task", json!({}), true);
                let mut expected = approval.clone();
                expected["remaining"] = json!(remaining);
                ensure!(
                    between["grant"] == expected
                        && between["preview"] == self.preview
                        && between["receipts"] == history
                        && between["lastRoundRestore"] == restored
                        && between["baselineConfirmed"] == true
                        && between.get("appliedCallId") == Some(&Value::Null)
                        && between["networkConfirmed"] == false
                        && between.get("roundCheck").is_none()
                        && between["secondsLeft"]
                            .as_u64()
                            .is_some_and(|s| (1..=LEASE_SECONDS).contains(&s)),
                    "round did not return to the same grant"
                );
                observe(Step::RoundRestored(round), Some(&expected))?;
                if self.end == End::BetweenRevoke {
                    prompt(&scope, "revoke");
                    wait(tool, &scope, "active", "revoked", deadline, &mut seq)?;
                    break;
                }
            }
            Ok(())
        }));
        let finish = finish_id.as_ref().map(|id| {
            catch_unwind(AssertUnwindSafe(|| {
                tool(base + 800, "mac_finish", json!({"id":id}), true)
            }))
        });
        observe(Step::Restored, None)
            .context("未能独立确认网络恢复。请立即在 Mac 上核查系统设置，保留恢复记录")?;
        attempt.map_err(|_| anyhow::anyhow!("Codex call interrupted"))??;
        let done = finish
            .and_then(Result::ok)
            .context("missing finish receipt")?;
        let state = match self.end {
            End::Deny => "denied",
            End::Revoke | End::BetweenRevoke => "revoked",
            End::Finish | End::Rounds => "applied",
        };
        let restore = state == "applied";
        ensure!(
            done["finished"] == true
                && done["auditRecorded"] == true
                && done["id"] == json!(finish_id)
                && done["preview"] == self.preview
                && done["stateBeforeFinish"] == state
                && done["restoredOnFinish"] == restore
                && done.get("appliedCallId") == Some(&json!(last_call.filter(|_| restore))),
            "wrong or incomplete network finish receipt"
        );
        Ok(Recovery {
            preview: self.preview,
            operation: operation.into(),
            end: self.end,
            id: finish_id.context("missing request")?,
            code: code.context("missing check code")?,
            pins,
        })
    }
}
