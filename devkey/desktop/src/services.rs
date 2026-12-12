#![cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
//! Only the app can request registration. macOS owns the consent prompt.
use std::{env, fs, path::PathBuf, process::Command};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Inspect,
    Enable,
    Disable,
    Pairing,
    Mcp,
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
    Copy(String),
}
type Result<T> = std::result::Result<T, String>;

trait Backend {
    fn state(&self, job: Job) -> Result<State>;
    fn enable(&self, job: Job) -> Result<()>;
    fn disable(&self, job: Job) -> Result<()>;
    fn stop_and_verify(&self) -> Result<()>;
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
        if a != State::Off {
            b.stop_and_verify()?;
        }
        if bridge != State::Off {
            b.disable(Job::Bridge)?;
        }
        if a != State::Off {
            b.disable(Job::Authority)?;
        }
    }
    summary(b)
}

fn helper() -> Result<PathBuf> {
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
fn snippet(path: &str, system: bool) -> String {
    let args = if system {
        r#"["--system", "mcp"]"#
    } else {
        r#"["mcp"]"#
    };
    format!(
        "[mcp_servers.devkey]\ncommand = {}\nargs = {args}\nstartup_timeout_sec = 10\ntool_timeout_sec = 45\n",
        serde_json::json!(path)
    )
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

pub fn run(system: bool, action: Action) -> Result<Output> {
    if action == Action::Mcp {
        let binary = helper()?;
        return Ok(Output::Copy(snippet(
            binary.to_str().ok_or("路径无法编码")?,
            system,
        )));
    }
    if action == Action::Pairing {
        let value = super::request(system, "pairing").ok_or("服务未就绪，请先启用")?;
        return Ok(Output::Copy(
            value.as_str().ok_or("无效配对码")?.to_string(),
        ));
    }
    let home = super::home(system).ok_or("找不到配置目录")?;
    if action == Action::Enable {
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
    platform::manage(system, action).map(Output::Message)
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;
    pub fn manage(_: bool, _: Action) -> Result<String> {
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
        fn stop_and_verify(&self) -> Result<()> {
            let home = super::super::home(self.system).ok_or("无法定位服务")?;
            let pending = home.join("pending-network.json");
            if let Some(state) = super::super::request(self.system, "stop") {
                if state["stopped"] != true
                    || state["recoveryRequired"] != false
                    || !state["pendingNetwork"].is_null()
                {
                    return Err("网络恢复未完成，已保留服务。请检查 Mac 网络设置。".into());
                }
            } else if self.state(Job::Authority)? == State::Enabled
                || home.join("control.sock").try_exists().unwrap_or(true)
            {
                return Err("无法确认服务已停止，已取消注销。请先检查服务状态。".into());
            }
            if pending.try_exists().unwrap_or(true) {
                return Err("无法确认网络已恢复，已取消注销。".into());
            }
            Ok(())
        }
    }
    pub fn manage(system: bool, action: Action) -> Result<String> {
        autoreleasepool(|_| {
            let backend = Services { system };
            match action {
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
        pending: bool,
    }
    impl Mock {
        fn new() -> Self {
            Self {
                a: Cell::new(State::Off),
                b: Cell::new(State::Off),
                log: RefCell::default(),
                blocked: false,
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
                self.b.set(State::Off);
                self.log.borrow_mut().push("disconnect")
            }
            Ok(())
        }
        fn stop_and_verify(&self) -> Result<()> {
            self.log.borrow_mut().push("stop");
            if self.blocked {
                Err("blocked".into())
            } else {
                Ok(())
            }
        }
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
            ["start", "bridge", "stop", "disconnect", "unregister"]
        );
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
        assert!(
            snippet("/Applications/DevKey.app/Contents/Helpers/devkey", true)
                .contains(r#"args = ["--system", "mcp"]"#)
        );
        assert!(!snippet("/Users/App User/bin", false).contains("--system"));
    }
}
