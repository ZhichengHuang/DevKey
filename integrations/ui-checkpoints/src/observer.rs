use super::{POLL, Purpose, Side, Signal, Stop, recovery::Tick};
use Reason::*;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{io, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::Notify,
    time::{sleep, timeout},
};

const PROTOCOL: &str = "2025-06-18";
const MAX_LINE: u64 = 4096;
const STATUS_LIMIT: Duration = Duration::from_secs(2);

pub(super) struct Reading {
    started: Tick,
    received: Tick,
    signal: Signal,
}

fn in_time(start: &Tick, limit: Duration) -> Result<(), Reason> {
    if Tick::now().age(start).is_ok_and(|age| age < limit) {
        Ok(())
    } else {
        Err(Timeout)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Locked,
    PreviouslyLocked,
    Unknown,
    CoverageLost,
    Unavailable,
    Disconnected,
    InvalidReply,
    Timeout,
}

/// One dedicated, trusted devkey-lock-check mcp --screen-watch connection.
/// Treat transport and executable authentication as operator responsibilities.
pub struct Observer {
    reader: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
    writer: Box<dyn AsyncWrite + Send + Unpin>,
    child: Option<Child>,
    // Each side has its own reply age even after the joined sample.
    confirmed: Option<(Tick, Tick)>,
    pub(super) history: super::LockHistory,
    // Follow and step review subscribe. Send once per side,
    // without blocking the read or cancelling an in-flight peer request.
    pub(super) first_lock: Option<(Side, tokio::sync::mpsc::Sender<Stop>)>,
    id: u64,
}

impl Drop for Observer {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.start_kill();
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply<T> {
    jsonrpc: String,
    id: u64,
    result: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Output {
    is_error: bool,
    content: [Text; 1],
    structured_content: Option<Snapshot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    r#type: String,
    text: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Snapshot {
    screen: String,
    interval: String,
    lock_observed: bool,
    ui_tested: bool,
    resume_allowed: bool,
}

impl Signal {
    pub(super) fn lock_reason(self) -> Option<Reason> {
        match self {
            Self::Locked => Some(Locked),
            Self::PreviouslyLocked => Some(PreviouslyLocked),
            Self::NoLockSignal => None,
        }
    }
}

impl Output {
    fn verify(self, initial: bool, purpose: Purpose) -> Result<Signal, Reason> {
        if self.is_error {
            return Err(Unavailable);
        }
        let snap = self.structured_content.ok_or(InvalidReply)?;
        let [text] = self.content;
        if text.r#type != "text"
            || snap.ui_tested
            || snap.resume_allowed
            || serde_json::from_str::<Snapshot>(&text.text).map_err(|_| InvalidReply)? != snap
        {
            return Err(InvalidReply);
        }
        let signal = match snap.screen.as_str() {
            "locked" => Signal::Locked,
            "unknown" => return Err(Unknown),
            "noLockSignal" if snap.lock_observed => Signal::PreviouslyLocked,
            "noLockSignal" => Signal::NoLockSignal,
            _ => return Err(InvalidReply),
        };
        // Preserve the step API's conservative stop on any suspected lock.
        // The monitor reports a lock only for a valid observation interval.
        let lock = signal.lock_reason();
        if purpose == Purpose::Step
            && let Some(reason) = lock
        {
            return Err(reason);
        }
        let expected = if initial { "firstCheck" } else { "sampled" };
        if snap.interval != expected {
            return Err(CoverageLost);
        }
        if initial && snap.lock_observed {
            return Err(InvalidReply);
        }
        if purpose == Purpose::Monitor
            && let Some(reason) = lock
        {
            return Err(reason);
        }
        Ok(signal)
    }
}

impl Observer {
    /// Spawn the previously verified local helper, without a shell or inherited
    /// secrets. Requires the absolute path selected by the operator.
    pub fn local(helper: &Path) -> io::Result<Self> {
        if !helper.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let process = Command::new(helper)
            .args(["mcp", "--screen-watch"])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        Self::from_child(process)
    }

    /// Take ownership of a fresh dedicated observer child with piped stdio.
    /// This is for an already configured transport to the other test Mac.
    /// On failure or drop, terminate that child, never the UI test target.
    pub fn from_child(mut process: Child) -> io::Result<Self> {
        let (Some(input), Some(output)) = (process.stdin.take(), process.stdout.take()) else {
            let _ = process.start_kill();
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let mut obs = Self::streams(output, input);
        obs.child = Some(process);
        Ok(obs)
    }

    fn streams(
        reader: impl AsyncRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
    ) -> Self {
        Self {
            reader: BufReader::new(Box::new(reader)),
            writer: Box::new(writer),
            child: None,
            confirmed: None,
            history: super::LockHistory::default(),
            first_lock: None,
            id: 0,
        }
    }

    async fn send(&mut self, msg: Value) -> Result<(), Reason> {
        self.writer
            .write_all(format!("{msg}\n").as_bytes())
            .await
            .map_err(|_| Disconnected)?;
        self.writer.flush().await.map_err(|_| Disconnected)
    }

    async fn request<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<T, Reason> {
        self.id = self.id.checked_add(1).ok_or(InvalidReply)?;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))
            .await?;
        let mut line = Vec::new();
        (&mut self.reader)
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| Disconnected)?;
        if line.is_empty() {
            return Err(Disconnected);
        }
        if line.last() != Some(&b'\n') {
            return Err(InvalidReply);
        }
        let reply: Reply<T> = serde_json::from_slice(&line).map_err(|_| InvalidReply)?;
        if reply.jsonrpc != "2.0" || reply.id != self.id || !self.reader.buffer().is_empty() {
            return Err(InvalidReply);
        }
        self.check_alive()?;
        Ok(reply.result)
    }

    pub(super) fn check_alive(&mut self) -> Result<(), Reason> {
        if let Some(child) = &mut self.child
            && child.try_wait().map_err(|_| Disconnected)?.is_some()
        {
            return Err(Disconnected);
        }
        Ok(())
    }

    async fn initialize(&mut self) -> Result<(), Reason> {
        let params = json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": {"name":"devkey-ui-checkpoints","version":env!("CARGO_PKG_VERSION")}
        });
        let init: Value = self.request("initialize", params).await?;
        if init["protocolVersion"] != PROTOCOL
            || init["serverInfo"]["name"] != "devkey-desktop"
            || init["capabilities"]["tools"] != json!({})
        {
            return Err(InvalidReply);
        }
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}}))
            .await?;
        Ok(())
    }

    // A valid response can expire while the other peer is finishing a read.
    pub(super) fn confirm(&mut self, reading: Reading) -> Result<Signal, Reason> {
        self.check_alive()?;
        in_time(&reading.started, STATUS_LIMIT)?;
        // If a refresh was in flight at the join, the peer may have been
        // idle while it finished. Never use a reply due for another poll.
        in_time(&reading.received, POLL)?;
        self.confirmed = Some((reading.started, reading.received));
        Ok(reading.signal)
    }

    // A callback may have stalled since confirm(). Do not reset either
    // deadline to the time at which the slower peer completed.
    pub(super) fn confirm_review(&mut self) -> Result<(), Reason> {
        self.check_alive()?;
        let (started, received) = self.confirmed.as_ref().ok_or(CoverageLost)?;
        in_time(started, STATUS_LIMIT)?;
        in_time(received, POLL)
    }

    async fn status(&mut self, initial: bool, purpose: Purpose) -> Result<Reading, Reason> {
        let started = Tick::now();
        let signal = Self::bounded(STATUS_LIMIT, async {
            self.request::<Output>(
                "tools/call",
                json!({"name":"get_screen_status","arguments":{}}),
            )
            .await?
            .verify(initial, purpose)
        })
        .await?;
        // Record the verified interval before check() folds fast refreshes
        // into a single signal while waiting for the slower peer.
        if purpose == Purpose::Wait {
            self.history.observe(signal);
        }
        if let Some(reason) = signal.lock_reason()
            && let Some((side, sender)) = self.first_lock.take()
        {
            // A full channel already contains the first lock of this run.
            let _ = sender.try_send(Stop { side, reason });
        }
        Ok(Reading {
            started,
            received: Tick::now(),
            signal,
        })
    }

    pub(super) async fn check(
        &mut self,
        initial: bool,
        purpose: Purpose,
        ready: Option<(&Notify, &Notify)>,
    ) -> Result<Reading, Reason> {
        // Never restart the round's budget when refreshing a fast reply.
        let limit = if initial {
            Duration::from_secs(12)
        } else {
            STATUS_LIMIT
        };
        Self::bounded(limit, async {
            if initial {
                self.initialize().await?;
            }
            let mut reading = self.status(initial, purpose).await?;
            if let Some((mine, peer)) = ready {
                mine.notify_one();
                loop {
                    // Only race the idle delay. An in-flight MCP exchange
                    // must complete so its reply cannot reach the next step.
                    tokio::select! {
                        biased;
                        _ = peer.notified() => break,
                        _ = sleep(POLL) => {}
                    }
                    let previous = reading.signal;
                    reading = self.status(false, purpose).await?;
                    // A wait can consume several readings before the peer
                    // answers. Carry any lock across the entire interval.
                    if previous != Signal::NoLockSignal && reading.signal == Signal::NoLockSignal {
                        reading.signal = Signal::PreviouslyLocked;
                    }
                }
            }
            Ok(reading)
        })
        .await
    }

    async fn bounded<T>(
        limit: Duration,
        read: impl Future<Output = Result<T, Reason>>,
    ) -> Result<T, Reason> {
        let start = Tick::now();
        let result = timeout(limit, read).await.map_err(|_| Timeout)?;
        // A suspended runtime may deliver a queued response before the timer.
        in_time(&start, limit)?;
        result
    }
}

#[cfg(test)]
pub(super) fn pipe() -> (Observer, tokio::io::DuplexStream) {
    let (a, b) = tokio::io::duplex(8192);
    let (r, w) = tokio::io::split(a);
    (Observer::streams(r, w), b)
}

#[cfg(test)]
pub(super) fn confirmed_pipe() -> Observer {
    let mut observer = pipe().0;
    let now = Tick::now();
    observer
        .confirm(Reading {
            started: now,
            received: now,
            signal: Signal::NoLockSignal,
        })
        .unwrap();
    observer
}

#[cfg(test)]
pub(super) async fn exited_pipe() -> Observer {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    assert!(child.wait().await.unwrap().success());
    let mut observer = confirmed_pipe();
    observer.child = Some(child);
    observer
}
