//! This is a historical note. Current alerts and controls always come from
//! the live service state, including after a manual retry.
use crate::tasks::Card;
use serde_json::Value;

pub fn note(system: bool, state: &Value) -> Option<Card> {
    let observation = &state["startupRecovery"];
    if observation.is_null() {
        return None;
    }
    Some(Card::note(
        label(system, state, observation)
            .unwrap_or_else(|| "本次启动的网络恢复结果无法核对，请检查服务版本和本机设置。".into()),
    ))
}

fn label(system: bool, state: &Value, observation: &Value) -> Option<String> {
    let service = state["service"].as_str()?;
    if observation["preview"].as_bool()? == system
        || (system && service != "network-only" && !service.starts_with("devkey.test."))
        || (!system && service != "preview")
        || observation["at"].as_u64()? == 0
    {
        return None;
    }
    let operation = match observation["operation"].as_str()? {
        "network.dns" => "DNS",
        "network.http" => "HTTP 代理",
        "network.https" => "HTTPS 代理",
        "network.socks" => "SOCKS 代理",
        "network.vpn" => "VPN",
        _ => return None,
    };
    let result = match observation["event"].as_str()? {
        "network_baseline_confirmed" => "当时已是初始设置，未执行更改",
        "network_restored" if system => "当时已恢复并核实初始设置",
        "recovery_required" => "当时未能确认恢复",
        _ => return None,
    };
    let mode = if system { "系统" } else { "模拟" };
    let audit = if observation["auditRecorded"].as_bool()? {
        ""
    } else {
        " · 启动审计写入失败"
    };
    Some(format!("本次启动 · {mode} {operation}\n{result}{audit}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state() -> Value {
        json!({"service":"network-only","startupRecovery":{"operation":"network.vpn",
            "event":"network_restored","preview":false,"at":100,"auditRecorded":true}})
    }

    #[test]
    fn startup_note_is_historical_and_separate_from_current_recovery() {
        let mut s = state();
        s["recoveryRequired"] = json!(true);
        let (heading, _, rows) = crate::describe(true, Some(s.clone()));
        assert!(heading.contains("恢复失败"));
        assert!(rows[0].text.contains("当时已恢复并核实初始设置"));
        s["recoveryRequired"] = json!(false);
        s["stopped"] = json!(true);
        s["startupRecovery"]["event"] = json!("recovery_required");
        s["startupRecovery"]["auditRecorded"] = json!(false);
        let (heading, _, rows) = crate::describe(true, Some(s));
        assert!(heading.contains("已紧急停止"));
        assert!(rows[0].text.contains("当时未能确认恢复 · 启动审计写入失败"));
    }

    #[test]
    fn startup_note_rejects_unknown_or_mixed_mode_reports() {
        let mut s = state();
        assert!(note(false, &s).unwrap().text.contains("无法核对"));
        for field in ["operation", "preview", "auditRecorded", "event", "at"] {
            let mut bad = s.clone();
            bad["startupRecovery"][field] = json!("hidden-data");
            let text = note(true, &bad).unwrap().text;
            assert!(text.contains("无法核对") && !text.contains("hidden-data"));
        }
        s["service"] = json!("preview");
        s["startupRecovery"]["preview"] = json!(true);
        assert!(note(false, &s).unwrap().text.contains("无法核对"));
        s["startupRecovery"]["event"] = json!("network_baseline_confirmed");
        let text = note(false, &s).unwrap().text;
        assert_eq!(text, "本次启动 · 模拟 VPN\n当时已是初始设置，未执行更改");
        assert!(note(false, &json!({})).is_none());
        assert!(note(false, &json!({"startupRecovery":null})).is_none());
    }
}
