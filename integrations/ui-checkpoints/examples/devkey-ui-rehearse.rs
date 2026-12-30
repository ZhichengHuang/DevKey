//! A dry run, with no UI access. The optional second observer must already
//! be a dedicated, independently authenticated screen-watch transport.
#[path = "support/restart.rs"]
mod restart;
#[path = "support/ui_mcp.rs"]
mod ui_mcp;

use devkey_ui_checkpoints::{
    FollowEvent, MonitoredError, MonitoredReview, Observer, Reason, Run, StepError, StepPhase,
    StepReview, WaitError, WaitReport, WatchEnd, follow_until_review, wait_for_review_report,
    watch_for_interruption,
};
use serde_json::json;
use std::process::Stdio;
use std::{env, process::ExitCode, time::Duration};
use tokio::process::Command;
use ui_mcp::Review;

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
    let report = wait_for_review_report(local, second, |signals| {
        println!(
            "{}",
            json!({"event":"observing","local":signals.local,"second":signals.second,
            "uiTested":false,"resumeAllowed":false})
        );
    })
    .await;
    if let Err(WaitError::Observer(stop)) = report.outcome {
        eprintln!("观察中止 {:?} {:?}", stop.side, stop.reason);
    }
    let (frame, status) = wait_frame(&report);
    println!("{frame}");
    ExitCode::from(status)
}

fn wait_frame(report: &WaitReport) -> (serde_json::Value, u8) {
    let (event, status) = match report.outcome {
        Ok(()) => ("reviewRequired", 0),
        Err(WaitError::NoInitialLock) => ("noInitialLock", 2),
        Err(WaitError::Observer(_)) => ("observerFailed", 3),
        Err(WaitError::Interrupted) => ("interrupted", 3),
        Err(WaitError::Timeout) => ("timeout", 4),
    };
    let mut frame = json!({"event":event,"uiTested":false,"resumeAllowed":false});
    if let Some(history) = report.cleared_during_startup() {
        frame["initial"] = json!(history);
    } else if let Some(history) = report.history {
        frame["initial"] = json!(report.initial);
        frame["lockObserved"] = json!({"local":history.local.locked,
            "second":history.second.map(|peer| peer.locked)});
        frame["relockObserved"] = json!({"local":history.local.relocked,
            "second":history.second.map(|peer| peer.relocked)});
    }
    (frame, status)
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
    let (mut frame, status) = stop_frame(end);
    frame["pair"] = json!(pair);
    frame["sequence"] = json!(sequence + 1);
    println!("{frame}");
    ExitCode::from(status)
}

// Share exactly one result format between the standalone check and Codex.
async fn cycle(
    local: Observer,
    second: Option<Observer>,
    progress: bool,
) -> (serde_json::Value, u8) {
    use devkey_ui_checkpoints::{CyclePhase, Side, observe_lock_cycle};
    let scope = ui_mcp::scope(second.is_some());
    let target = if second.is_some() {
        Side::Second
    } else {
        Side::Local
    };
    let mut phase = CyclePhase::Baseline;
    let frame = |mut row: serde_json::Value, phase| {
        row["check"] = json!("lockCycle");
        row["scope"] = json!(scope);
        row["target"] = json!(target);
        row["phase"] = json!(phase);
        row["uiTested"] = json!(false);
        row["resumeAllowed"] = json!(false);
        row
    };
    let result = observe_lock_cycle(local, second, |next| {
        phase = next;
        if progress {
            println!("{}", frame(json!({"event":"observing"}), next));
        }
    })
    .await;
    let (report, status) = match result {
        Ok(()) => (json!({"event":"reviewRequired"}), 0),
        Err(end) => stop_frame(end),
    };
    (frame(report, phase), status)
}

async fn cycle_cli(pair: bool) -> ExitCode {
    let Ok((local, second)) = ui_mcp::connect(pair) else {
        eprintln!("无法启动指定的观察连接。请保持测试暂停。");
        return ExitCode::FAILURE;
    };
    let (report, status) = cycle(local, second, true).await;
    println!("{report}");
    ExitCode::from(status)
}

async fn recheck(local: Observer, second: Option<Observer>) -> (serde_json::Value, u8) {
    let scope = ui_mcp::scope(second.is_some());
    let (mut report, status) =
        match devkey_ui_checkpoints::recheck_after_return(local, second).await {
            Ok(()) => (
                json!({"event":"reviewRequired","uiTested":false,"resumeAllowed":false}),
                0,
            ),
            Err(end) => stop_frame(end),
        };
    report["scope"] = json!(scope);
    report["check"] = json!("afterReturn");
    (report, status)
}

fn stop_frame(end: WatchEnd) -> (serde_json::Value, u8) {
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
    (
        json!({"event":event,"side":side,"reason":reason,
        "uiTested":false,"resumeAllowed":false}),
        status,
    )
}

// Rehearse a single cooperative wait. No real UI action is started.
async fn guard(local: Observer, second: Option<Observer>, with_review: bool) -> ExitCode {
    let pair = second.is_some();
    let stopped = |phase: &str, end, review| {
        let (mut frame, status) = match review {
            None => stop_frame(end),
            Some(outcome) => review_end(outcome, 2),
        };
        frame["uiTested"] = json!(false);
        frame["resumeAllowed"] = json!(false);
        frame["pair"] = json!(pair);
        frame["phase"] = json!(phase);
        println!("{frame}");
        ExitCode::from(status)
    };
    let mut run = match Run::start(local, second).await {
        Ok(run) => run,
        Err(stop) => return stopped("initial", WatchEnd::Observer(stop), None),
    };
    let send = |event: &str| {
        println!(
            "{}",
            json!({"event":event,"pair":pair,"uiTested":false,"resumeAllowed":false})
        );
    };
    let wait = || async {
        send("guardStarted");
        tokio::time::sleep(Duration::from_secs(10)).await;
        Ok::<(), ()>(())
    };
    let mut review = None;
    let result = if with_review {
        let mut phase = None;
        run.step_monitored_with_review(wait, |notice| {
            let mut frame = match notice {
                MonitoredReview::Paused(at, stop) => {
                    phase = Some(at);
                    json!({"event":"lockObserved","side":stop.side,"reason":stop.reason})
                }
                MonitoredReview::Observing(signals) => {
                    json!({"event":"observing","local":signals.local,"second":signals.second})
                }
                MonitoredReview::Finished(outcome) => {
                    review = Some(outcome);
                    return;
                }
            };
            frame["phase"] = json!(phase);
            frame["pair"] = json!(pair);
            frame["uiTested"] = json!(false);
            frame["resumeAllowed"] = json!(false);
            println!("{frame}");
        })
        .await
    } else {
        run.step_monitored(wait).await
    };
    match result {
        Ok(()) => {
            send("guardComplete");
            ExitCode::SUCCESS
        }
        Err(MonitoredError::Before(stop)) => stopped("before", WatchEnd::Observer(stop), review),
        Err(MonitoredError::During(end)) => stopped("during", end, review),
        Err(MonitoredError::After(end)) => stopped("after", end, review),
        Err(MonitoredError::Action(()) | MonitoredError::Ended) => {
            stopped("during", WatchEnd::Interrupted, None)
        }
    }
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
    let (last, status) = review_end(outcome, 0);
    send(last);
    ExitCode::from(status)
}

fn review_end(outcome: Result<(), WatchEnd>, success: u8) -> (serde_json::Value, u8) {
    match outcome {
        Ok(()) => (json!({"event":"reviewRequired"}), success),
        Err(WatchEnd::Observer(stop)) => (
            json!({"event":"observerFailed","side":stop.side,"reason":stop.reason}),
            3,
        ),
        Err(WatchEnd::Interrupted) => (json!({"event":"interrupted"}), 3),
        Err(WatchEnd::Timeout) => (json!({"event":"timeout"}), 4),
    }
}

// Demonstrate step boundaries with the same inert one-second action as
// local/pair. A lock always ends this run, even after a successful review.
async fn steps(local: Observer, second: Option<Observer>) -> ExitCode {
    let pair = second.is_some();
    let mut sequence = 0u32;
    let mut send = |mut frame: serde_json::Value, step: u64, completed: u64| {
        sequence += 1;
        frame["sequence"] = json!(sequence);
        frame["pair"] = json!(pair);
        frame["step"] = json!(step);
        frame["completed"] = json!(completed);
        frame["uiTested"] = json!(false);
        frame["resumeAllowed"] = json!(false);
        println!("{frame}");
    };
    let mut run = match Run::start(local, second).await {
        Ok(run) => run,
        Err(stop) => {
            send(
                json!({"event":"initialCheckFailed","side":stop.side,"reason":stop.reason}),
                0,
                0,
            );
            return ExitCode::from(3);
        }
    };
    for step in 1..=20 {
        let completed = run.completed();
        let mut phase = None;
        let mut review = None;
        let outcome = run.step_with_review(
            || async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                Ok::<(), ()>(())
            },
            |notice| {
                let frame = match notice {
                    StepReview::Paused(at, stop) => {
                        phase = Some(at);
                        json!({"event":"lockObserved","phase":at,"side":stop.side,"reason":stop.reason})
                    }
                    StepReview::Observing(signals) => json!({"event":"observing","phase":phase,
                        "local":signals.local,"second":signals.second}),
                    StepReview::Finished(result) => {
                        review = Some(result);
                        return;
                    }
                };
                send(frame, step, completed);
            },
        ).await;
        match outcome {
            Ok(()) => send(json!({"event":"stepConfirmed"}), step, run.completed()),
            Err(error) => {
                let (at, stop) = match error {
                    StepError::Before(stop) => (StepPhase::Before, stop),
                    StepError::After(stop) => (StepPhase::After, stop),
                    StepError::Action(_) | StepError::Ended => {
                        send(json!({"event":"interrupted"}), step, completed);
                        return ExitCode::from(3);
                    }
                };
                let (mut frame, status) =
                    review_end(review.unwrap_or(Err(WatchEnd::Observer(stop))), 2);
                frame["phase"] = json!(at);
                send(frame, step, completed);
                return ExitCode::from(status);
            }
        }
    }
    send(json!({"event":"rehearsalComplete"}), 20, run.completed());
    ExitCode::SUCCESS
}

fn observers(pair: bool) -> Option<(Observer, Option<Observer>)> {
    let Ok(exe) = env::current_exe() else {
        return None;
    };
    let Ok(local) = Observer::local(&exe.with_file_name("devkey-lock-check")) else {
        eprintln!("无法启动同目录的 devkey-lock-check");
        return None;
    };
    let second = if pair {
        let Ok(observer) = second_mac().spawn().and_then(Observer::from_child) else {
            eprintln!("无法启动第二台 Mac 的观察连接。");
            return None;
        };
        Some(observer)
    } else {
        None
    };
    Some((local, second))
}

enum Mode {
    Rehearse,
    Steps,
    Restart(bool),
    Guard(bool),
    Wait,
    Recheck,
    Monitor,
    Follow,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let (pair, mode) = match (args.next().as_deref().and_then(|a| a.to_str()), args.next()) {
        (Some("cycle-local"), None) => return cycle_cli(false).await,
        (Some("cycle-pair"), None) => return cycle_cli(true).await,
        (Some("mcp-cycle-local"), None) => return ui_mcp::run(false, &[Review::Cycle]).await,
        (Some("mcp-cycle-pair"), None) => return ui_mcp::run(true, &[Review::Cycle]).await,
        (Some("mcp-return-local"), None) => return ui_mcp::run(false, &[Review::Return]).await,
        (Some("mcp-return-pair"), None) => return ui_mcp::run(true, &[Review::Return]).await,
        (Some("mcp-wait-local"), None) => return ui_mcp::run(false, &[Review::Wait]).await,
        (Some("mcp-wait-pair"), None) => return ui_mcp::run(true, &[Review::Wait]).await,
        (Some("mcp-recheck-local"), None) => return ui_mcp::run(false, &[Review::Recheck]).await,
        (Some("mcp-recheck-pair"), None) => return ui_mcp::run(true, &[Review::Recheck]).await,
        (Some("mcp-review-local"), None) => {
            return ui_mcp::run(false, &[Review::Wait, Review::Recheck]).await;
        }
        (Some("mcp-review-pair"), None) => {
            return ui_mcp::run(true, &[Review::Wait, Review::Recheck]).await;
        }
        (Some("recheck-local"), None) => (false, Mode::Recheck),
        (Some("recheck-pair"), None) => (true, Mode::Recheck),
        (Some("local"), None) => (false, Mode::Rehearse),
        (Some("guard-local"), None) => (false, Mode::Guard(false)),
        (Some("guard-pair"), None) => (true, Mode::Guard(false)),
        (Some("guard-review-local"), None) => (false, Mode::Guard(true)),
        (Some("guard-review-pair"), None) => (true, Mode::Guard(true)),
        (Some("restart-live-local"), None) => (false, Mode::Restart(true)),
        (Some("restart-live-pair"), None) => (true, Mode::Restart(true)),
        (Some("restart-local"), None) => (false, Mode::Restart(false)),
        (Some("restart-pair"), None) => (true, Mode::Restart(false)),
        (Some("step-local"), None) => (false, Mode::Steps),
        (Some("step-pair"), None) => (true, Mode::Steps),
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
./devkey-ui-rehearse guard-local  在 10 秒空等待期间持续核对本机，遇锁即取消
./devkey-ui-rehearse guard-pair   在同一次等待中核对两台 Mac，任一端锁屏或失联即停止
./devkey-ui-rehearse guard-review-local  锁屏即取消空等待，保留本机观察连接供人工复核
./devkey-ui-rehearse guard-review-pair   锁屏即取消空等待，保留两端观察连接供人工复核
./devkey-ui-rehearse step-local  本机空步骤演练，遇到锁屏保留原连接等待人工复核
./devkey-ui-rehearse step-pair   双机空步骤演练，区分动作前 before 和动作后 after，后者不得重放
step 模式锁屏后即使收到 reviewRequired 也会中止本轮并返回 2。不能自动继续。
./devkey-ui-rehearse restart-live-local  本机沿用原连接，人工确认期间继续检查锁屏
./devkey-ui-rehearse restart-live-pair   双机沿用原连接，等候解锁、本人确认和 5 秒复查共用 120 秒
./devkey-ui-rehearse restart-local  仅终端，人工核对后从相应步骤开启新一轮空操作
./devkey-ui-rehearse restart-pair   仅终端，双机复核后用新连接复查至少 5 秒，禁止重放
./devkey-ui-rehearse cycle-local  先观察本机，再由本人锁屏和解锁，复查 15 秒
./devkey-ui-rehearse cycle-pair   只在第二台 Mac 演练锁屏和解锁，本机保持未锁屏
./devkey-ui-rehearse mcp-cycle-local  Codex 本机锁屏演练，测试须事先暂停
./devkey-ui-rehearse mcp-cycle-pair   Codex 双机锁屏演练，目标为第二台 Mac
./devkey-ui-rehearse mcp-return-local  Codex 本机等候锁屏解除后沿用原连接复查 5 秒
./devkey-ui-rehearse mcp-return-pair   Codex 两台 Mac 共用 120 秒，复查时再锁屏立即中止
./devkey-ui-rehearse mcp-review-local  Codex 本机等候或复查，共用一次机会
./devkey-ui-rehearse mcp-review-pair   Codex 双机等候或复查，共用一次机会
./devkey-ui-rehearse mcp-wait-local  Codex 只读等候本机，每条连接限一次
./devkey-ui-rehearse mcp-wait-pair   Codex 只读等候两台 Mac，调用时才连接 devkey-ui-b
./devkey-ui-rehearse wait-local  仅等待本机
./devkey-ui-rehearse wait-pair   同时等待本机与 devkey-ui-b
至少一端需明确锁屏。最多等 120 秒，reviewRequired 仅提示本人复核原桌面。
./devkey-ui-rehearse recheck-local  本人已解锁并断开共享后，重新观察本机至少 5 秒
./devkey-ui-rehearse recheck-pair   同时复查两台 Mac，任一端出现锁屏即停止
./devkey-ui-rehearse mcp-recheck-local  Codex 只读复查本机，每条连接限一次
./devkey-ui-rehearse mcp-recheck-pair   Codex 只读复查两端，调用时才连接 devkey-ui-b
复查仅覆盖新观察期间，无法确认原会话、窗口焦点或先前操作结果。须保持测试暂停。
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
    if let Mode::Restart(live) = mode {
        return restart::dry_run(pair, live).await;
    }
    let Some((local, second)) = observers(pair) else {
        return ExitCode::FAILURE;
    };
    match mode {
        Mode::Guard(review) => return guard(local, second, review).await,
        Mode::Steps => return steps(local, second).await,
        Mode::Monitor => return monitor(local, second).await,
        Mode::Follow => return follow(local, second).await,
        Mode::Wait => return wait(local, second).await,
        Mode::Recheck => {
            let (report, status) = recheck(local, second).await;
            println!("{report}");
            return ExitCode::from(status);
        }
        Mode::Rehearse => {}
        Mode::Restart(_) => unreachable!(),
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
