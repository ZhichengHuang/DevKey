//! A supervised rehearsal. Before locking the target, start on the
//! desktop(s) the owner wants to return to. Never replace either observer.
use super::{Observer, Purpose, Sampler, Side, Signal, Stop, WatchEnd};
use crate::Reason;
use std::time::Duration;

/// The phase about to begin. Only WaitingForLock invites the owner to
/// lock the target. No phase permits automated input or resumption.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CyclePhase {
    Baseline,
    WaitingForLock,
    WaitingForReturn,
    VerifyClear,
}

/// Observe a deliberate lock and return within one 120-second budget.
/// In pair mode only the second Mac is the target. The local Mac must
/// stay clear. After the first clear interval require 15 more seconds
/// of uninterrupted observation to catch a lock on disconnect. No UI,
/// remote-control or login state is verified. Callbacks must be brief.
pub async fn observe_lock_cycle(
    local: Observer,
    second: Option<Observer>,
    mut emit: impl FnMut(CyclePhase),
) -> Result<(), WatchEnd> {
    use CyclePhase::*;
    let target = if second.is_some() {
        Side::Second
    } else {
        Side::Local
    };
    let stop = |side, reason| WatchEnd::Observer(Stop { side, reason });
    let mut sampler = Sampler::new(local, second);
    emit(Baseline);
    // A handshake alone does not establish a monitored interval.
    sampler.next(Purpose::Monitor).await?;
    sampler.next(Purpose::Monitor).await?;
    emit(WaitingForLock);
    let mut locked = false;
    loop {
        let (_, signals) = sampler.next(Purpose::Wait).await?;
        let (signal, history) = match (signals.second, sampler.pair.1.as_ref()) {
            (Some(remote), Some(peer)) => {
                if let Some(reason) = signals.local.lock_reason() {
                    return Err(stop(Side::Local, reason));
                }
                (remote, peer.history)
            }
            (None, None) => (signals.local, sampler.pair.0.history),
            _ => return Err(WatchEnd::Interrupted),
        };
        // A fast peer may produce several samples during one joint poll.
        // Don't accept an earlier clear plus a second lock as one cycle.
        if history.relocked {
            return Err(stop(
                target,
                signal.lock_reason().unwrap_or(Reason::PreviouslyLocked),
            ));
        }
        match (locked, signal) {
            (false, Signal::PreviouslyLocked) => {
                return Err(stop(target, Reason::PreviouslyLocked));
            }
            (false, Signal::Locked) => {
                locked = true;
                emit(WaitingForReturn);
            }
            (true, Signal::NoLockSignal) => break,
            _ => {}
        }
    }
    emit(VerifyClear);
    sampler.verify_clear_for(Duration::from_secs(15)).await
}
