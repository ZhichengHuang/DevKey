//! Read-only observation before or after a pause. A wait never returns a Run or an
//! observer, so it cannot authorize or continue a previous action.
use super::{MonitoredError, Observer, POLL, Pair, Purpose, Side, Stop};
use serde::Serialize;
use std::time::{Duration, SystemTime};
use tokio::time::{Instant, sleep_until, timeout_at};

mod cycle;
pub use cycle::{CyclePhase, observe_lock_cycle};

const LIMIT: Duration = Duration::from_secs(120);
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

/// Monitoring always ends with a stop, never with permission to proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEnd {
    Observer(Stop),
    Interrupted,
    Timeout,
}

impl From<WatchEnd> for WaitError {
    fn from(end: WatchEnd) -> Self {
        match end {
            WatchEnd::Observer(stop) => Self::Observer(stop),
            WatchEnd::Interrupted => Self::Interrupted,
            WatchEnd::Timeout => Self::Timeout,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Tick {
    monotonic: Instant,
    wall: SystemTime,
}

impl Tick {
    pub(super) fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    // Instant may exclude sleep. Check both elapsed times and fail closed
    // on clock rollback, even if the transport already buffered a reply.
    pub(super) fn age(&self, earlier: &Tick) -> Result<Duration, WatchEnd> {
        let wall = self
            .wall
            .duration_since(earlier.wall)
            .map_err(|_| WatchEnd::Interrupted)?;
        let elapsed = self
            .monotonic
            .checked_duration_since(earlier.monotonic)
            .ok_or(WatchEnd::Interrupted)?;
        Ok(wall.max(elapsed))
    }
}

fn check_time(now: &Tick, start: &Tick, prior: Option<&Tick>) -> Result<(), WatchEnd> {
    if now.age(start)? >= LIMIT {
        return Err(WatchEnd::Timeout);
    }
    if let Some(t) = prior
        && now.age(t)? > MAX_GAP
    {
        return Err(WatchEnd::Interrupted);
    }
    Ok(())
}

// One deadline covers setup, both peers, callbacks and all later observations.
pub(super) struct Sampler {
    pair: Pair,
    start: Tick,
    prior: Option<Tick>,
    last_end: Tick,
}

impl Sampler {
    fn new(local: Observer, second: Option<Observer>) -> Self {
        let start = Tick::now();
        Self {
            pair: Pair(local, second),
            start,
            prior: None,
            last_end: start,
        }
    }

    async fn next(&mut self, purpose: Purpose) -> Result<(Tick, Signals), WatchEnd> {
        if self.prior.is_some() {
            sleep_until((self.start.monotonic + LIMIT).min(Instant::now() + POLL)).await;
        }
        self.read(purpose).await
    }

    async fn read(&mut self, purpose: Purpose) -> Result<(Tick, Signals), WatchEnd> {
        let initial = self.prior.is_none();
        let deadline = self.start.monotonic + LIMIT;
        let begin = Tick::now();
        begin.age(&self.last_end)?;
        check_time(&begin, &self.start, self.prior.as_ref())?;
        // Include the polling delay in the gap limit even if a peer never
        // answers. Do not start a fresh two-second timeout after each delay.
        let until = self
            .prior
            .map_or(deadline, |t| deadline.min(t.monotonic + MAX_GAP));
        let result = timeout_at(until, self.pair.observe(initial, purpose))
            .await
            .map_err(|_| {
                if until == deadline {
                    WatchEnd::Timeout
                } else {
                    WatchEnd::Interrupted
                }
            })?;
        let end = Tick::now();
        check_time(&end, &self.start, self.prior.as_ref())?;
        end.age(&begin)?;
        // Allow SSH setup time only for the first handshake.
        self.last_end = end;
        self.prior = Some(if initial { end } else { begin });
        Ok((begin, result.map_err(WatchEnd::Observer)?))
    }

    fn check_observers(
        &mut self,
        check: fn(&mut Observer) -> Result<(), super::Reason>,
    ) -> Result<(), WatchEnd> {
        check(&mut self.pair.0).map_err(|reason| {
            WatchEnd::Observer(Stop {
                side: Side::Local,
                reason,
            })
        })?;
        if let Some(peer) = self.pair.1.as_mut() {
            check(peer).map_err(|reason| {
                WatchEnd::Observer(Stop {
                    side: Side::Second,
                    reason,
                })
            })?;
        }
        Ok(())
    }

    // Even the last callback could block (for example a full output pipe).
    fn confirm_review(&mut self) -> Result<(), WatchEnd> {
        self.confirm_delivery()?;
        self.check_observers(Observer::confirm_review)
    }

    fn confirm_delivery(&self) -> Result<(), WatchEnd> {
        let now = Tick::now();
        now.age(&self.last_end)?;
        check_time(&now, &self.start, self.prior.as_ref())
    }
}

// Only race the idle timer. Never poll the action during an outstanding
// observation or abandon a request and reuse its reply as the post-check.
pub(super) async fn monitored<Fut, T, E>(
    pair: Pair,
    action: impl FnOnce() -> Fut,
    mut emit: Option<impl FnMut(MonitoredReview)>,
) -> Result<(Pair, T), MonitoredError<E>>
where
    Fut: Future<Output = Result<T, E>>,
{
    use MonitoredError::{Action, After, During};
    let mut sampler = Sampler::new(pair.0, pair.1);
    // Both peers have completed their handshake and the step pre-check.
    sampler.prior = Some(sampler.start);
    let result = {
        // Pin the optional action in place. Setting it to None drops even a
        // !Unpin future synchronously, before reporting the first lock.
        let mut future = std::pin::pin!(Some(action()));
        loop {
            let until = (sampler.last_end.monotonic + POLL)
                .min(sampler.start.monotonic + LIMIT)
                .min(sampler.prior.unwrap().monotonic + MAX_GAP);
            // Recheck both clocks on every wake, including an action wake
            // before a monotonic timer has noticed system sleep.
            let checked = std::future::poll_fn(|cx| {
                sampler.confirm_delivery().map_err(During)?;
                // A child can exit after a successful observation and before
                // the next scheduled poll. Never wake the action on a known exit.
                sampler
                    .check_observers(Observer::check_alive)
                    .map_err(During)?;
                future
                    .as_mut()
                    .as_pin_mut()
                    .expect("live action")
                    .poll(cx)
                    .map_err(Action)
            });
            tokio::select! {
                biased;
                _ = sleep_until(until) => {}
                value = checked => break value?,
            }
            sampler
                .guard(MonitoredPhase::During, &mut emit, || future.set(None))
                .await
                .map_err(During)?;
        }
    };
    // Drop even a completed action before the final observation.
    sampler
        .guard(MonitoredPhase::After, &mut emit, || {})
        .await
        .map_err(After)?;
    Ok((sampler.pair, result))
}

/// Observe fresh connections for at most 120 seconds. After the first complete
/// interval, issue a heartbeat on each sampled round. The callback must be
/// short, never launch UI actions, and never use a heartbeat as consent.
/// A lock ends observation even when the other peer is still responding.
pub async fn watch_for_interruption(
    local: Observer,
    second: Option<Observer>,
    mut heartbeat: impl FnMut(),
) -> WatchEnd {
    let mut sampler = Sampler::new(local, second);
    loop {
        let initial = sampler.prior.is_none();
        if let Err(end) = sampler.next(Purpose::Monitor).await {
            return end;
        }
        if !initial {
            heartbeat();
        }
    }
}

/// After the owner has returned and disconnected remote control, sample
/// fresh connections for at least five seconds. No prior lock is assumed.
/// Any current or transient lock stops the check, even during setup. This
/// does not establish continuity with an earlier session or permit replay.
pub async fn recheck_after_return(
    local: Observer,
    second: Option<Observer>,
) -> Result<(), WatchEnd> {
    rechecked_pair(local, second).await.map(drop)
}

// Reuse the fully checked connections, never a receipt plus a new blind interval.
pub(super) async fn rechecked_pair(
    local: Observer,
    second: Option<Observer>,
) -> Result<Pair, WatchEnd> {
    let mut sampler = Sampler::new(local, second);
    // Monitor rejects lock signals immediately. Exclude both setup time
    // and the final round trip from the observed window.
    sampler.next(Purpose::Monitor).await?;
    sampler.verify_clear_window().await?;
    Ok(sampler.pair)
}

impl Sampler {
    fn history(&self) -> WaitHistory {
        WaitHistory {
            local: self.pair.0.history,
            second: self.pair.1.as_ref().map(|peer| peer.history),
        }
    }

    // Callers enter only after a complete clear reading. Keep the
    // original deadline, observers, coverage checks and last interval.
    async fn verify_clear_window(&mut self) -> Result<(), WatchEnd> {
        self.verify_clear_for(Duration::from_secs(5)).await
    }

    async fn verify_clear_for(&mut self, duration: Duration) -> Result<(), WatchEnd> {
        let first = self.last_end.monotonic;
        loop {
            let (begin, _) = self.next(Purpose::Monitor).await?;
            if begin.monotonic.saturating_duration_since(first) >= duration {
                return self.confirm_review();
            }
        }
    }
}

/// Read-only evidence from one continuous observation. No UI action can be
/// resumed from this report. A startup lock may already be historical.
#[derive(Debug)]
#[must_use]
pub struct ReturnReport {
    /// None if the first joint reading failed.
    pub initial: Option<Signals>,
    /// Only complete joint readings through the waiting phase, excluding
    /// the later verification window. A failed reading is never committed.
    pub waiting_history: Option<WaitHistory>,
    /// A complete clear interval was seen after the initial lock evidence.
    /// This flag alone says nothing about the following five seconds.
    pub checking_clear_window: bool,
    pub outcome: Result<(), WaitError>,
}

/// Wait for an observed lock to clear, then require five more seconds
/// without any lock on either original connection. Accept a lock already
/// cleared during the initial join, but reject a completely clear start.
/// A new lock during verification ends the check, never resets the window.
/// Both phases share a single 120-second deadline. Only for paused tests.
pub async fn observe_ui_return(local: Observer, second: Option<Observer>) -> ReturnReport {
    let mut sampler = Sampler::new(local, second);
    let mut initial = None;
    let mut waiting_history = None;
    let mut checking_clear_window = false;
    let outcome = async {
        let (_, signals) = sampler.next(Purpose::Wait).await?;
        initial = Some(signals);
        if signals.clear() {
            return Err(WaitError::NoInitialLock);
        }
        waiting_history = Some(sampler.history());
        loop {
            let (_, signals) = sampler.next(Purpose::Wait).await?;
            waiting_history = Some(sampler.history());
            if signals.clear() {
                break;
            }
        }
        checking_clear_window = true;
        sampler.verify_clear_window().await.map_err(WaitError::from)
    }
    .await;
    ReturnReport {
        initial,
        waiting_history,
        checking_clear_window,
        outcome,
    }
}

/// After pausing automation, observe fresh connections for up to 120 seconds.
/// Report changes only. The callback must be short and must not start UI work.
/// Both observers must report uninterrupted no-lock intervals for at least two
/// seconds. Success only invites human review of the original desktop(s).
pub async fn wait_for_review(
    local: Observer,
    second: Option<Observer>,
    changed: impl FnMut(Signals),
) -> Result<(), WaitError> {
    wait_for_review_report(local, second, changed).await.outcome
}

/// Historical evidence for one observer, never its current state.
/// Only a complete lock-free interval separates two observed locks.
/// PreviouslyLocked immediately after Locked can be the same lock clearing.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockHistory {
    pub locked: bool,
    cleared: bool,
    pub relocked: bool,
}

impl LockHistory {
    pub(super) fn observe(&mut self, signal: Signal) {
        if signal == Signal::NoLockSignal {
            self.cleared |= self.locked;
        } else {
            self.locked = true;
            self.relocked |= self.cleared;
        }
    }
}

/// Per-side observations committed only at complete, validated joins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitHistory {
    pub local: LockHistory,
    pub second: Option<LockHistory>,
}

/// The first *complete* reading may include a lock that already cleared
/// while the other observer was connecting. It is historical only.
#[must_use]
#[derive(Debug)]
pub struct WaitReport {
    pub initial: Option<Signals>,
    /// Only present if a current lock started the wait. Failed or partial
    /// rounds never overwrite the last complete history.
    pub history: Option<WaitHistory>,
    pub outcome: Result<(), WaitError>,
}

impl WaitReport {
    /// A complete first reading with a historical lock but no current
    /// one. Does not imply that either desktop is accessible.
    pub fn cleared_during_startup(&self) -> Option<Signals> {
        self.initial
            .filter(|signals| self.outcome == Err(WaitError::NoInitialLock) && !signals.clear())
    }
}

/// Like [wait_for_review], but retain the joint initial reading even for
/// [WaitError::NoInitialLock]. The callback still requires a current lock.
/// No partial result is exposed when the initial join fails.
pub async fn wait_for_review_report(
    local: Observer,
    second: Option<Observer>,
    changed: impl FnMut(Signals),
) -> WaitReport {
    let mut initial = None;
    let mut history = None;
    let outcome = wait_inner(
        Sampler::new(local, second),
        &mut initial,
        &mut history,
        changed,
    )
    .await;
    WaitReport {
        initial,
        history,
        outcome,
    }
}

async fn wait_inner(
    mut sampler: Sampler,
    first: &mut Option<Signals>,
    history: &mut Option<WaitHistory>,
    mut changed: impl FnMut(Signals),
) -> Result<(), WaitError> {
    let mut previous = None;
    let mut stable = Stable::default();
    loop {
        let initial = previous.is_none();
        let (begin, signals) = sampler.next(Purpose::Wait).await?;
        if initial {
            *first = Some(signals);
        }
        // A lock may have cleared while the other Mac was connecting.
        // Only a current lock in the first joint reading can start a wait.
        if initial && signals.local != Signal::Locked && signals.second != Some(Signal::Locked) {
            return Err(WaitError::NoInitialLock);
        }
        // A joined signal can stay the same across a complete relock.
        // Commit every round, not just those sent to the change callback.
        *history = Some(sampler.history());
        if previous != Some(signals) {
            changed(signals);
            previous = Some(signals);
        }
        if stable.ready(signals, begin, sampler.last_end) {
            sampler.confirm_review()?;
            return Ok(());
        }
    }
}

#[derive(Default)]
struct Stable(Option<Instant>);

impl Stable {
    fn ready(&mut self, signals: Signals, begin: Tick, end: Tick) -> bool {
        if !signals.clear() {
            self.0 = None;
            return false;
        }
        // Neither response latency nor the first partly locked interval
        // counts towards the period when both desktops have been clear.
        let since = self.0.get_or_insert(end.monotonic);
        begin.monotonic.saturating_duration_since(*since) >= STABLE
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowEvent {
    Watching,
    LockObserved(Stop),
    Observing(Signals),
}

/// Before means the action has not been created. After means it returned
/// success but could not be confirmed. Never automatically replay either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StepPhase {
    Before,
    After,
}

/// During means the action was cancelled while pending. External effects
/// may have started. Before and After have the same meaning as StepPhase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum MonitoredPhase {
    Before,
    During,
    After,
}

pub type MonitoredReview = StepReview<MonitoredPhase>;

/// Only emitted for a sampled lock. A failed observer without a valid
/// lock goes directly to the step error instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepReview<P = StepPhase> {
    Paused(P, Stop),
    Observing(Signals),
    /// Success invites a person to check the prior effect and UI context.
    /// No final notice is guaranteed after cancellation or a panic.
    Finished(Result<(), WatchEnd>),
}

type Notices = tokio::sync::mpsc::Receiver<Stop>;

impl Pair {
    fn subscribe(&mut self) -> Notices {
        let (sender, first) = tokio::sync::mpsc::channel(1);
        if let Some(peer) = self.1.as_mut() {
            peer.first_lock = Some((Side::Second, sender.clone()));
        }
        self.0.first_lock = Some((Side::Local, sender));
        first
    }

    fn unsubscribe(&mut self) {
        self.0.first_lock = None;
        if let Some(peer) = self.1.as_mut() {
            peer.first_lock = None;
        }
    }
}

// Report the first lock without waiting for a slow peer. Always finish
// the joint sample. Dropping an in-flight request could leave an old reply
// for the next round. Both events may arrive within one poll.
async fn with_notice<T>(
    sample: impl Future<Output = T>,
    first: &mut Notices,
    notify: impl FnOnce(Stop),
) -> (Option<Stop>, T) {
    tokio::pin!(sample);
    tokio::select! {
        Some(stop) = first.recv() => {
            notify(stop);
            (Some(stop),sample.await)
        }
        result = &mut sample => {
            let stop = first.try_recv().ok();
            if let Some(stop) = stop { notify(stop); }
            (stop,result)
        }
    }
}

pub(super) async fn boundary<P>(
    mut pair: Pair,
    phase: P,
    emit: &mut impl FnMut(StepReview<P>),
    retained: &mut Option<Sampler>,
) -> Result<Pair, Stop> {
    let mut first = pair.subscribe();
    let start = Tick::now();
    let (stop, sample) = with_notice(pair.observe(false, Purpose::Wait), &mut first, |stop| {
        emit(StepReview::Paused(phase, stop))
    })
    .await;
    pair.unsubscribe();
    let Some(stop) = stop else {
        // Only a complete pair of valid clear intervals may permit the action.
        let signals = sample?;
        if !signals.clear() {
            return Err(Stop {
                side: if signals.local == Signal::NoLockSignal {
                    Side::Second
                } else {
                    Side::Local
                },
                reason: super::Reason::CoverageLost,
            });
        }
        return Ok(pair);
    };

    // Both connections are already initialized. Carry the very first
    // boundary timestamp forward. No new handshake or additional timeout.
    let mut sampler = Sampler {
        pair,
        start,
        prior: Some(start),
        last_end: Tick::now(),
    };
    if sampler
        .review(sample.map_err(WatchEnd::Observer), emit)
        .await
    {
        *retained = Some(sampler);
    }
    Err(stop)
}

impl Sampler {
    async fn guard(
        &mut self,
        phase: MonitoredPhase,
        emit: &mut Option<impl FnMut(MonitoredReview)>,
        cancel: impl FnOnce(),
    ) -> Result<(), WatchEnd> {
        let Some(emit) = emit else {
            return self.read(Purpose::Monitor).await.map(|_| ());
        };
        let mut first = self.pair.subscribe();
        let (stop, sample) = with_notice(self.read(Purpose::Wait), &mut first, |stop| {
            cancel();
            emit(MonitoredReview::Paused(phase, stop));
        })
        .await;
        self.pair.unsubscribe();
        let Some(stop) = stop else {
            return if sample?.1.clear() {
                Ok(())
            } else {
                Err(WatchEnd::Interrupted)
            };
        };

        // Never return to polling the action, even if the peer failed or
        // the lock cleared while its request was still in flight.
        self.review(sample.map(|(_, signals)| signals), emit).await;
        Err(WatchEnd::Observer(stop))
    }

    async fn review<P>(
        &mut self,
        sample: Result<Signals, WatchEnd>,
        emit: &mut impl FnMut(StepReview<P>),
    ) -> bool {
        let outcome = async {
            let signals = sample?;
            self.confirm_delivery()?;
            emit(StepReview::Observing(signals));
            let mut stable = Stable::default();
            loop {
                let (begin, signals) = self.next(Purpose::Wait).await?;
                emit(StepReview::Observing(signals));
                if stable.ready(signals, begin, self.last_end) {
                    return self.confirm_review();
                }
            }
        }
        .await;
        emit(StepReview::Finished(outcome));
        outcome.is_ok()
    }

    // Poll the operator only between complete rounds. Never abandon a
    // pending request to accept an answer and reuse its buffered reply.
    pub(super) async fn decision<T>(
        &mut self,
        ask: impl Future<Output = T>,
    ) -> Result<T, WatchEnd> {
        self.read(Purpose::Monitor).await?;
        tokio::pin!(ask);
        loop {
            self.confirm_delivery()?;
            self.check_observers(Observer::check_alive)?;
            let until = (self.last_end.monotonic + POLL)
                .min(self.start.monotonic + LIMIT)
                .min(self.prior.unwrap().monotonic + MAX_GAP);
            tokio::select! {
                biased;
                _ = sleep_until(until) => { self.read(Purpose::Monitor).await?; }
                decision = &mut ask => {
                    self.confirm_delivery()?;
                    return Ok(decision);
                }
            }
        }
    }

    pub(super) async fn after_decision(mut self) -> Result<Pair, WatchEnd> {
        // Cover the last interval through the operator's response before
        // starting the five-second window. Keep the original deadline.
        self.read(Purpose::Monitor).await?;
        self.verify_clear_window().await?;
        Ok(self.pair)
    }
}

/// Keep the same observers from the first sample through a lock and its
/// subsequent clearance. Stop all UI work immediately on LockObserved or
/// any loss of coverage. A successful return only calls for human review.
/// Emit must not block. No reconnects or deadline extensions are permitted.
pub async fn follow_until_review(
    local: Observer,
    second: Option<Observer>,
    mut emit: impl FnMut(FollowEvent),
) -> Result<(), WatchEnd> {
    let mut sampler = Sampler::new(local, second);
    let mut first = sampler.pair.subscribe();
    let mut stable = Stable::default();
    let mut paused = false;
    loop {
        let initial = sampler.prior.is_none();
        let result = if paused {
            sampler.next(Purpose::Wait).await
        } else {
            let (stop, result) = with_notice(sampler.next(Purpose::Wait), &mut first, |stop| {
                emit(FollowEvent::LockObserved(stop))
            })
            .await;
            paused = stop.is_some();
            result
        };
        let (begin, signals) = result?;
        if paused {
            emit(FollowEvent::Observing(signals));
            if stable.ready(signals, begin, sampler.last_end) {
                return sampler.confirm_review();
            }
        } else if !initial {
            emit(FollowEvent::Watching);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn review_rejects_either_stale_peer_even_after_a_recent_join() {
        use super::super::{Reason, observer};
        for side in [Side::Local, Side::Second] {
            let mut old = observer::confirmed_pipe();
            tokio::time::advance(POLL / 2).await;
            let mut fresh = observer::confirmed_pipe();
            if side == Side::Second {
                std::mem::swap(&mut fresh, &mut old);
            }
            let mut sampler = Sampler::new(old, Some(fresh));
            assert_eq!(sampler.confirm_review(), Ok(()));
            tokio::time::advance(POLL / 2).await;
            // The callback took only half a poll, but the faster peer is stale.
            assert_eq!(
                sampler.confirm_review(),
                Err(WatchEnd::Observer(Stop {
                    side,
                    reason: Reason::Timeout
                }))
            );
        }
    }

    #[tokio::test]
    async fn exited_observer_stops_pending_work_and_prevents_review() {
        use super::super::{Reason, observer};
        for side in [Side::Local, Side::Second] {
            let mut dead = observer::exited_pipe().await;
            let mut live = observer::confirmed_pipe();
            if side == Side::Second {
                std::mem::swap(&mut dead, &mut live);
            }
            let mut sampler = Sampler::new(dead, Some(live));
            let end = WatchEnd::Observer(Stop {
                side,
                reason: Reason::Disconnected,
            });
            assert_eq!(sampler.confirm_review(), Err(end));
            let result = monitored(
                sampler.pair,
                || async {
                    panic!("polled after observer exit");
                },
                None::<fn(MonitoredReview)>,
            )
            .await;
            let Err(error): Result<(Pair, ()), MonitoredError<()>> = result else {
                panic!()
            };
            assert_eq!(error, MonitoredError::During(end));
        }
    }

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
                Err(WatchEnd::Interrupted)
            );
        }
        assert_eq!(
            check_time(&tick(1, 120), &start, None),
            Err(WatchEnd::Timeout)
        );
    }
}
