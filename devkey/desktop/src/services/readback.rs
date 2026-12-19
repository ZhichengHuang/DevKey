//! Read the installed helper's bounded, peer-checked reply. Do not contact
//! the authority directly or render arbitrary subprocess output.
use super::{codex, helper, install};
use devkey_protocol::{
    MAX_NETWORK_ROUNDS,
    receipt::{Progress, Recovery},
};
use serde::Deserialize;

const MISSING: &str =
    "无法核实。请检查服务、原编号和最新核对码。记录最长保留 10 分钟，请勿重新申请。";
const INVALID: &str = "结果与申请或服务不符，请检查应用版本和本机状态。";

#[derive(Clone, PartialEq)]
pub(crate) struct Lookup {
    system: bool,
    id: String,
    code: String,
}

impl Lookup {
    pub(crate) fn new(system: bool, id: &str, code: &str) -> Option<Self> {
        let uuid = uuid::Uuid::parse_str(id).ok()?;
        if uuid.get_version_num() != 4
            || uuid.to_string() != id
            || code.len() != 9
            || !code.bytes().enumerate().all(|(i, b)| {
                if i == 4 {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit() && !b.is_ascii_lowercase()
                }
            })
        {
            return None;
        }
        Some(Self {
            system,
            id: id.into(),
            code: code.into(),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Report {
    id: String,
    preview: bool,
    operation: String,
    state: String,
    progress: Progress,
    readiness: String,
    stopped: bool,
    recovery_required: bool,
    confirmed: bool,
}

pub(crate) fn check(query: &Lookup) -> Result<String, &'static str> {
    install::bundle(query.system, true)?;
    let bin = helper().map_err(|_| MISSING)?;
    run(query, codex::command(&bin, query.system))
}

pub(super) fn run(query: &Lookup, mut cmd: std::process::Command) -> Result<String, &'static str> {
    let output = cmd
        .args(["check-network-recovery", &query.id, &query.code])
        .output()
        .map_err(|_| MISSING)?;
    describe(query, output.status.code(), &output.stdout)
}

fn describe(query: &Lookup, exit: Option<i32>, bytes: &[u8]) -> Result<String, &'static str> {
    if bytes.is_empty() || bytes.len() > 2048 || !matches!(exit, Some(0 | 1)) {
        return Err(MISSING);
    }
    let r: Report = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let n = r.progress.attempt;
    if r.id != query.id || r.preview == query.system || n > MAX_NETWORK_ROUNDS {
        return Err(INVALID);
    }
    let mode = if r.preview { "模拟" } else { "系统" };
    let operation = match r.operation.as_str() {
        "network.dns" => "DNS",
        "network.socks" => "SOCKS 代理",
        "network.http" => "HTTP 代理",
        "network.https" => "HTTPS 代理",
        "network.vpn" => "VPN",
        _ => return Err(INVALID),
    };
    let (state, ended) = match r.state.as_str() {
        "finished" => ("已结束", true),
        "expired" => ("已过期", true),
        "revoked" => ("已撤销", true),
        "spent" => ("次数已用完", true),
        "active" => ("授权仍有效", false),
        "applied" => ("测试中", false),
        "denied" => ("已拒绝", false),
        _ => return Err(INVALID),
    };
    let record = match r.progress.recovery {
        Recovery::NoRecord => "没有恢复记录",
        Recovery::Pending => "恢复待确认",
        Recovery::NeedsRecovery => "仍需恢复",
        Recovery::RestoredWithoutLog => "恢复审计不完整",
        Recovery::Restored => "已记录恢复",
    };
    let current = match r.readiness.as_str() {
        "ready" => "符合初始设置",
        "already_active" => "设置仍启用",
        "unknown" => "无法读取设置",
        "busy" => "网络操作占用中",
        "recovery_required" => "需要恢复",
        "stopped" => "服务已停止",
        _ => return Err(INVALID),
    };
    let verified = ended
        && n > 0
        && r.progress.recovery == Recovery::Restored
        && r.readiness == "ready"
        && !r.stopped
        && !r.recovery_required;
    if verified != r.confirmed || verified != (exit == Some(0)) {
        return Err(INVALID);
    }
    let result = match (verified, r.preview) {
        (true, true) => "已确认模拟恢复，未检查 Mac 系统网络。",
        (true, false) => "核对时已确认恢复。请另行检查实际流量。",
        (false, true) => "模拟恢复未确认，请检查预览服务。无需调整 Mac 网络。",
        (false, false) => "系统恢复未确认，请保留记录并核对本机设置。",
    };
    let caution = if r.recovery_required {
        " · 尚待恢复"
    } else if r.stopped {
        " · 已紧急停止"
    } else {
        ""
    };
    Ok(format!(
        "{mode} {operation} · {state}{caution}\n尝试次数 {n} · {record} · 本次读取 · {current}\n{result}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const ID: &str = "69be73ee-3509-46ba-8241-5d02af05870d";
    const CODE: &str = "78FC-9A12";
    fn report() -> Value {
        json!({"id":ID,"preview":true,"operation":"network.https","state":"finished","stopped":false,
            "recoveryRequired":false,"readiness":"ready","progress":{"attempt":1,"recovery":"restored"},"confirmed":true})
    }
    #[test]
    fn lookup_rejects_malformed_or_conflicting_recovery_evidence() {
        for id in [
            "",
            "--system",
            &ID.to_ascii_uppercase(),
            &ID.replace("-4", "-1"),
        ] {
            assert!(Lookup::new(false, id, CODE).is_none());
        }
        for code in [
            "",
            "--system",
            "78fc-9a12",
            "78FC9A12",
            "78FC-9A12\n",
            "AAAA-雪",
        ] {
            assert!(Lookup::new(false, ID, code).is_none());
        }
        let query = Lookup::new(false, ID, CODE).unwrap();
        let check = |r: &Value, code| describe(&query, code, &serde_json::to_vec(r).unwrap());
        assert!(
            check(&report(), Some(0))
                .unwrap()
                .contains("已确认模拟恢复")
        );
        for code in [None, Some(1), Some(2)] {
            assert!(check(&report(), code).is_err());
        }
        for (path, value) in [
            ("/id", json!("wrong")),
            ("/preview", json!(false)),
            ("/state", json!("active")),
            ("/operation", json!("private-field")),
            ("/readiness", json!("busy")),
            ("/progress/attempt", json!(0)),
            ("/progress/attempt", json!(4)),
            ("/progress/recovery", json!("restoredWithoutLog")),
            ("/stopped", json!(true)),
            ("/recoveryRequired", json!(true)),
            ("/confirmed", json!(false)),
        ] {
            let mut r = report();
            *r.pointer_mut(path).unwrap() = value;
            assert_eq!(check(&r, Some(0)), Err(INVALID), "{path}");
        }
        let mut r = report();
        r["extra"] = json!("private-field");
        assert_eq!(check(&r, Some(0)), Err(INVALID));
        assert_eq!(describe(&query, Some(0), &[0; 2049]), Err(MISSING));
        assert_eq!(describe(&query, Some(1), b""), Err(MISSING));
    }

    #[test]
    fn lookup_distinguishes_simulation_terminal_state_and_current_settings() {
        for system in [false, true] {
            let query = Lookup::new(system, ID, CODE).unwrap();
            for op in ["dns", "socks", "http", "https", "vpn"] {
                let mut r = report();
                r["preview"] = json!(!system);
                r["operation"] = json!(format!("network.{op}"));
                for state in ["revoked", "expired", "spent", "finished"] {
                    r["state"] = json!(state);
                    let message =
                        describe(&query, Some(0), &serde_json::to_vec(&r).unwrap()).unwrap();
                    assert_eq!(message.contains("模拟"), !system);
                    assert!(message.contains(&op.to_uppercase()));
                    assert!(!message.contains(ID) && !message.contains(CODE));
                }
                r["confirmed"] = json!(false);
                for (path, value) in [
                    ("/readiness", json!("unknown")),
                    ("/state", json!("denied")),
                    ("/state", json!("applied")),
                    ("/stopped", json!(true)),
                    ("/recoveryRequired", json!(true)),
                    ("/progress/recovery", json!("needsRecovery")),
                    ("/progress/recovery", json!("pending")),
                    ("/progress/recovery", json!("restoredWithoutLog")),
                    ("/progress/recovery", json!("noRecord")),
                ] {
                    let mut v = r.clone();
                    *v.pointer_mut(path).unwrap() = value;
                    let message =
                        describe(&query, Some(1), &serde_json::to_vec(&v).unwrap()).unwrap();
                    assert!(message.contains("恢复未确认"));
                    assert_eq!(message.contains("无需调整 Mac 网络"), !system);
                }
            }
        }
    }
}
