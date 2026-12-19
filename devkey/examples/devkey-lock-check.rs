//! Standalone observer for an operator's test Mac. Deliberately separate
//! from the app, privileged helper, Codex client and phone signing code.
#[path = "../tests/support/checkpoint.rs"]
mod checkpoint;
#[path = "../tests/support/locked.rs"]
mod locked;

use checkpoint::Checkpoint;
use std::{ffi::OsString, io::IsTerminal, process::ExitCode};

const HELP: &str = "DevKey · Mac 锁屏标志预检
在 Apple Silicon Mac 的私人终端中用普通用户运行 ./devkey-lock-check observe
由本人锁屏并正常解锁。工具只观察当前控制台会话，不会解锁、申请权限或启动 Codex。
预检通过仅说明本次观察到锁屏标志，不能证明手机审批或网络恢复成功。";

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Observe,
}

fn command(args: &[OsString]) -> Result<Command, &'static str> {
    match args {
        [arg] if arg == "--help" => Ok(Command::Help),
        [arg] if arg == "observe" => Ok(Command::Observe),
        _ => Err("请使用 ./devkey-lock-check --help 查看用法。"),
    }
}

fn eligible(supported: bool, uid: u32, euid: u32, terminal: [bool; 3]) -> Result<(), &'static str> {
    if !supported {
        return Err("锁屏预检需要 Apple Silicon Mac。");
    }
    if uid == 0 || uid != euid {
        return Err("请用当前登录的普通用户运行，不要使用 sudo。");
    }
    if terminal.contains(&false) {
        return Err("请直接在私人交互终端中运行，不要使用管道或重定向。");
    }
    Ok(())
}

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

fn run() -> Result<(), &'static str> {
    let args = std::env::args_os().skip(1).take(2).collect::<Vec<_>>();
    if command(&args)? == Command::Help {
        println!("{HELP}");
        return Ok(());
    }
    eligible(
        cfg!(all(target_os = "macos", target_arch = "aarch64")),
        unsafe { libc::getuid() },
        unsafe { libc::geteuid() },
        [
            std::io::stdin().is_terminal(),
            std::io::stdout().is_terminal(),
            std::io::stderr().is_terminal(),
        ],
    )?;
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
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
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
