//! Separate opt-in view of this authority's startup, never a task receipt.
use super::{BufReader, Result, UnixStream, Value, exchange, json, round_check};

const TOOL: &str = "get_startup_recovery";
const FAILED: &str = "Startup recovery unavailable. Inspect the Mac and its network settings. Do not resume or replay.";

pub(super) fn tool(preview: bool) -> Value {
    let mode = if preview {
        "Simulated preview."
    } else {
        "System mode."
    };
    json!({
        "name":TOOL,
        "description":format!("{mode} Read this Mac service's startup network event and current pending flags only. Null means no startup observation. Never confirms a task, current settings or traffic. Keep tests paused and inspect the Mac. Do not replay."),
        "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
    })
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

pub(super) async fn call(
    peer: &mut BufReader<UnixStream>,
    preview: bool,
    params: &Value,
) -> Result<Value> {
    let unavailable = || json!({"isError":true,"content":[{"type":"text","text":FAILED}]});
    if params["name"] != TOOL
        || params
            .get("arguments")
            .is_some_and(|args| args != &json!({}))
    {
        return Ok(unavailable());
    }
    // Transport failure terminates this bound connection. Never reconnect
    // silently to a different service or reuse a delayed response.
    let (reply, now) =
        round_check::timed(exchange(peer, json!({"kind":"startup-recovery"})), FAILED)
            .await
            .map_err(|_| anyhow::anyhow!(FAILED))?;
    let Some(result) = report(&reply, preview, now) else {
        return Ok(unavailable());
    };
    Ok(json!({"isError":false,"structuredContent":result,
        "content":[{"type":"text","text":result.to_string()}]}))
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
}
