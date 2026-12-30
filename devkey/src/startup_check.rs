//! Separate opt-in view of this authority's startup, never a task receipt.
use super::{BufReader, Result, UnixStream, Value, exchange, json, round_check};

#[derive(Clone, Copy)]
pub(super) enum View {
    History,
    Baseline,
}
const FAILED: &str = "Startup recovery unavailable. Inspect the Mac and its network settings. Do not resume or replay.";

impl View {
    pub(super) fn server_name(self) -> &'static str {
        match self {
            Self::History => "devkey-startup",
            Self::Baseline => "devkey-baseline",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::History => "get_startup_recovery",
            Self::Baseline => "check_startup_baseline",
        }
    }

    pub(super) fn tool(self, preview: bool) -> Value {
        let mode = if preview {
            "Simulated preview."
        } else {
            "System mode."
        };
        let detail = match self {
            Self::History => {
                "Read this Mac service's startup network event and current pending flags only. Null means no startup observation. Never confirms a task, current settings or traffic."
            }
            Self::Baseline => {
                "Read this Mac service's startup event and check the current setting only for an exact policy match. Null readiness means no matching startup target. Only ready indicates a sampled baseline. Never confirms a task, audit completeness or traffic."
            }
        };
        json!({
            "name":self.name(),
            "description":format!("{mode} {detail} Keep tests paused and inspect the Mac. Do not replay."),
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
        })
    }
}

// Rebuild from allowed values and require an exact reply. In particular,
// never forward a full status snapshot, an old service error, or a target.
fn report(reply: &Value, preview: bool, now: u64) -> Option<Value> {
    let state = &reply["result"];
    let pending = state["networkPending"].as_bool()?;
    let required = state["recoveryRequired"].as_bool()?;
    if required && !pending {
        return None;
    }
    let record = state.get("startupRecovery")?;
    let startup = if record.is_null() {
        Value::Null
    } else {
        let operation = record["operation"].as_str()?;
        let event = record["event"].as_str()?;
        let at = record["at"].as_u64()?;
        if !matches!(
            operation,
            "network.dns" | "network.http" | "network.https" | "network.socks" | "network.vpn"
        ) || !matches!(
            event,
            "network_baseline_confirmed" | "network_restored" | "recovery_required"
        ) || !(1..=now).contains(&at)
        {
            return None;
        }
        json!({"operation":operation, "event":event, "at":at, "preview":preview,
            "auditRecorded":record["auditRecorded"].as_bool()?})
    };
    let mut result = json!({"preview":preview, "startupRecovery":startup,
        "stopped":state["stopped"].as_bool()?, "networkPending":pending,
        "recoveryRequired":required});
    if reply != &json!({"result":result}) {
        return None;
    }
    result["requestMatched"] = json!(false);
    result["currentSettingsChecked"] = json!(false);
    result["resumeAllowed"] = json!(false);
    Some(result)
}

// A successful startup event says nothing about the current setting.
// Only a fresh, conclusive read may set currentSettingsChecked.
fn baseline_report(mut reply: Value, preview: bool, now: u64) -> Option<Value> {
    use devkey::network::Readiness;
    let value = reply
        .get_mut("result")?
        .as_object_mut()?
        .remove("readiness")?;
    if !value.is_null() && !value.is_string() {
        return None;
    }
    let readiness: Option<Readiness> = serde_json::from_value(value).ok()?;
    let mut result = report(&reply, preview, now)?;
    let matched = readiness.is_some();
    let checked = if let Some(state) = readiness {
        if result["startupRecovery"].is_null() {
            return None;
        }
        let required = result["recoveryRequired"].as_bool()?;
        let stopped = result["stopped"].as_bool()?;
        let pending = result["networkPending"].as_bool()?;
        if result["startupRecovery"]["event"] == "recovery_required" && !stopped {
            return None;
        }
        // Match the authority's precedence, including an idle-looking
        // service with a waiting grant (busy without a journal).
        let consistent = match state {
            Readiness::RecoveryRequired => required,
            Readiness::Stopped => stopped && !required,
            Readiness::Busy => !required && !stopped,
            _ => !required && !stopped && !pending,
        };
        if !consistent {
            return None;
        }
        matches!(state, Readiness::Ready | Readiness::AlreadyActive)
    } else {
        false
    };
    result["targetMatched"] = json!(matched);
    result["readiness"] = json!(readiness);
    result["currentSettingsChecked"] = json!(checked);
    Some(result)
}

impl View {
    pub(super) async fn call(
        self,
        peer: &mut BufReader<UnixStream>,
        preview: bool,
        params: &Value,
    ) -> Result<Value> {
        let unavailable = || json!({"isError":true,"content":[{"type":"text","text":FAILED}]});
        if params["name"] != self.name()
            || params
                .get("arguments")
                .is_some_and(|args| args != &json!({}))
        {
            return Ok(unavailable());
        }
        // Transport failure terminates this bound connection. Never reconnect
        // silently to a different service or reuse a delayed response.
        let kind = match self {
            Self::History => "startup-recovery",
            Self::Baseline => "startup-baseline",
        };
        let (reply, now) = round_check::timed(exchange(peer, json!({"kind":kind})), FAILED)
            .await
            .map_err(|_| anyhow::anyhow!(FAILED))?;
        let result = match self {
            Self::History => report(&reply, preview, now),
            Self::Baseline => baseline_report(reply, preview, now),
        };
        let Some(result) = result else {
            return Ok(unavailable());
        };
        Ok(json!({"isError":false,"structuredContent":result,
        "content":[{"type":"text","text":result.to_string()}]}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_history_is_independent_of_current_recovery_and_never_confirms_a_task() {
        let good = json!({"result":{"preview":false,"networkPending":true,"recoveryRequired":true,"stopped":true,
            "startupRecovery":{"event":"network_restored","operation":"network.vpn","preview":false,"at":10,"auditRecorded":false}}});
        let value = report(&good, false, 10).unwrap();
        assert_eq!(value["recoveryRequired"], true);
        assert_eq!(value["startupRecovery"]["auditRecorded"], false);
        assert_eq!(value["resumeAllowed"], false);
        let mut cleared = good.clone();
        cleared["result"]["startupRecovery"]["event"] = json!("recovery_required");
        cleared["result"]["networkPending"] = json!(false);
        cleared["result"]["recoveryRequired"] = json!(false);
        assert!(report(&cleared, false, 12).is_some());
        assert!(report(&good, false, 9).is_none());
        assert!(report(&good, true, 12).is_none());
        for (ptr, value) in [
            ("/result/networkPending", json!(false)),
            ("/result/stopped", json!(0)),
            ("/result/startupRecovery/preview", json!(true)),
            ("/result/startupRecovery/operation", json!("secret")),
            ("/result/startupRecovery/event", json!("secret")),
            ("/result/startupRecovery/at", json!(0)),
            ("/result/startupRecovery/auditRecorded", json!("yes")),
        ] {
            let mut bad = good.clone();
            *bad.pointer_mut(ptr).unwrap() = value;
            assert!(report(&bad, false, 12).is_none());
        }
        for ptr in ["", "/result", "/result/startupRecovery"] {
            let mut bad = good.clone();
            bad.pointer_mut(ptr).unwrap()["extra"] = json!("secret");
            assert!(report(&bad, false, 12).is_none());
        }
        let mut old = good;
        old["result"]
            .as_object_mut()
            .unwrap()
            .remove("startupRecovery");
        assert!(report(&old, false, 12).is_none());
    }

    #[test]
    fn baseline_requires_a_fresh_consistent_read_and_the_bound_mode() {
        let reply = json!({"result":{"preview":false, "stopped":false,
            "networkPending":false,"recoveryRequired":false,"readiness":"ready",
            "startupRecovery":{"event":"network_restored","operation":"network.https",
                "at":10,"preview":false,"auditRecorded":false}}});
        assert!(report(&reply, false, 11).is_none());
        assert!(baseline_report(reply.clone(), true, 11).is_none());
        assert!(baseline_report(reply.clone(), false, 9).is_none());
        for (state, checked) in [
            ("ready", true),
            ("already_active", true),
            ("unknown", false),
            ("busy", false),
        ] {
            let mut r = reply.clone();
            r["result"]["readiness"] = json!(state);
            let out = baseline_report(r, false, 11).unwrap();
            assert_eq!(out["currentSettingsChecked"], checked);
            assert_eq!(out["targetMatched"], true);
            assert_eq!(out["requestMatched"], false);
            assert_eq!(out["resumeAllowed"], false);
            assert_eq!(out["startupRecovery"]["auditRecorded"], false);
        }
        let mut missing = reply.clone();
        missing["result"]
            .as_object_mut()
            .unwrap()
            .remove("readiness");
        assert!(baseline_report(missing, false, 11).is_none());
        for (name, value) in [
            ("startupRecovery", Value::Null),
            ("target", json!("private")),
            ("networkPending", json!(true)),
            ("stopped", json!(true)),
            ("readiness", json!("stopped")),
            ("readiness", json!("recovery_required")),
            ("readiness", json!({"ready":null})),
            ("readiness", json!("private")),
        ] {
            let mut bad = reply.clone();
            bad["result"][name] = value;
            assert!(baseline_report(bad, false, 11).is_none());
        }
    }
}
