//! Cooperative boundaries for a trusted, fixed plan in a separate process.
//! The test owns all UI operations. No arbitrary commands, input or screenshots.
#[path = "support/connections.rs"]
mod connections;
#[path = "support/progress.rs"]
mod progress;
use devkey_ui_checkpoints::{
    LiveStep, LiveStepError, OperatorReview, RestartError, ReviewPoint, Run, StepError, StepPhase,
    StepReview, Stop, WatchEnd,
};
use progress::{Event, Phase, Progress};
use std::{
    cell::Cell,
    env,
    fs::{File, OpenOptions},
    io::{self, BufRead, IsTerminal, Read, Write},
    path::PathBuf,
    process::ExitCode,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{Mutex, mpsc, oneshot};

const HELP: &str = "devkey-ui-steps local|pair COUNT [--review] [--report /absolute/path.jsonl]
可选进度记录只在本机私有目录中新建。记录不授权恢复或重试。
仅供受信任的测试脚本通过管道调用，1 到 100 个短步骤。pair 固定使用 devkey-ui-b。
先人工核对原桌面和焦点。默认锁屏即停止。--review 只由本人在控制终端复核。
不执行 UI 动作，不接收命令或密码。测试方须自行停止输入、录屏和截图。";
const LIMIT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq)]
struct Plan {
    pair: bool,
    count: u64,
    review: bool,
    report: Option<PathBuf>,
}
impl Plan {
    fn parse(args: &[String]) -> Option<Self> {
        let [mode, n, tail @ ..] = args else {
            return None;
        };
        let pair = match mode.as_str() {
            "local" => false,
            "pair" => true,
            _ => return None,
        };
        let review = tail.first().is_some_and(|s| s == "--review");
        let report = match &tail[usize::from(review)..] {
            [] => None,
            [flag, path] if flag == "--report" && std::path::Path::new(path).is_absolute() => {
                Some(path.into())
            }
            _ => return None,
        };
        let count = n.parse().ok()?;
        (matches!(count, 1..=100) && count.to_string() == *n).then_some(Self {
            pair,
            count,
            review,
            report,
        })
    }
}

fn nonce() -> io::Result<String> {
    let mut bytes = [0; 8];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:016X}", u64::from_be_bytes(bytes)))
}
fn send(line: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")?;
    out.flush()
}
fn line(input: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    input.take(64).read_until(b'\n', &mut buf).ok()?;
    buf.strip_suffix(b"\n").map(<[u8]>::to_vec)
}

// Keep blocking OS reads off the runtime. Stalled input must not prevent
// the timeout or the peer observations from completing.
struct Pipe(Mutex<mpsc::Receiver<Vec<u8>>>);
impl Pipe {
    fn open() -> Self {
        let (tx, rx) = mpsc::channel(1);
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            while let Some(msg) = line(&mut input) {
                if tx.blocking_send(msg).is_err() {
                    break;
                }
            }
        });
        Self(Mutex::new(rx))
    }
    async fn receive(&self) -> Option<Vec<u8>> {
        self.0.lock().await.recv().await
    }
    async fn idle(&self) -> Result<(), ()> {
        match self.0.lock().await.try_recv() {
            Err(mpsc::error::TryRecvError::Empty) => Ok(()),
            _ => Err(()),
        }
    }
    async fn exchange(&self, step: u64, prompt: &str, reply: &str) -> Result<(), ()> {
        self.idle().await?;
        let tag = nonce().map_err(|_| ())?;
        let wall = SystemTime::now();
        let start = Instant::now();
        send(&format!("{prompt} {step} {tag}")).map_err(|_| ())?;
        let result = tokio::time::timeout(LIMIT, self.receive())
            .await
            .map_err(|_| ())?
            .ok_or(())?;
        if start.elapsed() >= LIMIT
            || !wall.elapsed().is_ok_and(|e| e < LIMIT)
            || result != format!("{reply} {step} {tag}").as_bytes()
        {
            return Err(());
        }
        Ok(())
    }
}

// No approval text or comparison value travels on the test script pipes.
// A controlling terminal is a user interface, not an authentication boundary.
async fn confirm(
    pipe: &Pipe,
    tty: &File,
    point: ReviewPoint,
    report_failed: bool,
) -> Option<OperatorReview> {
    if report_failed {
        return None;
    }
    pipe.idle().await.ok()?;
    let mut tty = tty.try_clone().ok()?;
    let step = point.step;
    let (word, description, decision) = match point.phase {
        StepPhase::Before => (
            "START",
            "尚未发送给脚本。确认可以执行",
            OperatorReview::NotStarted { step },
        ),
        StepPhase::After => (
            "DONE",
            "已返回成功。确认效果无误并跳过",
            OperatorReview::EffectVerified { step },
        ),
    };
    let challenge = format!("{word} {step} {}", nonce().ok()?);
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        if writeln!(tty,"第 {step} 步{description}。请本人核对原会话、窗口、焦点和计划，结束临时远控。\n输入下方整行后有 5 秒切回测试窗口。不确定请按回车停止，勿输入密码。\n{challenge}").is_err(){return}
        let answer = line(&mut io::BufReader::new(tty));
        let _ = tx.send(answer.as_deref() == Some(challenge.as_bytes()));
    });
    tokio::select! {
        biased;
        _=pipe.receive()=>None, // Client exited or sent unsolicited input.
        answer=rx=>answer.ok()?.then_some(decision)
    }
}

fn stopped(step: u64, phase: &str, stop: Stop) {
    let _ = send(&format!(
        "stop {step} {phase} {:?} {:?}",
        stop.side, stop.reason
    ));
}

fn step_failure(
    report: &mut Progress,
    step: u64,
    error: StepError<()>,
    notify: bool,
) -> Result<(), ()> {
    let (phase, reason) = match error {
        StepError::Before(stop) => {
            if notify {
                stopped(step, "Before", stop)
            }
            (Phase::Before, Some(WatchEnd::Observer(stop)))
        }
        StepError::After(stop) => {
            if notify {
                stopped(step, "After", stop)
            }
            (Phase::After, Some(WatchEnd::Observer(stop)))
        }
        StepError::Action(()) | StepError::Ended => (Phase::Action, None),
    };
    report.record(step, Event::Stopped(phase, reason))?;
    Err(())
}

async fn session(
    mut run: Run,
    count: u64,
    tty: Option<File>,
    mut report: Progress,
) -> Result<(), ()> {
    let pipe = Pipe::open();
    loop {
        let n = run.next_step().ok_or(())?;
        if n == count + 1 {
            send(&format!("complete {count}")).map_err(|_| ())?;
            return report.record(count, Event::Complete);
        }
        // Persist uncertainty before the handshake. Never do file I/O between
        // a successful pre-check and begin, or between ok and the post-check.
        report.record(n, Event::Pending)?;
        if pipe.exchange(n, "ready", "check").await.is_err() {
            report.record(n, Event::Stopped(Phase::Before, None))?;
            return Err(());
        }
        let action = || pipe.exchange(n, "begin", "ok");
        if let Some(tty) = tty.as_ref() {
            let mut pause = None;
            let mut failure = None;
            let failed = Cell::new(false);
            let notice = |event| {
                if let StepReview::Finished(Err(end)) = event {
                    failure = Some(end)
                }
                if let StepReview::Paused(at, stop) = event {
                    pause = Some(at);
                    let _ = send(&format!(
                        "pause {n} {at:?} {:?} {:?}",
                        stop.side, stop.reason
                    ));
                    let _ = writeln!(
                        &*tty,
                        "第 {n} 步暂停 {at:?} {:?} {:?}。停止自动输入、截图和录制，由本人解锁。",
                        stop.side, stop.reason
                    );
                    failed.set(report.record(n, Event::Paused(at, stop)).is_err());
                }
            };
            let result = run
                .step_with_live_review(action, notice, |point| {
                    confirm(&pipe, tty, point, failed.get())
                })
                .await;
            if failed.get() {
                return Err(());
            }
            let (next, outcome) = match result {
                Ok(value) => value,
                Err(LiveStepError::Step(error)) if failure.is_none() => {
                    return step_failure(&mut report, n, error, false);
                }
                Err(error) => {
                    let at = pause.ok_or(())?;
                    if let LiveStepError::Review(RestartError::Recheck(end)) = error {
                        failure = Some(end);
                    }
                    report.record(n, Event::Stopped(at.into(), failure))?;
                    return Err(());
                }
            };
            run = next;
            if let LiveStep::Reviewed(point) = outcome {
                report.record(n, Event::Reviewed(point.phase))?;
                send(&format!("reviewed {n} {:?}", point.phase)).map_err(|_| ())?;
                // No action was issued in Before. Require an entirely new handshake.
                if point.phase == StepPhase::Before {
                    continue;
                }
            }
        } else if let Err(error) = run.step(action).await {
            return step_failure(&mut report, n, error, true);
        }
        report.record(n, Event::Confirmed)?;
        send(&format!("done {n}")).map_err(|_| ())?;
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let Ok(args) = env::args_os()
        .skip(1)
        .map(|s| s.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        return ExitCode::FAILURE;
    };
    if args == ["--help"] {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let Some(plan) = Plan::parse(&args) else {
        eprintln!("{HELP}");
        return ExitCode::FAILURE;
    };
    if io::stdin().is_terminal() || io::stdout().is_terminal() {
        eprintln!("请使用测试脚本的独立管道。");
        return ExitCode::FAILURE;
    }
    let tty = if plan.review {
        match OpenOptions::new().read(true).write(true).open("/dev/tty") {
            Ok(file) if file.is_terminal() => Some(file),
            _ => {
                eprintln!("人工复核需要操作员的控制终端。");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    let Ok(mut report) = Progress::open(&plan) else {
        eprintln!("无法新建测试记录，请使用本人私有目录下不存在的绝对路径。");
        return ExitCode::FAILURE;
    };
    let Ok((a, b)) = connections::connect(plan.pair) else {
        let _ = report.record(0, Event::Stopped(Phase::Initial, None));
        eprintln!("无法启动原观察连接。");
        return ExitCode::FAILURE;
    };
    let run = match Run::start(a, b).await {
        Ok(run) => run,
        Err(stop) => {
            stopped(0, "Initial", stop);
            let _ = report.record(
                0,
                Event::Stopped(Phase::Initial, Some(WatchEnd::Observer(stop))),
            );
            return ExitCode::from(2);
        }
    };
    match session(run, plan.count, tty, report).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(()) => {
            eprintln!("测试检查中止，请手动核对上一步，勿自动重试。");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steps_require_fixed_scope_count_and_explicit_review() {
        let parse =
            |s: &str| Plan::parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>());
        assert_eq!(
            parse("pair 100 --review"),
            Some(Plan {
                pair: true,
                count: 100,
                review: true,
                report: None
            })
        );
        assert_eq!(
            parse("local 1"),
            Some(Plan {
                pair: false,
                count: 1,
                review: false,
                report: None
            })
        );
        assert_eq!(
            parse("pair 4 --review --report /private/log")
                .unwrap()
                .report,
            Some("/private/log".into())
        );
        for s in [
            "",
            "local",
            "pair 0",
            "local 101",
            "local 01",
            "pair +5",
            "pair 1 --resume",
            "remote 1",
            "pair 2 cmd",
            "local 1 --review --review",
            "pair 1 --report",
            "local 2 --report relative",
            "pair 1 --report /a --report /b",
        ] {
            assert_eq!(parse(s), None)
        }
    }
    #[test]
    fn pipes_reject_truncated_and_overlong_messages() {
        for buf in [b"ok 1".as_slice(), b"", &[b'x'; 64]] {
            assert!(line(&mut &*buf).is_none())
        }
        assert_eq!(line(&mut &b"ok\n"[..]).unwrap(), b"ok");
    }
}
