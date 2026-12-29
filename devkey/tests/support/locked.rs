//! Diagnostic evidence, never an authorization source. A lock indication is
//! optional across OS versions. Only an explicit locked signal counts.
use super::Checkpoint;
use anyhow::{Context, Result, ensure};
use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

const INTERVAL: Duration = Duration::from_millis(200);
const MAX_GAP: Duration = Duration::from_secs(1);
const STEPS: [Checkpoint; 7] = [
    Checkpoint::Start,
    Checkpoint::Waiting,
    Checkpoint::Approved,
    Checkpoint::Performing,
    Checkpoint::Applied,
    Checkpoint::Revoked,
    Checkpoint::Finished,
];

const DENIAL: [Checkpoint; 4] = [
    Checkpoint::Start,
    Checkpoint::Waiting,
    Checkpoint::Denied,
    Checkpoint::Finished,
];

include!("../../console.rs");

struct Evidence {
    steps: &'static [Checkpoint],
    sensor: fn() -> Option<Reading>,
    console: Console,
    last: Duration,
    step: usize,
    count: usize,
    failed: bool,
}

impl Evidence {
    fn record(
        &mut self,
        start: Duration,
        reading: Option<Reading>,
        end: Duration,
        step: Option<Checkpoint>,
    ) -> bool {
        // Use continuous time across sleep and include time spent querying
        // CoreGraphics. Once continuity breaks, later locks cannot repair it.
        self.failed |= !reading.is_some_and(|v| v.locked && v.console == self.console)
            || start < self.last
            || end < start
            || end.saturating_sub(self.last) > MAX_GAP
            || step.is_some_and(|s| self.steps.get(self.step) != Some(&s));
        if self.failed {
            return false;
        }
        self.last = start;
        self.step += usize::from(step.is_some());
        self.count += 1;
        true
    }

    fn sample(&mut self, step: Option<Checkpoint>) -> bool {
        let start = devkey::continuous_time();
        let value = (self.sensor)();
        let end = devkey::continuous_time();
        match (start, end) {
            (Ok(a), Ok(b)) => self.record(a, value, b, step),
            _ => {
                self.failed = true;
                false
            }
        }
    }
}

struct Worker {
    evidence: Arc<Mutex<Evidence>>,
    stop: mpsc::Sender<()>,
    handle: Option<thread::JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(super) struct Watch {
    steps: &'static [Checkpoint],
    console: Console,
    worker: Option<Worker>,
}
impl Watch {
    pub(super) fn new() -> Result<Self> {
        let uid = unsafe { libc::geteuid() };
        let (session, locked) =
            current(uid).context("cannot establish an active macOS console session")?;
        ensure!(!locked, "start at your own signed-in desktop");
        Ok(Self {
            steps: &STEPS,
            console: Console { uid, session },
            worker: None,
        })
    }

    pub(super) fn for_denial() -> Result<Self> {
        Ok(Self {
            steps: &DENIAL,
            ..Self::new()?
        })
    }

    fn start(&mut self) -> Result<()> {
        ensure!(self.worker.is_none(), "lock observation already started");
        let deadline = devkey::continuous_time()? + Duration::from_secs(45);
        loop {
            let reading = read().context("no active console session")?;
            ensure!(
                reading.console == self.console && devkey::continuous_time()? < deadline,
                "lock deadline or console changed"
            );
            if reading.locked {
                break;
            }
            thread::sleep(INTERVAL);
        }
        self.begin(read)
    }

    fn begin(&mut self, sensor: fn() -> Option<Reading>) -> Result<()> {
        let mut proof = Evidence {
            steps: self.steps,
            sensor,
            console: self.console,
            last: devkey::continuous_time()?,
            step: 0,
            count: 0,
            failed: false,
        };
        ensure!(proof.sample(Some(Checkpoint::Start)), "lock unavailable");
        let evidence = Arc::new(Mutex::new(proof));
        let state = evidence.clone();
        let (stop, rx) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("lock-observer".into())
            .spawn(move || {
                while matches!(
                    rx.recv_timeout(INTERVAL),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if !state.lock().is_ok_and(|mut v| v.sample(None)) {
                        break;
                    }
                }
            })?;
        self.worker = Some(Worker {
            evidence,
            stop,
            handle: Some(handle),
        });
        Ok(())
    }

    pub(super) fn checkpoint(&mut self, step: Checkpoint) -> bool {
        if step == Checkpoint::Start {
            return self.start().is_ok();
        }
        self.worker.as_ref().is_some_and(|w| {
            w.handle.as_ref().is_some_and(|h| !h.is_finished())
                && w.evidence.lock().is_ok_and(|mut v| v.sample(Some(step)))
        })
    }

    // Exercise the actual observer before requiring Codex or an iPhone.
    // A successful sensor check cannot satisfy any approval checkpoint.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn preflight(mut self) -> Result<usize> {
        self.start()?;
        thread::sleep(Duration::from_secs(3));
        self.close(1)
    }

    pub(super) fn finish(self) -> Result<usize> {
        let expected = self.steps.len();
        self.close(expected)
    }

    fn close(mut self, expected: usize) -> Result<usize> {
        let mut worker = self
            .worker
            .take()
            .context("lock observation never started")?;
        worker
            .stop
            .send(())
            .context("lock observation interrupted")?;
        worker
            .handle
            .take()
            .context("missing observer")?
            .join()
            .map_err(|_| anyhow::anyhow!("observer failed"))?;
        let mut proof = worker
            .evidence
            .lock()
            .map_err(|_| anyhow::anyhow!("observation incomplete"))?;
        ensure!(
            proof.step == expected && proof.count > expected && proof.sample(None),
            "incomplete lock evidence"
        );
        Ok(proof.count)
    }
}

#[test]
fn locked_samples_require_same_session_continuity_and_order() {
    let console = Console {
        uid: 501,
        session: 101,
    };
    let reading = Reading {
        console,
        locked: true,
    };
    let new = || Evidence {
        steps: &STEPS,
        sensor: read,
        console,
        last: Duration::ZERO,
        step: 0,
        count: 0,
        failed: false,
    };
    let ms = Duration::from_millis;
    let mut denial = Evidence {
        steps: &DENIAL,
        ..new()
    };
    for (i, step) in DENIAL.into_iter().enumerate() {
        let t = ms(i as u64 * 200);
        assert!(denial.record(t, Some(reading), t, Some(step)));
    }
    assert_eq!(denial.step, DENIAL.len());
    for (steps, wrong) in [
        (&STEPS[..], Checkpoint::Denied),
        (&DENIAL[..], Checkpoint::Approved),
        (&DENIAL[..], Checkpoint::Finished),
    ] {
        let mut evidence = Evidence { steps, ..new() };
        for step in [Checkpoint::Start, Checkpoint::Waiting] {
            assert!(evidence.record(ms(100), Some(reading), ms(101), Some(step)));
        }
        assert!(!evidence.record(ms(200), Some(reading), ms(201), Some(wrong)));
    }
    let mut proof = new();
    for (i, step) in STEPS.into_iter().enumerate() {
        let t = Duration::from_millis((i * 200) as u64);
        assert!(proof.record(t, Some(reading), t, Some(step)));
        assert!(proof.record(t, Some(reading), t, None));
    }
    assert_eq!(proof.step, STEPS.len());
    for (start, end, value, step) in [
        (200, 210, None, None),
        (
            200,
            210,
            Some(Reading {
                locked: false,
                ..reading
            }),
            None,
        ),
        (
            200,
            210,
            Some(Reading {
                console: Console {
                    uid: 502,
                    ..console
                },
                ..reading
            }),
            None,
        ),
        (
            200,
            210,
            Some(Reading {
                console: Console {
                    session: 102,
                    ..console
                },
                ..reading
            }),
            None,
        ),
        (200, 210, Some(reading), Some(Checkpoint::Approved)),
        (200, 210, Some(reading), Some(Checkpoint::Start)),
        (200, 1201, Some(reading), None),
        (1201, 1201, Some(reading), None),
        (200, 199, Some(reading), None),
        (99, 210, Some(reading), None),
    ] {
        let mut p = new();
        assert!(p.record(ms(100), Some(reading), ms(101), Some(Checkpoint::Start)));
        assert!(!p.record(ms(start), value, ms(end), step));
        assert!(!p.record(ms(400), Some(reading), ms(410), Some(Checkpoint::Waiting)));
    }
}

#[test]
fn locked_worker_catches_breaks_between_synchronous_samples() {
    const CONSOLE: Console = Console {
        uid: 501,
        session: 999,
    };
    let new = || Watch {
        steps: &STEPS,
        console: CONSOLE,
        worker: None,
    };
    let sample = || {
        Some(Reading {
            console: CONSOLE,
            locked: true,
        })
    };
    let mut watch = new();
    // Synchronous checkpoints would always pass. Only the independent
    // thread sees the missing observation during an in-flight RPC.
    watch
        .begin(|| {
            if thread::current().name() == Some("lock-observer") {
                None
            } else {
                Some(Reading {
                    console: CONSOLE,
                    locked: true,
                })
            }
        })
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !watch
        .worker
        .as_ref()
        .unwrap()
        .handle
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!watch.checkpoint(Checkpoint::Waiting));
    assert!(watch.finish().is_err());
    let mut watch = new();
    watch.begin(sample).unwrap();
    assert!(watch.finish().is_err());
    let mut watch = new();
    watch.begin(sample).unwrap();
    for &step in &STEPS[1..] {
        assert!(watch.checkpoint(step));
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while watch
        .worker
        .as_ref()
        .unwrap()
        .evidence
        .lock()
        .unwrap()
        .count
        == STEPS.len()
    {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(watch.finish().unwrap() > STEPS.len());
}
