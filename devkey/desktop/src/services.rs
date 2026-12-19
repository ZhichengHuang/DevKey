#![cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
//! Only the app can request registration. macOS owns the consent prompt.
use std::{env, fs, path::PathBuf, process::Command};
mod bridge;
mod codex;
pub(super) use bridge::check as check_bridge;
#[path = "../../codex_config.rs"]
mod codex_config;
#[path = "../../install.rs"]
mod install;
mod maintenance;
mod readback;
mod removal;
pub(super) use readback::{Lookup, check as check_recovery};
#[path = "../../tunnel_login.rs"]
mod tunnel_login;
pub(super) use codex::copy as reviewed_copy;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Inspect,
    CheckInstall,
    Maintenance,
    MaintenanceBoth,
    CheckNetwork,
    PreviewExamples,
    InspectPhone,
    Environments,
    Pause(usize),
    RevokePhone,
    ReplacePhone,
    Enable,
    Disable,
    Pairing,
    Qr,
    Mcp,
    ReviewedCopy,
    Doctor,
    CheckBridge,
    CheckHttps,
}
#[derive(Copy, Clone, PartialEq, Debug)]
enum State {
    Off,
    Enabled,
    Approval,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Job {
    Authority,
    Bridge,
}

pub enum Output {
    Message(String),
    Phone(String, String),
    Environments(Vec<String>),
    Copy(String, &'static str),
    Pair(devkey_protocol::pairing::Pairing),
}
type Result<T> = std::result::Result<T, String>;

trait Backend {
    fn state(&self, job: Job) -> Result<State>;
    fn enable(&self, job: Job) -> Result<()>;
    fn disable(&self, job: Job) -> Result<()>;
    fn stop_and_verify(&self, state: State) -> Result<impl FnOnce() -> Result<()>>;
}

fn summary(b: &impl Backend) -> Result<String> {
    let label = |s| match s {
        State::Off => "已关闭",
        State::Enabled => "已注册",
        State::Approval => "待系统批准",
    };
    let authority = b.state(Job::Authority)?;
    let bridge = b.state(Job::Bridge)?;
    Ok(format!(
        "授权服务{} · 手机桥{}{}",
        label(authority),
        label(bridge),
        if [authority, bridge].contains(&State::Approval) {
            "\n请前往「系统设置 → 通用 → 登录项与扩展」批准，再点击启用。"
        } else {
            ""
        }
    ))
}

fn change(b: &impl Backend, enable: bool) -> Result<String> {
    let a = b.state(Job::Authority)?;
    let bridge = b.state(Job::Bridge)?;
    if enable {
        if a == State::Off {
            b.enable(Job::Authority)?;
        }
        // Approval can remain pending for an arbitrary time. Do not start
        // a new bridge until the authority is allowed to run.
        if b.state(Job::Authority)? == State::Enabled && bridge == State::Off {
            b.enable(Job::Bridge)
                .map_err(|e| format!("授权服务已注册，手机桥未启用。{e}"))?;
        }
    } else {
        // SMAppService.unregister may kill the process without waiting.
        // First latch the stop and verify recovery while the authority is alive.
        let recheck = if a != State::Off {
            Some(b.stop_and_verify(a)?)
        } else {
            None
        };
        if bridge != State::Off {
            b.disable(Job::Bridge)?;
        }
        if let Some(recheck) = recheck {
            // Registration and the live authority can change independently
            // while macOS processes bridge removal. Never stop a replacement.
            if b.state(Job::Bridge)? != State::Off || b.state(Job::Authority)? != a {
                return Err(
                    "后台服务登记状态发生变化或手机桥尚未注销。请稍后复查，暂勿替换应用。".into(),
                );
            }
            recheck()?;
            b.disable(Job::Authority)?;
        }
    }
    summary(b)
}

pub(super) fn helper() -> Result<PathBuf> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let contents = exe
        .parent()
        .and_then(|p| p.parent())
        .ok_or("找不到应用目录")?;
    let binary = contents.join("Helpers/devkey");
    if !contents.ends_with("Contents") || !binary.is_file() {
        return Err("请使用打包后的 DevKey.app".into());
    }
    Ok(binary)
}
fn snippet(binary: &std::path::Path, system: bool, state: &serde_json::Value) -> Result<String> {
    // SAFETY: geteuid has no arguments or side effects.
    let pin = codex_config::read(state, system, unsafe { libc::geteuid() })
        .ok_or("授权服务版本、模式或本机用户不匹配，请核对后再复制")?;
    let home = env::var_os("DEVKEY_HOME").map(PathBuf::from);
    codex_config::render(binary, system, pin, home.as_deref())
        .ok_or_else(|| "请核对辅助程序和预览配置目录的绝对路径".to_string())
}
pub fn initialize(project: &str, keys: &str) -> Result<String> {
    if project.is_empty() || keys.len() > 256 || !keys.contains('.') {
        return Err("请填写项目名和手机复制的两把公钥".into());
    }
    let output = Command::new(helper()?)
        .args(["init", project, keys])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("初始化失败。请核对公钥和项目名，已有配置不会被覆盖。".into());
    }
    Ok("预览已初始化，点击启用后台服务后复制配对码。".into())
}

fn describe_checks(state: &serde_json::Value, system: bool) -> Result<String> {
    if state["preview"] != !system {
        return Err("服务模式不匹配，请检查连接".into());
    }
    if state["recoveryRequired"] == true {
        return Err("网络尚未恢复，请在 Mac 上核对原始设置".into());
    }
    if state["stopped"] != false || state["recoveryRequired"] != false {
        return Err("授权服务已停止或状态未知".into());
    }
    let checks = state["checks"].as_array().ok_or("请更新本机 DevKey 服务")?;
    if checks.is_empty() {
        return Ok("未登记网络测试目标，请先核对 network.json 并重启服务。".into());
    }
    let mut lines = vec![if system {
        "系统模式 · 仅检查当前配置".to_owned()
    } else {
        "预览模式 · 仅模拟，未读取 Mac 网络设置".to_owned()
    }];
    for check in checks {
        let target = &check["target"];
        let service = || target["service"].as_str().ok_or("缺少网络服务名");
        let name = match target["kind"].as_str() {
            Some("dns") => format!("DNS · {}", service()?),
            Some(kind @ ("socks" | "http" | "https")) => format!(
                "{} · {} · 127.0.0.1:{}",
                kind.to_ascii_uppercase(),
                service()?,
                target["port"].as_u64().ok_or("缺少端口")?
            ),
            Some("vpn") => format!("VPN · {}", target["uuid"].as_str().ok_or("缺少 VPN 标识")?),
            _ => return Err("未知网络操作".into()),
        };
        let detail = match check["readiness"].as_str() {
            Some("ready") => "可申请",
            Some("already_active") => "已经启用，保持原样",
            Some("busy") => "已有申请或测试",
            Some("recovery_required") => "等待网络恢复",
            Some("stopped") => "服务已停止",
            _ => "无法确认初始设置，暂不可申请",
        };
        lines.push(format!("{name} · {detail}"));
    }
    Ok(lines.join("\n"))
}

fn phone_state(state: &serde_json::Value) -> Result<Output> {
    let id = state["phoneId"]
        .as_str()
        .filter(|v| {
            v.len() == 35
                && v.split('-').count() == 4
                && v.split('-')
                    .all(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        })
        .ok_or("缺少手机指纹，请检查服务版本")?;
    let note = if state["phoneRevoked"] == true {
        if state["revocationSaved"] != true {
            "已阻止手机，但撤销记录未保存。立即关闭隧道，检查磁盘并重试撤销。"
        } else if state["recoveryRequired"] != false {
            "手机已撤销，网络还需恢复。请核对网络设置。"
        } else {
            "已保存此模式的手机撤销记录。换机前请停用并注销服务。"
        }
    } else if state["phoneRevoked"] == false {
        "请与 iPhone 复制配对公钥后显示的指纹逐段核对。"
    } else {
        return Err("无法确认手机状态".into());
    };
    Ok(Output::Phone(id.into(), note.into()))
}
pub fn revoke_phone(system: bool, id: &str) -> Result<Output> {
    let state = super::request_body(
        system,
        serde_json::json!({"kind":"revoke-phone","phoneId":id}),
    )
    .ok_or("未确认撤销。请立即关闭外部隧道，再核对手机状态。")?;
    if state["phoneId"] != id || state["phoneRevoked"] != true || state["stopped"] != true {
        return Err("撤销结果不匹配，请重新核对手机".into());
    }
    phone_state(&state)
}
pub fn replace_preview(old: &str, keys: &str) -> Result<Output> {
    if keys.len() > 256 || !keys.contains('.') {
        return Err("请在配对栏粘贴新手机的两把公钥".into());
    }
    let output = Command::new(helper()?)
        .args(["replace-phone", old, keys])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(
            "换机失败。请确认已撤销旧手机、恢复网络并注销后台服务，且两把公钥都是新的。".into(),
        );
    }
    Ok(Output::Phone(
        String::from_utf8_lossy(&output.stdout).trim().into(),
        "预览已换机。请核对新手机指纹，再启用服务并复制新配对码。".into(),
    ))
}
fn read_environments(state: &serde_json::Value) -> Result<Vec<String>> {
    let names = state["configuredEnvironments"]
        .as_array()
        .ok_or("请更新本机 DevKey 服务")?;
    if state["service"] != "preview" || names.len() > 2 {
        return Err("网关环境列表异常".into());
    }
    names
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| {
                    (1..=63).contains(&s.len())
                        && s.bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                        && !s.starts_with('-')
                        && !s.ends_with('-')
                })
                .map(str::to_owned)
                .ok_or("网关环境名称无效".into())
        })
        .collect()
}

fn pause_message(env: &str, state: &serde_json::Value) -> Result<String> {
    if state["environment"] != env || state["state"] != "paused" {
        return Err("未确认暂停，请核对授权状态".into());
    }
    if state["saved"] != true {
        return Err(format!(
            "{env} 已暂停，未确认保存。请检查磁盘，重试暂停，暂勿重启。"
        ));
    }
    Ok(format!("{env} 已暂停并保存。恢复需停服后在本机操作。"))
}

pub fn pause(env: &str) -> Result<Output> {
    let state = super::request_body(
        false,
        serde_json::json!({"kind":"pause-environment","environment":env}),
    )
    .ok_or("未确认暂停，请核对授权状态")?;
    pause_message(env, &state).map(Output::Message)
}

pub fn run(system: bool, action: Action, reminders: [bool; 2]) -> Result<Output> {
    if action == Action::Environments && !system {
        let state = super::request(false, "status").ok_or("请先启用预览服务")?;
        return read_environments(&state).map(Output::Environments);
    }
    if action == Action::InspectPhone {
        let state = super::request(system, "status").ok_or("请先启用授权服务")?;
        return phone_state(&state);
    }
    if action == Action::PreviewExamples {
        if system {
            return Err("系统模式不支持模拟示例".into());
        }
        let result = Command::new(helper()?)
            .arg("preview-network-examples")
            .output()
            .map_err(|_| "无法启动预览助手")?;
        if !result.status.success() {
            return Err("未确认创建。请检查预览初始化、停服状态、待恢复记录和已有的 network.json。已有文件不会被覆盖。".into());
        }
        return Ok(Output::Message(
            "已创建五项模拟目标。启用预览服务后点「检查网络设置」核对。".into(),
        ));
    }
    if action == Action::CheckNetwork {
        let state =
            super::request(system, "check-network").ok_or("无法检查，请确认服务在线并已更新")?;
        return describe_checks(&state, system).map(Output::Message);
    }
    if action == Action::Doctor {
        return codex::doctor(system);
    }
    if action == Action::ReviewedCopy || (system && action == Action::Mcp) {
        return Err("请先核对系统策略摘要".into());
    }
    if action == Action::Mcp {
        let binary = helper()?;
        let state = super::request(false, "codex-binding")
            .ok_or("请先启用同版本的本机授权服务，再复制 Codex 配置")?;
        return snippet(&binary, false, &state).map(|value| {
            Output::Copy(
                value,
                "已复制预览服务绑定配置。合并后重启 Codex，核对项目和预览模式。",
            )
        });
    }
    if action == Action::Pairing {
        let value = super::request(system, "pairing").ok_or("服务未就绪，请先启用")?;
        return Ok(Output::Copy(
            value.as_str().ok_or("无效配对码")?.to_string(),
            "已复制配对码",
        ));
    }
    if matches!(action, Action::Maintenance | Action::MaintenanceBoth) {
        return platform::manage(system, action, reminders).map(Output::Message);
    }
    let home = super::home(system).ok_or("找不到配置目录")?;
    if action == Action::CheckInstall {
        let report = install::inspect(&home, system, true)?;
        let mode = if system { "系统" } else { "预览" };
        let jobs = if report.system_jobs {
            "含系统服务文件"
        } else {
            "仅含预览服务文件"
        };
        let network = if report.network_policy {
            "存在 network.json"
        } else {
            "未安装 network.json"
        };
        let note = if report.recovery_record {
            "检测到网络恢复记录，请在 Mac 核对设置，暂勿升级或卸载。"
        } else {
            "未发现恢复记录。仍需核对签名、公证、访问控制和策略内容。"
        };
        return Ok(Output::Message(format!(
            "{mode}模式 · 安装文件属性检查\n{jobs} · {network}\n{note}"
        )));
    }
    if action == Action::Enable {
        if system {
            // Check the actual running bundle again, independent of any
            // earlier inspection. Stop, recovery and removal remain available.
            // Do not suppress recovery on startup merely because a journal
            // is present. The authority owns the recovery decision.
            install::inspect(&home, true, true)?;
        }
        let config = fs::symlink_metadata(home.join("config.json")).map_err(|_| {
            if system {
                "请先安装管理员审核过的系统策略"
            } else {
                "请先初始化预览"
            }
        })?;
        if !config.is_file() {
            return Err("配置文件无效".into());
        }
    }
    platform::manage(system, action, reminders).map(Output::Message)
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;
    pub fn manage(_: bool, _: Action, _: [bool; 2]) -> Result<String> {
        Err("后台服务需要 macOS".into())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_foundation::NSString;
    use objc2_service_management::{SMAppService, SMAppServiceStatus as Status};
    struct Services {
        system: bool,
    }
    impl Services {
        fn service(&self, job: Job) -> Result<Retained<SMAppService>> {
            let (directory, id) = match (self.system, job) {
                (false, Job::Authority) => ("LaunchAgents", "dev.devkey.preview.plist"),
                (false, Job::Bridge) => ("LaunchAgents", "dev.devkey.preview-bridge.plist"),
                (true, Job::Bridge) => ("LaunchAgents", "dev.devkey.bridge.plist"),
                (true, Job::Authority) => ("LaunchDaemons", "dev.devkey.authority.plist"),
            };
            let contents = helper()?.parent().unwrap().parent().unwrap().to_owned();
            if !contents.join("Library").join(directory).join(id).is_file() {
                return Err("当前应用包未包含该服务。系统模式需要已公证的正式构建。".into());
            }
            let name = NSString::from_str(id);
            // Safety: the concrete service class and name correspond to a bundled plist.
            Ok(unsafe {
                if directory == "LaunchDaemons" {
                    SMAppService::daemonServiceWithPlistName(&name)
                } else {
                    SMAppService::agentServiceWithPlistName(&name)
                }
            })
        }
    }
    impl Backend for Services {
        fn state(&self, job: Job) -> Result<State> {
            let service = self.service(job)?;
            // Safety: this method takes no extra arguments and is available since macOS 13.
            match unsafe { service.status() } {
                Status::NotRegistered => Ok(State::Off),
                Status::Enabled => Ok(State::Enabled),
                Status::RequiresApproval => Ok(State::Approval),
                _ => Err("系统未找到服务。请检查应用安装位置和代码签名。".into()),
            }
        }
        fn enable(&self, job: Job) -> Result<()> {
            let service = self.service(job)?;
            // Safety: framework receives a retained, bundle-backed service object.
            unsafe { service.registerAndReturnError() }.map_err(|e| format!("注册失败 · {e}"))
        }
        fn disable(&self, job: Job) -> Result<()> {
            let service = self.service(job)?;
            // Safety: executed after the stop and recovery checks in change().
            unsafe { service.unregisterAndReturnError() }.map_err(|e| format!("注销失败 · {e}"))
        }
        fn stop_and_verify(&self, state: State) -> Result<impl FnOnce() -> Result<()>> {
            let home = super::super::home(self.system).ok_or("无法定位服务")?;
            removal::prepare(home, self.system, state)
        }
    }
    pub fn manage(system: bool, action: Action, reminders: [bool; 2]) -> Result<String> {
        autoreleasepool(|_| {
            let backend = Services { system };
            let inspect = |mode: bool| {
                maintenance::check(
                    |job| Services { system: mode }.state(job),
                    mode,
                    super::super::home(mode).as_deref(),
                    reminders[mode as usize],
                    tunnel_login::inspect(mode),
                    maintenance::port_clear,
                )
            };
            match action {
                Action::Maintenance => Ok(inspect(system).single()),
                Action::MaintenanceBoth => Ok(maintenance::combined(inspect)),
                Action::Enable => change(&backend, true),
                Action::Disable => change(&backend, false),
                _ => summary(&backend),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    struct Mock {
        a: Cell<State>,
        b: Cell<State>,
        log: RefCell<Vec<&'static str>>,
        blocked: bool,
        changed: bool,
        delayed: bool,
        restarted: bool,
        pending: bool,
    }
    impl Mock {
        fn new() -> Self {
            Self {
                a: Cell::new(State::Off),
                b: Cell::new(State::Off),
                log: RefCell::default(),
                blocked: false,
                changed: false,
                delayed: false,
                restarted: false,
                pending: false,
            }
        }
    }
    impl Backend for Mock {
        fn state(&self, j: Job) -> Result<State> {
            Ok(if j == Job::Authority {
                self.a.get()
            } else {
                self.b.get()
            })
        }
        fn enable(&self, j: Job) -> Result<()> {
            if j == Job::Authority {
                self.a.set(if self.pending {
                    State::Approval
                } else {
                    State::Enabled
                });
                self.log.borrow_mut().push("start")
            } else {
                self.b.set(State::Enabled);
                self.log.borrow_mut().push("bridge")
            }
            Ok(())
        }
        fn disable(&self, j: Job) -> Result<()> {
            if j == Job::Authority {
                self.a.set(State::Off);
                self.log.borrow_mut().push("unregister")
            } else {
                if !self.delayed {
                    self.b.set(State::Off);
                }
                if self.changed {
                    self.a.set(State::Approval);
                }
                self.log.borrow_mut().push("disconnect")
            }
            Ok(())
        }
        fn stop_and_verify(&self, state: State) -> Result<impl FnOnce() -> Result<()>> {
            assert_eq!(state, self.a.get());
            self.log.borrow_mut().push("stop");
            if self.blocked {
                Err("blocked".into())
            } else {
                Ok(|| {
                    self.log.borrow_mut().push("recheck");
                    if self.restarted {
                        Err("lost".into())
                    } else {
                        Ok(())
                    }
                })
            }
        }
    }
    #[test]
    fn maintenance_reads_only_status_and_never_echoes_private_details() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            os::unix::{fs::symlink, net::UnixListener},
        };
        let home = PathBuf::from("/tmp").join(format!("dk-check-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let socket = home.join("control.sock");
        let server = UnixListener::bind(&socket).unwrap();
        let reply = std::thread::spawn(move || {
            let (mut conn, _) = server.accept().unwrap();
            let mut buf = String::new();
            BufReader::new(&conn).read_line(&mut buf).unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&buf).unwrap(),
                serde_json::json!({"kind":"status"})
            );
            let body = serde_json::json!({"result":{"service":"preview","stopped":false,
                "phoneRevoked":false,"revocationSaved":false,"phoneId":"private-id",
                "pausedEnvironments":[],"recoveryRequired":false,"pendingNetwork":{"target":"private-name"},
                "grants":[{"state":"waiting"},{"state":"active"},{"state":"applied"}]}});
            writeln!(conn, "{body}").unwrap();
        });
        let m = Mock::new();
        m.a.set(State::Enabled);
        let journal = home.join("pending-network.json");
        symlink("absent", &journal).unwrap();
        let bridge = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let msg = maintenance::check(
            |job| m.state(job),
            false,
            Some(&home),
            true,
            tunnel_login::Login {
                file: Some(true),
                loaded: Some(true),
            },
            |port| {
                assert_eq!(port, 8791);
                maintenance::port_clear(bridge.local_addr().unwrap().port())
            },
        )
        .single();
        reply.join().unwrap();
        assert!(m.log.borrow().is_empty());
        assert!(!msg.contains("private"));
        for expected in [
            "桌面提醒仍在运行",
            "隧道登录项仍处于加载状态",
            "隧道登录项文件仍在",
            "等待审批 1",
            "已批准 1",
            "网络测试 1",
            "网络尚未确认恢复",
            "核对网络恢复记录",
            "8791",
            "已登记",
        ] {
            assert!(msg.contains(expected), "{msg}");
        }
        assert!(!maintenance::absent(&home, "control.sock"));
        assert!(!maintenance::absent(&journal, "control.sock"));
        fs::remove_file(journal).unwrap();
        fs::remove_file(socket).unwrap();
        assert!(maintenance::absent(&home, "pending-network.json"));
        fs::remove_dir(&home).unwrap();
        assert!(maintenance::absent(&home, "control.sock"));
    }

    #[test]
    fn revocation_message_never_treats_a_disk_failure_as_durable() {
        let mut s = serde_json::json!({"phoneId":"12345678-01234567-abcd1234-abcdef01","phoneRevoked":true,"revocationSaved":false,"recoveryRequired":false});
        let note = |v: &serde_json::Value| {
            let Output::Phone(_, n) = phone_state(v).unwrap() else {
                panic!()
            };
            n
        };
        s["stopped"] = true.into();
        s["service"] = "preview".into();
        s["pendingNetwork"] = serde_json::Value::Null;
        s["pausedEnvironments"] = serde_json::json!([]);
        s["grants"] = serde_json::json!([]);
        assert!(note(&s).contains("未保存"));
        assert!(maintenance::verify_stop(&s, false).is_err());
        s["revocationSaved"] = true.into();
        assert!(note(&s).contains("已保存此模式"));
        assert!(maintenance::verify_stop(&s, false).is_ok());
        s["recoveryRequired"] = true.into();
        assert!(note(&s).contains("还需恢复"));
        s["phoneId"] = "".into();
        assert!(phone_state(&s).is_err());
    }
    #[test]
    fn examples_are_never_forwarded_in_system_mode() {
        assert!(
            matches!(run(true,Action::PreviewExamples,[false;2]),Err(note) if note.contains("系统模式"))
        );
    }
    #[test]
    fn network_report_distinguishes_preview_conflict_and_recovery() {
        let mut report = serde_json::json!({"preview":true,"stopped":false,"recoveryRequired":false,
            "checks":[
                {"target":{"kind":"dns","service":"Wi-Fi"},"readiness":"already_active"},
                {"target":{"kind":"socks","service":"LAN","port":1080},"readiness":"ready"},
                {"target":{"kind":"http","service":"LAN","port":8080},"readiness":"ready"},
                {"target":{"kind":"https","service":"LAN","port":8080},"readiness":"already_active"},
                {"target":{"kind":"vpn","uuid":"test"},"readiness":"unknown"}]});
        let summary = describe_checks(&report, false).unwrap();
        for detail in [
            "仅模拟",
            "已经启用",
            "SOCKS · LAN · 127.0.0.1:1080",
            "HTTP · LAN · 127.0.0.1:8080 · 可申请",
            "HTTPS · LAN · 127.0.0.1:8080 · 已经启用",
            "可申请",
            "暂不可申请",
        ] {
            assert!(summary.contains(detail));
        }
        assert!(describe_checks(&report, true).is_err());
        report["recoveryRequired"] = true.into();
        report["stopped"] = true.into();
        assert!(
            describe_checks(&report, false)
                .unwrap_err()
                .contains("尚未恢复")
        );
    }
    #[test]
    fn registration_is_explicit_and_idempotent() {
        let mut m = Mock::new();
        m.pending = true;
        change(&m, true).unwrap();
        change(&m, true).unwrap();
        assert_eq!(*m.log.borrow(), ["start"]);
        m.a.set(State::Enabled);
        change(&m, true).unwrap();
        change(&m, true).unwrap();
        change(&m, false).unwrap();
        change(&m, false).unwrap();
        assert_eq!(
            *m.log.borrow(),
            [
                "start",
                "bridge",
                "stop",
                "disconnect",
                "recheck",
                "unregister"
            ]
        );
    }
    #[test]
    fn removal_rechecks_after_bridge_detach_even_when_retrying_without_a_bridge() {
        for (changed, delayed, restarted) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let mut m = Mock::new();
            change(&m, true).unwrap();
            m.log.borrow_mut().clear();
            m.changed = changed;
            m.delayed = delayed;
            m.restarted = restarted;
            assert!(change(&m, false).is_err());
            assert_ne!(m.a.get(), State::Off);
            if restarted {
                assert_eq!(*m.log.borrow(), ["stop", "disconnect", "recheck"]);
                m.log.borrow_mut().clear();
                assert!(change(&m, false).is_err());
                assert_eq!(*m.log.borrow(), ["stop", "recheck"]);
            } else {
                assert_eq!(*m.log.borrow(), ["stop", "disconnect"]);
            }
        }
    }

    #[test]
    fn failed_recovery_blocks_removal() {
        let mut m = Mock::new();
        change(&m, true).unwrap();
        m.blocked = true;
        assert!(change(&m, false).is_err());
        assert_eq!(*m.log.borrow(), ["start", "bridge", "stop"]);
        assert_eq!(m.a.get(), State::Enabled);
    }
    #[test]
    fn mode_is_explicit_in_mcp() {
        let pin = "a".repeat(64);
        for system in [true, false] {
            let state = serde_json::json!({"version":1,"uid":unsafe {libc::geteuid()},"preview":!system,
                "binding":pin,"contract":"8".repeat(64)});
            let path = std::path::Path::new("/Applications/DevKey.app/Contents/Helpers/devkey");
            let config = snippet(path, system, &state).unwrap();
            assert!(config.contains("tool_timeout_sec = 60\n"));
            assert_eq!(config.contains("--system"), system);
            assert!(config.contains(&format!(r#""mcp-bound", "{pin}"]"#)));
            assert!(!config.contains(&"8".repeat(64)));
            assert!(snippet(path, !system, &state).is_err());
            assert!(snippet(path, system, &serde_json::Value::Null).is_err());
        }
    }

    #[test]
    fn pauses_match_the_exact_preview_environment_and_require_confirmation() {
        use serde_json::json;
        assert_eq!(
            read_environments(
                &json!({"service":"preview","configuredEnvironments":["demo","test-two"]})
            )
            .unwrap(),
            ["demo", "test-two"]
        );
        for state in [
            json!({"service":"network-only","configuredEnvironments":["demo"]}),
            json!({"service":"preview","configuredEnvironments":["bad\nname"]}),
            json!({"service":"preview","configuredEnvironments":["demo","two","three"]}),
        ] {
            assert!(read_environments(&state).is_err())
        }
        let mut reply = json!({"state":"paused","environment":"demo","saved":true});
        assert!(
            pause_message("demo", &reply)
                .unwrap()
                .contains("已暂停并保存")
        );
        assert!(pause_message("other", &reply).is_err());
        reply["saved"] = json!(false);
        assert!(
            pause_message("demo", &reply)
                .unwrap_err()
                .contains("暂勿重启")
        );
    }
}
