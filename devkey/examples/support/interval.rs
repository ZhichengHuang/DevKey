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
    // A stable no-lock status arms one event wait. Idle ticks never rearm it.
    can_wait: bool,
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

    pub(super) fn take_wait(&mut self) -> bool {
        std::mem::take(&mut self.can_wait)
    }

    // The wait observes the existing interval. It must not renew the
    // five-minute deadline, erase a transient lock or start a new interval.
    pub(super) fn interruption(
        &mut self,
        deadline: Duration,
        mut clock: impl FnMut() -> Option<Duration>,
        mut read: impl FnMut() -> Sample,
    ) -> Option<Value> {
        let start = clock();
        let mut at = start;
        if self.valid_start(start) && !self.saw_lock && start.is_some_and(|t| t < deadline) {
            let sample = read();
            at = clock();
            self.record(start, sample, at);
        }
        let event = if let Some(reason) = self.stopped {
            reason
        } else if self.active.is_none() || at.is_none() {
            "interrupted"
        } else if self.saw_lock {
            "lockObserved"
        } else if at.is_some_and(|t| t >= deadline) {
            "timeout"
        } else {
            return None;
        };
        Some(json!({"event":event,"lockObserved":self.saw_lock,
                    "uiTested":false,"resumeAllowed":false}))
    }

    pub(super) fn report(&mut self, snapshot: &mut Value, stable: Sample) {
        self.finish(snapshot, stable, now());
    }

    fn start(at: Option<Duration>, stable: Sample) -> Option<Self> {
        at.zip(stable).and_then(|(at, (_, locked))| {
            Some(Self {
                active: Some(Active {
                    deadline: at.checked_add(LIMIT)?,
                    last_start: at,
                    last_end: at,
                    next: Instant::now() + POLL,
                }),
                saw_lock: locked,
                saw_clear: !locked,
                can_wait: !locked,
                ..Self::default()
            })
        })
    }

    fn finish(&mut self, snapshot: &mut Value, stable: Sample, at: Option<Duration>) {
        self.valid_start(at);
        let next = Self::start(at, stable);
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

// Script-facing JSON lines. A missing first sample or a different session
// ends observation. Never print session IDs, invoke a command or resume UI.
pub(super) fn watch(
    limit: Duration,
    mut clock: impl FnMut() -> Option<Duration>,
    mut read: impl FnMut() -> Sample,
    mut sleep: impl FnMut(Duration),
    mut output: impl std::io::Write,
) -> std::io::Result<u8> {
    let start = clock();
    let first = start.and_then(|_| read());
    let mut interval = Interval::start(start, first).unwrap_or_default();
    let deadline = start.and_then(|t| t.checked_add(limit)).unwrap_or_default();
    let mut announced = false;
    loop {
        if let Some(report) = interval.interruption(deadline, &mut clock, || {
            let session = first?.0;
            read().filter(|s| s.0 == session)
        }) {
            writeln!(output, "{report}")?;
            output.flush()?;
            return Ok(match report["event"].as_str() {
                Some("lockObserved") => 2,
                Some("timeout") => 4,
                _ => 3,
            });
        }
        if !announced {
            let ready = json!({"event":"watching","uiTested":false,"resumeAllowed":false});
            writeln!(output, "{ready}")?;
            output.flush()?;
            announced = true;
        }
        sleep(POLL);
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
    #[test]
    fn event_wait_honors_both_deadlines_and_coverage_gaps() {
        let seconds = Duration::from_secs;
        let init = || {
            let mut interval = Interval::default();
            interval.finish(&mut json!({}), CLEAR, Some(Duration::ZERO));
            assert!(interval.take_wait());
            assert!(!interval.take_wait());
            interval
        };
        let mut interval = init();
        for n in 1..10 {
            assert!(
                interval
                    .interruption(seconds(10), || Some(seconds(n)), || CLEAR)
                    .is_none()
            );
        }
        assert_eq!(
            interval
                .interruption(seconds(10), || Some(seconds(10)), || panic!())
                .unwrap(),
            json!({"event":"timeout","lockObserved":false,"uiTested":false,"resumeAllowed":false})
        );
        assert!(interval.next().is_some());
        assert!(!interval.take_wait());
        for (at, expected) in [
            (Some(seconds(3)), "interrupted"),
            (None, "interrupted"),
            (Some(LIMIT), "expired"),
        ] {
            let mut interval = init();
            let report = interval
                .interruption(seconds(310), || at, || panic!())
                .unwrap();
            assert_eq!(report["event"], expected);
            assert!(interval.next().is_none());
            assert!(!interval.take_wait());
        }
        for (end, expected) in [
            (Some(seconds(2)), "timeout"),
            (Some(seconds(3)), "interrupted"),
            (None, "interrupted"),
        ] {
            let mut interval = init();
            let mut clock = [Some(seconds(1)), end].into_iter();
            let report = interval
                .interruption(seconds(2), || clock.next().unwrap(), || CLEAR)
                .unwrap();
            assert_eq!(report["event"], expected);
            assert_eq!(report["resumeAllowed"], false);
        }
        let mut interval = init();
        interval.record(Some(seconds(1)), LOCK, Some(seconds(1)));
        let report = interval
            .interruption(seconds(310), || Some(LIMIT), || panic!())
            .unwrap();
        assert_eq!(report["event"], "expired");
        assert_eq!(report["lockObserved"], true);
    }
    #[test]
    fn script_watch_reports_once_and_stops_on_the_original_console() {
        use std::cell::Cell;
        for (samples, event, code, started) in [
            (vec![None], "interrupted", 3, false),
            (vec![LOCK], "lockObserved", 2, false),
            (vec![CLEAR, LOCK], "lockObserved", 2, false),
            (vec![CLEAR, Some((9, false))], "interrupted", 3, false),
            (vec![CLEAR, CLEAR, None], "interrupted", 3, true),
            (vec![CLEAR, CLEAR, Some((9, true))], "interrupted", 3, true),
            (vec![CLEAR, CLEAR, CLEAR, LOCK], "lockObserved", 2, true),
            (vec![CLEAR; 41], "timeout", 4, true),
            (vec![CLEAR; 1201], "expired", 3, true),
        ] {
            let mut output = Vec::new();
            let at = Cell::new(Duration::ZERO);
            let limit = if event == "expired" {
                LIMIT
            } else {
                Duration::from_secs(10)
            };
            let mut samples = samples.into_iter();
            assert_eq!(
                watch(
                    limit,
                    || Some(at.get()),
                    || samples.next().unwrap(),
                    |d| at.set(at.get() + d),
                    &mut output
                )
                .unwrap(),
                code
            );
            assert!(samples.next().is_none());
            let lines = std::str::from_utf8(&output)
                .unwrap()
                .lines()
                .map(|v| serde_json::from_str::<Value>(v).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(lines.len(), if started { 2 } else { 1 });
            if started {
                assert_eq!(
                    lines[0],
                    json!({"event":"watching","uiTested":false,"resumeAllowed":false})
                );
            }
            assert_eq!(
                lines.last().unwrap(),
                &json!({"event":event,"lockObserved":event=="lockObserved","uiTested":false,"resumeAllowed":false})
            );
        }
        let mut out = Vec::new();
        assert_eq!(
            watch(LIMIT, || None, || panic!(), |_| panic!(), &mut out).unwrap(),
            3
        );
        let mut full = [0u8; 0];
        assert!(
            watch(
                LIMIT,
                || Some(Duration::ZERO),
                || CLEAR,
                |_| panic!(),
                &mut full[..]
            )
            .is_err()
        );
    }
}
