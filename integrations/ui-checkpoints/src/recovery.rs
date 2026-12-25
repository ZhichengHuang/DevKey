//! Read-only observation after a pause. A wait never returns a Run or an
//! observer, so it cannot authorize or continue a previous action.
use super::{Observer, Pair, Purpose, Stop};
use serde::Serialize;
use std::time::{Duration, SystemTime};
use tokio::time::{Instant, sleep_until, timeout_at};

const LIMIT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(500);
const STABLE: Duration = Duration::from_secs(2);
const MAX_GAP: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Signal {
    Locked,
    /// Currently clear, but this observer sampled a lock since the last poll.
    PreviouslyLocked,
    NoLockSignal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Signals {
    pub local: Signal,
    /// None only when started with a single observer.
    pub second: Option<Signal>,
}

impl Signals {
    fn clear(self) -> bool {
        self.local == Signal::NoLockSignal && self.second.is_none_or(|s| s == Signal::NoLockSignal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitError {
    NoInitialLock,
    Observer(Stop),
    Interrupted,
    Timeout,
}

#[derive(Clone, Copy)]
struct Tick {
    monotonic: Instant,
    wall: SystemTime,
}

impl Tick {
    fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    // Instant may exclude sleep. Check both elapsed times and fail closed
    // on clock rollback, even if the transport already buffered a reply.
    fn age(&self, earlier: &Tick) -> Result<Duration, WaitError> {
        let wall = self
            .wall
            .duration_since(earlier.wall)
            .map_err(|_| WaitError::Interrupted)?;
        let elapsed = self
            .monotonic
            .checked_duration_since(earlier.monotonic)
            .ok_or(WaitError::Interrupted)?;
        Ok(wall.max(elapsed))
    }
}

fn check_time(now: &Tick, start: &Tick, prior: Option<&Tick>) -> Result<(), WaitError> {
    if now.age(start)? >= LIMIT {
        return Err(WaitError::Timeout);
    }
    if let Some(t) = prior
        && now.age(t)? > MAX_GAP
    {
        return Err(WaitError::Interrupted);
    }
    Ok(())
}

/// After pausing automation, observe fresh connections for up to 120 seconds.
/// Report changes only. The callback must be short and must not start UI work.
/// Both observers must report uninterrupted no-lock intervals for at least two
/// seconds. Success only invites human review of the original desktop(s).
pub async fn wait_for_review(
    local: Observer,
    second: Option<Observer>,
    mut changed: impl FnMut(Signals),
) -> Result<(), WaitError> {
    let mut pair = Pair(local, second);
    let start = Tick::now();
    let deadline = start.monotonic + LIMIT;
    let mut previous = None;
    let mut last = None;
    let mut last_end = start;
    let mut clear_since = None;
    loop {
        let begin = Tick::now();
        begin.age(&last_end)?;
        check_time(&begin, &start, last.as_ref())?;
        let initial = previous.is_none();
        let result = timeout_at(deadline, pair.observe(initial, Purpose::Wait))
            .await
            .map_err(|_| WaitError::Timeout)?;
        let end = Tick::now();
        check_time(&end, &start, last.as_ref())?;
        end.age(&begin)?;
        let signals = result.map_err(WaitError::Observer)?;
        if initial && signals.clear() {
            return Err(WaitError::NoInitialLock);
        }
        if previous != Some(signals) {
            changed(signals);
            previous = Some(signals);
        }
        if signals.clear() {
            // Neither response latency nor the first partly locked interval
            // counts towards the period when both desktops have been clear.
            if let Some(since) = clear_since {
                if begin.monotonic.saturating_duration_since(since) >= STABLE {
                    return Ok(());
                }
            } else {
                clear_since = Some(end.monotonic);
            }
        } else {
            clear_since = None;
        }
        // Allow SSH setup time only for the initial handshake. Subsequent
        // rounds include the delay and time spent waiting for the slower peer.
        last_end = end;
        last = Some(if initial { end } else { begin });
        sleep_until(deadline.min(Instant::now() + POLL)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suspension_or_reversed_clocks_invalidate_the_wait() {
        let start = Tick::now();
        let tick = |mono, wall| Tick {
            monotonic: start.monotonic + Duration::from_secs(mono),
            wall: start.wall + Duration::from_secs(wall),
        };
        for (mono, wall) in [(4, 1), (1, 4), (0, 1), (1, 0)] {
            assert_eq!(
                check_time(&tick(mono, wall), &start, Some(&tick(1, 1))),
                Err(WaitError::Interrupted)
            );
        }
        assert_eq!(
            check_time(&tick(1, 120), &start, None),
            Err(WaitError::Timeout)
        );
    }
}
