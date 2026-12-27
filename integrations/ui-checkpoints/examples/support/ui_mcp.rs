//! Single-use read-only wait. Discovery and rejected calls must never start
//! either observer. The operator selects the topology outside the protocol.
use super::{Observer, WaitError, second_mac, wait_for_review};
use devkey_ui_checkpoints::{Signal, Signals};
use serde_json::{Value, json};
use std::{env, io, process::ExitCode, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const TOOL: &str = "wait_for_ui_review";
const LIMIT: usize = 16 * 1024;

fn scope(pair: bool) -> &'static str {
    if pair { "pair" } else { "local" }
}

fn tools(pair: bool) -> Value {
    let target = if pair {
        "this Mac and the operator-configured second Mac over SSH"
    } else {
        "this Mac only"
    };
    json!({"tools":[{
        "name":TOOL,
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":pair,"idempotentHint":false},
        "description":format!("After the owner requests a check and input, screenshots and recording are stopped, wait once up to 120 seconds on {target}. Requires an initial lock. relockObserved means a lock, a clear interval and another lock on that same side. Never unlocks, confirms login or permits resuming. Always have the owner verify the original desktop(s), window and last action. Do not retry automatically."),
        "inputSchema":{"type":"object","properties":{"scope":{"type":"string","enum":[scope(pair)]}},"required":["scope"],"additionalProperties":false}
    }]})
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

fn matches_call(bytes: &[u8], req: &Value, pair: bool) -> bool {
    req["params"]["arguments"].is_object()
        && serde_json::from_slice::<Call>(bytes).is_ok_and(|call| {
            call.jsonrpc == "2.0"
                && call.method == "tools/call"
                && call.id == req["id"]
                && call.params.name == TOOL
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

fn connect(pair: bool) -> io::Result<(Observer, Option<Observer>)> {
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

// Only a complete lock-free interval separates two observed locks.
// PreviouslyLocked immediately after Locked can be the same lock clearing.
#[derive(Default)]
struct History {
    locked: bool,
    cleared: bool,
    relocked: bool,
}

impl History {
    fn observe(&mut self, signal: Signal) {
        if signal == Signal::NoLockSignal {
            self.cleared |= self.locked;
        } else {
            self.locked = true;
            self.relocked |= self.cleared;
        }
    }
}

async fn review(local: Observer, second: Option<Observer>) -> Value {
    let pair = second.is_some();
    let mut first = None;
    let mut here = History::default();
    let mut peer = History::default();
    let result = wait_for_review(local, second, |signals: Signals| {
        first.get_or_insert(signals);
        here.observe(signals.local);
        if let Some(signal) = signals.second {
            peer.observe(signal);
        }
    })
    .await;
    let mut report = json!({"scope":scope(pair),"uiTested":false,"resumeAllowed":false});
    let event = match result {
        Ok(()) => "reviewRequired",
        Err(WaitError::NoInitialLock) => "noInitialLock",
        Err(WaitError::Interrupted) => "interrupted",
        Err(WaitError::Timeout) => "timeout",
        Err(WaitError::Observer(stop)) => {
            report["side"] = json!(stop.side);
            report["reason"] = json!(stop.reason);
            "observerFailed"
        }
    };
    // Only summarize complete joint observations. Never present a cached
    // clear reading as the current state, especially after a failure.
    if let Some(initial) = first {
        report["initial"] = json!(initial);
        report["lockObserved"] = json!({"local":here.locked,"second":pair.then_some(peer.locked)});
        report["relockObserved"] =
            json!({"local":here.relocked,"second":pair.then_some(peer.relocked)});
    }
    report["event"] = json!(event);
    json!({"isError":result.is_err(),"content":[{"type":"text","text":report.to_string()}],"structuredContent":report})
}

pub(super) async fn run(pair: bool) -> ExitCode {
    match serve(
        pair,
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
        let valid = method == "tools/call" && matches_call(&line, &req, pair);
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
            "tools/list" if ready => msg["result"] = tools(pair),
            "tools/call" if ready && valid => {
                msg["result"] = match connect.take() {
                    None => failure("This wait was already used. Keep automation paused."),
                    Some(open) => match open(pair) {
                        Ok((local, other)) if other.is_some() == pair => {
                            pending = Some((id.clone(), Box::pin(review(local, other))));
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
    for (a, b, expected) in [
        ("late", "stable", "reviewRequired"),
        ("late", "relock", "reviewRequired"),
        ("relock", "late", "reviewRequired"),
        ("stable", "gap", "observerFailed"),
        ("stable", "bad", "observerFailed"),
        ("clear", "clear", "noInitialLock"),
    ] {
        let (client, server) = duplex(LIMIT);
        let (reader, mut writer) = tokio::io::split(client);
        let mut lines = BufReader::new(reader).lines();
        let (read, write) = tokio::io::split(server);
        let helper = |case: &str| Observer::local(&root.join(case).join("devkey-lock-check"));
        let server = serve(true, BufReader::new(read), write, |pair| {
            assert!(pair);
            Ok((helper(a)?, Some(helper(b)?)))
        });
        let client = async {
            for msg in [
                json!({"jsonrpc":"2.0","id":1,"method":"initialize"}),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
                    "params":{"name":TOOL,"arguments":{"scope":"pair"}}}),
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
            match expected {
                "reviewRequired" => {
                    assert_eq!(
                        data["initial"],
                        if a == "relock" {
                            json!({"local":"locked","second":"noLockSignal"})
                        } else {
                            json!({"local":"noLockSignal","second":"locked"})
                        }
                    );
                    assert_eq!(data["lockObserved"], json!({"local":true,"second":true}));
                    assert_eq!(
                        data["relockObserved"],
                        json!({"local":a=="relock","second":b=="relock"})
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
                _ => {
                    for name in ["initial", "lockObserved", "relockObserved"] {
                        assert!(data.get(name).is_none());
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
