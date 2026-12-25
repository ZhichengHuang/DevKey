//! A dry run, with no UI access. The optional second observer must already
//! be a dedicated, independently authenticated screen-watch transport.
use devkey_ui_checkpoints::{Observer, Run, StepError, WaitError, wait_for_review};
use serde_json::json;
use std::process::Stdio;
use std::{env, process::ExitCode, time::Duration};
use tokio::process::Command;

// The operator must verify this alias and restrict the server to the
// same command. Never construct a remote command from program arguments.
fn second_mac() -> Command {
    let mut ssh = Command::new("/usr/bin/ssh");
    ssh.args([
        "-T",
        "-a",
        "-x",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oClearAllForwardings=yes",
        "-oPermitLocalCommand=no",
        "-oControlPath=none",
        "-oConnectTimeout=8",
        "devkey-ui-b",
        "/Users/tester/Tools/DevKey/devkey-lock-check",
        "mcp",
        "--screen-watch",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    ssh
}

#[test]
fn second_observer_has_a_fixed_destination_and_no_interactive_fallback() {
    let cmd = second_mac();
    let cmd = cmd.as_std();
    assert_eq!(cmd.get_program(), "/usr/bin/ssh");
    let args: Vec<_> = cmd.get_args().map(|arg| arg.to_str().unwrap()).collect();
    assert_eq!(
        &args[args.len() - 4..],
        &[
            "devkey-ui-b",
            "/Users/tester/Tools/DevKey/devkey-lock-check",
            "mcp",
            "--screen-watch"
        ]
    );
    for flag in [
        "-T",
        "-a",
        "-x",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oClearAllForwardings=yes",
        "-oPermitLocalCommand=no",
        "-oControlPath=none",
    ] {
        assert!(args.contains(&flag));
    }
}

// This branch consumes both observers. It cannot start a Run, send input,
// launch a user command, or return a previous session for reuse.
async fn wait(local: Observer, second: Option<Observer>) -> ExitCode {
    let outcome = wait_for_review(local, second, |signals| {
        println!(
            "{}",
            json!({"event":"observing","local":signals.local,"second":signals.second,
            "uiTested":false,"resumeAllowed":false})
        );
    })
    .await;
    let (event, status) = match outcome {
        Ok(()) => ("reviewRequired", 0),
        Err(WaitError::NoInitialLock) => ("noInitialLock", 2),
        Err(WaitError::Observer(stop)) => {
            eprintln!("观察中止 {:?} {:?}", stop.side, stop.reason);
            ("observerFailed", 3)
        }
        Err(WaitError::Interrupted) => ("interrupted", 3),
        Err(WaitError::Timeout) => ("timeout", 4),
    };
    println!(
        "{}",
        json!({"event":event,"uiTested":false,"resumeAllowed":false})
    );
    ExitCode::from(status)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (pair, recovery) = match (args.next().as_deref().and_then(|a| a.to_str()), args.next()) {
        (Some("local"), None) => (false, false),
        (Some("wait-local"), None) => (false, true),
        (Some("pair"), None) => (true, false),
        (Some("wait-pair"), None) => (true, true),
        (Some("--help"), None) => {
            println!(
                "DevKey · UI 测试暂停演练
./devkey-ui-rehearse local  仅检查本机，使用同目录的 devkey-lock-check
./devkey-ui-rehearse pair   同时通过已配置的受限 SSH 别名 devkey-ui-b 检查第二台 Mac
以上演练仅执行 20 个短等待。暂停实际测试后还可单独等待机主解锁。
./devkey-ui-rehearse wait-local  仅等待本机
./devkey-ui-rehearse wait-pair   同时等待本机与 devkey-ui-b
至少一端需明确锁屏。最多等 120 秒，reviewRequired 仅提示本人复核原桌面。
不控制桌面，不输入密码，不解锁或恢复测试。双机模式使用前请核对固定连接和远端命令。"
            );
            return ExitCode::SUCCESS;
        }
        _ => return ExitCode::FAILURE,
    };
    let Ok(exe) = env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let Ok(local) = Observer::local(&exe.with_file_name("devkey-lock-check")) else {
        eprintln!("无法启动同目录的 devkey-lock-check");
        return ExitCode::FAILURE;
    };
    let second = if pair {
        let Ok(observer) = second_mac().spawn().and_then(Observer::from_child) else {
            eprintln!("无法启动第二台 Mac 的观察连接。");
            return ExitCode::FAILURE;
        };
        Some(observer)
    } else {
        None
    };
    if recovery {
        return wait(local, second).await;
    }
    let mut run = match Run::start(local, second).await {
        Ok(run) => run,
        Err(stop) => {
            eprintln!(
                "首次核对中止 {:?} {:?}，completed=0",
                stop.side, stop.reason
            );
            return ExitCode::from(2);
        }
    };
    for _ in 0..20 {
        let result = run
            .step(|| async {
                // Only demonstrate a short step. Do not spawn background actions.
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok::<(), ()>(())
            })
            .await;
        if let Err(error) = result {
            let phase = match error {
                StepError::Before(_) => "下一步尚未执行",
                StepError::After(_) => "上一步已执行，结果待核实",
                StepError::Action(_) | StepError::Ended => "步骤执行中断",
            };
            eprintln!(
                "暂停演练，{phase}，completed={}，{error:?}",
                run.completed()
            );
            return ExitCode::from(2);
        }
        println!("演练 completed={}", run.completed());
    }
    println!("观察演练结束，未执行 UI 操作。");
    ExitCode::SUCCESS
}
