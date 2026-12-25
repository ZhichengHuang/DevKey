//! Cooperative boundaries for short UI test actions. See the README for setup.
//! A check is a stop signal, never proof of focus, consent or login. No input,
//! screenshots, unlocks, retries or interrupts of in-flight actions.
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod observer;
mod recovery;
pub use observer::{Observer, Reason};
pub use recovery::{Signal, Signals, WaitError, WatchEnd, wait_for_review, watch_for_interruption};

/// The local or second observer that ended a run. Local is the only
/// observer in a single-host run. A failure on one says nothing about the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    Local,
    Second,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop {
    pub side: Side,
    pub reason: Reason,
}

/// After means the action returned success, but the following observation
/// failed. Do not replay it. Ended includes a cancelled or panicked step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepError<E> {
    Before(Stop),
    Action(E),
    After(Stop),
    Ended,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Step,
    Monitor,
    Wait,
}

const POLL: std::time::Duration = std::time::Duration::from_millis(500);

struct Pair(Observer, Option<Observer>);

impl Pair {
    async fn check(&mut self, initial: bool) -> Result<(), Stop> {
        self.observe(initial, Purpose::Step).await.map(|_| ())
    }

    async fn observe(&mut self, initial: bool, purpose: Purpose) -> Result<Signals, Stop> {
        // At startup, keep sampling a connected Mac until its peer is ready.
        // Either observer can still stop the pair while the other is stalled.
        let local_stop = |reason| Stop {
            side: Side::Local,
            reason,
        };
        let second_stop = |reason| Stop {
            side: Side::Second,
            reason,
        };
        let Some(peer) = self.1.as_mut() else {
            let reading = self
                .0
                .check(initial, purpose, None)
                .await
                .map_err(local_stop)?;
            return Ok(Signals {
                local: self.0.confirm(reading).map_err(local_stop)?,
                second: None,
            });
        };
        let ready = initial.then(|| (tokio::sync::Notify::new(), tokio::sync::Notify::new()));
        let (a, b) = tokio::try_join!(
            async {
                self.0
                    .check(initial, purpose, ready.as_ref().map(|(a, b)| (a, b)))
                    .await
                    .map_err(local_stop)
            },
            async {
                peer.check(initial, purpose, ready.as_ref().map(|(a, b)| (b, a)))
                    .await
                    .map_err(second_stop)
            },
        )?;
        let local = self.0.confirm(a).map_err(local_stop)?;
        let second = Some(peer.confirm(b).map_err(second_stop)?);
        Ok(Signals { local, second })
    }
}

/// A single run owns fresh, independent observer connections for its lifetime.
pub struct Run {
    live: Option<Pair>,
    completed: u64,
}

impl Run {
    /// Start only after the operator has verified the original desktop(s).
    pub async fn start(local: Observer, second: Option<Observer>) -> Result<Self, Stop> {
        let mut pair = Pair(local, second);
        pair.check(true).await?;
        Ok(Self {
            live: Some(pair),
            completed: 0,
        })
    }

    /// Number of successful callbacks with a completed post-check.
    pub fn completed(&self) -> u64 {
        self.completed
    }

    /// Check before creating the action future and after it succeeds.
    /// The closure must contain the entire action. Don't pass a spawned task.
    pub async fn step<F, Fut, T, E>(&mut self, action: F) -> Result<T, StepError<E>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        // Taking ownership before the first await makes failure, cancellation
        // and unwinding terminal even if the caller catches/ignores an error.
        let mut pair = self.live.take().ok_or(StepError::Ended)?;
        pair.check(false).await.map_err(StepError::Before)?;
        let result = action().await.map_err(StepError::Action)?;
        pair.check(false).await.map_err(StepError::After)?;
        self.completed += 1;
        self.live = Some(pair);
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
