//! Separate current recovery guidance from the historical startup observation.
pub(crate) mod lookup;
use crate::tasks::Card;
use serde_json::Value;

use crate::stop::matches_mode;

// Never echo unvalidated status JSON or suggest changing a real interface
// for a simulated operation. The baseline is an expectation, not a reading.
pub fn pending(system: bool, state: &Value) -> Option<String> {
    use devkey_protocol::Network;
    if state["recoveryRequired"] != true
        || state["stopped"] != true
        || !matches_mode(system, state["service"].as_str()?)
    {
        return None;
    }
    let target: Network = serde_json::from_value(state["pendingNetwork"].clone()).ok()?;
    if !target.valid() {
        return None;
    }
    let (name, baseline) = match &target {
        Network::Dns { service } => (format!("DNS · {service}"), "自动 DNS"),
        Network::Vpn { uuid } => (format!("VPN · {uuid}"), "已断开"),
        Network::Socks { service, port }
        | Network::Http { service, port }
        | Network::Https { service, port } => {
            let proxy = target
                .operation()
                .trim_start_matches("network.")
                .to_ascii_uppercase();
            (
                format!("{proxy} · {service} · 127.0.0.1:{port}"),
                "代理关闭，地址和端口保留",
            )
        }
    };
    let verify_only = match state.get("recoveryVerifyOnly") {
        None => false,
        Some(flag) => flag.as_bool()?,
    };
    let recorded = match state.get("recoveryVerifyRecorded") {
        None => None,
        Some(Value::Null) if !verify_only => None,
        Some(Value::Bool(value)) if verify_only => Some(*value),
        _ => return None,
    };
    Some(if system && verify_only {
        let progress = match recorded {
            Some(true) => "已核对仅核验记录。关闭命令可能尚未执行。",
            Some(false) => "未确认仅核验记录已保存。保留服务和记录，不要重启。",
            None => "旧版服务未报告记录状态，请勿依靠重启恢复。",
        };
        format!(
            "仅核验 · {name}\n请核对初始设置 · {baseline}\n{progress}\n本次重试不会再更改网络。请本人确认并按需手动恢复，再点紧急停止核验。"
        )
    } else if system {
        format!("待恢复 · {name}\n请核对初始设置 · {baseline}")
    } else {
        format!(
            "模拟待恢复 · {name}\n请检查预览目录权限和可用空间，再点紧急停止重试。无需调整 Mac 网络。"
        )
    })
}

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
        || !matches_mode(system, service)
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
    fn verification_only_requires_a_valid_local_recovery() {
        let mut s = json!({"service":"network-only", "recoveryRequired":true,
            "stopped":true,"recoveryVerifyOnly":true, "pendingNetwork":{"kind":"dns","service":"Lab"}});
        let text = pending(true, &s).unwrap();
        assert!(
            text.contains("仅核验") && text.contains("不会再更改网络") && text.contains("自动 DNS")
        );
        assert!(pending(false, &s).is_none());
        s["service"] = json!("preview");
        let simulated = pending(false, &s).unwrap();
        assert!(simulated.contains("无需调整") && !simulated.contains("手动恢复"));
        s["service"] = json!("network-only");
        s["recoveryVerifyOnly"] = json!("private");
        assert!(pending(true, &s).is_none());
        s["recoveryVerifyOnly"] = json!(false);
        assert!(pending(true, &s).unwrap().starts_with("待恢复"));
        s["stopped"] = json!(false);
        assert!(pending(true, &s).is_none());
    }

    #[test]
    fn verification_marker_requires_current_scope_and_never_claims_success() {
        let mut s = json!({"service":"network-only","stopped":true,"recoveryRequired":true,
            "recoveryVerifyOnly":true,"pendingNetwork":{"kind":"dns","service":"Lab"}});
        assert!(pending(true, &s).unwrap().contains("旧版服务"));
        for (saved, note) in [(false, "不要重启"), (true, "可能尚未执行")] {
            s["recoveryVerifyRecorded"] = json!(saved);
            let guidance = pending(true, &s).unwrap();
            assert!(guidance.contains(note) && guidance.contains("手动恢复"));
            assert!(!guidance.contains("已恢复"));
        }
        for invalid in [json!(null), json!("secret"), json!(1)] {
            s["recoveryVerifyRecorded"] = invalid;
            assert!(pending(true, &s).is_none());
        }
        s["recoveryVerifyOnly"] = json!(false);
        s["recoveryVerifyRecorded"] = json!(true);
        assert!(pending(true, &s).is_none());
        s["recoveryVerifyRecorded"] = Value::Null;
        assert!(pending(true, &s).unwrap().starts_with("待恢复"));
    }

    #[test]
    fn live_recovery_names_only_valid_targets_and_distinguishes_simulation() {
        let mut s = state();
        s["recoveryRequired"] = json!(true);
        s["stopped"] = json!(true);
        let targets: Vec<Value> =
            serde_json::from_str(include_str!("../../macos/network.example.json")).unwrap();
        assert_eq!(targets.len(), 5);
        for target in targets {
            s["pendingNetwork"] = target.clone();
            let kind = target["kind"].as_str().unwrap();
            for system in [false, true] {
                s["service"] = json!(if system { "network-only" } else { "preview" });
                let text = pending(system, &s).unwrap();
                assert!(text.contains(&kind.to_ascii_uppercase()));
                assert_eq!(text.contains("无需调整 Mac 网络"), !system);
                assert_eq!(text.contains("请核对初始设置"), system);
                match kind {
                    "dns" => assert_eq!(text.contains("自动 DNS"), system),
                    "vpn" => {
                        assert!(text.contains(target["uuid"].as_str().unwrap()));
                        assert_eq!(text.contains("已断开"), system);
                    }
                    _ => {
                        assert!(text.contains(&format!("127.0.0.1:{}", target["port"])));
                        assert_eq!(text.contains("代理关闭"), system);
                    }
                }
                assert!(pending(!system, &s).is_none());
            }
        }
        for field in ["stopped", "recoveryRequired", "pendingNetwork", "service"] {
            let mut bad = s.clone();
            bad[field] = json!("private-field");
            assert!(pending(true, &bad).is_none());
            assert!(!crate::describe(true, Some(bad)).1.contains("private-field"));
        }
        for target in [
            json!({"kind":"vpn","uuid":"private-field"}),
            json!({"kind":"socks","service":"Wi-Fi","port":12}),
            json!({"kind":"http","service":"Wi-Fi","port":8080,"unexpected":"private-field"}),
        ] {
            s["pendingNetwork"] = target;
            assert!(pending(true, &s).is_none());
            assert!(
                !crate::describe(true, Some(s.clone()))
                    .1
                    .contains("private-field")
            );
        }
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
