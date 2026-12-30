//! Standalone observer for an operator's test Mac. Deliberately separate
//! from the app, privileged helper, approval service and phone signing code.
#[path = "../tests/support/checkpoint.rs"]
mod checkpoint;
// The standalone observer does not drive the approval checkpoints.
#[allow(dead_code)]
#[path = "../tests/support/locked.rs"]
mod locked;

use checkpoint::Checkpoint;
use std::{ffi::OsString, process::ExitCode};
#[path = "support/cycle.rs"]
mod cycle;
#[path = "support/default_file.rs"]
mod default_file;
#[path = "support/desktop.rs"]
mod desktop;
use desktop::Mode;
#[path = "../../xtask/src/signing/keychain.rs"]
mod keychain;
#[path = "support/pause.rs"]
mod pause;
#[path = "support/signing_policy.rs"]
mod signing_policy;
#[path = "support/signing_wait.rs"]
mod signing_wait;
#[path = "support/signing_watch.rs"]
mod signing_watch;
use signing_watch::{Purpose, Source};

const HELP: &str = "DevKey · Mac 锁屏标志预检
在 Apple Silicon Mac 的私人终端中用普通用户运行 ./devkey-lock-check observe
由本人锁屏并正常解锁。工具只观察当前控制台会话，不会解锁、申请权限或启动 Codex。
预检通过仅说明本次观察到锁屏标志，不能证明手机审批或网络恢复成功。
./devkey-lock-check observe-signing 10  在私人终端比较锁屏前、锁屏期间和返回后的钥匙串状态。锁屏采样延时为 10 至 600 秒。
可给 observe-default-cycle、observe-signing-cycle、wait-default-review、wait-signing-review 末尾加 --recheck。总时限为 20 至 600 秒。稳定两秒后再观察 15 秒，复查时重锁立即停止。对应 MCP 参数可加 recheck=true，时限为 20 至 300 秒。无法检测远控断开时间。
./devkey-lock-check observe-default-cycle 300  从未锁屏且默认文件已解锁开始，连续观察一次锁屏、返回和稳定状态，10 至 600 秒。
./devkey-lock-check observe-signing-cycle 300  对 DEVKEY_SIGNING_KEYCHAIN 指定文件执行同一观察，10 至 600 秒。
./devkey-lock-check mcp --default-cycle  仅提供 observe_default_lock_cycle，每条连接一次，最长 300 秒。
./devkey-lock-check mcp --signing-cycle  仅提供 observe_signing_lock_cycle，每条连接一次，最长 300 秒。
./devkey-lock-check watch-default 300  限时观察当前用户的默认文件钥匙串和锁屏信号，10 至 600 秒。不会读取签名配置。
./devkey-lock-check wait-default-review 300  等候原桌面和同一默认文件钥匙串稳定后提示人工复核，10 至 600 秒。
./devkey-lock-check mcp --default-watch  仅提供 watch_default_keychain，每条连接一次，最长 300 秒。
./devkey-lock-check mcp --default-review  仅提供 wait_for_default_review，每条连接一次，最长 300 秒。
默认文件可能不包含打包所用身份。以上命令不解锁、不读取条目、不签名、不恢复操作。
./devkey-lock-check watch-signing 300  打包期间只读观察独立钥匙串和锁屏信号 10 至 600 秒。文件锁定、中断或到期后结束。
./devkey-lock-check mcp --signing-watch  仅允许本机 Codex 观察一次独立钥匙串和锁屏信号，最长 300 秒。
./devkey-lock-check wait-signing-review 300  等候原会话未见锁屏且指定签名文件解锁的共同稳定窗口，10 至 600 秒。仍需人工复核。
./devkey-lock-check mcp --signing-review  仅提供 wait_for_signing_review，每条连接一次，最长 300 秒。不会解锁或恢复打包。
./devkey-lock-check watch-screen 120  只读观察 10 至 300 秒。锁屏、中断或到期即结束，测试程序需自行暂停。
./devkey-lock-check screen-status  仅检查当前用户的控制台锁屏标志，不查询钥匙串。
./devkey-lock-check status  只读查看当前桌面和默认文件钥匙串的状态，不能证明私钥可用。
./devkey-lock-check wait-clear 300  等待原会话锁屏标志消失，时限为 10 至 600 秒。
./devkey-lock-check signing-status  只读检查 DEVKEY_SIGNING_KEYCHAIN 指定的独立钥匙串。
./devkey-lock-check signing-policy  只读检查指定独立钥匙串的睡眠和超时锁定设置。
./devkey-lock-check mcp --signing-policy  仅向本机 Codex 提供独立钥匙串的锁定设置检查。
./devkey-lock-check wait-signing 300  最多等候指定独立钥匙串稳定解锁，时限为 10 至 600 秒。不读取条目或执行签名。
./devkey-lock-check mcp --screen-watch  两次查询间限时观察本机锁屏标志，最长 5 分钟，可用 wait_for_screen_interruption 等待中断，不查询钥匙串。
./devkey-lock-check mcp --screen-only  仅提供 get_screen_status 和 wait_for_lock_clear，不查询钥匙串。
./devkey-lock-check mcp --signing-keychain  允许 Codex 查询并等待启动时指定的独立文件状态。
./devkey-lock-check mcp  为本机 Codex 提供只读状态和等待，使用标准输入输出。
status、signing-status 和 wait-clear 适合直接从脚本调用。wait-clear 需要起初明确锁屏。退出后请先核对窗口，工具不会恢复操作。";

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Observe,
    ObserveSigning(u64),
    Status,
    SigningStatus,
    SigningPolicy,
    WaitSigning(u64),
    ScreenStatus,
    WatchScreen(u64),
    WatchFile(u64, Purpose, Source, bool),
    Mcp(Mode),
    Wait(u64),
}

fn command(args: &[OsString]) -> Result<Command, &'static str> {
    match args {
        [arg] if arg == "--help" => Ok(Command::Help),
        [arg] if arg == "observe" => Ok(Command::Observe),
        [arg] if arg == "mcp" => Ok(Command::Mcp(Mode::Standard)),
        [arg, flag] if arg == "mcp" && flag == "--default-cycle" => {
            Ok(Command::Mcp(Mode::DefaultCycle))
        }
        [arg, flag] if arg == "mcp" && flag == "--signing-cycle" => {
            Ok(Command::Mcp(Mode::SigningCycle))
        }
        [arg, flag] if arg == "mcp" && flag == "--default-watch" => {
            Ok(Command::Mcp(Mode::DefaultWatch))
        }
        [arg, flag] if arg == "mcp" && flag == "--default-review" => {
            Ok(Command::Mcp(Mode::DefaultReview))
        }
        [arg, flag] if arg == "mcp" && flag == "--signing-keychain" => {
            Ok(Command::Mcp(Mode::Signing))
        }
        [arg, flag] if arg == "mcp" && flag == "--signing-review" => {
            Ok(Command::Mcp(Mode::SigningReview))
        }
        [arg, flag] if arg == "mcp" && flag == "--signing-watch" => {
            Ok(Command::Mcp(Mode::SigningWatch))
        }
        [arg, flag] if arg == "mcp" && flag == "--screen-watch" => Ok(Command::Mcp(Mode::Watch)),
        [arg, flag] if arg == "mcp" && flag == "--screen-only" => Ok(Command::Mcp(Mode::Screen)),
        [arg] if arg == "screen-status" => Ok(Command::ScreenStatus),
        [arg, flag] if arg == "mcp" && flag == "--signing-policy" => Ok(Command::Mcp(Mode::Policy)),
        [arg] if arg == "signing-policy" => Ok(Command::SigningPolicy),
        [arg] if arg == "signing-status" => Ok(Command::SigningStatus),
        [arg] if arg == "status" => Ok(Command::Status),
        [_, _, flag] if flag == "--recheck" => match command(&args[..2])? {
            Command::WatchFile(seconds, purpose, source, false)
                if purpose != Purpose::FirstLock && seconds >= 20 =>
            {
                Ok(Command::WatchFile(seconds, purpose, source, true))
            }
            _ => Err("请使用 ./devkey-lock-check --help 核对复查模式及总时限。"),
        },
        [arg, seconds]
            if arg == "watch-screen"
                || arg == "observe-default-cycle"
                || arg == "observe-signing-cycle"
                || arg == "watch-default"
                || arg == "wait-default-review"
                || arg == "watch-signing"
                || arg == "wait-signing-review"
                || arg == "wait-clear"
                || arg == "observe-signing"
                || arg == "wait-signing" =>
        {
            if let Some(s) = seconds.to_str()
                && s.len() <= 3
                && !s.starts_with('0')
                && s.bytes().all(|b| b.is_ascii_digit())
                && let Ok(n @ 10..=600) = s.parse()
                && (arg != "watch-screen" || n <= 300)
            {
                return Ok(if arg == "watch-screen" {
                    Command::WatchScreen(n)
                } else if arg == "observe-default-cycle" {
                    Command::WatchFile(n, Purpose::Cycle, Source::DefaultFile, false)
                } else if arg == "observe-signing-cycle" {
                    Command::WatchFile(n, Purpose::Cycle, Source::Selected, false)
                } else if arg == "watch-default" {
                    Command::WatchFile(n, Purpose::FirstLock, Source::DefaultFile, false)
                } else if arg == "wait-default-review" {
                    Command::WatchFile(n, Purpose::Review, Source::DefaultFile, false)
                } else if arg == "watch-signing" {
                    Command::WatchFile(n, Purpose::FirstLock, Source::Selected, false)
                } else if arg == "wait-signing-review" {
                    Command::WatchFile(n, Purpose::Review, Source::Selected, false)
                } else if arg == "wait-clear" {
                    Command::Wait(n)
                } else if arg == "wait-signing" {
                    Command::WaitSigning(n)
                } else {
                    Command::ObserveSigning(n)
                });
            }
            Err("请使用 ./devkey-lock-check --help 核对等待秒数。")
        }
        _ => Err("请使用 ./devkey-lock-check --help 查看用法。"),
    }
}

#[path = "support/terminal.rs"]
mod terminal;
#[cfg(test)]
use terminal::eligible;

fn observe<T>(
    baseline: impl FnOnce() -> anyhow::Result<T>,
    prompt: impl FnOnce(),
    sample: impl FnOnce(T) -> anyhow::Result<usize>,
) -> Result<usize, &'static str> {
    let watcher =
        baseline().map_err(|_| "无法确认当前登录桌面。请先在自己的 Mac 上登录并保持桌面解锁。")?;
    prompt();
    sample(watcher).map_err(|_|"未能连续确认锁屏标志。请检查是否及时锁屏、过早解锁、发生睡眠或切换了用户。部分 macOS 版本可能不提供此标志。")
}

// Resolve once at startup. The observer neither operates on a checkout
// nor accepts paths from MCP. An invalid initial selection stays invalid.
struct SigningProbe(Option<keychain::Keychain>);

impl SigningProbe {
    fn configured() -> Self {
        Self(keychain::Keychain::from_env(None).ok())
    }
    fn read(&mut self) -> keychain::State {
        if let Some(Ok(state)) = self.0.as_ref().map(|k| k.inspect()) {
            return state;
        }
        // A file swap or unsafe mode invalidates this connection's selection.
        self.0 = None;
        keychain::State::Invalid
    }
}

fn run() -> Result<ExitCode, &'static str> {
    let args = std::env::args_os().skip(1).take(4).collect::<Vec<_>>();
    match command(&args)? {
        Command::Help => {
            println!("{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        Command::WaitSigning(seconds) => {
            return signing_wait::run(seconds).map(|_| ExitCode::SUCCESS);
        }
        Command::SigningPolicy => {
            pause::operator()?;
            let report = SigningProbe::configured().policy();
            println!("{report}");
            return Ok(if report["policyChecked"] == true {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            });
        }
        Command::SigningStatus => {
            pause::operator()?;
            let state = SigningProbe::configured().read();
            println!("{}", state.report());
            return Ok(if state == keychain::State::Unlocked {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            });
        }
        Command::Mcp(mode) => return desktop::run(mode).map(|_| ExitCode::SUCCESS),
        Command::WatchFile(seconds, purpose, source, recheck) => {
            return signing_watch::run(seconds, purpose, source, recheck).map(ExitCode::from);
        }
        Command::WatchScreen(seconds) => return desktop::watch_screen(seconds).map(ExitCode::from),
        Command::ScreenStatus => {
            let uid = pause::operator()?;
            println!(
                "{}",
                pause::screen_snapshot(locked::current(uid), locked::current(uid))
            );
            return Ok(ExitCode::SUCCESS);
        }
        Command::Status => return pause::status().map(|_| ExitCode::SUCCESS),
        Command::Wait(seconds) => return pause::wait(seconds).map(|_| ExitCode::SUCCESS),
        Command::ObserveSigning(seconds) => return cycle::run(seconds).map(|_| ExitCode::SUCCESS),
        Command::Observe => terminal::require_terminal()?,
    }
    let count = observe(
        locked::Watch::new,
        || {
            eprintln!(
                "请在 45 秒内按 Control + Command + Q。看到锁屏后至少等待 6 秒，再由本人正常解锁。请勿合盖、睡眠或切换用户。"
            )
        },
        locked::Watch::preflight,
    )?;
    println!("锁屏标志预检通过，累计 {count} 个样本。未运行 Codex 或手机审批。");
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(note) => {
            eprintln!("{note}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_interactive_observation_by_the_login_user_is_eligible() {
        assert_eq!(command(&["observe".into()]), Ok(Command::Observe));
        assert_eq!(command(&["--help".into()]), Ok(Command::Help));
        for args in [
            vec![],
            vec!["unlock".into()],
            vec!["observe".into(), "CANARY".into()],
            vec!["--system".into()],
        ] {
            assert!(!command(&args).unwrap_err().contains("CANARY"));
        }
        for mask in 0..8 {
            let tty = [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0];
            assert_eq!(eligible(true, 501, 501, tty).is_ok(), mask == 7);
        }
        for (supported, uid, euid) in [
            (false, 501, 501),
            (true, 0, 0),
            (true, 0, 501),
            (true, 501, 0),
            (true, 501, 502),
        ] {
            assert!(eligible(supported, uid, euid, [true; 3]).is_err());
        }
    }
    #[test]
    fn status_and_wait_never_accept_a_command_or_path() {
        assert_eq!(command(&["mcp".into()]), Ok(Command::Mcp(Mode::Standard)));
        assert_eq!(
            command(&["mcp".into(), "--signing-keychain".into()]),
            Ok(Command::Mcp(Mode::Signing))
        );
        assert_eq!(
            command(&["signing-status".into()]),
            Ok(Command::SigningStatus)
        );
        assert_eq!(command(&["status".into()]), Ok(Command::Status));
        assert_eq!(
            command(&["screen-status".into()]),
            Ok(Command::ScreenStatus)
        );
        assert_eq!(
            command(&["mcp".into(), "--screen-only".into()]),
            Ok(Command::Mcp(Mode::Screen))
        );
        assert_eq!(
            command(&["mcp".into(), "--screen-watch".into()]),
            Ok(Command::Mcp(Mode::Watch))
        );
        assert_eq!(
            command(&["mcp".into(), "--signing-review".into()]),
            Ok(Command::Mcp(Mode::SigningReview))
        );
        for limit in [10, 120, 300] {
            assert_eq!(
                command(&["watch-screen".into(), limit.to_string().into()]),
                Ok(Command::WatchScreen(limit))
            );
        }
        assert_eq!(
            command(&["mcp".into(), "--signing-watch".into()]),
            Ok(Command::Mcp(Mode::SigningWatch))
        );
        for limit in [10, 300, 600] {
            assert_eq!(
                command(&["watch-signing".into(), limit.to_string().into()]),
                Ok(Command::WatchFile(
                    limit,
                    Purpose::FirstLock,
                    Source::Selected,
                    false
                ))
            );
            assert_eq!(
                command(&["wait-signing-review".into(), limit.to_string().into()]),
                Ok(Command::WatchFile(
                    limit,
                    Purpose::Review,
                    Source::Selected,
                    false
                ))
            );
            assert_eq!(
                command(&["wait-signing".into(), limit.to_string().into()]),
                Ok(Command::WaitSigning(limit))
            );
            assert_eq!(
                command(&["observe-signing".into(), limit.to_string().into()]),
                Ok(Command::ObserveSigning(limit))
            );
            assert_eq!(
                command(&["wait-clear".into(), limit.to_string().into()]),
                Ok(Command::Wait(limit))
            );
        }
        for arg in ["", "-1", "0", "9", "+10", "010", "601", "10 ", "CANARY"] {
            assert!(
                !command(&["wait-clear".into(), arg.into()])
                    .unwrap_err()
                    .contains("CANARY")
            );
        }
        for args in [
            vec!["observe-signing"],
            vec!["observe-signing", "10", "CANARY"],
            vec!["wait-clear"],
            vec!["wait-clear", "30", "CANARY"],
            vec!["status", "CANARY"],
            vec!["mcp", "CANARY"],
            vec!["watch-screen"],
            vec!["watch-screen", "010"],
            vec!["watch-screen", "9"],
            vec!["watch-screen", "301"],
            vec!["watch-screen", "10", "CANARY"],
            vec!["screen-status", "CANARY"],
            vec!["mcp", "--screen-only", "--signing-keychain"],
            vec!["mcp", "--signing-keychain", "--screen-only"],
            vec!["mcp", "--screen-only", "CANARY"],
            vec!["mcp", "--screen-watch", "--signing-keychain"],
            vec!["mcp", "--screen-only", "--screen-watch"],
            vec!["mcp", "--signing-keychain", "CANARY"],
            vec!["signing-status", "CANARY"],
            vec!["wait-signing", "10", "CANARY"],
            vec!["wait-signing", "9"],
            vec!["wait-signing", "601"],
            vec!["wait-signing", "010"],
        ] {
            assert!(
                !command(&args.into_iter().map(OsString::from).collect::<Vec<_>>())
                    .unwrap_err()
                    .contains("CANARY")
            );
        }
    }

    #[test]
    fn a_missing_baseline_never_prompts_and_failed_samples_are_private() {
        let failure =
            observe::<()>(|| anyhow::bail!("CANARY"), || panic!(), |_| panic!()).unwrap_err();
        assert!(!failure.contains("CANARY"));
        let prompted = std::cell::Cell::new(false);
        let interrupted = observe(
            || Ok(()),
            || prompted.set(true),
            |_| {
                assert!(prompted.get());
                anyhow::bail!("CANARY")
            },
        )
        .unwrap_err();
        assert_ne!(failure, interrupted);
        assert!(!interrupted.contains("CANARY"));
        assert_eq!(observe(|| Ok(15), || (), Ok), Ok(15));
    }
}
