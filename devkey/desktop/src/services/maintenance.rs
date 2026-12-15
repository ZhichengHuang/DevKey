//! Advisory, per-mode inspection. Never send a stop, register a service,
//! edit policy or use a previous preflight result to authorize removal.
use super::{Backend, Job, Result, State, tunnel_login::Login};
use serde_json::Value;
use std::{
    fs,
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    time::Duration,
};

const UNKNOWN: &str = "服务状态不完整或版本不匹配。请核对当前模式和服务版本，暂勿注销或替换应用。";

#[derive(Default)]
struct Activity {
    waiting: usize,
    active: usize,
    applied: usize,
    stopped: bool,
    pending: bool,
    recovery: bool,
}

fn snapshot(state: &Value, system: bool) -> Result<Activity> {
    let service = state["service"].as_str().ok_or(UNKNOWN)?;
    if !crate::recovery::matches_mode(system, service) {
        return Err(UNKNOWN.into());
    }
    let revoked = state["phoneRevoked"].as_bool().ok_or(UNKNOWN)?;
    let saved = state["revocationSaved"].as_bool().ok_or(UNKNOWN)?;
    if revoked && !saved {
        return Err("手机撤销记录未保存。请关闭隧道，修复存储后重试撤销，暂勿注销或重启。".into());
    }
    let pauses = state["pausedEnvironments"].as_array().ok_or(UNKNOWN)?;
    if (system && !pauses.is_empty())
        || pauses
            .iter()
            .any(|v| v["environment"].as_str().is_none_or(str::is_empty))
    {
        return Err(UNKNOWN.into());
    }
    if pauses.iter().any(|v| v["saved"] != true) {
        return Err(
            "网关暂停记录未确认保存。请隔离外部访问，修复存储后在 Mac 重试暂停，暂勿注销或重启。"
                .into(),
        );
    }
    let mut activity = Activity {
        stopped: state["stopped"].as_bool().ok_or(UNKNOWN)?,
        pending: !state.get("pendingNetwork").ok_or(UNKNOWN)?.is_null(),
        recovery: state["recoveryRequired"].as_bool().ok_or(UNKNOWN)?,
        ..Activity::default()
    };
    for grant in state["grants"].as_array().ok_or(UNKNOWN)? {
        match grant["state"].as_str() {
            Some("waiting") => activity.waiting += 1,
            Some("active") => activity.active += 1,
            Some("applied") => activity.applied += 1,
            Some("expired" | "spent" | "denied" | "revoked") if grant["remaining"] == 0 => (),
            // A preview grant MCP client can remain connected after the
            // test token has been retired. No live uses remain in this state.
            Some("verified" | "failed")
                if !system
                    && grant["remaining"] == 0
                    && grant["scope"]["operation"] == devkey_protocol::grant::OPERATION
                    && grant["scope"]["resource"]
                        .as_str()
                        .and_then(devkey_protocol::grant::parse_verification)
                        .is_some() => {}
            _ => return Err(UNKNOWN.into()),
        }
    }
    Ok(activity)
}

pub(super) fn verify_stop(state: &Value, system: bool) -> Result<()> {
    let a = snapshot(state, system)?;
    if a.recovery || a.pending || a.applied > 0 {
        return Err(if system {
            "网络恢复未完成，已保留服务。请在概览核对目标和初始设置，保留恢复记录，暂勿重启。"
        } else {
            "模拟网络恢复未完成，已保留服务。请检查预览目录权限和可用空间，保留恢复记录，无需调整 Mac 网络。"
        }.into());
    }
    if !a.stopped || a.waiting > 0 || a.active > 0 {
        return Err("尚未确认所有授权和申请已结束，已保留服务。".into());
    }
    Ok(())
}

// A dangling symlink, an unreadable directory or any other error is not
// evidence that the recovery journal / control socket is absent.
pub(super) fn absent(home: &Path, file: &str) -> bool {
    match fs::symlink_metadata(home) {
        Ok(meta) if meta.is_dir() => {
            matches!(fs::symlink_metadata(home.join(file)), Err(e) if e.kind() == ErrorKind::NotFound)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => true,
        _ => false,
    }
}

pub(super) fn port_clear(port: u16) -> bool {
    let local = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let result = TcpStream::connect_timeout(&local, Duration::from_millis(500));
    matches!(result, Err(e) if e.kind() == ErrorKind::ConnectionRefused)
}

fn bridge_port(system: bool) -> u16 {
    if system { 8792 } else { 8791 }
}

pub(super) fn check(
    b: &impl Backend,
    system: bool,
    home: &Path,
    reminder_active: bool,
    login: Login,
    probe: impl FnOnce(u16) -> bool,
) -> Result<String> {
    let authority = b.state(Job::Authority)?;
    let bridge = b.state(Job::Bridge)?;
    let state = super::super::request_at(home, serde_json::json!({"kind":"status"}));
    let evidence = Evidence {
        authority,
        bridge,
        no_journal: absent(home, "pending-network.json"),
        no_socket: absent(home, "control.sock"),
        no_listener: probe(bridge_port(system)),
        login,
        reminder_active,
    };
    Ok(report(system, evidence, state.as_ref()))
}

#[derive(Clone, Copy)]
struct Evidence {
    authority: State,
    bridge: State,
    no_journal: bool,
    no_socket: bool,
    no_listener: bool,
    login: Login,
    reminder_active: bool,
}

fn report(system: bool, observed: Evidence, state: Option<&Value>) -> String {
    let mode = if system { "系统" } else { "预览" };
    let mut reasons = Vec::<String>::new();
    if let Some(value) = state {
        match snapshot(value, system) {
            Err(reason) => reasons.push(reason),
            Ok(a) => {
                if a.waiting + a.active + a.applied > 0 {
                    reasons.push(format!(
                        "等待审批 {} · 已批准 {} · 网络测试 {}。请先结束任务。",
                        a.waiting, a.active, a.applied
                    ));
                }
                if a.recovery || a.pending || a.applied > 0 {
                    reasons.push(
                        if system {
                            "网络尚未确认恢复，请在 Mac 上核对设置。"
                        } else {
                            "模拟网络尚未确认恢复，请核对预览任务与记录，无需调整 Mac 网络。"
                        }
                        .into(),
                    );
                }
            }
        }
        if observed.authority == State::Off {
            reasons.push("授权服务仍在线，请核对手动启动的进程。".into());
        }
    } else if !observed.no_socket || observed.authority == State::Enabled {
        reasons.push("无法确认授权服务状态。请核对服务进程和控制连接。".into());
    }
    if !observed.no_journal {
        reasons.push("需核对网络恢复记录，请保留原配置及应用。".into());
    }
    if observed.authority != State::Off || observed.bridge != State::Off {
        reasons
            .push("后台任务已登记或待批准。请核实网络和保存状态后停用并注销，再重新检查。".into());
    }
    if !observed.no_listener {
        reasons.push(format!(
            "无法确认手机桥端口 {} 已释放。",
            bridge_port(system)
        ));
    }
    if observed.reminder_active {
        reasons.push("本模式的桌面提醒仍在运行。请在「iPhone 审批提醒」中停止后复查。".into());
    }
    if !observed.login.clear() {
        if observed.login.loaded == Some(true) {
            reasons.push("隧道登录项仍处于加载状态，可能自动重启。请核对来源并单独停用。".into());
        }
        if observed.login.file == Some(true) {
            reasons.push("隧道登录项文件仍在。停用后请核对文件并移出登录目录。".into());
        }
        if observed.login.loaded.is_none() || observed.login.file.is_none() {
            reasons.push("无法确认隧道登录项已移除。请在当前登录用户的图形会话中复查。".into());
        }
    }
    if reasons.is_empty() {
        format!("{mode}模式 · 未发现阻塞项。仍需核对其他模式、手动进程、隧道和备份。")
    } else {
        format!("{mode}模式 · 暂勿升级或卸载\n{}", reasons.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stopped() -> Value {
        json!({"service":"preview","stopped":true,"phoneRevoked":false,
               "revocationSaved":false,"pausedEnvironments":[],"grants":[],
               "pendingNetwork":null,"recoveryRequired":false})
    }

    #[test]
    fn stop_requires_an_explicit_complete_snapshot_of_the_right_mode() {
        let mut v = stopped();
        assert!(verify_stop(&v, false).is_ok());
        for field in v.as_object().unwrap().keys() {
            let mut partial = v.clone();
            partial.as_object_mut().unwrap().remove(field);
            assert!(verify_stop(&partial, false).is_err(), "{field}");
        }
        assert!(verify_stop(&v, true).is_err());
        for service in ["network-only", "devkey.test.demo"] {
            v["service"] = json!(service);
            assert!(verify_stop(&v, true).is_ok());
            assert!(verify_stop(&v, false).is_err());
        }
        for service in ["devkey.test.", "devkey.test.bad name", "unknown"] {
            v["service"] = json!(service);
            assert!(verify_stop(&v, true).is_err());
        }
    }

    #[test]
    fn stop_requires_durable_pauses_no_open_grants_and_no_recovery() {
        for (key, bad) in [
            ("stopped", json!(false)),
            ("pendingNetwork", json!({})),
            ("recoveryRequired", json!(true)),
            (
                "pausedEnvironments",
                json!([{"environment":"demo","saved":false}]),
            ),
            ("pausedEnvironments", json!([{"saved":true}])),
            ("grants", json!([{"state":"revoked","remaining":1}])),
        ] {
            let mut v = stopped();
            v[key] = bad;
            assert!(verify_stop(&v, false).is_err(), "{key}");
        }
        let mut v = stopped();
        v["pausedEnvironments"] = json!([{"environment":"demo","saved":true}]);
        for state in [
            "active",
            "waiting",
            "applied",
            "unexpected",
            "revoked",
            "denied",
            "spent",
            "expired",
        ] {
            v["grants"] = json!([{"state":state,"remaining":0}]);
            assert_eq!(
                verify_stop(&v, false).is_ok(),
                matches!(state, "revoked" | "denied" | "spent" | "expired"),
                "{state}"
            );
        }
    }

    #[test]
    fn only_closed_preview_verification_tasks_allow_teardown() {
        for terminal in ["verified", "failed"] {
            let mut state = stopped();
            let target =
                devkey_protocol::grant::verification("demo", "openai", "gateway.example.org")
                    .unwrap();
            state["grants"] = json!([{"state":terminal,"remaining":0,"scope":{"operation":"gateway.grant","resource":target}}]);
            assert!(verify_stop(&state, false).is_ok());
            for (field, bad) in [
                ("/grants/0/remaining", json!(1)),
                ("/grants/0/scope/operation", json!("network.vpn")),
                ("/grants/0/scope/resource", json!("other")),
                ("/grants/0/scope", json!(null)),
                ("/recoveryRequired", json!(true)),
            ] {
                let mut wrong = state.clone();
                *wrong.pointer_mut(field).unwrap() = bad;
                assert!(verify_stop(&wrong, false).is_err());
            }
            state["service"] = json!("network-only");
            assert!(verify_stop(&state, true).is_err());
        }
    }

    #[test]
    fn maintenance_never_clears_unknown_or_manually_started_services() {
        let off = Evidence {
            authority: State::Off,
            bridge: State::Off,
            no_journal: true,
            no_socket: true,
            no_listener: true,
            login: Login {
                file: Some(false),
                loaded: Some(false),
            },
            reminder_active: false,
        };
        assert!(report(false, off, None).contains("未发现阻塞项"));
        for file in [Some(true), Some(false), None] {
            for loaded in [Some(true), Some(false), None] {
                let login = Login { file, loaded };
                let note = report(false, Evidence { login, ..off }, None);
                assert_eq!(note.contains("暂勿升级"), !login.clear());
                assert_eq!(note.contains("仍处于加载状态"), loaded == Some(true));
                assert_eq!(note.contains("文件仍在"), file == Some(true));
                assert_eq!(
                    note.contains("无法确认隧道"),
                    loaded.is_none() || file.is_none()
                );
            }
        }
        for blocked in [
            Evidence {
                reminder_active: true,
                ..off
            },
            Evidence {
                authority: State::Approval,
                ..off
            },
            Evidence {
                authority: State::Enabled,
                ..off
            },
            Evidence {
                bridge: State::Approval,
                ..off
            },
            Evidence {
                bridge: State::Enabled,
                ..off
            },
            Evidence {
                no_journal: false,
                ..off
            },
            Evidence {
                no_socket: false,
                ..off
            },
            Evidence {
                no_listener: false,
                ..off
            },
        ] {
            assert!(report(true, blocked, None).contains("暂勿升级"));
        }
        assert!(report(false, off, Some(&stopped())).contains("手动启动"));
        assert!(report(true, off, Some(&stopped())).contains(UNKNOWN));
        assert_eq!(bridge_port(true), 8792);
    }
}
