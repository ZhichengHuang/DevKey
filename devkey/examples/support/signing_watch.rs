//! Observe one operator-selected signing file alongside a build. A lock
//! signal is context, not a reason to assume a keychain was locked.
use super::{SigningProbe, keychain::State, locked, pause};
use serde_json::{Value, json};
use std::{io::Write, time::Duration};

const POLL: Duration = Duration::from_millis(500);

pub(super) enum Step {
    Continue(Duration, Option<Value>),
    End(u8, Value),
}

pub(super) struct Watch {
    start: Duration,
    deadline: Duration,
    previous: Duration,
    end: Duration,
    session: Option<u32>,
    first_lock_ms: Option<u64>,
    last: Option<(&'static str, State)>,
}

fn now() -> Option<Duration> {
    devkey::continuous_time().ok()
}

impl Watch {
    pub(super) fn start(seconds: u64) -> Option<Self> {
        Self::new(now()?, seconds)
    }

    fn new(start: Duration, seconds: u64) -> Option<Self> {
        Some(Self {
            start,
            deadline: start.checked_add(Duration::from_secs(seconds))?,
            previous: start,
            end: start,
            session: None,
            first_lock_ms: None,
            last: None,
        })
    }

    fn report(&self, event: &str) -> Value {
        let last = self.last.map(|(screen, state)| {
            json!({
                "elapsedMs": (self.end - self.start).as_millis() as u64,
                "screen": screen, "signingKeychain": state
            })
        });
        json!({"event": event, "lastSample": last, "firstScreenLockMs": self.first_lock_ms,
               "signingTested": false, "uiTested": false, "resumeAllowed": false})
    }

    pub(super) fn poll(
        &mut self,
        read: &mut impl FnMut() -> pause::Sample,
        probe: &mut SigningProbe,
    ) -> Step {
        self.step(now, read, || probe.read())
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
        // If no console is available initially, observe only the file.
        // Never adopt a session that appears later.
        let before = if self.last.is_none() || self.session.is_some() {
            read()
        } else {
            None
        };
        if self.session.is_some() && before.map(|s| s.0) != self.session {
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

pub(super) fn run(seconds: u64) -> Result<u8, &'static str> {
    let uid = pause::operator()?;
    let mut probe = SigningProbe::configured();
    let mut watch = Watch::start(seconds).ok_or("无法核对观察时间。")?;
    let mut out = std::io::stdout().lock();
    let mut emit = |row: Value| {
        writeln!(out, "{row}")
            .and_then(|_| out.flush())
            .map_err(|_| "签名观察输出中断。")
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
        Watch::new(Duration::ZERO, 10).unwrap()
    }

    fn sample(w: &mut Watch, start: u64, end: u64, screen: pause::Sample, state: State) -> Step {
        let mut clock = [start, end].into_iter();
        w.step(
            || clock.next().map(Duration::from_millis),
            || screen,
            || state,
        )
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
        assert!(Watch::new(Duration::MAX, 10).is_none());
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
