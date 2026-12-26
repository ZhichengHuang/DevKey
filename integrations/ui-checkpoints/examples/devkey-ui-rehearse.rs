//! A dry run, with no UI access. The optional second observer must already
//! be a dedicated, independently authenticated screen-watch transport.
use devkey_ui_checkpoints::{
    FollowEvent, Observer, Reason, Run, StepError, WaitError, WatchEnd, follow_until_review,
    wait_for_review, watch_for_interruption,
};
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

// The consumer must stop on any missing or invalid record, including a
// broken stdout pipe. A heartbeat is not a test result.
async fn monitor(local: Observer, second: Option<Observer>) -> ExitCode {
    let pair = second.is_some();
    let mut sequence = 0u32;
    let end = watch_for_interruption(local, second, || {
        sequence += 1;
        println!(
            "{}",
            json!({"event":"watching","pair":pair,"sequence":sequence,
            "uiTested":false,"resumeAllowed":false})
        );
    })
    .await;
    let (event, side, reason, status) = match end {
        WatchEnd::Observer(stop) => {
            let (event, status) = match stop.reason {
                Reason::Locked | Reason::PreviouslyLocked => ("lockObserved", 2),
                _ => ("observerFailed", 3),
            };
            (event, Some(stop.side), Some(stop.reason), status)
        }
        WatchEnd::Interrupted => ("interrupted", None, None, 3),
        WatchEnd::Timeout => ("timeout", None, None, 4),
    };
    println!(
        "{}",
        json!({"event":event,"pair":pair,"sequence":sequence+1,
        "side":side,"reason":reason,"uiTested":false,"resumeAllowed":false})
    );
    ExitCode::from(status)
}

// A single observer lifetime across the pause. In particular, do not
// restart the remote tool when the first lock is detected.
async fn follow(local: Observer, second: Option<Observer>) -> ExitCode {
    let pair = second.is_some();
    let mut sequence = 0u32;
    let mut send = |mut frame: serde_json::Value| {
        sequence += 1;
        frame["sequence"] = json!(sequence);
        frame["pair"] = json!(pair);
        frame["uiTested"] = json!(false);
        frame["resumeAllowed"] = json!(false);
        println!("{frame}");
    };
    let outcome = follow_until_review(local, second, |event| {
        send(match event {
            FollowEvent::Watching => json!({"event":"watching"}),
            FollowEvent::LockObserved(stop) => {
                json!({"event":"lockObserved","side":stop.side,"reason":stop.reason})
            }
            FollowEvent::Observing(signals) => {
                json!({"event":"observing","local":signals.local,"second":signals.second})
            }
        })
    })
    .await;
    let (last, status) = match outcome {
        Ok(()) => (json!({"event":"reviewRequired"}), 0),
        Err(WatchEnd::Observer(stop)) => (
            json!({"event":"observerFailed","side":stop.side,"reason":stop.reason}),
            3,
        ),
        Err(WatchEnd::Interrupted) => (json!({"event":"interrupted"}), 3),
        Err(WatchEnd::Timeout) => (json!({"event":"timeout"}), 4),
    };
    send(last);
    ExitCode::from(status)
}

enum Mode {
    Rehearse,
    Wait,
    Monitor,
    Follow,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (pair, mode) = match (args.next().as_deref().and_then(|a| a.to_str()), args.next()) {
        (Some("local"), None) => (false, Mode::Rehearse),
        (Some("wait-local"), None) => (false, Mode::Wait),
        (Some("pair"), None) => (true, Mode::Rehearse),
        (Some("wait-pair"), None) => (true, Mode::Wait),
        (Some("watch-local"), None) => (false, Mode::Monitor),
        (Some("watch-pair"), None) => (true, Mode::Monitor),
        (Some("follow-local"), None) => (false, Mode::Follow),
        (Some("follow-pair"), None) => (true, Mode::Follow),
        (Some("--help"), None) => {
            println!(
                "DevKey · UI 测试暂停演练
./devkey-ui-rehearse local  仅检查本机，使用同目录的 devkey-lock-check
./devkey-ui-rehearse pair   同时通过已配置的受限 SSH 别名 devkey-ui-b 检查第二台 Mac
以上演练仅执行 20 个短等待。暂停实际测试后还可单独等待机主解锁。
./devkey-ui-rehearse wait-local  仅等待本机
./devkey-ui-rehearse wait-pair   同时等待本机与 devkey-ui-b
至少一端需明确锁屏。最多等 120 秒，reviewRequired 仅提示本人复核原桌面。
./devkey-ui-rehearse watch-local  提前观察本机锁屏，逐行输出 JSON
./devkey-ui-rehearse watch-pair   提前观察两台 Mac，任一端锁屏或断线即报告并结束
./devkey-ui-rehearse follow-local  本机观察到锁屏后，保留原连接等候本人解锁
./devkey-ui-rehearse follow-pair   双机任一端锁屏即通知，继续核对原两端直至需要本人复核
follow 收到 lockObserved 须立即暂停输入和录制。全程共用 120 秒，reviewRequired 不能恢复测试。
观察最长 120 秒。watching 只表示观察仍在进行。记录中断、超时或退出时须停止后续操作。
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
    match mode {
        Mode::Monitor => return monitor(local, second).await,
        Mode::Follow => return follow(local, second).await,
        Mode::Wait => return wait(local, second).await,
        Mode::Rehearse => {}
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
