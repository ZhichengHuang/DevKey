//! One session per mode for the lifetime of this desktop application.
//! The UI holds only non-secret identifiers, a liveness pipe and status codes.
use crate::services;
use devkey_protocol::alerts::valid_topic;
use nsh_base::{button, input, theme};
use nsh_core::prelude::*;
use std::{
    io::{Read, Write},
    path::Path,
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};
#[path = "../../notify_pipe.rs"]
mod pipe;
use pipe::*;

const INVALID: &str = "请填写 10 位大写字母或数字的 Team ID、Key ID 及有效的 Bundle ID。";
const FAILED: &str = "提醒进程异常结束，请核对应用版本和本机服务。";
const CLOSED: &str = "已停止桌面提醒。再次启动前请等 30 秒，已发出的通知仍可能到达。";

struct Settings {
    environment: &'static str,
    team: String,
    key: String,
    topic: String,
}
impl Settings {
    fn validate(&self) -> Result<(), &'static str> {
        if !identifier(&self.team)
            || !identifier(&self.key)
            || !valid_topic(&self.topic, self.environment)
        {
            return Err(INVALID);
        }
        Ok(())
    }
    fn command(&self, path: &Path, system: bool) -> Result<Command, &'static str> {
        self.validate()?;
        let mut command = Command::new(path);
        if system {
            if path != Path::new("/Applications/DevKey.app/Contents/Helpers/devkey") ||
                !Path::new("/Applications/DevKey.app/Contents/Library/LaunchDaemons/dev.devkey.authority.plist").is_file() {
                return Err("系统模式需要安装到 /Applications 的正式版。");
            }
            command.arg("--system");
        }
        command.args([
            "notify-attached",
            self.environment,
            &self.team,
            &self.key,
            &self.topic,
        ]);
        Ok(command)
    }
}

fn status(code: u8) -> (&'static str, bool) {
    match code {
        KEYCHAIN => ("正在从登录钥匙串读取推送密钥，请核对系统提示。", true),
        KEY_FAILED => (
            "未能读取推送密钥，请检查钥匙串项目、访问权限与密钥格式。",
            false,
        ),
        UNAVAILABLE => ("未能连接。请检查本机服务、手机状态或其他发送进程。", false),
        WAITING => (
            "发送进程在线，请在 5 分钟内到 iPhone「连接设置」开启提醒。",
            true,
        ),
        REGISTERED => ("手机已登记提醒，收到通知后仍需手动核对申请。", true),
        ACCEPTED => ("Apple 已受理最近一次提醒，送达和审批仍需核实。", true),
        REJECTED => (
            "Apple 拒绝提醒。请检查环境、应用标识和密钥后重新登记。",
            false,
        ),
        UNCONFIRMED => ("上次提醒未确认送达，请在 iPhone 手动刷新。", true),
        ENDED => ("登记已关闭或超时。如需继续，请等待 30 秒再启动。", false),
        _ => (FAILED, false),
    }
}

struct Session {
    // Dropping this writer also stops the helper if the UI exits unexpectedly.
    _owner: ChildStdin,
    events: Receiver<u8>,
}
impl Session {
    fn spawn(mut command: Command) -> std::io::Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut owner = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        let (tx, events) = mpsc::sync_channel(16);
        std::thread::Builder::new().spawn(move || {
            let mut byte = [0];
            while output.read_exact(&mut byte).is_ok() {
                if tx.send(byte[0]).is_err() {
                    break;
                }
            }
            drop(tx);
            let _ = child.wait();
        })?;
        owner.write_all(&[START])?;
        Ok(Self {
            _owner: owner,
            events,
        })
    }
}

#[derive(Clone, Copy)]
struct Control {
    session: Stored<Option<Session>>,
    active: Signal<bool>,
    note: Signal<&'static str>,
    production: Signal<bool>,
    team: Signal<String>,
    key: Signal<String>,
    topic: Signal<String>,
}
impl Control {
    fn new() -> Self {
        let this = Self {
            session: stored(None),
            active: signal(false),
            note: signal("默认关闭。请先在登录钥匙串中准备专用 APNs 密钥。"),
            production: signal(false),
            team: signal(String::new()),
            key: signal(String::new()),
            topic: signal(String::new()),
        };
        set_interval(Duration::from_millis(250), move || this.poll());
        this
    }
    fn poll(self) {
        while self.active.get() {
            let code = self.session.with(|s| s.as_ref().unwrap().events.try_recv());
            let (note, live) = match code {
                Ok(code) => status(code),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => (FAILED, false),
            };
            if live {
                self.note.set(note);
            } else {
                self.end(note);
            }
        }
    }
    fn end(self, note: &'static str) {
        self.session.with(|s| *s = None);
        self.active.set(false);
        self.note.set(note);
    }
    fn environment(self) -> &'static str {
        if self.production.get() {
            "production"
        } else {
            "development"
        }
    }
    fn start(self, system: bool) -> Result<(), &'static str> {
        if self.active.get() {
            return Ok(());
        }
        let config = Settings {
            environment: self.environment(),
            team: self.team.get().trim().into(),
            key: self.key.get().trim().into(),
            topic: self.topic.get().trim().into(),
        };
        config.validate()?;
        let helper = services::helper().map_err(|_| "请使用打包后的 DevKey.app。")?;
        let process = Session::spawn(config.command(&helper, system)?)
            .map_err(|_| "无法启动提醒，请检查应用安装位置和签名。")?;
        self.session.with(|s| *s = Some(process));
        self.active.set(true);
        self.note.set("正在核对本机服务…");
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Reminders([Control; 2]);
impl Reminders {
    pub fn new() -> Self {
        Self([Control::new(), Control::new()])
    }
    pub fn active(self, system: bool) -> bool {
        self.0[system as usize].active.get()
    }
    pub fn stop(self, system: bool) {
        let c = self.0[system as usize];
        if c.active.get() {
            c.end(CLOSED)
        }
    }
    pub fn summary(self, system: bool) -> String {
        let c = self.0[system as usize];
        let mut note = String::new();
        if c.active.get() {
            note = format!("桌面提醒 · {} · {}", c.environment(), c.note.get());
        }
        if self.0[(!system) as usize].active.get() {
            if !note.is_empty() {
                note.push('\n')
            }
            note.push_str(if system {
                "预览模式的桌面提醒仍在运行"
            } else {
                "系统模式的桌面提醒仍在运行"
            });
        }
        note
    }
    pub fn panel(self, system: bool, running: Signal<bool>) -> impl IntoElement {
        let c = self.0[system as usize];
        let field = |state: Signal<String>, hint: &'static str| {
            input()
                .value(move || state.get())
                .placeholder(hint)
                .on_change(move |v: &str| state.set(v.to_owned()))
                .px_3()
                .py_2()
                .rounded(px(8.))
                .border_1()
                .border_color(move || theme().input)
                .text_color(move || theme().foreground)
        };
        let configure = move || {
            let environment = button()
                .p_2()
                .bg(move || theme().secondary)
                .rounded(px(8.))
                .on_press(move || c.production.set(!c.production.get()))
                .child(text(move || {
                    format!("推送环境 · {}  /  点击切换", c.environment())
                }));
            view()
                .gap_2()
                .child(environment)
                .child(field(c.team, "Team ID · 10 位"))
                .child(field(c.key, "Key ID · 10 位"))
                .child(field(
                    c.topic,
                    "iPhone Bundle ID，如 com.example.devkey.phone",
                ))
        };
        let current = move || {
            text(move || {
                format!(
                    "{} · {} · {} · {}",
                    c.environment(),
                    c.team.get().trim(),
                    c.key.get().trim(),
                    c.topic.get().trim()
                )
            })
        };
        let toggle = button()
            .p_3()
            .rounded(px(10.))
            .bg(move || theme().secondary)
            .disabled(move || running.get() && !c.active.get())
            .on_press(move || {
                if c.active.get() {
                    self.stop(system);
                } else if !running.get()
                    && let Err(note) = c.start(system)
                {
                    c.note.set(note);
                }
            })
            .child(text(move || {
                if c.active.get() {
                    "停止桌面提醒"
                } else {
                    "启动桌面提醒"
                }
            }));
        let warning = "仅供自己的 Mac 使用。启动后可向 Apple 发送真实提醒，预览模式也会联网。退出应用会停止桌面提醒。请勿在这里填写私钥。";
        view()
            .gap_2()
            .child(text("iPhone 审批提醒").text_size(px(17.)))
            .child(text(warning).text_color(move || theme().muted_foreground))
            .child(when(move || !c.active.get(), configure).otherwise(current))
            .child(text(move || c.note.get()))
            .child(toggle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_accepts_identifiers_only_and_never_uses_a_shell() {
        let mut config = Settings {
            environment: "development",
            team: "TEAM000001".into(),
            key: "KEY0000001".into(),
            topic: "org.example.devkey".into(),
        };
        let bin = Path::new("/local path/DevKey.app/Contents/Helpers/devkey");
        let command = config.command(bin, false).unwrap();
        assert_eq!(command.get_program(), bin);
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "notify-attached",
                "development",
                "TEAM000001",
                "KEY0000001",
                "org.example.devkey"
            ]
        );
        assert!(config.command(bin, true).is_err());
        for v in [
            "-----BEGIN PRIVATE KEY-----",
            "abcd",
            "A00000000a",
            "A0000000;1",
        ] {
            config.key = v.into();
            assert!(config.command(bin, false).is_err());
        }
        config.key = "KEY0000001".into();
        config.topic = "org.test\n--system".into();
        assert!(config.command(bin, false).is_err());
    }

    #[test]
    fn only_fixed_events_can_reach_the_desktop() {
        for code in [KEYCHAIN, WAITING, REGISTERED, ACCEPTED, UNCONFIRMED] {
            assert!(status(code).1);
        }
        for code in [KEY_FAILED, UNAVAILABLE, REJECTED, ENDED, 0, 255] {
            assert!(!status(code).1);
        }
        assert!(status(ACCEPTED).0.contains("送达和审批仍需核实"));
        assert_eq!(status(255).0, FAILED);
    }

    #[test]
    fn desktop_session_sends_one_handshake_and_releases_the_child() {
        // cat echoes exactly the handshake, then sleeps on the private pipe
        // until we drop the only writer. Never launch an APNs client here.
        let Session {
            _owner: owner,
            events,
        } = Session::spawn(Command::new("/bin/cat")).unwrap();
        assert_eq!(events.recv_timeout(Duration::from_secs(2)), Ok(START));
        assert_eq!(events.try_recv(), Err(TryRecvError::Empty));
        drop(owner);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
