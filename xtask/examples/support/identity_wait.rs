//! Wait on one pinned file, then make at most one exact identity lookup.
//! No screen access. A currently locked desktop need not block a build.
use super::{Report, Selection, State, Visibility, clock, stability, valid_label};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

const SECONDS: u64 = 120;

fn report(target: &str, wait: &str, probe: Report) -> Value {
    json!({"target":target,"wait":wait,"signingKeychain":probe.signing_keychain,
           "identity":probe.identity,"signingTested":false,"resumeAllowed":false})
}

// The scoped worker performs exactly one lookup. A failed sample discards
// its result, but we still join it before returning to the caller.
pub(super) fn watched_lookup(
    query: impl FnOnce() -> Report + Send,
    sample: &mut dyn FnMut() -> Option<()>,
) -> Option<Report> {
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .spawn_scoped(scope, move || {
                let _ = tx.send(query());
            })
            .ok()?;
        let result = loop {
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(report) => break Some(report),
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) if sample().is_none() => break None,
                Err(RecvTimeoutError::Timeout) => {}
            }
        };
        worker.join().ok()?;
        result
    })
}

// Check both sides of each metadata read. Even a lookup that returns before
// the first timer tick needs a final sample inside the continuity window.
pub(super) fn continuous_lookup(
    mut now: impl FnMut() -> Option<Duration>,
    mut verify: impl FnMut() -> Option<()>,
    query: impl FnOnce(&mut dyn FnMut() -> Option<()>) -> Option<Report>,
) -> Option<Report> {
    let mut previous = now()?;
    let mut end = previous;
    let mut sample = || {
        let start = now()?;
        if start < end {
            return None;
        }
        verify()?;
        end = now()?;
        if end < start || end.checked_sub(previous)? > Duration::from_secs(2) {
            return None;
        }
        previous = start;
        Some(())
    };
    let result = query(&mut sample)?;
    sample()?;
    Some(result)
}

pub(super) fn run(selected: &Selection, pause: impl FnMut(Duration) -> bool) -> Option<Value> {
    observe(
        selected.target,
        &selected.label,
        || clock::continuous_time().ok(),
        || selected.inspect(),
        |sample| watched_lookup(|| selected.check(), sample),
        pause,
    )
}

fn observe(
    target: &str,
    label: &str,
    mut now: impl FnMut() -> Option<Duration>,
    mut inspect: impl FnMut() -> State,
    query: impl FnOnce(&mut dyn FnMut() -> Option<()>) -> Option<Report>,
    mut pause: impl FnMut(Duration) -> bool,
) -> Option<Value> {
    let failed = |why, state| {
        Some(report(
            target,
            why,
            Report::new(state, Visibility::NotChecked),
        ))
    };
    if !valid_label(target, label) {
        return failed("invalidLabel", State::Unavailable);
    }
    let Ok(mut window) = stability::SigningWait::new(SECONDS, now()) else {
        return failed("interrupted", State::Unavailable);
    };
    let mut confirming = false;
    loop {
        let mut sampled = State::Unavailable;
        let result = window.step(&mut now, || {
            sampled = inspect();
            sampled
        });
        match result {
            Ok(Some(delay)) if !pause(delay) => return None,
            Ok(Some(_)) => confirming = false,
            Ok(None) if confirming => break,
            Ok(None) => {
                if !pause(Duration::ZERO) {
                    return None;
                }
                confirming = true;
            }
            Err(stability::TIMEOUT) => return failed("timeout", State::Unavailable),
            Err(_) => {
                // Never advertise an unlocked reading after a clock discontinuity.
                return failed(
                    "interrupted",
                    match sampled {
                        State::Invalid | State::NotSelected => sampled,
                        _ => State::Unavailable,
                    },
                );
            }
        }
    }
    // Drain pending cancellation before starting a security subprocess.
    if !pause(Duration::ZERO) {
        return None;
    }
    let mut saw_lock = false;
    let result = continuous_lookup(
        now,
        || {
            let file = inspect();
            saw_lock |= file == State::Locked;
            (file == State::Unlocked).then_some(())
        },
        query,
    );
    if !pause(Duration::ZERO) {
        return None;
    }
    // A lock can be visible only to the lookup worker. Keep that
    // observation distinct from the state of the file after it joins.
    if saw_lock
        || result
            .as_ref()
            .is_some_and(|r| r.relocked || r.signing_keychain == State::Locked)
    {
        let state = if inspect() == State::Locked {
            State::Locked
        } else {
            State::Unavailable
        };
        let mut outcome = failed("interrupted", state)?;
        outcome["interruption"] = json!("keychainRelocked");
        return Some(outcome);
    }
    let Some(checked) = result else {
        return failed("interrupted", State::Unavailable);
    };
    let status = if checked.signing_keychain == State::Unlocked {
        "stable"
    } else {
        "interrupted"
    };
    Some(report(target, status, checked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const NAME: &str = "Apple Development: PRIVATE_TEST";

    #[test]
    fn relock_restarts_the_wait_and_only_one_redacted_lookup_follows() {
        let ms = Cell::new(0);
        let result = observe(
            "ios",
            NAME,
            || Some(Duration::from_millis(ms.get())),
            || {
                if matches!(ms.get(), 0 | 2000) {
                    State::Locked
                } else {
                    State::Unlocked
                }
            },
            |_| {
                assert_eq!(ms.get(), 4500);
                Some(Report::new(State::Unlocked, Visibility::Visible))
            },
            |delay| {
                ms.set(ms.get() + delay.as_millis() as u64);
                true
            },
        );
        assert_eq!(
            result,
            Some(
                json!({"target":"ios","wait":"stable","signingKeychain":"unlocked",
            "identity":"visible","signingTested":false,"resumeAllowed":false})
            )
        );
    }

    #[test]
    fn timeout_lost_sampling_and_cancellation_do_not_launch_a_query() {
        for (mode, expected) in [
            ("timeout", Some("timeout")),
            ("sleep", Some("interrupted")),
            ("cancel", None),
            ("cancelBeforeLookup", None),
            ("file", Some("interrupted")),
        ] {
            let at = Cell::new(Duration::ZERO);
            let result = observe(
                "mac",
                NAME,
                || Some(at.get()),
                || match mode {
                    "file" => State::Invalid,
                    "timeout" => State::Locked,
                    _ => State::Unlocked,
                },
                |_| panic!("must not query"),
                |delay| {
                    at.set(
                        at.get()
                            + if mode == "sleep" {
                                Duration::from_secs(3)
                            } else {
                                delay
                            },
                    );
                    mode != "cancel" && !(mode == "cancelBeforeLookup" && delay.is_zero())
                },
            );
            assert_eq!(result.as_ref().and_then(|v| v["wait"].as_str()), expected);
            if let Some(r) = result {
                assert_eq!(r["identity"], "notChecked");
                assert_ne!(r["signingKeychain"], "unlocked");
                assert_eq!(r["resumeAllowed"], false);
            }
            if mode == "timeout" {
                assert_eq!(at.get(), Duration::from_secs(SECONDS));
            }
        }
    }

    #[test]
    fn background_lookup_discards_transient_locks_file_changes_and_sampling_gaps() {
        for fault in [
            "relock",
            "swapped",
            "missing",
            "gap",
            "clock",
            "final",
            "worker",
            "workerLocked",
            "clear",
        ] {
            let at = Cell::new(Duration::ZERO);
            let file = Cell::new(State::Unlocked);
            let result = observe(
                "mac",
                NAME,
                || Some(at.get()),
                || file.get(),
                |sample| {
                    file.set(match fault {
                        "relock" => State::Locked,
                        "swapped" => State::Invalid,
                        "missing" => State::Unavailable,
                        _ => State::Unlocked,
                    });
                    at.set(match fault {
                        "gap" => at.get() + Duration::from_millis(2001),
                        "clock" => Duration::ZERO,
                        _ => at.get() + Duration::from_millis(250),
                    });
                    let observation = sample();
                    file.set(if fault == "final" {
                        State::Locked
                    } else {
                        State::Unlocked
                    });
                    observation?;
                    Some(if fault == "worker" {
                        crate::probe(
                            "mac",
                            NAME,
                            || State::Unlocked,
                            |_| Err(crate::QueryIssue::Locked.into()),
                        )
                    } else if fault == "workerLocked" {
                        // The worker sampled a lock. It cleared before the
                        // main thread's last file check.
                        Report::new(State::Locked, Visibility::NotChecked)
                    } else {
                        Report::new(State::Unlocked, Visibility::Visible)
                    })
                },
                |delay| {
                    at.set(at.get() + delay);
                    true
                },
            )
            .unwrap();
            assert_eq!(result["resumeAllowed"], false);
            assert!(result.get("screen").is_none());
            assert!(!result.to_string().contains("PRIVATE_TEST"));
            if fault == "clear" {
                assert_eq!(result["wait"], "stable");
                assert_eq!(result["identity"], "visible");
            } else {
                assert_eq!(result["wait"], "interrupted", "{fault}");
                assert_eq!(result["identity"], "notChecked", "{fault}");
                let expected = if fault == "final" {
                    "locked"
                } else {
                    "unavailable"
                };
                assert_eq!(result["signingKeychain"], expected, "{fault}");
                if matches!(fault, "relock" | "final" | "worker" | "workerLocked") {
                    assert_eq!(result["interruption"], "keychainRelocked", "{fault}");
                } else {
                    assert!(result.get("interruption").is_none(), "{fault}");
                }
            }
        }
    }

    #[test]
    fn cancellation_during_lookup_discards_the_result() {
        let at = Cell::new(Duration::ZERO);
        let cancelled = Cell::new(false);
        let result = observe(
            "mac",
            NAME,
            || Some(at.get()),
            || State::Unlocked,
            |_| {
                cancelled.set(true);
                Some(Report::new(State::Unlocked, Visibility::Visible))
            },
            |delay| {
                at.set(at.get() + delay);
                !cancelled.get()
            },
        );
        assert!(cancelled.get() && result.is_none());
    }
}
