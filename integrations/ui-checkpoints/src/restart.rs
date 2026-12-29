//! One explicitly reviewed transition between two independent runs.
//! The legacy handoff keeps only a position. A live review keeps its observers through confirmation.
use super::{
    Observer, Run, StepError, StepPhase, StepReview, WatchEnd,
    recovery::{self, Tick},
};
use std::time::Duration;

/// A position in the caller's original, unchanged test plan. One-based.
/// Contains no verification of the outcome, target host, focus or operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewPoint {
    pub step: u64,
    pub phase: StepPhase,
    pub paired: bool,
}

/// The operator must verify the original desktop(s), target, focus and
/// plan before making either assertion. A successful callback alone cannot
/// establish that an action took effect. Do not derive this from a signal.
#[derive(Debug, PartialEq, Eq)]
pub enum OperatorReview {
    NotStarted { step: u64 },
    EffectVerified { step: u64 },
}

#[derive(Debug, PartialEq, Eq)]
pub enum RestartError {
    NotReviewable,
    WrongScope,
    WrongStep,
    WrongPhase,
    Expired,
    Recheck(WatchEnd),
}

pub(super) struct Pending {
    point: ReviewPoint,
    since: Tick,
}

impl Pending {
    fn remaining(&self) -> Result<Duration, RestartError> {
        match Tick::now().age(&self.since) {
            Ok(age) if age < Duration::from_secs(120) => Ok(Duration::from_secs(120) - age),
            _ => Err(RestartError::Expired),
        }
    }
}

// Record only the successful final observation. Commit it to the run only
// after the entire step has returned normally, including the event callback.
pub(super) fn observe<P: Copy>(
    cleared: &mut Option<Tick>,
    emit: &mut impl FnMut(StepReview<P>),
    notice: StepReview<P>,
) {
    if let StepReview::Finished(Ok(())) = notice {
        *cleared = Some(Tick::now());
    }
    emit(notice);
}

impl Run {
    pub(super) fn remember(&mut self, phase: StepPhase, paired: bool, cleared: Option<Tick>) {
        if let (Some(since), Some(step)) = (cleared, self.position()) {
            self.pending = Some(Pending {
                point: ReviewPoint {
                    step,
                    phase,
                    paired,
                },
                since,
            });
        }
    }

    fn position(&self) -> Option<u64> {
        self.offset.checked_add(self.completed)?.checked_add(1)
    }

    /// One-based position in the original plan, including previous runs.
    /// None after a stop. The caller must dispatch exactly this plan entry.
    pub fn next_step(&self) -> Option<u64> {
        self.live.as_ref()?;
        self.position()
    }

    /// Only a lock before or after an action followed by a complete
    /// observation can yield a point. A point is not authorization.
    pub fn review_point(&self) -> Option<ReviewPoint> {
        let pending = self.pending.as_ref()?;
        pending.remaining().ok()?;
        Some(pending.point)
    }

    /// Consume the stopped run once, even on error or cancellation. Use
    /// only after independent human review. The caller must authenticate
    /// the same machines and supply new, dedicated connections. The number
    /// of observers must match. The 120 seconds include the five-second
    /// recheck. No action is executed and the old callback cannot be replayed.
    pub async fn restart_after_review(
        self,
        review: OperatorReview,
        local: Observer,
        second: Option<Observer>,
    ) -> Result<Self, RestartError> {
        let pending = self.pending.ok_or(RestartError::NotReviewable)?;
        let budget = pending.remaining()?;
        let point = pending.point;
        if second.is_some() != point.paired {
            return Err(RestartError::WrongScope);
        }
        let offset = position_after_review(point, review)?;
        let pair = tokio::time::timeout(budget, recovery::rechecked_pair(local, second))
            .await
            .map_err(|_| RestartError::Expired)?
            .map_err(RestartError::Recheck)?;
        pending.remaining()?;
        Ok(Self {
            live: Some(pair),
            offset,
            completed: 0,
            pending: None,
        })
    }
}

fn position_after_review(point: ReviewPoint, review: OperatorReview) -> Result<u64, RestartError> {
    let (step, phase) = match review {
        OperatorReview::NotStarted { step } => (step, StepPhase::Before),
        OperatorReview::EffectVerified { step } => (step, StepPhase::After),
    };
    if point.step != step {
        return Err(RestartError::WrongStep);
    }
    if point.phase != phase {
        return Err(RestartError::WrongPhase);
    }
    let offset = match phase {
        StepPhase::Before => step - 1,
        StepPhase::After => step,
    };
    Ok(offset)
}

/// Completed includes a successful post-check. Reviewed starts a new run
/// with the reviewed position, without returning or replaying the old action.
#[derive(Debug, PartialEq, Eq)]
pub enum LiveStep<T> {
    Completed(T),
    Reviewed(ReviewPoint),
}

#[derive(Debug, PartialEq, Eq)]
pub enum LiveStepError<E> {
    Step(StepError<E>),
    Declined,
    Review(RestartError),
}

impl Run {
    /// Consume one run and check one short action. On a sampled lock at a
    /// boundary, observe through operator confirmation and five further
    /// clear seconds, using the original observers and one 120-second budget.
    /// The caller must stop input and recording on Paused. Only a person may
    /// verify the original desktop(s), focus, plan and last action's effect.
    /// The decision future must be nonblocking and safe to drop at any time.
    /// Never use it to operate the UI. A successful handoff executes no step.
    pub async fn step_with_live_review<F, T, E, D>(
        mut self,
        action: impl FnOnce() -> F,
        mut emit: impl FnMut(StepReview),
        confirm: impl FnOnce(ReviewPoint) -> D,
    ) -> Result<(Self, LiveStep<T>), LiveStepError<E>>
    where
        F: Future<Output = Result<T, E>>,
        D: Future<Output = Option<OperatorReview>>,
    {
        use LiveStepError::{Declined, Review, Step};
        let step = self.next_step().ok_or(Step(StepError::Ended))?;
        let pair = self.live.take().ok_or(Step(StepError::Ended))?;
        let paired = pair.1.is_some();
        let mut retained = None;
        let outcome = pair.reviewed_step(action, &mut emit, &mut retained).await;
        let phase = match outcome {
            Ok((pair, result)) => {
                self.completed += 1;
                self.live = Some(pair);
                return Ok((self, LiveStep::Completed(result)));
            }
            Err(StepError::Before(_)) if retained.is_some() => StepPhase::Before,
            Err(StepError::After(_)) if retained.is_some() => StepPhase::After,
            Err(error) => return Err(Step(error)),
        };
        let point = ReviewPoint {
            step,
            phase,
            paired,
        };
        let mut sampler = retained.ok_or(Review(RestartError::NotReviewable))?;
        let failure = |end| Review(RestartError::Recheck(end));
        // Defer even creating the prompt until a new clear round succeeds.
        let answer = sampler
            .decision(async { confirm(point).await })
            .await
            .map_err(failure)?;
        let offset = position_after_review(point, answer.ok_or(Declined)?).map_err(Review)?;
        let pair = sampler.after_decision().await.map_err(failure)?;
        Ok((
            Self {
                live: Some(pair),
                completed: 0,
                offset,
                pending: None,
            },
            LiveStep::Reviewed(point),
        ))
    }
}
