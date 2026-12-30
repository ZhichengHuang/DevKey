//! Single-use read-only wait or post-return check. Discovery and rejected calls must never start
//! either observer. The operator selects the topology outside the protocol.
use super::{Observer, WaitError, second_mac, wait_for_review_report};
use serde_json::{Value, json};
use std::{env, io, process::ExitCode, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Review {
    Wait,
    Cycle,
    Return,
    Recheck,
}

impl Review {
    fn name(self) -> &'static str {
        match self {
            Self::Wait => "wait_for_ui_review",
            Self::Cycle => "observe_ui_lock_cycle",
            Self::Return => "observe_ui_return",
            Self::Recheck => "recheck_ui_after_return",
        }
    }
}
const LIMIT: usize = 16 * 1024;

pub(super) fn scope(pair: bool) -> &'static str {
    if pair { "pair" } else { "local" }
}

fn tools(pair: bool, modes: &[Review]) -> Value {
    let entries: Vec<_> = modes
        .iter()
        .map(|&mode| tool(pair, mode, modes.len() > 1))
        .collect();
    json!({"tools":entries})
}

fn tool(pair: bool, mode: Review, shared: bool) -> Value {
    let target = if pair {
        "this Mac and the operator-configured second Mac over SSH"
    } else {
        "this Mac only"
    };
    let action = match mode {
        Review::Wait => format!(
            "wait once up to 120 seconds on {target}. Requires an initial lock. relockObserved means a lock, a clear interval and another lock on that same side."
        ),
        Review::Cycle => {
            let subject = if pair {
                "the second Mac only, keeping this Mac clear"
            } else {
                "this Mac"
            };
            format!(
                "observe {target} for one supervised rehearsal of up to 120 seconds. Start with no locks. The owner must manually lock and unlock {subject}. Check 15 seconds after a clear interval. Cannot tell whether remote control disconnected."
            )
        }
        Review::Return => format!(
            "observe {target} once for up to 120 seconds. Requires a lock observed at startup, even if it cleared during connection. After the first complete clear interval, any lock during a five-second check stops observation."
        ),
        Review::Recheck => format!(
            "check {target} once for at least five seconds. Only call after the owner has returned and disconnected remote control. Any lock ends the check. Results cover only new observations."
        ),
    };
    let shared = if shared {
        " Choose only the check explicitly requested by the owner. Both tools share one call per connection, including cancellation or failure."
    } else {
        ""
    };
    json!({
        "name":mode.name(),
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":pair,"idempotentHint":false},
        "description":format!("After the owner requests a check and input, screenshots and recording are stopped, {action} Never unlocks, confirms login or permits resuming. Always have the owner verify the original desktop(s), window and last action. Do not retry automatically.{shared}"),
        "inputSchema":{"type":"object","properties":{"scope":{"type":"string","enum":[scope(pair)]}},"required":["scope"],"additionalProperties":false}
    })
}

fn failure(message: &'static str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":message}]})
}

// Decode the original bytes too. A map alone would silently collapse
// duplicate argument keys. Reject positional arrays and unknown inputs.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    jsonrpc: String,
    id: Value,
    method: String,
    params: Params,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    name: String,
    arguments: Args,
    #[serde(rename = "_meta")]
    _meta: Option<serde::de::IgnoredAny>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    scope: String,
}

fn matches_call(bytes: &[u8], req: &Value, pair: bool, mode: Review) -> bool {
    req["params"]["arguments"].is_object()
        && serde_json::from_slice::<Call>(bytes).is_ok_and(|call| {
            call.jsonrpc == "2.0"
                && call.method == "tools/call"
                && call.id == req["id"]
                && call.params.name == mode.name()
                && call.params.arguments.scope == scope(pair)
        })
}

#[cfg(target_os = "macos")]
fn pair_supported() -> bool {
    // SAFETY: both functions only read this process's numeric identity.
    let (real, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
    cfg!(target_arch = "aarch64") && real != 0 && real == effective
}
#[cfg(not(target_os = "macos"))]
fn pair_supported() -> bool {
    false
}

pub(super) fn connect(pair: bool) -> io::Result<(Observer, Option<Observer>)> {
    if pair && !pair_supported() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let local = Observer::local(&env::current_exe()?.with_file_name("devkey-lock-check"))?;
    let second = if pair {
        let mut command = second_mac();
        command.env_clear();
        if let Some(socket) = env::var_os("SSH_AUTH_SOCK") {
            command.env("SSH_AUTH_SOCK", socket);
        }
        Some(Observer::from_child(command.spawn()?)?)
    } else {
        None
    };
    Ok((local, second))
}

async fn review(local: Observer, second: Option<Observer>, mode: Review) -> Value {
    if mode == Review::Cycle {
        let (report, status) = super::cycle(local, second, false).await;
        return response(report, status != 0);
    }
    if mode == Review::Recheck {
        let (report, status) = super::recheck(local, second).await;
        return response(report, status != 0);
    }
    let pair = second.is_some();
    if mode == Review::Return {
        let observed = devkey_ui_checkpoints::observe_ui_return(local, second).await;
        let mut report = match observed.outcome {
            Ok(()) => json!({"event":"reviewRequired","resumeAllowed":false,"uiTested":false}),
            Err(WaitError::NoInitialLock) => {
                json!({"event":"noInitialLock","resumeAllowed":false,"uiTested":false})
            }
            Err(WaitError::Observer(stop)) => super::stop_frame(super::WatchEnd::Observer(stop)).0,
            Err(WaitError::Interrupted) => super::stop_frame(super::WatchEnd::Interrupted).0,
            Err(WaitError::Timeout) => super::stop_frame(super::WatchEnd::Timeout).0,
        };
        report["scope"] = json!(scope(pair));
        report["check"] = json!("continuousReturn");
        report["phase"] = json!(if observed.checking_clear_window {
            "verifyClear"
        } else {
            "waiting"
        });
        if let Some(initial) = observed.initial {
            report["initial"] = json!(initial);
        }
        if let Some(history) = observed.waiting_history {
            report["waiting"] = json!({
                "lockObserved": {"local":history.local.locked,"second":history.second.map(|h| h.locked)},
                "relockObserved": {"local":history.local.relocked,"second":history.second.map(|h| h.relocked)}
            });
        }
        return response(report, observed.outcome.is_err());
    }
    let wait = wait_for_review_report(local, second, |_| {}).await;
    let (mut report, _) = super::wait_frame(&wait);
    report["scope"] = json!(scope(pair));
    if let Err(WaitError::Observer(stop)) = wait.outcome {
        report["side"] = json!(stop.side);
        report["reason"] = json!(stop.reason);
    }
    response(report, wait.outcome.is_err())
}

fn response(report: Value, failed: bool) -> Value {
    json!({"isError":failed,"content":[{"type":"text","text":report.to_string()}],"structuredContent":report})
}

pub(super) async fn run(pair: bool, modes: &[Review]) -> ExitCode {
    match serve(
        pair,
        modes,
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        connect,
    )
    .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

async fn send(output: &mut (impl tokio::io::AsyncWrite + Unpin), reply: Value) -> io::Result<()> {
    tokio::time::timeout(Duration::from_secs(2), async {
        output.write_all(format!("{reply}\n").as_bytes()).await?;
        output.flush().await
    })
    .await?
}

async fn serve(
    pair: bool,
    modes: &[Review],
    mut input: impl tokio::io::AsyncBufRead + Unpin,
    mut output: impl tokio::io::AsyncWrite + Unpin,
    connect: impl FnOnce(bool) -> io::Result<(Observer, Option<Observer>)>,
) -> io::Result<()> {
    let mut connect = Some(connect);
    let mut initialized = false;
    let mut ready = false;
    let mut line = Vec::new();
    let mut pending = None;
    loop {
        let mut source = (&mut input).take((LIMIT - line.len()) as u64);
        // Only one pending wait. Cancellation, EOF and malformed frames drop
        // the future and its child processes without restoring the call budget.
        tokio::select! {
            result = async {
                let (id, task): &mut (Value, _) = pending.as_mut().unwrap();
                json!({"jsonrpc":"2.0","id":id,"result":task.await})
            }, if pending.is_some() => {
                pending = None;
                send(&mut output, result).await?;
                continue;
            }
            n = source.read_until(b'\n', &mut line) => {
                if n? == 0 { return Ok(()) }
            }
        }
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        if line.last() != Some(&b'\n') {
            return Err(invalid());
        }
        let req: Value = serde_json::from_slice(&line).map_err(|_| invalid())?;
        if req["jsonrpc"] != "2.0" {
            return Err(invalid());
        }
        let method = req["method"].as_str().ok_or_else(invalid)?;
        let selected = modes
            .iter()
            .copied()
            .find(|&mode| method == "tools/call" && matches_call(&line, &req, pair, mode));
        line.clear();
        let Some(id) = req.get("id") else {
            if method == "notifications/initialized" && initialized {
                ready = true;
            }
            if method == "notifications/cancelled"
                && pending
                    .as_ref()
                    .is_some_and(|(active, _)| *active == req["params"]["requestId"])
            {
                pending = None;
            }
            continue;
        };
        if !(id.is_string() || id.is_i64() || id.is_u64())
            || pending.as_ref().is_some_and(|(active, _)| active == id)
        {
            return Err(invalid());
        }
        let mut msg = json!({"jsonrpc":"2.0","id":id});
        match method {
            "initialize" if !initialized => {
                initialized = true;
                let version = req["params"]["protocolVersion"]
                    .as_str()
                    .filter(|v| {
                        ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"].contains(v)
                    })
                    .unwrap_or("2025-06-18");
                msg["result"] = json!({"protocolVersion":version,"capabilities":{"tools":{}},
                            "serverInfo":{"name":"devkey-ui-review","version":env!("CARGO_PKG_VERSION")}});
            }
            "ping" => msg["result"] = json!({}),
            "tools/list" if ready => msg["result"] = tools(pair, modes),
            "tools/call" if ready && selected.is_some() => {
                let mode = selected.unwrap();
                msg["result"] = match connect.take() {
                    None if modes.len() > 1 => {
                        failure("The shared check was already used. Keep automation paused.")
                    }
                    None => failure(match mode {
                        Review::Wait => "This wait was already used. Keep automation paused.",
                        Review::Cycle | Review::Return => {
                            "This observation was already used. Keep automation paused."
                        }
                        Review::Recheck => "This recheck was already used. Keep automation paused.",
                    }),
                    Some(open) => match open(pair) {
                        Ok((local, other)) if other.is_some() == pair => {
                            pending = Some((id.clone(), Box::pin(review(local, other, mode))));
                            continue;
                        }
                        _ => {
                            failure("Cannot start the selected observers. Keep automation paused.")
                        }
                    },
                };
            }
            "tools/call" => {
                msg["result"] =
                    failure("Invalid tool, scope or initialization. Keep automation paused.")
            }
            _ => msg["error"] = json!({"code":-32601,"message":"Method not found"}),
        }
        send(&mut output, msg).await?;
    }
}

#[tokio::test]
#[ignore = "needs two synthetic observers from check-ui-review.py"]
async fn pair_review_uses_both_original_pipes_or_stops() {
    use std::path::PathBuf;
    use tokio::io::duplex;
    let root = PathBuf::from(env::var_os("DEVKEY_UI_FIXTURE").unwrap());
    for (mode, a, b, expected) in [
        (
            Review::Wait,
            "delayed-lock",
            "early-relock",
            "reviewRequired",
        ),
        (Review::Wait, "late", "stable", "reviewRequired"),
        (Review::Wait, "late", "relock", "reviewRequired"),
        (Review::Wait, "relock", "late", "reviewRequired"),
        (Review::Wait, "stable", "gap", "observerFailed"),
        (Review::Wait, "stable", "bad", "observerFailed"),
        (Review::Wait, "clear", "clear", "noInitialLock"),
        (Review::Wait, "stable", "slow", "noInitialLock"),
        (Review::Wait, "slow", "stable", "noInitialLock"),
        (Review::Return, "slow", "stable", "reviewRequired"),
        (Review::Return, "fresh", "relock", "lockObserved"),
        (Review::Return, "stable", "lost", "observerFailed"),
        (Review::Recheck, "fresh", "fresh", "reviewRequired"),
        (Review::Recheck, "fresh", "stable", "lockObserved"),
        (Review::Recheck, "fresh", "late", "lockObserved"),
        (Review::Recheck, "fresh", "lost", "observerFailed"),
    ] {
        let (client, server) = duplex(LIMIT);
        let (reader, mut writer) = tokio::io::split(client);
        let mut lines = BufReader::new(reader).lines();
        let (read, write) = tokio::io::split(server);
        let helper = |case: &str| Observer::local(&root.join(case).join("devkey-lock-check"));
        let modes: &[Review] = if mode == Review::Return {
            &[Review::Return]
        } else {
            &[Review::Wait, Review::Recheck]
        };
        let server = serve(true, modes, BufReader::new(read), write, |pair| {
            assert!(pair);
            Ok((helper(a)?, Some(helper(b)?)))
        });
        let client = async {
            for msg in [
                json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
                    "params":{"name":mode.name(),"arguments":{"scope":"pair"}}}),
            ] {
                send(&mut writer, msg).await.unwrap();
            }
            lines.next_line().await.unwrap().unwrap();
            let line = lines.next_line().await.unwrap().unwrap();
            assert!(!line.contains("PRIVATE"));
            let reply: Value = serde_json::from_str(&line).unwrap();
            let result = &reply["result"];
            let data = &result["structuredContent"];
            assert_eq!(data["scope"], "pair");
            assert_eq!(data["event"], expected);
            assert_eq!(data["resumeAllowed"], false);
            assert_eq!(data["uiTested"], false);
            assert_eq!(result["isError"], expected != "reviewRequired");
            if mode == Review::Return {
                assert_eq!(data["check"], "continuousReturn");
                assert_eq!(
                    data["phase"],
                    if b == "lost" {
                        "waiting"
                    } else {
                        "verifyClear"
                    }
                );
                match b {
                    "stable" => {
                        assert_eq!(
                            data["initial"],
                            json!({"local":"noLockSignal","second":"previouslyLocked"})
                        );
                        // The slow fixture has a clear initial read but
                        // a short lock in its very next sampled interval.
                        assert_eq!(
                            data["waiting"]["lockObserved"],
                            json!({"local":true,"second":true})
                        );
                    }
                    "relock" | "lost" => {
                        assert_eq!(data["side"], "second");
                        assert_eq!(
                            data["reason"],
                            if b == "lost" {
                                "coverageLost"
                            } else {
                                "previouslyLocked"
                            }
                        );
                    }
                    _ => unreachable!(),
                }
            } else if mode == Review::Recheck {
                assert_eq!(data["check"], "afterReturn");
                assert!(data.get("initial").is_none());
                if b != "fresh" {
                    assert_eq!(data["side"], "second");
                    assert_eq!(
                        data["reason"],
                        match b {
                            "stable" => "locked",
                            "late" => "previouslyLocked",
                            "lost" => "coverageLost",
                            _ => unreachable!(),
                        }
                    );
                }
            } else {
                match expected {
                    "reviewRequired" => {
                        assert_eq!(
                            data["initial"],
                            if b == "early-relock" {
                                json!({"local":"locked","second":"previouslyLocked"})
                            } else if a == "relock" {
                                json!({"local":"locked","second":"noLockSignal"})
                            } else {
                                json!({"local":"noLockSignal","second":"locked"})
                            }
                        );
                        assert_eq!(data["lockObserved"], json!({"local":true,"second":true}));
                        assert_eq!(
                            data["relockObserved"],
                            json!({"local":a=="relock","second":matches!(b,"relock"|"early-relock")})
                        );
                    }
                    "observerFailed" => {
                        assert_eq!(data["side"], "second");
                        assert_eq!(
                            data["reason"],
                            if b == "gap" {
                                "coverageLost"
                            } else {
                                "invalidReply"
                            }
                        );
                    }
                    "noInitialLock" if a == "slow" || b == "slow" => {
                        assert_eq!(
                            data["initial"],
                            if a == "slow" {
                                json!({"local":"noLockSignal","second":"previouslyLocked"})
                            } else {
                                json!({"local":"previouslyLocked","second":"noLockSignal"})
                            }
                        );
                        assert!(data.get("lockObserved").is_none());
                        assert!(data.get("relockObserved").is_none());
                    }
                    _ => {
                        for name in ["initial", "lockObserved", "relockObserved"] {
                            assert!(data.get(name).is_none());
                        }
                    }
                }
            }
            writer.shutdown().await.unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(server, client)
        })
        .await
        .unwrap();
        result.unwrap();
    }
}
