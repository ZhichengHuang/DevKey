//! Opt-in local stdio observer. No connection to an approval service or remote host.
use super::{
    SigningProbe, locked,
    pause::{self, Sample, Tracker},
};
use serde_json::{Value, json};
use std::{io, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::Instant,
};

const LIMIT: usize = 16384;
const CHECK: &str = "请先在同一连接调用 get_desktop_status，确认当前会话明确锁屏。";
const CHANGED: &str = "无法确认原桌面，请保持暂停，人工核对后重新连接。";

fn tools(signing: bool) -> Value {
    let annotations = json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false});
    let mut items = vec![
        json!({"name":"get_desktop_status","annotations":annotations,
         "description":"Read this Mac's screen lock signal and default file keychain flags only. No signal does not prove the UI or signing key is usable. Pause automation before the owner authenticates.",
         "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"wait_for_lock_clear","annotations":annotations,
         "description":"After get_desktop_status reports locked, wait for the owner to unlock the same local session. Never unlocks or resumes a task. Keep input and capture paused until the owner confirms the desktop and you verify the original window and last action.",
         "inputSchema":{"type":"object","properties":{"seconds":{"type":"integer","minimum":10,"maximum":300}},"required":["seconds"],"additionalProperties":false}}),
    ];
    if signing {
        items.push(json!({"name":"get_signing_keychain_status","annotations":annotations,
            "description":"Check the one local signing keychain configured by the operator at startup. No path input. Only unlocked passes this metadata check. It does not prove a signing identity or private key is usable, and grants no authority to sign.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}));
    }
    json!({"tools":items})
}

fn success(v: Value) -> Value {
    json!({"content":[{"type":"text","text":v.to_string()}],"structuredContent":v,"isError":false})
}
fn failure(reason: &'static str) -> Value {
    json!({"content":[{"type":"text","text":reason}],"isError":true})
}

struct Wait {
    id: Value,
    session: u32,
    tracker: Tracker,
    next: Instant,
}
impl Wait {
    fn sample(&mut self, read: &mut impl FnMut() -> Sample) -> Option<Value> {
        match self.tracker.poll(
            || devkey::continuous_time().ok(),
            || read().filter(|s| s.0 == self.session),
        ) {
            Ok(Some(delay)) => {
                self.next = Instant::now() + delay;
                None
            }
            Ok(None) => Some(success(
                json!({"screen":"lockSignalCleared","uiTested":false,"resumeAllowed":false}),
            )),
            Err(note) => Some(failure(note)),
        }
    }
}

// A locked snapshot is usable for one wait only. Keep the first stable
// session ID private and reject switches, even between separate tool calls.
#[derive(Default)]
struct Observer {
    signing: Option<SigningProbe>,
    session: Option<u32>,
    locked: bool,
    waiting: Option<Wait>,
}
impl Observer {
    fn call(
        &mut self,
        id: &Value,
        params: &Value,
        read: &mut impl FnMut() -> Sample,
        keychain: &mut impl FnMut() -> Option<bool>,
    ) -> Option<Value> {
        if self.waiting.is_some() {
            return Some(failure("已有等待正在进行。"));
        }
        let args = params.get("arguments");
        let invalid = Some(failure("工具或参数无效。"));
        match params["name"].as_str() {
            Some("get_signing_keychain_status") if args.is_none_or(|v| v == &json!({})) => {
                match self.signing.as_mut() {
                    Some(probe) => Some(success(probe.read().report())),
                    None => invalid,
                }
            }
            Some("get_desktop_status") if args.is_none_or(|v| v == &json!({})) => {
                self.locked = false;
                let before = read();
                let chain = keychain();
                let after = read();
                if let Some((session, locked)) = before.filter(|_| before == after) {
                    if *self.session.get_or_insert(session) != session {
                        return Some(failure(CHANGED));
                    }
                    self.locked = locked;
                }
                Some(success(pause::snapshot(before, chain, after)))
            }
            Some("wait_for_lock_clear") => {
                let Some(seconds @ 10..=300) = params["arguments"]["seconds"].as_u64() else {
                    return invalid;
                };
                if params["arguments"] != json!({"seconds":seconds}) {
                    return invalid;
                }
                let Some(session) = self.session.filter(|_| std::mem::take(&mut self.locked))
                else {
                    return Some(failure(CHECK));
                };
                let tracker = match Tracker::new(
                    Duration::from_secs(seconds),
                    devkey::continuous_time().ok(),
                ) {
                    Ok(t) => t,
                    Err(e) => return Some(failure(e)),
                };
                let mut wait = Wait {
                    id: id.clone(),
                    session,
                    tracker,
                    next: Instant::now(),
                };
                if let Some(done) = wait.sample(read) {
                    return Some(done);
                }
                self.waiting = Some(wait);
                None
            }
            _ => invalid,
        }
    }
}

async fn send(out: &mut (impl AsyncWrite + Unpin), value: Value) -> io::Result<()> {
    out.write_all(format!("{value}\n").as_bytes()).await?;
    out.flush().await
}

// read_until is cancellation-safe: if the timer wins, preserve the partial
// frame and count it against the same limit on the next iteration.
async fn serve(
    mut input: impl AsyncBufRead + Unpin,
    mut out: impl AsyncWrite + Unpin,
    operator: Result<u32, &'static str>,
    signing: bool,
    mut read: impl FnMut() -> Sample,
    mut keychain: impl FnMut() -> Option<bool>,
) -> io::Result<()> {
    let mut observer = Observer {
        signing: (operator.is_ok() && signing).then(SigningProbe::configured),
        ..Observer::default()
    };
    let mut initialized = false;
    let mut buf = Vec::new();
    loop {
        let mut source = (&mut input).take((LIMIT - buf.len()) as u64);
        let next = observer.waiting.as_ref().map(|w| w.next);
        tokio::select! {
            n = source.read_until(b'\n', &mut buf) => {
                if n? == 0 {return Ok(())}
                if buf.last() != Some(&b'\n') { return Err(io::ErrorKind::InvalidData.into()); }
            }
            _ = async { if let Some(t) = next {tokio::time::sleep_until(t).await} }, if next.is_some() => {
                if let Some(wait) = observer.waiting.as_mut()
                    && let Some(result) = wait.sample(&mut read) {
                    send(&mut out,json!({"jsonrpc":"2.0","id":wait.id,"result":result})).await?;
                    observer.waiting = None;
                }
                continue;
            }
        }
        let req = serde_json::from_slice::<Value>(&buf);
        buf.clear();
        let Ok(req) = req else {
            send(
                &mut out,
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            )
            .await?;
            continue;
        };
        if req["jsonrpc"] != "2.0" {
            continue;
        }
        let method = req["method"].as_str();
        let params = &req["params"];
        let Some(id) = req.get("id") else {
            if method == Some("notifications/cancelled")
                && observer
                    .waiting
                    .as_ref()
                    .is_some_and(|w| w.id == params["requestId"])
            {
                observer.waiting = None;
            }
            continue;
        };
        if !(id.is_i64() || id.is_u64() || id.is_string())
            || observer.waiting.as_ref().is_some_and(|w| &w.id == id)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let result = match method {
            Some("initialize") if !initialized => {
                initialized = true;
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|s| {
                        ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"].contains(s)
                    })
                    .unwrap_or("2025-06-18");
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"devkey-desktop","version":env!("CARGO_PKG_VERSION")}})
            }
            Some("ping") => json!({}),
            Some("tools/list") if initialized => tools(signing),
            Some("tools/call") if initialized => match operator {
                Err(note) => failure(note),
                Ok(_) => match observer.call(id, params, &mut read, &mut keychain) {
                    Some(v) => v,
                    None => continue,
                },
            },
            _ => {
                send(&mut out,json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})).await?;
                continue;
            }
        };
        send(&mut out, json!({"jsonrpc":"2.0","id":id,"result":result})).await?;
    }
}

pub(super) fn run(signing: bool) -> Result<(), &'static str> {
    let operator = pause::operator();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|_| "无法启动只读观察。")?;
    runtime
        .block_on(serve(
            BufReader::new(tokio::io::stdin()),
            tokio::io::stdout(),
            operator,
            signing,
            || locked::current(operator.ok()?),
            pause::default_keychain,
        ))
        .map_err(|_| "只读观察连接已中断。")
}

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod tests;
