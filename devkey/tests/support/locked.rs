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

#[derive(Clone, Copy, PartialEq)]
struct Console {
    uid: u32,
    session: u32,
}
#[derive(Clone, Copy)]
struct Reading {
    console: Console,
    locked: bool,
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use core_foundation::{
        base::{CFType, TCFType},
        boolean::CFBoolean,
        dictionary::{CFDictionary, CFDictionaryRef},
        number::CFNumber,
        string::CFString,
    };

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    }

    fn decode(session: &CFDictionary<CFString, CFType>) -> Option<Reading> {
        let number = |name: &str| -> Option<u32> {
            let n = session.find(&CFString::new(name))?.downcast::<CFNumber>()?;
            n.to_i64()?.try_into().ok()
        };
        let flag = |name: &str| -> Option<bool> {
            Some(
                session
                    .find(&CFString::new(name))?
                    .downcast::<CFBoolean>()?
                    .into(),
            )
        };
        if !flag("kCGSSessionOnConsoleKey")? || !flag("kCGSSessionLoginDoneKey")? {
            return None;
        }
        // The screen-lock hint is commonly absent on an unlocked desktop.
        // Never infer a lock from a missing value, screen blanking or logout.
        let key = "CGSSessionScreenIsLocked";
        let locked = if session.contains_key(&CFString::new(key)) {
            flag(key)?
        } else {
            false
        };
        Some(Reading {
            console: Console {
                uid: number("kCGSSessionUserIDKey")?,
                session: number("kCGSSessionAuditIDKey")?,
            },
            locked,
        })
    }

    pub(super) fn read() -> Option<Reading> {
        // SAFETY: the public CoreGraphics Copy function returns either a null
        // pointer or an owned CF dictionary with CFString keys and CF values.
        let raw = unsafe { CGSessionCopyCurrentDictionary() };
        if raw.is_null() {
            return None;
        }
        let session = unsafe { CFDictionary::wrap_under_create_rule(raw) };
        decode(&session)
    }

    #[test]
    fn session_dictionary_requires_explicit_typed_lock_and_console() {
        let pairs = [
            ("kCGSSessionUserIDKey", CFNumber::from(501).as_CFType()),
            ("kCGSSessionAuditIDKey", CFNumber::from(1001).as_CFType()),
            (
                "kCGSSessionOnConsoleKey",
                CFBoolean::true_value().as_CFType(),
            ),
            (
                "kCGSSessionLoginDoneKey",
                CFBoolean::true_value().as_CFType(),
            ),
        ];
        let mut values = pairs.map(|(k, v)| (CFString::new(k), v)).to_vec();
        let parse = |rows: &[_]| decode(&CFDictionary::from_CFType_pairs(rows));
        assert!(!parse(&values).unwrap().locked);
        values.push((
            CFString::new("CGSSessionScreenIsLocked"),
            CFBoolean::true_value().as_CFType(),
        ));
        assert!(parse(&values).unwrap().locked);
        for i in 0..4 {
            let mut invalid = values.clone();
            invalid.remove(i);
            assert!(parse(&invalid).is_none());
        }
        values[4].1 = CFNumber::from(1).as_CFType();
        assert!(parse(&values).is_none());
        values[4].1 = CFBoolean::true_value().as_CFType();
        values[2].1 = CFBoolean::false_value().as_CFType();
        assert!(parse(&values).is_none());
    }
}

#[cfg(target_os = "macos")]
use mac::read;
#[cfg(not(target_os = "macos"))]
fn read() -> Option<Reading> {
    None
}

// Do not expose another user's state. The audit session identifier stays
// in memory so the caller can reject switches even within the same account.
fn owned(reading: Option<Reading>, uid: u32) -> Option<(u32, bool)> {
    let r = reading?;
    (uid != 0 && r.console.uid == uid && r.console.session != 0)
        .then_some((r.console.session, r.locked))
}

pub(super) fn current(uid: u32) -> Option<(u32, bool)> {
    owned(read(), uid)
}

#[test]
fn owner_check_hides_foreign_and_invalid_consoles() {
    let sample = |uid, session| {
        Some(Reading {
            console: Console { uid, session },
            locked: true,
        })
    };
    assert_eq!(owned(sample(501, 7), 501), Some((7, true)));
    assert_eq!(owned(sample(502, 7), 501), None);
    assert_eq!(owned(sample(501, 0), 501), None);
    assert_eq!(owned(sample(0, 7), 0), None);
    assert_eq!(owned(None, 501), None);
}

struct Evidence {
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
            || step.is_some_and(|s| STEPS.get(self.step) != Some(&s));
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
            console: Console { uid, session },
            worker: None,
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
        self.close(STEPS.len())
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
        sensor: read,
        console,
        last: Duration::ZERO,
        step: 0,
        count: 0,
        failed: false,
    };
    let mut proof = new();
    for (i, step) in STEPS.into_iter().enumerate() {
        let t = Duration::from_millis((i * 200) as u64);
        assert!(proof.record(t, Some(reading), t, Some(step)));
        assert!(proof.record(t, Some(reading), t, None));
    }
    assert_eq!(proof.step, STEPS.len());
    let ms = Duration::from_millis;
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
