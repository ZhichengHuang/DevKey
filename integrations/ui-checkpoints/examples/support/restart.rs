// Only an interactive demonstration. There is no external command or UI input.
use super::observers;
use devkey_ui_checkpoints::{LiveStep, OperatorReview, ReviewPoint, Run, StepPhase, StepReview};
use std::{
    io::{self, BufRead, IsTerminal, Read},
    process::ExitCode,
    time::Duration,
};

async fn confirm(point: ReviewPoint) -> Option<OperatorReview> {
    let step = point.step;
    let (word, hint, decision) = match point.phase {
        StepPhase::Before => (
            "START",
            "尚未开始，复查后从这一步开始",
            OperatorReview::NotStarted { step },
        ),
        StepPhase::After => (
            "DONE",
            "已返回成功，确认效果后跳过这一步",
            OperatorReview::EffectVerified { step },
        ),
    };
    // A new suffix prevents a line queued before the pause being treated
    // as feedback. It is a comparison value only, never a credential.
    let mut bytes = [0; 4];
    std::fs::File::open("/dev/urandom")
        .ok()?
        .read_exact(&mut bytes)
        .ok()?;
    let expected = format!("{word} {step} {:08X}", u32::from_be_bytes(bytes));
    eprintln!(
        "第 {step} 步{hint}。请本人核实原会话、窗口、焦点和操作结果，结束远程控制后在本机输入以下整行。不确定请按回车停止。不要输入密码。"
    );
    eprintln!("{expected}");
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = Vec::new();
        let ok = io::stdin()
            .lock()
            .take(32)
            .read_until(b'\n', &mut line)
            .is_ok()
            && line.strip_suffix(b"\n") == Some(expected.as_bytes());
        let _ = tx.send(ok);
    });
    tokio::time::timeout(Duration::from_secs(120), rx)
        .await
        .ok()?
        .ok()?
        .then_some(decision)
}

pub(super) async fn dry_run(pair: bool, live: bool) -> ExitCode {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() || !io::stderr().is_terminal() {
        eprintln!("请在本机交互终端演练，不能重定向。");
        return ExitCode::FAILURE;
    }
    let Some((local, second)) = observers(pair) else {
        return ExitCode::FAILURE;
    };
    let Ok(mut run) = Run::start(local, second).await else {
        eprintln!("首次核对失败，未开始演练。");
        return ExitCode::from(2);
    };
    while let Some(step) = run.next_step() {
        if step > 3 {
            println!("3 个空步骤结束，未执行 UI 操作。");
            return ExitCode::SUCCESS;
        }
        let action = || async {
            println!("空步骤 {step} 开始");
            tokio::time::sleep(Duration::from_secs(3)).await;
            println!("空步骤 {step} 返回");
            Ok::<_, ()>(())
        };
        let notice = |e| {
            if let StepReview::Paused(_, stop) = e {
                eprintln!(
                    "已暂停 {:?} {:?}，请停止自动输入和录制，由本人解锁。",
                    stop.side, stop.reason
                );
                if live {
                    eprintln!("请在本次 120 秒内完成解锁和确认，预留至少 5 秒复查。");
                }
            }
        };
        if live {
            match run.step_with_live_review(action, notice, confirm).await {
                Ok((next, outcome)) => {
                    run = next;
                    if matches!(outcome, LiveStep::Reviewed(_)) {
                        println!("原连接复查通过");
                    }
                    continue;
                }
                Err(error) => {
                    eprintln!("原连接演练中止 {error:?}");
                    break;
                }
            }
        }
        let outcome = run.step_with_review(action, notice).await;
        if outcome.is_ok() {
            continue;
        }
        let Some(point) = run.review_point() else {
            break;
        };
        let Some(decision) = confirm(point).await else {
            break;
        };
        if run.review_point() != Some(point) {
            break;
        }
        let Some((local, second)) = observers(pair) else {
            break;
        };
        let Ok(next) = run.restart_after_review(decision, local, second).await else {
            break;
        };
        run = next;
        println!("新连接复查通过");
    }
    eprintln!("演练停止，未自动重试。");
    ExitCode::from(2)
}
