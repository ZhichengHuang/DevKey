//! Observe one explicitly selected or default file keychain alongside a build. A lock
//! signal is context, not a reason to assume a keychain was locked.
use super::{SigningProbe, default_file, keychain::State, locked, pause};
use serde_json::{Value, json};
use std::{io::Write, time::Duration};

const RECHECK: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Purpose {
    FirstLock,
    Review,
    Cycle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Source {
    Selected,
    DefaultFile,
}

impl Source {
    pub(super) fn pin(self) -> SigningProbe {
        match self {
            Self::Selected => SigningProbe::configured(),
            Self::DefaultFile => default_file::pin(),
        }
    }
}

#[derive(Default)]
struct Review {
    since: Option<Duration>,
    saw_file_lock: bool,
    cycle: Option<Cycle>,
    recheck: Option<Recheck>,
}

// Start a new, uninterrupted window only after joint stability. A later
// lock ends this check, even if the screen or file immediately clears.
#[derive(Default)]
struct Recheck {
    started: Option<Duration>,
}

// Retain the first return separately from the eventual joint reading.
// Never infer the state of the file from a desktop transition.
#[derive(Default)]
struct Cycle {
    locked_together: bool,
    first_return: Option<State>,
    relocked: bool,
}

pub(super) enum Step {
    Continue(Duration, Option<Value>),
    End(u8, Value),
}

pub(super) struct Watch {
    source: Source,
    start: Duration,
    deadline: Duration,
    previous: Duration,
    end: Duration,
    session: Option<u32>,
    review: Option<Review>,
    first_lock_ms: Option<u64>,
    last: Option<(&'static str, State)>,
}

fn now() -> Option<Duration> {
    devkey::continuous_time().ok()
}

impl Watch {
    pub(super) fn start(
        seconds: u64,
        purpose: Purpose,
        source: Source,
        recheck: bool,
    ) -> Option<Self> {
        Self::new(now()?, seconds, purpose, source, recheck)
    }

    fn new(
        start: Duration,
        seconds: u64,
        purpose: Purpose,
        source: Source,
        recheck: bool,
    ) -> Option<Self> {
        if recheck && (purpose == Purpose::FirstLock || seconds < 20) {
            return None;
        }
        Some(Self {
            source,
            start,
            deadline: start.checked_add(Duration::from_secs(seconds))?,
            previous: start,
            end: start,
            session: None,
            review: (purpose != Purpose::FirstLock).then(|| Review {
                cycle: (purpose == Purpose::Cycle).then(Cycle::default),
                recheck: recheck.then(Recheck::default),
                ..Review::default()
            }),
            first_lock_ms: None,
            last: None,
        })
    }

    pub(super) fn is_review(&self) -> bool {
        self.review.is_some()
    }

    fn report(&self, event: &str) -> Value {
        let field = match self.source {
            Source::Selected => "signingKeychain",
            Source::DefaultFile => "defaultFileKeychain",
        };
        let last = self.last.map(|(screen, state)| {
            json!({
                "elapsedMs": (self.end - self.start).as_millis() as u64,
                "screen": screen, (field): state
            })
        });
        let mut row = json!({"event": event, "lastSample": last, "firstScreenLockMs": self.first_lock_ms,
               "signingTested": false, "uiTested": false, "resumeAllowed": false});
        if let Some(review) = &self.review {
            row["keychainLockObserved"] = json!(review.saw_file_lock);
            if let Some(recheck) = &review.recheck {
                row["recheckSeconds"] = json!(RECHECK.as_secs());
                row["recheckStartedMs"] =
                    json!(recheck.started.map(|t| (t - self.start).as_millis() as u64));
            }
            if let Some(cycle) = &review.cycle {
                row["keychainLockedWithScreen"] = json!(cycle.locked_together);
                row["keychainAtFirstReturn"] = json!(cycle.first_return);
                row["screenRelocked"] = json!(cycle.relocked);
            }
        }
        row
    }

    pub(super) fn poll(
        &mut self,
        read: &mut impl FnMut() -> pause::Sample,
        probe: &mut SigningProbe,
    ) -> Step {
        let source = self.source;
        self.step(now, read, || match source {
            Source::Selected => probe.read(),
            Source::DefaultFile => default_file::read(probe),
        })
    }

    fn step(
        &mut self,
        mut clock: impl FnMut() -> Option<Duration>,
        mut read: impl FnMut() -> pause::Sample,
        chain: impl FnOnce() -> State,
    ) -> Step {
        let interrupted = || Step::End(3, self.report("interrupted"));
        let Some(begin) = clock() else {
            return interrupted();
        };
        if begin < self.end || begin - self.previous > pause::GAP {
            return interrupted();
        }
        if begin >= self.deadline {
            return Step::End(4, self.report("timeout"));
        }
        // Only the first-lock watch can fall back to file-only observation.
        // Never adopt a session that appears later.
        let before = if self.last.is_none() || self.session.is_some() {
            read()
        } else {
            None
        };
        if (self.review.is_some() && before.is_none())
            || (self.session.is_some() && before.map(|s| s.0) != self.session)
        {
            return interrupted();
        }
        let state = chain();
        let after = before.and_then(|_| read());
        let Some(end) = clock() else {
            return interrupted();
        };
        if end < begin
            || end - self.previous > pause::GAP
            || end >= self.deadline
            || before.map(|s| s.0) != after.map(|s| s.0)
        {
            return interrupted();
        }
        let screen = match before.filter(|_| before == after) {
            Some((_, true)) => "locked",
            Some((_, false)) => "noLockSignal",
            None => "unknown",
        };
        self.session = before.map(|s| s.0);
        self.previous = begin;
        self.end = end;
        if screen == "locked" {
            self.first_lock_ms
                .get_or_insert((end - self.start).as_millis() as u64);
        }
        let previous = self.last.replace((screen, state));
        if let Some(review) = &mut self.review {
            if !matches!(state, State::Locked | State::Unlocked) {
                return Step::End(3, self.report("interrupted"));
            }
            review.saw_file_lock |= state == State::Locked;
            if let Some(cycle) = &mut review.cycle {
                match screen {
                    "locked" => {
                        cycle.locked_together |= state == State::Locked;
                        cycle.relocked |= cycle.first_return.is_some();
                    }
                    "noLockSignal" if self.first_lock_ms.is_some() => {
                        cycle.first_return.get_or_insert(state);
                    }
                    _ => {}
                }
                if previous.is_none() && (screen != "noLockSignal" || state != State::Unlocked) {
                    return Step::End(3, self.report("baselineRequired"));
                }
            }
            // Bracket each file read with matching console observations.
            // A transition inside the read also breaks the joint window.
            // A quiet desktop at startup can never complete a cycle.
            let eligible = review.cycle.is_none() || self.first_lock_ms.is_some();
            let clear = screen == "noLockSignal" && state == State::Unlocked;
            if let Some(started) = review.recheck.as_ref().and_then(|r| r.started) {
                if screen == "unknown" {
                    return Step::End(3, self.report("interrupted"));
                }
                if !clear {
                    return Step::End(2, self.report("recheckFailed"));
                }
                if begin - started >= RECHECK {
                    return Step::End(0, self.report("reviewRequired"));
                }
            } else if eligible && clear {
                if begin.saturating_sub(*review.since.get_or_insert(end)) >= pause::STABLE {
                    let Some(recheck) = &mut review.recheck else {
                        return Step::End(0, self.report("reviewRequired"));
                    };
                    recheck.started = Some(end);
                    return Step::Continue(
                        POLL.min(self.deadline - end),
                        Some(self.report("rechecking")),
                    );
                }
            } else {
                review.since = None;
            }
            let notice = match previous {
                None if !eligible => Some(self.report("waitingForLock")),
                None => Some(self.report("waitingForReview")),
                Some(old) if old != (screen, state) => Some(self.report("sampleChanged")),
                _ => None,
            };
            return Step::Continue(POLL.min(self.deadline - end), notice);
        }
        match state {
            State::Locked => Step::End(2, self.report("keychainLocked")),
            State::Unlocked => {
                let notice = match previous {
                    None => Some(self.report("watching")),
                    Some((old, _)) if old != screen => Some(self.report("screenChanged")),
                    _ => None,
                };
                Step::Continue(POLL.min(self.deadline - end), notice)
            }
            _ => Step::End(3, self.report("interrupted")),
        }
    }
}

pub(super) fn run(
    seconds: u64,
    purpose: Purpose,
    source: Source,
    recheck: bool,
) -> Result<u8, &'static str> {
    let uid = pause::operator()?;
    let mut probe = source.pin();
    let mut watch = Watch::start(seconds, purpose, source, recheck).ok_or("无法核对观察时间。")?;
    let mut out = std::io::stdout().lock();
    let mut emit = |row: Value| {
        writeln!(out, "{row}")
            .and_then(|_| out.flush())
            .map_err(|_| "钥匙串观察输出中断。")
    };
    loop {
        match watch.poll(&mut || locked::current(uid), &mut probe) {
            Step::Continue(delay, notice) => {
                if let Some(row) = notice {
                    emit(row)?;
                }
                std::thread::sleep(delay);
            }
            Step::End(code, row) => {
                emit(row)?;
                return Ok(code);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: pause::Sample = Some((973847, false));
    const LOCK: pause::Sample = Some((973847, true));
    fn watch() -> Watch {
        Watch::new(
            Duration::ZERO,
            10,
            Purpose::FirstLock,
            Source::Selected,
            false,
        )
        .unwrap()
    }

    fn sample(w: &mut Watch, start: u64, end: u64, screen: pause::Sample, state: State) -> Step {
        let mut clock = [start, end].into_iter();
        w.step(
            || clock.next().map(Duration::from_millis),
            || screen,
            || state,
        )
    }

    fn rechecking(source: Source, purpose: Purpose, seconds: u64) -> Watch {
        let mut w = Watch::new(Duration::ZERO, seconds, purpose, source, true).unwrap();
        // Simulate a desktop returning before the file is unlocked.
        for (t, screen, file) in [
            (0, CLEAR, State::Unlocked),
            (500, LOCK, State::Unlocked),
            (1000, CLEAR, State::Locked),
            (1500, CLEAR, State::Unlocked),
            (2500, CLEAR, State::Unlocked),
            (3500, CLEAR, State::Unlocked),
        ] {
            assert!(matches!(
                sample(&mut w, t, t + 10, screen, file),
                Step::Continue(..)
            ));
        }
        let Step::Continue(_, Some(row)) = sample(&mut w, 3510, 3520, CLEAR, State::Unlocked)
        else {
            panic!()
        };
        assert_eq!(row["event"], "rechecking");
        assert_eq!(row["recheckSeconds"], 15);
        assert_eq!(row["recheckStartedMs"], 3520);
        if purpose == Purpose::Cycle {
            assert_eq!(row["keychainAtFirstReturn"], "locked");
        }
        for t in (4000..=18500).step_by(500) {
            assert!(matches!(
                sample(&mut w, t, t + 10, CLEAR, State::Unlocked),
                Step::Continue(_, None)
            ));
        }
        w
    }

    #[test]
    fn recheck_requires_full_window_and_catches_final_screen_or_file_relock() {
        for source in [Source::Selected, Source::DefaultFile] {
            for purpose in [Purpose::Cycle, Purpose::Review] {
                for (screen, file, code) in [
                    (LOCK, State::Unlocked, 2),
                    (CLEAR, State::Locked, 2),
                    (LOCK, State::Locked, 2),
                    (CLEAR, State::Unlocked, 0),
                ] {
                    let mut w = rechecking(source, purpose, 20);
                    let Step::End(actual, row) = sample(&mut w, 18520, 18530, screen, file) else {
                        panic!()
                    };
                    assert_eq!(actual, code);
                    assert_eq!(
                        row["event"],
                        if code == 0 {
                            "reviewRequired"
                        } else {
                            "recheckFailed"
                        }
                    );
                    assert_eq!(
                        row["lastSample"]["screen"],
                        if screen == LOCK {
                            "locked"
                        } else {
                            "noLockSignal"
                        }
                    );
                    let field = if source == Source::Selected {
                        "signingKeychain"
                    } else {
                        "defaultFileKeychain"
                    };
                    assert_eq!(row["lastSample"][field], json!(file));
                    assert_eq!(row["recheckStartedMs"], 3520);
                    assert_eq!(row["resumeAllowed"], false);
                    if purpose == Purpose::Cycle {
                        assert_eq!(row["screenRelocked"], screen == LOCK);
                        assert_eq!(row["keychainAtFirstReturn"], "locked");
                    }
                }
            }
        }
    }

    #[test]
    fn recheck_does_not_extend_deadline_or_accept_ambiguous_samples() {
        let start = || rechecking(Source::Selected, Purpose::Review, 20);
        for (t, screen, state, code) in [
            (18520, None, State::Unlocked, 3),
            (18520, Some((42, false)), State::Unlocked, 3),
            (18520, CLEAR, State::Invalid, 3),
            (18509, CLEAR, State::Unlocked, 3),
            (20000, CLEAR, State::Unlocked, 4),
        ] {
            let Step::End(actual, row) = sample(&mut start(), t, t, screen, state) else {
                panic!()
            };
            assert_eq!(actual, code);
            assert_eq!(
                row["event"],
                if code == 4 { "timeout" } else { "interrupted" }
            );
            assert_eq!(row["resumeAllowed"], false);
        }
        let mut readings = [CLEAR, LOCK].into_iter();
        let Step::End(3, row) = start().step(
            || Some(Duration::from_secs(19)),
            || readings.next().unwrap(),
            || State::Unlocked,
        ) else {
            panic!()
        };
        assert_eq!(row["event"], "interrupted");
        assert_eq!(row["lastSample"]["screen"], "unknown");
        let mut w = Watch::new(
            Duration::ZERO,
            60,
            Purpose::Review,
            Source::DefaultFile,
            true,
        )
        .unwrap();
        for t in [0, 1000, 2000] {
            assert!(matches!(
                sample(&mut w, t, t, CLEAR, State::Unlocked),
                Step::Continue(..)
            ));
        }
        assert!(matches!(
            sample(&mut w, 4001, 4001, CLEAR, State::Unlocked),
            Step::End(3, _)
        ));
    }

    fn cycle(source: Source) -> Watch {
        Watch::new(Duration::ZERO, 10, Purpose::Cycle, source, false).unwrap()
    }

    #[test]
    fn cycle_requires_a_clear_baseline_and_an_actual_screen_lock() {
        for source in [Source::Selected, Source::DefaultFile] {
            for (screen, file) in [
                (LOCK, State::Unlocked),
                (CLEAR, State::Locked),
                (LOCK, State::Locked),
            ] {
                let Step::End(3, row) = sample(&mut cycle(source), 0, 0, screen, file) else {
                    panic!()
                };
                assert_eq!(row["event"], "baselineRequired");
                assert_eq!(
                    row["keychainLockedWithScreen"],
                    screen == LOCK && file == State::Locked
                );
            }
            let mut w = cycle(source);
            for t in (0..10000).step_by(1000) {
                let state = if t == 4000 {
                    State::Locked
                } else {
                    State::Unlocked
                };
                let Step::Continue(_, notice) = sample(&mut w, t, t, CLEAR, state) else {
                    panic!()
                };
                if t == 0 {
                    assert_eq!(notice.unwrap()["event"], "waitingForLock");
                }
            }
            let Step::End(4, row) = sample(&mut w, 10000, 10000, CLEAR, State::Unlocked) else {
                panic!()
            };
            assert_eq!(row["event"], "timeout");
            assert_eq!(row["keychainLockObserved"], true);
            assert_eq!(row["keychainLockedWithScreen"], false);
            assert!(row["firstScreenLockMs"].is_null() && row["keychainAtFirstReturn"].is_null());
        }
    }

    #[test]
    fn cycle_preserves_first_return_and_restarts_stability_on_relock() {
        for source in [Source::Selected, Source::DefaultFile] {
            let mut w = cycle(source);
            for (time, screen, file) in [
                (0, CLEAR, State::Unlocked),
                (500, LOCK, State::Unlocked),
                (1000, LOCK, State::Locked),
                (1500, CLEAR, State::Locked),
                (2000, CLEAR, State::Unlocked),
                (3000, CLEAR, State::Unlocked),
                (3500, LOCK, State::Unlocked),
                (4000, CLEAR, State::Unlocked),
                (5000, CLEAR, State::Unlocked),
                (6000, CLEAR, State::Unlocked),
            ] {
                assert!(matches!(
                    sample(&mut w, time, time + 10, screen, file),
                    Step::Continue(..)
                ));
            }
            let Step::End(0, row) = sample(&mut w, 6010, 6020, CLEAR, State::Unlocked) else {
                panic!()
            };
            let field = if source == Source::DefaultFile {
                "defaultFileKeychain"
            } else {
                "signingKeychain"
            };
            assert_eq!(
                row,
                json!({"event":"reviewRequired","firstScreenLockMs":510,
                "keychainLockObserved":true,"keychainLockedWithScreen":true,
                "keychainAtFirstReturn":"locked","screenRelocked":true,
                "lastSample":{"elapsedMs":6020,"screen":"noLockSignal",(field):"unlocked"},
                "signingTested":false,"uiTested":false,"resumeAllowed":false})
            );
        }
    }

    #[test]
    fn cycle_rejects_lost_context_and_skips_ambiguous_return_samples() {
        let start = || {
            let mut w = cycle(Source::Selected);
            sample(&mut w, 0, 0, CLEAR, State::Unlocked);
            sample(&mut w, 500, 500, LOCK, State::Unlocked);
            w
        };
        for (t, screen, state) in [
            (1000, None, State::Unlocked),
            (1000, Some((4, false)), State::Unlocked),
            (1000, CLEAR, State::Invalid),
            (2501, CLEAR, State::Unlocked),
        ] {
            let Step::End(3, row) = sample(&mut start(), t, t, screen, state) else {
                panic!()
            };
            assert_eq!(row["event"], "interrupted");
            assert!(row["keychainAtFirstReturn"].is_null());
        }
        let mut w = start();
        let mut readings = [LOCK, CLEAR].into_iter();
        let Step::Continue(_, Some(row)) = w.step(
            || Some(Duration::from_secs(1)),
            || readings.next().unwrap(),
            || State::Locked,
        ) else {
            panic!()
        };
        assert_eq!(row["lastSample"]["screen"], "unknown");
        assert!(row["keychainAtFirstReturn"].is_null());
        for t in [1500, 2500] {
            assert!(matches!(
                sample(&mut w, t, t, CLEAR, State::Unlocked),
                Step::Continue(..)
            ));
        }
        let Step::End(0, row) = sample(&mut w, 3500, 3500, CLEAR, State::Unlocked) else {
            panic!()
        };
        assert_eq!(row["keychainAtFirstReturn"], "unlocked");
        assert_eq!(row["keychainLockedWithScreen"], false);
        assert_eq!(row["screenRelocked"], false);
    }

    fn review() -> Watch {
        Watch::new(Duration::ZERO, 10, Purpose::Review, Source::Selected, false).unwrap()
    }

    #[test]
    fn default_file_lock_is_independent_of_screen_and_never_claims_signing() {
        let start =
            |purpose| Watch::new(Duration::ZERO, 10, purpose, Source::DefaultFile, false).unwrap();
        let mut first = start(Purpose::FirstLock);
        let Step::Continue(_, Some(baseline)) = sample(&mut first, 0, 10, LOCK, State::Unlocked)
        else {
            panic!()
        };
        assert_eq!(baseline["lastSample"]["defaultFileKeychain"], "unlocked");
        let Step::End(2, row) = sample(&mut first, 500, 510, CLEAR, State::Locked) else {
            panic!()
        };
        assert_eq!(
            row,
            json!({"event":"keychainLocked","firstScreenLockMs":10,
            "lastSample":{"elapsedMs":510,"screen":"noLockSignal","defaultFileKeychain":"locked"},
            "signingTested":false,"uiTested":false,"resumeAllowed":false})
        );
        let mut review = start(Purpose::Review);
        for (t, screen, state) in [
            (0, CLEAR, State::Locked),
            (500, LOCK, State::Unlocked),
            (1000, CLEAR, State::Unlocked),
            (2000, CLEAR, State::Unlocked),
            (2500, CLEAR, State::Locked),
            (3000, CLEAR, State::Unlocked),
            (4000, CLEAR, State::Unlocked),
            (5000, CLEAR, State::Unlocked),
        ] {
            assert!(matches!(
                sample(&mut review, t, t + 10, screen, state),
                Step::Continue(..)
            ));
        }
        let Step::End(0, row) = sample(&mut review, 5010, 5020, CLEAR, State::Unlocked) else {
            panic!()
        };
        assert_eq!(
            row,
            json!({"event":"reviewRequired","firstScreenLockMs":510,"keychainLockObserved":true,
            "lastSample":{"elapsedMs":5020,"screen":"noLockSignal","defaultFileKeychain":"unlocked"},
            "signingTested":false,"uiTested":false,"resumeAllowed":false})
        );
        let mut missing = start(Purpose::Review);
        assert!(matches!(
            sample(&mut missing, 0, 10, None, State::Unlocked),
            Step::End(3, _)
        ));
    }

    #[test]
    fn review_restarts_on_either_lock_and_excludes_boundary_reads() {
        let mut w = review();
        for (t, screen, state) in [
            (0, LOCK, State::Unlocked),
            (500, CLEAR, State::Locked),
            (1000, CLEAR, State::Unlocked),
            (2000, CLEAR, State::Unlocked),
            (2500, LOCK, State::Unlocked),
            (3000, CLEAR, State::Unlocked),
            (4000, CLEAR, State::Unlocked),
            (4500, CLEAR, State::Locked),
            (5000, CLEAR, State::Unlocked),
            (6000, CLEAR, State::Unlocked),
            (7000, CLEAR, State::Unlocked),
        ] {
            let Step::Continue(_, notice) = sample(&mut w, t, t + 10, screen, state) else {
                panic!("premature completion at {t}")
            };
            if t == 0 {
                assert_eq!(notice.unwrap()["event"], "waitingForReview");
            } else if t == 2500 || t == 4500 {
                assert_eq!(notice.unwrap()["event"], "sampleChanged");
            }
        }
        let Step::End(0, row) = sample(&mut w, 7010, 7020, CLEAR, State::Unlocked) else {
            panic!()
        };
        assert_eq!(
            row,
            json!({"event":"reviewRequired", "firstScreenLockMs":10,
            "keychainLockObserved":true,
            "lastSample":{"elapsedMs":7020,"screen":"noLockSignal","signingKeychain":"unlocked"},
            "signingTested":false,"uiTested":false,"resumeAllowed":false})
        );
    }

    #[test]
    fn review_never_falls_back_to_a_file_or_a_new_console() {
        let Step::End(3, row) = review().step(|| Some(Duration::ZERO), || None, || panic!()) else {
            panic!()
        };
        assert!(row["lastSample"].is_null());
        for changed in [None, Some((27, false))] {
            for after in [false, true] {
                let mut w = review();
                sample(&mut w, 0, 0, CLEAR, State::Unlocked);
                sample(&mut w, 1000, 1000, CLEAR, State::Unlocked);
                let mut readings = [if after { CLEAR } else { changed }, changed].into_iter();
                let Step::End(3, row) = w.step(
                    || Some(Duration::from_secs(2)),
                    || readings.next().unwrap(),
                    || {
                        assert!(after);
                        State::Unlocked
                    },
                ) else {
                    panic!()
                };
                assert_eq!(row["event"], "interrupted");
                assert_eq!(row["lastSample"]["elapsedMs"], 1000);
            }
        }
        let mut w = review();
        sample(&mut w, 0, 0, CLEAR, State::Unlocked);
        sample(&mut w, 1000, 1000, CLEAR, State::Unlocked);
        let mut readings = [LOCK, CLEAR].into_iter();
        assert!(matches!(
            w.step(
                || Some(Duration::from_secs(2)),
                || readings.next().unwrap(),
                || State::Unlocked
            ),
            Step::Continue(..)
        ));
        for t in [2500, 3500, 4000] {
            assert!(matches!(
                sample(&mut w, t, t, CLEAR, State::Unlocked),
                Step::Continue(..)
            ));
        }
        assert!(matches!(
            sample(&mut w, 4500, 4500, CLEAR, State::Unlocked),
            Step::End(0, _)
        ));
    }

    #[test]
    fn review_rejects_lost_files_sleep_and_late_samples() {
        for state in [State::Invalid, State::Unavailable, State::NotSelected] {
            let mut w = review();
            sample(&mut w, 0, 0, CLEAR, State::Unlocked);
            assert!(matches!(
                sample(&mut w, 500, 510, CLEAR, state),
                Step::End(3, _)
            ));
        }
        let mut w = review();
        sample(&mut w, 0, 0, CLEAR, State::Unlocked);
        assert!(matches!(
            sample(&mut w, 2000, 2001, CLEAR, State::Unlocked),
            Step::End(3, _)
        ));
        for at in [9999, 10000] {
            let mut w = review();
            for t in (0..8000).step_by(1000) {
                assert!(matches!(
                    sample(&mut w, t, t, LOCK, State::Unlocked),
                    Step::Continue(..)
                ));
            }
            for t in [7999, 9000] {
                assert!(matches!(
                    sample(&mut w, t, t, CLEAR, State::Unlocked),
                    Step::Continue(..)
                ));
            }
            let Step::End(code, row) = sample(&mut w, at, 10000, CLEAR, State::Unlocked) else {
                panic!()
            };
            assert_eq!(code, if at == 10000 { 4 } else { 3 });
            assert_eq!(row["lastSample"]["elapsedMs"], 9000);
            assert_eq!(row["resumeAllowed"], false);
        }
    }

    #[test]
    fn screen_lock_is_retained_without_ending_the_file_watch() {
        let mut w = watch();
        let Step::Continue(_, Some(start)) = sample(&mut w, 0, 10, CLEAR, State::Unlocked) else {
            panic!()
        };
        assert_eq!(start["event"], "watching");
        assert_eq!(start["lastSample"]["screen"], "noLockSignal");
        assert!(start["firstScreenLockMs"].is_null());
        let Step::Continue(_, Some(change)) = sample(&mut w, 510, 525, LOCK, State::Unlocked)
        else {
            panic!()
        };
        assert_eq!(change["event"], "screenChanged");
        assert_eq!(change["lastSample"]["screen"], "locked");
        assert!(matches!(
            sample(&mut w, 1030, 1040, LOCK, State::Unlocked),
            Step::Continue(_, None)
        ));
        let Step::End(2, report) = sample(&mut w, 1540, 1555, CLEAR, State::Locked) else {
            panic!()
        };
        assert_eq!(
            report,
            json!({"event":"keychainLocked","firstScreenLockMs":525,
            "lastSample":{"elapsedMs":1555,"screen":"noLockSignal","signingKeychain":"locked"},
            "signingTested":false,"uiTested":false,"resumeAllowed":false})
        );
    }

    #[test]
    fn missing_or_changing_console_never_attributes_a_lock_to_another_user() {
        let mut w = watch();
        assert!(matches!(
            sample(&mut w, 0, 1, None, State::Unlocked),
            Step::Continue(..)
        ));
        let Step::End(2, row) = w.step(|| Some(POLL), || panic!(), || State::Locked) else {
            panic!()
        };
        assert_eq!(row["lastSample"]["screen"], "unknown");
        assert!(row["firstScreenLockMs"].is_null());
        for switched in [None, Some((2, true))] {
            let mut w = watch();
            sample(&mut w, 0, 1, CLEAR, State::Unlocked);
            let Step::End(3, row) = w.step(|| Some(POLL), || switched, || panic!()) else {
                panic!()
            };
            assert_eq!(row["lastSample"]["elapsedMs"], 1);
            let mut reads = [CLEAR, switched].into_iter();
            let Step::End(3, row) =
                watch().step(|| Some(POLL), || reads.next().unwrap(), || State::Locked)
            else {
                panic!()
            };
            assert!(row["lastSample"].is_null());
        }
        let mut reads = [CLEAR, LOCK].into_iter();
        let Step::End(2, row) =
            watch().step(|| Some(POLL), || reads.next().unwrap(), || State::Locked)
        else {
            panic!()
        };
        assert_eq!(row["lastSample"]["screen"], "unknown");
        assert!(row["firstScreenLockMs"].is_null());
    }

    #[test]
    fn file_loss_deadlines_and_gaps_never_publish_a_late_lock() {
        for state in [State::Invalid, State::Unavailable, State::NotSelected] {
            let Step::End(3, row) = sample(&mut watch(), 0, 1, CLEAR, state) else {
                panic!()
            };
            assert_eq!(row["lastSample"]["signingKeychain"], json!(state));
            assert_eq!(row["event"], "interrupted");
        }
        for (begin, end) in [(2001, 2001), (510, 2001), (9, 55), (90, 89)] {
            let mut w = watch();
            sample(&mut w, 0, 10, CLEAR, State::Unlocked);
            let Step::End(3, row) = sample(&mut w, begin, end, LOCK, State::Locked) else {
                panic!()
            };
            assert!(row["firstScreenLockMs"].is_null());
            assert_eq!(row["lastSample"]["signingKeychain"], "unlocked");
        }
        assert!(
            Watch::new(
                Duration::MAX,
                10,
                Purpose::FirstLock,
                Source::Selected,
                false
            )
            .is_none()
        );
        assert!(matches!(
            watch().step(|| None, || panic!(), || panic!()),
            Step::End(3, _)
        ));
        for overrun in [true, false] {
            let mut w = watch();
            for t in (0..=9000).step_by(1000) {
                assert!(matches!(
                    sample(&mut w, t, t, CLEAR, State::Unlocked),
                    Step::Continue(..)
                ));
            }
            if overrun {
                let Step::End(3, row) = sample(&mut w, 9700, 10000, LOCK, State::Locked) else {
                    panic!()
                };
                assert_eq!(row["lastSample"]["elapsedMs"], 9000);
            } else {
                let Step::Continue(delay, None) =
                    sample(&mut w, 9700, 9800, CLEAR, State::Unlocked)
                else {
                    panic!()
                };
                assert_eq!(delay, Duration::from_millis(200));
                let Step::End(4, row) =
                    w.step(|| Some(Duration::from_secs(10)), || panic!(), || panic!())
                else {
                    panic!()
                };
                assert_eq!(row["event"], "timeout");
                assert_eq!(row["lastSample"]["elapsedMs"], 9800);
                assert_eq!(row["resumeAllowed"], false);
            }
        }
    }
}
