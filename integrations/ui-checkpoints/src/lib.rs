//! Cooperative boundaries for short UI test actions. See the README for setup.
//! A check is a stop signal, never proof of focus, consent or login. No input,
//! screenshots, unlocks or retries. Only monitored steps drop a pending action on lock.
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod observer;
mod recovery;
mod restart;
pub use observer::{Observer, Reason};
pub use recovery::{
    CyclePhase, FollowEvent, LockHistory, MonitoredPhase, MonitoredReview, ReturnReport, Signal,
    Signals, StepPhase, StepReview, WaitError, WaitHistory, WaitReport, WatchEnd,
    follow_until_review, observe_lock_cycle, observe_ui_return, recheck_after_return,
    wait_for_review, wait_for_review_report, watch_for_interruption,
};
pub use restart::{LiveStep, LiveStepError, OperatorReview, RestartError, ReviewPoint};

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

/// A monitored action must be safe to cancel by dropping its future.
/// During includes a pending action whose external effects may have started.
/// After means the action returned success but its final check failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitoredError<E> {
    Before(Stop),
    During(WatchEnd),
    Action(E),
    After(WatchEnd),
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
    async fn reviewed_step<T, E, F>(
        self,
        action: impl FnOnce() -> F,
        emit: &mut impl FnMut(StepReview),
        retained: &mut Option<recovery::Sampler>,
    ) -> Result<(Pair, T), StepError<E>>
    where
        F: Future<Output = Result<T, E>>,
    {
        let pair = recovery::boundary(self, StepPhase::Before, emit, retained)
            .await
            .map_err(StepError::Before)?;
        let result = action().await.map_err(StepError::Action)?;
        let pair = recovery::boundary(pair, StepPhase::After, emit, retained)
            .await
            .map_err(StepError::After)?;
        Ok((pair, result))
    }

    async fn check(&mut self, initial: bool) -> Result<(), Stop> {
        self.observe(initial, Purpose::Step).await.map(|_| ())
    }

    async fn observe(&mut self, initial: bool, purpose: Purpose) -> Result<Signals, Stop> {
        // Keep sampling the first responder on every round, even after
        // startup. A slow peer must not hide a lock before a UI action.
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
        let a = tokio::sync::Notify::new();
        let b = tokio::sync::Notify::new();
        let (a, b) = tokio::try_join!(
            async {
                self.0
                    .check(initial, purpose, Some((&a, &b)))
                    .await
                    .map_err(local_stop)
            },
            async {
                peer.check(initial, purpose, Some((&b, &a)))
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
    offset: u64,
    pending: Option<restart::Pending>,
}

impl Run {
    /// Start only after the operator has verified the original desktop(s).
    pub async fn start(local: Observer, second: Option<Observer>) -> Result<Self, Stop> {
        let mut pair = Pair(local, second);
        pair.check(true).await?;
        Ok(Self {
            live: Some(pair),
            completed: 0,
            offset: 0,
            pending: None,
        })
    }

    /// Number of successful callbacks with a completed post-check in this run only.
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

    /// Monitor a cancellation-safe, nonblocking UI wait on the same observer(s).
    /// Poll the future only between successful observation rounds. A lock, lost
    /// coverage or the 120-second limit drops the pending future and ends this
    /// Run. A successful result requires a fresh observation after completion.
    ///
    /// Use for cooperative waits, never for spawned tasks, blocking calls or
    /// operations that must finish once started. Dropping the future cannot
    /// undo previous input, cancel external work or guarantee a safe desktop.
    pub async fn step_monitored<F, Fut, T, E>(&mut self, action: F) -> Result<T, MonitoredError<E>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let mut pair = self.live.take().ok_or(MonitoredError::Ended)?;
        pair.check(false).await.map_err(MonitoredError::Before)?;
        let (pair, result) = recovery::monitored(pair, action, None::<fn(MonitoredReview)>).await?;
        self.completed += 1;
        self.live = Some(pair);
        Ok(result)
    }

    /// Like step_monitored, but cancel the pending future before notifying
    /// the caller of a sampled lock. Keep the original connections for one
    /// read-only review, without restarting the monitoring deadline. Neither
    /// a review nor a clear signal permits resuming this Run. A lost observer
    /// alone ends the run with no review. Both callbacks must be nonblocking.
    pub async fn step_monitored_with_review<F, Fut, T, E>(
        &mut self,
        action: F,
        mut emit: impl FnMut(MonitoredReview),
    ) -> Result<T, MonitoredError<E>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let pair = self.live.take().ok_or(MonitoredError::Ended)?;
        let paired = pair.1.is_some();
        let mut cleared = None;
        let outcome = async {
            let mut notify = |e| restart::observe(&mut cleared, &mut emit, e);
            let pair = recovery::boundary(pair, MonitoredPhase::Before, &mut notify, &mut None)
                .await
                .map_err(MonitoredError::Before)?;
            recovery::monitored(pair, action, Some(notify)).await
        }
        .await;
        match &outcome {
            Err(MonitoredError::Before(_)) => self.remember(StepPhase::Before, paired, cleared),
            Err(MonitoredError::After(_)) => self.remember(StepPhase::After, paired, cleared),
            _ => {}
        }
        let (pair, result) = outcome?;
        self.completed += 1;
        self.live = Some(pair);
        Ok(result)
    }

    /// Like step, but keep the original observer connections for a single
    /// read-only review if either reports a lock at a step boundary. Pause
    /// all automation immediately on Paused. The callback must not block.
    ///
    /// Even a successful review returns the original Before/After error.
    /// No action is retried, and a stopped Run cannot be resumed. A cancelled
    /// future may have already started its action. Inspect the actual effect.
    pub async fn step_with_review<F, Fut, T, E>(
        &mut self,
        action: F,
        mut emit: impl FnMut(StepReview),
    ) -> Result<T, StepError<E>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let pair = self.live.take().ok_or(StepError::Ended)?;
        let paired = pair.1.is_some();
        let mut cleared = None;
        let outcome = pair
            .reviewed_step(
                action,
                &mut |e| restart::observe(&mut cleared, &mut emit, e),
                &mut None,
            )
            .await;
        match &outcome {
            Err(StepError::Before(_)) => self.remember(StepPhase::Before, paired, cleared),
            Err(StepError::After(_)) => self.remember(StepPhase::After, paired, cleared),
            _ => {}
        }
        let (pair, result) = outcome?;
        self.completed += 1;
        self.live = Some(pair);
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
