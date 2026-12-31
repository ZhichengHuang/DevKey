//! Cooperative monitoring of an already applied network test round.
//!
//! Only use with a cancellation-safe future. No process is started, no
//! permission is granted or renewed, and no settings are written here.
//! See docs/network.md for the required MCP finish and recovery checks.
use crate::{clock, continuous_time, now};
use devkey_protocol::LEASE_SECONDS;
use serde::Deserialize;
use std::{os::unix::fs::MetadataExt, path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    time::{sleep, timeout},
};

const INTERVAL: Duration = Duration::from_secs(1);
const CHECK_LIMIT: Duration = Duration::from_secs(5);
const MAX_REPLY: u64 = 1024;

/// Explicit selection only. A system check never falls back to preview.
#[derive(Clone, Copy)]
pub enum Mode<'a> {
    /// The absolute path of the ordinary user's private DevKey preview home.
    Preview(&'a Path),
    /// The root service in /Library/DevKey on macOS.
    System,
}

/// The guard never includes the pin, path or raw service reply in a stop reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Unsupported mode, operation, activation ID or time budget.
    InvalidInput,
    /// Local service, socket identity or bounded read failed.
    Unavailable,
    /// No exact positive reply for the same operation, round and lease.
    Unconfirmed,
    /// Could not establish a continuous time window across observations.
    ClockChanged,
    /// Budget exhausted or not enough time on the original lease.
    Deadline,
}

/// During and After mean that external effects are possible. Never replay a
/// partially completed action based on an error from the guard.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure<E> {
    Before(Stop),
    During(Stop),
    Action(E),
    After(Stop),
}

/// Syntax only. A matching ID still needs a fresh check with the daemon.
pub fn valid_round(operation: &str, pin: &str) -> bool {
    matches!(
        operation,
        "network.dns" | "network.socks" | "network.http" | "network.https" | "network.vpn"
    ) && pin.strip_prefix("nr1-").is_some_and(|id| {
        uuid::Uuid::parse_str(id).is_ok_and(|u| {
            u.get_version_num() == 4
                && u.get_variant() == uuid::Variant::RFC4122
                && u.to_string() == id
        })
    })
}

/// A local observation clock. Compare only samples from this process.
pub struct Sample {
    elapsed: Duration,
    wall: u64,
    suspended: Duration,
}

impl Sample {
    pub fn read() -> Result<Self, Stop> {
        Ok(Self {
            elapsed: continuous_time().map_err(|_| Stop::ClockChanged)?,
            wall: now(),
            suspended: clock::suspended().map_err(|_| Stop::ClockChanged)?,
        })
    }

    /// Reject a reversed or inconsistent clock and detected suspend gaps.
    pub fn since(&self, earlier: &Self) -> Result<Duration, Stop> {
        let span = self
            .elapsed
            .checked_sub(earlier.elapsed)
            .ok_or(Stop::ClockChanged)?;
        let wall = self
            .wall
            .checked_sub(earlier.wall)
            .ok_or(Stop::ClockChanged)?;
        if wall.abs_diff(span.as_secs()) > 1 || clock::changed(self.suspended, earlier.suspended) {
            return Err(Stop::ClockChanged);
        }
        Ok(span)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    result: Reading,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reading {
    operation: String,
    round_check: String,
    preview: bool,
    network_confirmed: bool,
    until: u64,
}

struct Round<'a> {
    operation: &'a str,
    pin: &'a str,
    preview: bool,
    request: Vec<u8>,
    until: Option<u64>,
}

impl<'a> Round<'a> {
    fn new(operation: &'a str, pin: &'a str, preview: bool) -> Result<Self, Stop> {
        if !valid_round(operation, pin) {
            return Err(Stop::InvalidInput);
        }
        let mut request = serde_json::json!({"kind":"check-network-round","operation":operation,
            "roundCheck":pin,"preview":preview})
        .to_string()
        .into_bytes();
        request.push(b'\n');
        Ok(Self {
            operation,
            pin,
            preview,
            request,
            until: None,
        })
    }

    fn verify(&mut self, bytes: &[u8], at: u64, minimum: u64) -> Result<(), Stop> {
        // Typed decoding rejects duplicate fields. Also exclude positional
        // structs, which serde would otherwise deserialize from JSON arrays.
        let shape: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|_| Stop::Unconfirmed)?;
        if !shape["result"].is_object() {
            return Err(Stop::Unconfirmed);
        }
        let Reply { result: r } = serde_json::from_slice(bytes).map_err(|_| Stop::Unconfirmed)?;
        if r.operation != self.operation
            || r.round_check != self.pin
            || r.preview != self.preview
            || !r.network_confirmed
            || self.until.is_some_and(|v| v != r.until)
        {
            return Err(Stop::Unconfirmed);
        }
        let left = r.until.saturating_sub(at);
        // The wall clock uses integer seconds. Always reserve the fraction.
        if left <= minimum || left > LEASE_SECONDS {
            return Err(Stop::Deadline);
        }
        self.until = Some(r.until);
        Ok(())
    }

    async fn sample(
        &mut self,
        peer: &mut BufReader<UnixStream>,
        minimum: u64,
    ) -> Result<Sample, Stop> {
        let before = Sample::read()?;
        let read = async {
            peer.get_mut().write_all(&self.request).await?;
            let mut bytes = Vec::new();
            (&mut *peer)
                .take(MAX_REPLY)
                .read_until(b'\n', &mut bytes)
                .await?;
            Ok::<_, std::io::Error>(bytes)
        };
        let bytes = timeout(CHECK_LIMIT, read)
            .await
            .map_err(|_| Stop::Unavailable)?
            .map_err(|_| Stop::Unavailable)?;
        let after = Sample::read()?;
        if after.since(&before)? > CHECK_LIMIT {
            return Err(Stop::Deadline);
        }
        if bytes.last() != Some(&b'\n') || !peer.buffer().is_empty() {
            return Err(Stop::Unavailable);
        }
        self.verify(&bytes, after.wall, minimum)?;
        Ok(after)
    }
}

async fn connect(mode: Mode<'_>) -> Result<BufReader<UnixStream>, Stop> {
    // The helper checks both sides of the Unix socket. Preview is a
    // same-user simulation, never evidence of real network settings.
    let uid = unsafe { libc::geteuid() };
    if uid == 0 || uid != unsafe { libc::getuid() } {
        return Err(Stop::Unavailable);
    }
    let (dir, owner, mask) = match mode {
        Mode::Preview(dir) if dir.is_absolute() => (dir, uid, 0o077),
        Mode::System if cfg!(target_os = "macos") => (Path::new("/Library/DevKey"), 0, 0o022),
        _ => return Err(Stop::InvalidInput),
    };
    let m = dir.symlink_metadata().map_err(|_| Stop::Unavailable)?;
    if !m.is_dir() || m.uid() != owner || m.mode() & mask != 0 {
        return Err(Stop::Unavailable);
    }
    let stream = timeout(CHECK_LIMIT, UnixStream::connect(dir.join("control.sock")))
        .await
        .map_err(|_| Stop::Unavailable)?
        .map_err(|_| Stop::Unavailable)?;
    if stream.peer_cred().map_err(|_| Stop::Unavailable)?.uid() != owner {
        return Err(Stop::Unavailable);
    }
    Ok(BufReader::new(stream))
}

/// Run one short, cancellation-safe Tokio test with a budget of 1..=299
/// seconds. The caller supplies the exact operation and roundCheck from
/// mac_current_task. Keep its MCP connection open. A failed observation
/// drops the action future. This cannot cancel detached work, interrupt a
/// blocking operation or undo network requests. A final check is required
/// before returning a successful value. Never automatically repeat a test.
///
/// An offline rehearsal in an existing HTTPS proxy preview round:
///
/// ```no_run
/// use devkey::round_guard::{self, Failure, Mode};
/// use std::{path::Path, time::Duration};
///
/// async fn rehearse(home: &Path, pin: &str) -> Result<(), Failure<()>> {
///     round_guard::run(Mode::Preview(home), "network.https", pin, 10, || async {
///         tokio::time::sleep(Duration::from_secs(3)).await;
///         Ok(())
///     }).await
/// }
/// ```
pub async fn run<T, E, F: Future<Output = Result<T, E>>>(
    mode: Mode<'_>,
    operation: &str,
    pin: &str,
    seconds: u64,
    action: impl FnOnce() -> F,
) -> Result<T, Failure<E>> {
    if !(1..LEASE_SECONDS).contains(&seconds) {
        return Err(Failure::Before(Stop::InvalidInput));
    }
    let round =
        Round::new(operation, pin, matches!(mode, Mode::Preview(_))).map_err(Failure::Before)?;
    let peer = connect(mode).await.map_err(Failure::Before)?;
    monitor(peer, round, seconds, action).await
}

async fn monitor<T, E, F: Future<Output = Result<T, E>>>(
    mut peer: BufReader<UnixStream>,
    mut round: Round<'_>,
    seconds: u64,
    action: impl FnOnce() -> F,
) -> Result<T, Failure<E>> {
    let start = round
        .sample(&mut peer, seconds)
        .await
        .map_err(Failure::Before)?;
    let budget = Duration::from_secs(seconds);
    let until = round.until.ok_or(Failure::Before(Stop::Unconfirmed))?;
    let check_budget = || {
        let at = Sample::read()?;
        if at.since(&start)? >= budget || at.wall >= until {
            return Err(Stop::Deadline);
        }
        Ok(())
    };
    let step = async {
        // A Tokio timer may not advance in system sleep. Check the continuous
        // clock before each poll, including the first one on waking.
        let mut task = std::pin::pin!(async move { action().await });
        let mut fut = std::future::poll_fn(|cx| {
            check_budget().map_err(Failure::During)?;
            task.as_mut().poll(cx).map_err(Failure::Action)
        });
        loop {
            // Do not poll the action during a readback. The same socket is
            // retained throughout; a replacement daemon cannot take over.
            tokio::select! {
                biased;
                _=peer.fill_buf()=>return Err(Failure::During(Stop::Unavailable)),
                _=sleep(INTERVAL)=>{},
                output=&mut fut=>return output,
            }
            round.sample(&mut peer, 0).await.map_err(Failure::During)?;
        }
    };
    let value = timeout(budget, step)
        .await
        .map_err(|_| Failure::During(Stop::Deadline))??;
    check_budget().map_err(Failure::After)?;
    let last = round.sample(&mut peer, 0).await.map_err(Failure::After)?;
    last.since(&start).map_err(Failure::After)?;
    Ok(value)
}

#[cfg(test)]
mod tests;
