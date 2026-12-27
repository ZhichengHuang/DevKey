//! Optional observations from the build user's console while codesign runs.
//! No console call or thread join on the child supervision path.
use crate::{clock, console};
use std::{
    io::Write,
    sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError},
    thread,
    time::Duration,
};

const INTERVAL: Duration = Duration::from_millis(250);
const MAX_GAP: Duration = Duration::from_secs(2);

type Reading = Option<(u32, bool)>;
struct Sample {
    start: Duration,
    reading: Reading,
}

#[derive(Default)]
struct Trace {
    session: Option<u32>,
    last_start: Duration,
    last_end: Duration,
    locked: bool,
    saw_lock: bool,
    cleared: bool,
    relocked: bool,
}

impl Trace {
    fn record(&mut self, sample: Sample, end: Duration) -> Option<()> {
        let (session, locked) = sample.reading?;
        if session == 0
            || self.session.is_some_and(|id| session != id)
            || sample.start < self.last_end
            || end < sample.start
            || end.checked_sub(self.last_start)? > MAX_GAP
        {
            return None;
        }
        self.session = Some(session);
        self.last_start = sample.start;
        self.last_end = end;
        self.locked = locked;
        self.saw_lock |= locked;
        self.cleared |= self.saw_lock && !locked;
        self.relocked |= self.cleared && locked;
        Some(())
    }

    fn report(&self, now: Duration) -> Option<String> {
        if now < self.last_end || now.checked_sub(self.last_start)? > MAX_GAP {
            return None;
        }
        if self.session.is_none() {
            return Some("notSampled".into());
        }
        let last = if self.locked {
            "locked"
        } else {
            "noLockSignal"
        };
        Some(format!(
            "last={last} sawLock={} sawClearAfterLock={} sawRelock={}",
            self.saw_lock, self.cleared, self.relocked
        ))
    }
}

pub(super) struct Watch {
    samples: Receiver<Sample>,
    // Dropping this sender wakes the worker, including on timeout/error.
    _stop: SyncSender<()>,
    trace: Trace,
}

impl Watch {
    pub(super) fn start() -> Option<Self> {
        // SAFETY: both UID getters are infallible and have no preconditions.
        let (uid, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
        if uid == 0 || uid != effective {
            return None;
        }
        let start = clock::continuous_time().ok()?;
        let (tx, samples) = mpsc::sync_channel(1);
        let (stop, done) = mpsc::sync_channel(0);
        thread::Builder::new()
            .spawn(move || {
                while let Ok(start) = clock::continuous_time() {
                    if !matches!(done.try_recv(), Err(TryRecvError::Empty)) {
                        break;
                    }
                    let reading = console::current(uid);
                    if tx.send(Sample { start, reading }).is_err()
                        || reading.is_none()
                        || !matches!(done.recv_timeout(INTERVAL), Err(RecvTimeoutError::Timeout))
                    {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            samples,
            _stop: stop,
            trace: Trace {
                last_start: start,
                last_end: start,
                ..Trace::default()
            },
        })
    }

    fn update(&mut self) -> Option<()> {
        match self.samples.try_recv() {
            Ok(sample) => self.trace.record(sample, clock::continuous_time().ok()?),
            Err(TryRecvError::Empty) => Some(()),
            Err(TryRecvError::Disconnected) => None,
        }
    }

    pub(super) fn tick(active: &mut Option<Self>) {
        if active
            .as_mut()
            .is_some_and(|watch| watch.update().is_none())
        {
            // Losing the original console is permanent for this invocation.
            *active = None;
        }
    }

    pub(super) fn log(active: &Option<Self>, stage: &str) {
        let value = active
            .as_ref()
            .and_then(|w| w.trace.report(clock::continuous_time().ok()?));
        let _ = writeln!(
            std::io::stderr(),
            "DevKey codesign screen ({stage}): {}",
            value.as_deref().unwrap_or("unavailable")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64, reading: Reading) -> Sample {
        Sample {
            start: Duration::from_millis(ms),
            reading,
        }
    }

    #[test]
    fn transient_locks_survive_later_clear_without_identifying_the_console() {
        let mut trace = Trace::default();
        assert_eq!(trace.report(Duration::ZERO).unwrap(), "notSampled");
        for (ms, locked) in [
            (0, false),
            (250, true),
            (500, false),
            (750, true),
            (1000, false),
        ] {
            let sample = at(ms, Some((900121, locked)));
            trace.record(sample, Duration::from_millis(ms + 1)).unwrap();
            let current = trace.report(Duration::from_millis(ms + 2)).unwrap();
            assert_eq!(
                current,
                format!(
                    "last={} sawLock={} sawClearAfterLock={} sawRelock={}",
                    if locked { "locked" } else { "noLockSignal" },
                    ms >= 250,
                    ms >= 500,
                    ms >= 750
                )
            );
        }
    }

    #[test]
    fn never_continue_a_trace_across_a_gap_clock_fault_or_session_change() {
        for (start, end, signal) in [
            (300, 310, None),
            (300, 310, Some((0, false))),
            (300, 310, Some((2, false))),
            (300, 299, Some((1, false))),
            (109, 200, Some((1, false))),
            (2000, 2101, Some((1, false))),
        ] {
            let mut trace = Trace::default();
            trace
                .record(at(100, Some((1, true))), Duration::from_millis(110))
                .unwrap();
            assert!(trace.report(Duration::from_millis(109)).is_none());
            assert!(trace.report(Duration::from_millis(2101)).is_none());
            assert!(
                trace
                    .record(at(start, signal), Duration::from_millis(end))
                    .is_none()
            );
        }
    }
}
