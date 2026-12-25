//! A dry run, with no UI access. The optional second observer must already
//! be a dedicated, independently authenticated screen-watch transport.
use devkey_ui_checkpoints::{Observer, Run, StepError};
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

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let pair = match (args.next().as_deref().and_then(|a| a.to_str()), args.next()) {
        (Some("local"), None) => false,
        (Some("pair"), None) => true,
        (Some("--help"), None) => {
            println!(
                "DevKey · UI 测试暂停演练
./devkey-ui-rehearse local  仅检查本机，使用同目录的 devkey-lock-check
./devkey-ui-rehearse pair   同时通过已配置的受限 SSH 别名 devkey-ui-b 检查第二台 Mac
仅执行 20 个短等待，不控制桌面，不输入密码，不解锁。使用 pair 前请核对固定连接和远端命令。"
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
