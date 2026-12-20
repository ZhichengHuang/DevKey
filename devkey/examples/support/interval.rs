//! One bounded interval between explicit status requests. Keep only the
//! lock signal, never a timestamp log, desktop contents or a session ID.
use super::pause::{GAP, POLL, Sample};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

const LIMIT: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Interval {
    active: Option<Active>,
    stopped: Option<&'static str>,
    saw_lock: bool,
    saw_clear: bool,
}

struct Active {
    deadline: Duration,
    last_start: Duration,
    last_end: Duration,
    next: Instant,
}

fn now() -> Option<Duration> {
    devkey::continuous_time().ok()
}

impl Interval {
    pub(super) fn next(&self) -> Option<Instant> {
        self.active.as_ref().map(|a| a.next)
    }

    fn stop(&mut self, reason: &'static str) {
        self.active = None;
        self.stopped = Some(reason);
    }

    fn valid_start(&mut self, start: Option<Duration>) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        if start.is_some_and(|t| t >= active.deadline) {
            self.stop("expired");
        } else if start.is_none_or(|t| t < active.last_end || t - active.last_start > GAP) {
            self.stop("interrupted");
        }
        self.active.is_some()
    }

    fn record(&mut self, start: Option<Duration>, sample: Sample, end: Option<Duration>) {
        if !self.valid_start(start) {
            return;
        }
        let (Some(active), Some(start), Some((_, locked)), Some(end)) =
            (self.active.as_mut(), start, sample, end)
        else {
            return self.stop("interrupted");
        };
        if end < start || end - active.last_start > GAP {
            return self.stop("interrupted");
        }
        if end >= active.deadline {
            return self.stop("expired");
        }
        self.saw_lock |= locked;
        self.saw_clear |= !locked;
        active.last_start = start;
        active.last_end = end;
        active.next = Instant::now() + POLL;
    }

    // After a clear or any break in coverage, a previous locked result
    // cannot justify waiting. A new lock needs a fresh status request.
    pub(super) fn tick(&mut self, read: &mut impl FnMut() -> Sample) -> bool {
        let start = now();
        if self.valid_start(start) {
            self.record(start, read(), now());
        }
        self.active.is_some() && !self.saw_clear
    }

    // An explicit status or an already running wait may still read the
    // current screen when idle monitoring has ended.
    pub(super) fn read(&mut self, read: &mut impl FnMut() -> Sample) -> Sample {
        if self.active.is_none() {
            return read();
        }
        let start = now();
        let sample = read();
        self.record(start, sample, now());
        sample
    }

    pub(super) fn report(&mut self, snapshot: &mut Value, stable: Sample) {
        self.finish(snapshot, stable, now());
    }

    fn finish(&mut self, snapshot: &mut Value, stable: Sample, at: Option<Duration>) {
        self.valid_start(at);
        let next = at.zip(stable).and_then(|(at, (_, locked))| {
            Some(Self {
                active: Some(Active {
                    deadline: at.checked_add(LIMIT)?,
                    last_start: at,
                    last_end: at,
                    next: Instant::now() + POLL,
                }),
                saw_lock: locked,
                saw_clear: !locked,
                ..Self::default()
            })
        });
        let coverage = if next.is_none() {
            "interrupted"
        } else if self.active.is_some() {
            "sampled"
        } else {
            self.stopped.unwrap_or("firstCheck")
        };
        snapshot["interval"] = json!(coverage);
        snapshot["lockObserved"] = json!(self.saw_lock);
        *self = next.unwrap_or_else(|| Self {
            stopped: Some("interrupted"),
            ..Self::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const CLEAR: Sample = Some((5, false));
    const LOCK: Sample = Some((5, true));

    #[test]
    fn expired_or_interrupted_intervals_never_claim_continuity() {
        let seconds = Duration::from_secs;
        for (start, sample, end, expected) in [
            (None, CLEAR, Some(seconds(1)), "interrupted"),
            (Some(seconds(2)), CLEAR, None, "interrupted"),
            (Some(seconds(1)), None, Some(seconds(1)), "interrupted"),
            (Some(seconds(1)), CLEAR, Some(seconds(3)), "interrupted"),
            (Some(seconds(2)), CLEAR, Some(seconds(1)), "interrupted"),
            (Some(seconds(3)), CLEAR, Some(seconds(3)), "interrupted"),
            (Some(LIMIT), CLEAR, Some(LIMIT), "expired"),
        ] {
            let mut snapshot = json!({});
            let mut interval = Interval::default();
            interval.finish(&mut snapshot, CLEAR, Some(Duration::ZERO));
            assert_eq!(snapshot["interval"], "firstCheck");
            interval.record(start, sample, end);
            assert!(interval.next().is_none());
            assert!(!interval.tick(&mut || panic!("idle watch must stop")));
            interval.finish(&mut snapshot, CLEAR, Some(seconds(301)));
            assert_eq!(snapshot["interval"], expected);
            assert!(interval.next().is_some());
        }
    }

    #[test]
    fn samples_do_not_extend_the_deadline_or_erase_a_lock() {
        let mut view = json!({});
        let mut interval = Interval::default();
        interval.finish(&mut view, CLEAR, Some(Duration::ZERO));
        for i in 1..300 {
            let t = Some(Duration::from_secs(i));
            interval.record(t, if i == 7 { LOCK } else { CLEAR }, t);
        }
        interval.record(Some(LIMIT - POLL), CLEAR, Some(LIMIT));
        assert!(interval.next().is_none());
        interval.finish(&mut view, CLEAR, Some(LIMIT));
        assert_eq!(view, json!({"interval":"expired","lockObserved":true}));
        interval.finish(&mut view, CLEAR, Some(LIMIT + POLL));
        assert_eq!(view, json!({"interval":"sampled","lockObserved":false}));
    }
}
