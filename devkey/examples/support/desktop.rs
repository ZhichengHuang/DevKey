//! Opt-in local stdio observer. No connection to an approval service or remote host.
use super::{
    SigningProbe,
    keychain::State,
    locked,
    pause::{self, Sample, Tracker},
    signing_wait::{self, SigningWait},
    signing_watch::{self, Purpose, Source},
};
use serde_json::{Value, json};
use std::{io, time::Duration};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::Instant,
};

#[path = "interval.rs"]
mod interval;

const LIMIT: usize = 16384;
const CHECK: &str = "请先在同一连接调用 get_desktop_status，确认当前会话明确锁屏。";
const CHANGED: &str = "无法确认原桌面，请保持暂停，人工核对后重新连接。";

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) enum Mode {
    #[default]
    Standard,
    Signing,
    SigningWatch,
    SigningReview,
    DefaultWatch,
    DefaultReview,
    DefaultCycle,
    SigningCycle,
    Policy,
    Screen,
    Watch,
}

impl Mode {
    fn screen(self) -> bool {
        matches!(self, Self::Screen | Self::Watch)
    }

    fn file_observer(self) -> Option<(&'static str, Purpose, Source)> {
        match self {
            Self::DefaultCycle => Some((
                "observe_default_lock_cycle",
                Purpose::Cycle,
                Source::DefaultFile,
            )),
            Self::SigningCycle => Some((
                "observe_signing_lock_cycle",
                Purpose::Cycle,
                Source::Selected,
            )),
            Self::DefaultWatch => Some((
                "watch_default_keychain",
                Purpose::FirstLock,
                Source::DefaultFile,
            )),
            Self::DefaultReview => Some((
                "wait_for_default_review",
                Purpose::Review,
                Source::DefaultFile,
            )),
            Self::SigningWatch => Some((
                "watch_signing_keychain",
                Purpose::FirstLock,
                Source::Selected,
            )),
            Self::SigningReview => {
                Some(("wait_for_signing_review", Purpose::Review, Source::Selected))
            }
            _ => None,
        }
    }

    fn status(self) -> &'static str {
        if self.screen() {
            "get_screen_status"
        } else {
            "get_desktop_status"
        }
    }
}

fn tools(mode: Mode) -> Value {
    if let Some((name, purpose, source)) = mode.file_observer() {
        let description = match (source, purpose) {
            (Source::DefaultFile, Purpose::Cycle) => {
                "Start before locking. Observe one screen lock and return on the same console and original unlocked default file keychain. The file may not hold the signing identity. Only reviewRequired invites manual review. Never unlock, sign or resume."
            }
            (Source::Selected, Purpose::Cycle) => {
                "Start before locking. Observe one screen lock and return on the same console and original unlocked signing file keychain. Only reviewRequired invites manual review. Never unlock, sign or resume."
            }
            (Source::DefaultFile, Purpose::Review) => {
                "Wait once for two stable seconds on the original console and default file keychain. Only reviewRequired invites manual inspection. The default file may not contain the signing identity. Never unlock, sign, retry or resume."
            }
            (Source::DefaultFile, Purpose::FirstLock) => {
                "Observe the original default file keychain and screen lock signal once. A screen lock need not lock the file. lastSample is historical. The default file may not contain the signing identity. Never unlock, sign, retry or resume."
            }
            (Source::Selected, Purpose::Review) => {
                "Wait once for two seconds of joint observations on the same local console and selected signing file. Only reviewRequired invites manual inspection. No lock signal cannot prove desktop access. Never unlock, sign, retry or resume automatically. Verify the original session, identity, artifact and prior result with the owner."
            }
            (Source::Selected, Purpose::FirstLock) => {
                "Observe one selected signing file and local screen lock signal once per connection. A screen lock does not imply keychain lock. lastSample is historical. No UI access, unlock, signing, or automatic resume. A timeout or missing signal proves nothing about readiness."
            }
        };
        let mut properties = json!({"seconds":{"type":"integer","minimum":10,"maximum":300}});
        if purpose != Purpose::FirstLock {
            properties["recheck"] = json!({"type":"boolean","description":"With seconds >= 20, add 15 seconds of continuous sampling after two stable seconds within the same deadline. Stops on relock or uncertainty. Does not detect remote disconnect."});
        }
        return json!({"tools":[{
            "name":name,
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false},
            "description":description,
            "inputSchema":{"type":"object","properties":properties,"required":["seconds"],"additionalProperties":false}
        }]});
    }
    if mode == Mode::Policy {
        return json!({"tools":[{
            "name":"get_signing_keychain_policy",
            "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false},
            "description":"Read sleep and timeout lock settings of one operator-selected file keychain. No path input. Sleep is distinct from screen lock. Null settings are unknown unless idleLockEnabled is false. This does not test signing, unlock, change settings or permit resuming.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}
        }]});
    }
    let description = if mode == Mode::Watch {
        "Read this Mac's lock signal. A stable check starts up to five minutes of local sampling. interval describes the previous interval. Pause input and capture on lockObserved, a coverage gap or unknown status. Never automatically resume."
    } else if mode == Mode::Screen {
        "Read only this Mac's console lock signal. No signal does not prove that the original desktop is usable. Pause input and screen capture before the owner authenticates."
    } else {
        "Read this Mac's screen lock signal and default file keychain flags only. No signal does not prove the UI or signing key is usable. Pause automation before the owner authenticates."
    };
    let annotations = json!({"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false});
    let mut items = vec![
        json!({"name":mode.status(),"annotations":annotations,
         "description":description,
         "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}),
        json!({"name":"wait_for_lock_clear","annotations":annotations,
         "description":format!("After {} reports locked, wait for the owner to unlock the same local session. Never unlocks or resumes a task. Keep input and capture paused until the owner confirms the desktop and you verify the original window and last action.", mode.status()),
         "inputSchema":{"type":"object","properties":{"seconds":{"type":"integer","minimum":10,"maximum":300}},"required":["seconds"],"additionalProperties":false}}),
    ];
    if mode == Mode::Watch {
        items.push(json!({"name":"wait_for_screen_interruption","annotations":annotations,
            "description":"After get_screen_status reports noLockSignal, wait once on this connection for a sampled lock or loss of coverage. Timeout and expiry do not prove continuity. Stop input and capture on interruption, then recheck both Macs. This tool cannot pause or resume other processes.",
            "inputSchema":{"type":"object","properties":{"seconds":{"type":"integer","minimum":10,"maximum":300}},"required":["seconds"],"additionalProperties":false}}));
    }
    if mode == Mode::Signing {
        items.push(json!({"name":"get_signing_keychain_status","annotations":annotations,
            "description":"Check the one local signing keychain configured by the operator at startup. No path input. Only unlocked passes this metadata check. It does not prove a signing identity or private key is usable, and grants no authority to sign.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}}));
        items.push(json!({"name":"wait_for_signing_keychain","annotations":annotations,
            "description":"After get_signing_keychain_status reports locked on this connection, wait once for stable unlocked metadata on that same configured file. The owner authenticates separately. Never signs, unlocks, or resumes. Recheck the intended artifact, identity and previous result before continuing.",
            "inputSchema":{"type":"object","properties":{"seconds":{"type":"integer","minimum":10,"maximum":300}},"required":["seconds"],"additionalProperties":false}}));
    }
    json!({"tools":items})
}

fn success(v: Value) -> Value {
    json!({"content":[{"type":"text","text":v.to_string()}],"structuredContent":v,"isError":false})
}
fn failure(reason: &'static str) -> Value {
    json!({"content":[{"type":"text","text":reason}],"isError":true})
}

enum Condition {
    Desktop { session: u32, tracker: Tracker },
    Signing(SigningWait),
    SigningWatch(signing_watch::Watch),
    Interruption { session: u32, deadline: Duration },
}
struct Wait {
    id: Value,
    condition: Condition,
    next: Instant,
}
impl Wait {
    fn sample(
        &mut self,
        read: &mut impl FnMut() -> Sample,
        signing: &mut Option<SigningProbe>,
        interval: &mut interval::Interval,
    ) -> Option<Value> {
        let (result, report): (_, fn() -> Value) = match &mut self.condition {
            Condition::Desktop { session, tracker } => (
                tracker.poll(
                    || devkey::continuous_time().ok(),
                    || interval.read(read).filter(|s| s.0 == *session),
                ),
                || json!({"screen":"lockSignalCleared","uiTested":false,"resumeAllowed":false}),
            ),
            Condition::Interruption { session, deadline } => {
                let event = interval.interruption(
                    *deadline,
                    || devkey::continuous_time().ok(),
                    || read().filter(|s| s.0 == *session),
                );
                self.next = Instant::now() + pause::POLL;
                return event.map(success);
            }
            Condition::SigningWatch(watch) => {
                let Some(probe) = signing.as_mut() else {
                    return Some(failure("无法核实独立签名钥匙串。"));
                };
                return match watch.poll(read, probe) {
                    signing_watch::Step::Continue(delay, _) => {
                        self.next = Instant::now() + delay;
                        None
                    }
                    signing_watch::Step::End(code, report) => {
                        let mut result = success(report);
                        if code != 0 && watch.is_review() {
                            result["isError"] = json!(true);
                        }
                        Some(result)
                    }
                };
            }
            Condition::Signing(wait) => (
                match signing.as_mut() {
                    Some(probe) => wait.poll(probe),
                    None => Err("无法核实独立签名钥匙串。"),
                },
                signing_wait::report,
            ),
        };
        match result {
            Ok(Some(delay)) => {
                self.next = Instant::now() + delay;
                None
            }
            Ok(None) => Some(success(report())),
            Err(note) => Some(failure(note)),
        }
    }
}

fn limit(params: &Value) -> Option<u64> {
    let seconds = params["arguments"]["seconds"].as_u64()?;
    ((10..=300).contains(&seconds) && params["arguments"] == json!({"seconds":seconds}))
        .then_some(seconds)
}

fn file_limit(params: &Value, purpose: Purpose) -> Option<(u64, bool)> {
    if let Some(seconds) = limit(params) {
        return Some((seconds, false));
    }
    let args = &params["arguments"];
    let seconds = args["seconds"].as_u64()?;
    let recheck = args["recheck"].as_bool()?;
    let min = if recheck { 20 } else { 10 };
    (purpose != Purpose::FirstLock
        && (min..=300).contains(&seconds)
        && args == &json!({"seconds":seconds,"recheck":recheck}))
        .then_some((seconds, recheck))
}

// A locked snapshot is usable for one wait only. Keep the first stable
// session ID private and reject switches, even between separate tool calls.
#[derive(Default)]
struct Observer {
    mode: Mode,
    signing: Option<SigningProbe>,
    session: Option<u32>,
    locked: bool,
    signing_locked: bool,
    watch_used: bool,
    waiting: Option<Wait>,
    interval: interval::Interval,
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
        if let Some((name, purpose, source)) = self.mode.file_observer() {
            let Some((seconds, recheck)) = file_limit(params, purpose) else {
                return invalid;
            };
            if params["name"] != name || self.signing.is_none() {
                return invalid;
            }
            if std::mem::replace(&mut self.watch_used, true) {
                return Some(failure("本次观察已使用，请重新连接。"));
            }
            let Some(watch) = signing_watch::Watch::start(seconds, purpose, source, recheck) else {
                return Some(failure("无法核对观察时间。"));
            };
            return self.begin(id, Condition::SigningWatch(watch), read);
        }
        // Policy mode has no console, default keychain, or wait tools.
        if self.mode == Mode::Policy {
            return match self.signing.as_mut() {
                Some(probe)
                    if params["name"] == "get_signing_keychain_policy"
                        && args.is_none_or(|v| v == &json!({})) =>
                {
                    Some(success(probe.policy()))
                }
                _ => invalid,
            };
        }
        match params["name"].as_str() {
            Some("get_signing_keychain_status")
                if self.mode == Mode::Signing && args.is_none_or(|v| v == &json!({})) =>
            {
                match self.signing.as_mut() {
                    Some(probe) => {
                        let state = probe.read();
                        self.signing_locked = state == State::Locked;
                        Some(success(state.report()))
                    }
                    None => invalid,
                }
            }
            Some(name) if name == self.mode.status() && args.is_none_or(|v| v == &json!({})) => {
                self.locked = false;
                let before = self.interval.read(read);
                // Screen observers never touch Security.framework, including
                // when the caller inherited a signing keychain selection.
                let chain = if self.mode.screen() { None } else { keychain() };
                let after = self.interval.read(read);
                let stable = before.filter(|_| before == after);
                if let Some((session, locked)) = stable {
                    if *self.session.get_or_insert(session) != session {
                        return Some(failure(CHANGED));
                    }
                    self.locked = locked;
                }
                Some(success(if self.mode.screen() {
                    let mut snapshot = pause::screen_snapshot(before, after);
                    if self.mode == Mode::Watch {
                        self.interval.report(&mut snapshot, stable);
                    }
                    snapshot
                } else {
                    pause::snapshot(before, chain, after)
                }))
            }
            Some("wait_for_signing_keychain") if self.mode == Mode::Signing => {
                let Some(seconds) = limit(params) else {
                    return invalid;
                };
                if !std::mem::take(&mut self.signing_locked) {
                    return Some(failure(
                        "请先在同一连接调用 get_signing_keychain_status，确认独立钥匙串已锁定。",
                    ));
                }
                let tracker = match SigningWait::start(seconds) {
                    Ok(t) => t,
                    Err(e) => return Some(failure(e)),
                };
                self.begin(id, Condition::Signing(tracker), read)
            }
            Some("wait_for_screen_interruption") if self.mode == Mode::Watch => {
                let Some(seconds) = limit(params) else {
                    return invalid;
                };
                let Some(session) = self.session.filter(|_| self.interval.take_wait()) else {
                    return Some(failure(
                        "请先在同一连接调用 get_screen_status，确认读数为 noLockSignal。",
                    ));
                };
                let Some(deadline) = devkey::continuous_time()
                    .ok()
                    .and_then(|t| t.checked_add(Duration::from_secs(seconds)))
                else {
                    return Some(failure("无法核对等待时间，请保持暂停。"));
                };
                self.begin(id, Condition::Interruption { session, deadline }, read)
            }
            Some("wait_for_lock_clear") => {
                let Some(seconds) = limit(params) else {
                    return invalid;
                };
                if self.mode == Mode::Watch && self.locked && !self.interval.tick(read) {
                    self.locked = false;
                }
                let Some(session) = self.session.filter(|_| std::mem::take(&mut self.locked))
                else {
                    return Some(failure(if self.mode.screen() {
                        "请先在同一连接调用 get_screen_status，确认当前会话明确锁屏。"
                    } else {
                        CHECK
                    }));
                };
                let tracker = match Tracker::new(
                    Duration::from_secs(seconds),
                    devkey::continuous_time().ok(),
                ) {
                    Ok(t) => t,
                    Err(e) => return Some(failure(e)),
                };
                self.begin(id, Condition::Desktop { session, tracker }, read)
            }
            _ => invalid,
        }
    }

    fn begin(
        &mut self,
        id: &Value,
        condition: Condition,
        read: &mut impl FnMut() -> Sample,
    ) -> Option<Value> {
        let mut wait = Wait {
            id: id.clone(),
            condition,
            next: Instant::now(),
        };
        // A change in one resource says nothing about the other. Require
        // a fresh snapshot before any subsequent wait, including on cancel.
        self.locked = false;
        self.signing_locked = false;
        if let Some(done) = wait.sample(read, &mut self.signing, &mut self.interval) {
            return Some(done);
        }
        self.waiting = Some(wait);
        None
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
    mode: Mode,
    mut read: impl FnMut() -> Sample,
    mut keychain: impl FnMut() -> Option<bool>,
) -> io::Result<()> {
    let mut observer = Observer {
        mode,
        signing: match (operator.is_ok(), mode.file_observer()) {
            (true, Some((_, _, source))) => Some(source.pin()),
            (true, None) if matches!(mode, Mode::Signing | Mode::Policy) => {
                Some(SigningProbe::configured())
            }
            _ => None,
        },
        ..Observer::default()
    };
    // Screen-only connections may originate from another test host. Bind
    // the first observed console, including reads made while waiting. After
    // an observed loss or switch never adopt a new session on this pipe.
    let mut original = None;
    let mut lost = false;
    let mut read = || {
        if !mode.screen() {
            return read();
        }
        if lost {
            return None;
        }
        let sample = read();
        match sample {
            Some((id, _)) if *original.get_or_insert(id) == id => sample,
            _ => {
                lost = original.is_some();
                None
            }
        }
    };
    let mut initialized = false;
    let mut buf = Vec::new();
    loop {
        let mut source = (&mut input).take((LIMIT - buf.len()) as u64);
        let next = observer
            .waiting
            .as_ref()
            .map(|w| w.next)
            .or_else(|| observer.interval.next());
        tokio::select! {
            n = source.read_until(b'\n', &mut buf) => {
                if n? == 0 {return Ok(())}
                if buf.last() != Some(&b'\n') { return Err(io::ErrorKind::InvalidData.into()); }
            }
            _ = async { if let Some(t) = next {tokio::time::sleep_until(t).await} }, if next.is_some() => {
                if let Some(wait) = observer.waiting.as_mut() {
                    let result = wait.sample(&mut read, &mut observer.signing, &mut observer.interval);
                    if let Some(result) = result {
                        send(&mut out,json!({"jsonrpc":"2.0","id":wait.id,"result":result})).await?;
                        observer.waiting = None;
                    }
                } else if !observer.interval.tick(&mut read) {
                    observer.locked = false;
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
            Some("tools/list") if initialized => tools(mode),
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

pub(super) fn watch_screen(seconds: u64) -> Result<u8, &'static str> {
    let uid = pause::operator()?;
    interval::watch(
        Duration::from_secs(seconds),
        || devkey::continuous_time().ok(),
        || locked::current(uid),
        std::thread::sleep,
        std::io::stdout().lock(),
    )
    .map_err(|_| "锁屏观察输出中断，请暂停测试。")
}

pub(super) fn run(mode: Mode) -> Result<(), &'static str> {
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
            mode,
            || locked::current(operator.ok()?),
            pause::default_keychain,
        ))
        .map_err(|_| "只读观察连接已中断。")
}

#[cfg(test)]
#[path = "desktop_tests.rs"]
mod tests;
