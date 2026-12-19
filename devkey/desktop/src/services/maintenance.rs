//! Advisory, per-mode inspection. Never send a stop, register a service,
//! edit policy or use a previous preflight result to authorize removal.
use super::{Job, Result, State, tunnel_login::Login};
use serde_json::Value;
use std::{
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::fs::FileTypeExt,
    path::Path,
    time::Duration,
};

#[cfg(test)]
use crate::stop::UNKNOWN;
use crate::stop::snapshot;
pub(super) use crate::stop::{absent, verify_stop};

pub(super) fn port_clear(port: u16) -> bool {
    let local = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let result = TcpStream::connect_timeout(&local, Duration::from_millis(500));
    matches!(result, Err(e) if e.kind() == ErrorKind::ConnectionRefused)
}

fn bridge_port(system: bool) -> u16 {
    if system { 8792 } else { 8791 }
}

pub(super) struct Report {
    system: bool,
    reasons: Vec<String>,
}

impl Report {
    fn label(&self) -> &'static str {
        if self.system {
            "系统模式"
        } else {
            "预览模式"
        }
    }

    pub(super) fn single(&self) -> String {
        let mode = self.label();
        if self.reasons.is_empty() {
            format!("{mode} · 未发现阻塞项。仍需核对其他模式、手动进程、隧道和备份。")
        } else {
            format!("{mode} · 暂勿升级或卸载\n{}", self.reasons.join("\n"))
        }
    }
}

// Never short-circuit on the first unknown mode. A preview app in particular
// lacks the system plists, but may still see a system recovery journal.
pub(super) fn combined(inspect: impl FnMut(bool) -> Report) -> String {
    let reports = [false, true].map(inspect);
    let mut lines = vec![if reports.iter().all(|r| r.reasons.is_empty()) {
        "两种模式 · 本次未发现阻塞项。仍需核对其他用户、手动进程、外部隧道和备份。".to_owned()
    } else {
        "两种模式 · 暂勿升级或卸载".to_owned()
    }];
    for report in reports {
        lines.push(format!(
            "{} · {} 项提示",
            report.label(),
            report.reasons.len()
        ));
        lines.extend(report.reasons);
    }
    lines.join("\n")
}

fn status(home: &Path) -> Option<Value> {
    if !home.symlink_metadata().ok()?.is_dir()
        || !home
            .join("control.sock")
            .symlink_metadata()
            .ok()?
            .file_type()
            .is_socket()
    {
        return None;
    }
    super::super::request_at(home, serde_json::json!({"kind":"status"}))
}

pub(super) fn check(
    state_of: impl Fn(Job) -> Result<State>,
    system: bool,
    home: Option<&Path>,
    reminder_active: bool,
    login: Login,
    probe: impl FnOnce(u16) -> bool,
) -> Report {
    let Some(home) = home else {
        return Report {
            system,
            reasons: vec!["无法定位配置目录，请核对当前登录用户。".into()],
        };
    };
    let authority = state_of(Job::Authority).ok();
    let bridge = state_of(Job::Bridge).ok();
    let no_socket = absent(home, "control.sock");
    let state = status(home);
    let no_listener = probe(bridge_port(system));
    // Registration may change while a slow service is answering.
    let stable = |job, before: Option<State>| before.filter(|s| state_of(job).ok() == Some(*s));
    let evidence = Evidence {
        authority: stable(Job::Authority, authority),
        bridge: stable(Job::Bridge, bridge),
        no_journal: absent(home, "pending-network.json"),
        no_socket: no_socket && absent(home, "control.sock"),
        no_listener,
        login,
        reminder_active,
    };
    assess(system, evidence, state.as_ref())
}

#[derive(Clone, Copy)]
struct Evidence {
    authority: Option<State>,
    bridge: Option<State>,
    no_journal: bool,
    no_socket: bool,
    no_listener: bool,
    login: Login,
    reminder_active: bool,
}

fn assess(system: bool, observed: Evidence, state: Option<&Value>) -> Report {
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
        if observed.authority == Some(State::Off) {
            reasons.push("授权服务仍在线，请核对手动启动的进程。".into());
        }
    } else if !observed.no_socket || observed.authority == Some(State::Enabled) {
        reasons.push("无法确认授权服务状态。请核对服务进程和控制连接。".into());
    }
    if !observed.no_journal {
        reasons.push("需核对网络恢复记录，请保留原配置及应用。".into());
    }
    let jobs = [observed.authority, observed.bridge];
    if jobs.contains(&None) {
        reasons.push(
            if system {
                "无法确认后台任务登记状态。预览包不含系统任务，请用原安装的正式应用复查。"
            } else {
                "无法确认后台任务登记状态。请核对应用安装位置和签名后复查。"
            }
            .into(),
        );
    }
    if jobs.iter().flatten().any(|s| *s != State::Off) {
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
    Report { system, reasons }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn report(system: bool, observed: Evidence, state: Option<&Value>) -> String {
        assess(system, observed, state).single()
    }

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

    const NO_LOGIN: Login = Login {
        file: Some(false),
        loaded: Some(false),
    };

    #[test]
    fn combined_inspects_both_modes_and_never_clears_a_partial_result() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        for preview in [false, true] {
            for system in [false, true] {
                let mut seen = Vec::new();
                let msg = combined(|mode| {
                    seen.push(mode);
                    check(
                        |_| Ok(State::Off),
                        mode,
                        Some(&home),
                        [preview, system][mode as usize],
                        NO_LOGIN,
                        |port| {
                            assert_eq!(port, if mode { 8792 } else { 8791 });
                            true
                        },
                    )
                });
                assert_eq!(seen, [false, true]);
                assert_eq!(msg.contains("未发现阻塞项"), !(preview || system));
                assert_eq!(msg.contains("暂勿升级或卸载"), preview || system);
                let (a, b) = msg.split_once("系统模式 · ").unwrap();
                assert!(a.contains("预览模式 · "));
                assert_eq!(a.contains("桌面提醒"), preview);
                assert_eq!(b.contains("桌面提醒"), system);
            }
        }
    }

    #[test]
    fn unknown_registration_keeps_recovery_and_bridge_evidence_visible() {
        use std::{fs, os::unix::fs::symlink};
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&home).unwrap();
        let journal = home.join("pending-network.json");
        let socket = home.join("control.sock");
        symlink("private-name", &journal).unwrap();
        symlink("private-socket", &socket).unwrap();
        let msg = combined(|mode| {
            check(
                |job| match job {
                    Job::Authority => Err("private-error".into()),
                    Job::Bridge => Ok(State::Approval),
                },
                mode,
                mode.then_some(home.as_path()),
                false,
                NO_LOGIN,
                |port| {
                    assert_eq!(port, 8792);
                    false
                },
            )
        });
        assert!(!msg.contains("private"));
        assert!(!msg.contains("未发现阻塞项"));
        let (a, b) = msg.split_once("系统模式 · ").unwrap();
        assert!(a.contains("无法定位配置目录"));
        for reason in [
            "核对网络恢复记录",
            "无法确认后台任务登记状态",
            "已登记或待批准",
            "8792",
            "无法确认授权服务状态",
        ] {
            assert!(b.contains(reason), "{msg}");
        }
        for file in [journal, socket] {
            assert!(file.is_symlink());
            fs::remove_file(file).unwrap();
        }
        fs::remove_dir(home).unwrap();
    }

    #[test]
    fn changing_registration_during_inspection_requires_a_recheck() {
        let home = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        for job in [Job::Authority, Job::Bridge] {
            let changed = std::cell::Cell::new(false);
            let msg = check(
                |j| {
                    Ok(if j == job && changed.get() {
                        State::Enabled
                    } else {
                        State::Off
                    })
                },
                false,
                Some(&home),
                false,
                NO_LOGIN,
                |_| {
                    changed.set(true);
                    true
                },
            )
            .single();
            assert!(msg.contains("暂勿升级或卸载"));
            assert!(msg.contains("无法确认后台任务登记状态"));
        }
    }

    #[test]
    fn maintenance_never_clears_unknown_or_manually_started_services() {
        let off = Evidence {
            authority: Some(State::Off),
            bridge: Some(State::Off),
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
                authority: None,
                ..off
            },
            Evidence {
                bridge: None,
                ..off
            },
            Evidence {
                reminder_active: true,
                ..off
            },
            Evidence {
                authority: Some(State::Approval),
                ..off
            },
            Evidence {
                authority: Some(State::Enabled),
                ..off
            },
            Evidence {
                bridge: Some(State::Approval),
                ..off
            },
            Evidence {
                bridge: Some(State::Enabled),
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
