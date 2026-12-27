//! Explicit desktop-dependent build review. The normal identity wait stays
//! usable by background builders without any console inspection.
use super::{Report, Selection, State, Visibility, clock, console, stability, valid_label};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

#[derive(Default)]
struct Observations {
    session: Option<u32>,
    screen_lock: bool,
    file_lock: bool,
    interruption: Option<&'static str>,
}

impl Observations {
    fn lock(&mut self, sample: Option<(u32, bool)>) -> Option<bool> {
        let Some((session, locked)) = sample else {
            self.interruption = Some("consoleUnavailable");
            return None;
        };
        if *self.session.get_or_insert(session) != session {
            self.interruption = Some("sessionChanged");
            return None;
        }
        self.screen_lock |= locked;
        Some(locked)
    }

    fn report(&self, target: &str, wait: &str, result: Report) -> Value {
        json!({
            "target":target,"wait":wait,
            "screen":if wait=="stable" {"noLockSignal"} else {"unknown"},
            "screenLockObserved":self.screen_lock,
            "keychainLockObserved":self.file_lock,
            "signingKeychain":result.signing_keychain,"identity":result.identity,
            "signingTested":false,"uiTested":false,"resumeAllowed":false
        })
    }

    fn stopped(&self, target: &str, reason: &str) -> Option<Value> {
        let mut result = self.report(
            target,
            reason,
            Report::new(State::Unavailable, Visibility::NotChecked),
        );
        if reason == "interrupted" {
            result["interruption"] = json!(self.interruption.unwrap_or("samplingInterrupted"));
        }
        Some(result)
    }
}

pub(super) fn run(
    selected: &Selection,
    uid: u32,
    pause: impl FnMut(Duration) -> bool,
) -> Option<Value> {
    let start = clock::suspended().ok();
    observe(
        selected,
        || {
            if clock::changed(start?, clock::suspended().ok()?) {
                return None;
            }
            clock::continuous_time().ok()
        },
        || console::current(uid),
        || selected.inspect(),
        |sample| watched_lookup(|| selected.check(), sample),
        pause,
    )
}

// Only the explicit joint review observes the console during lookup. Keep
// the pinned file checks and the single identity query together. A scoped
// worker cannot outlive the request, even when a sample invalidates it.
fn watched_lookup(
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

fn observe(
    selected: &Selection,
    mut now: impl FnMut() -> Option<Duration>,
    mut screen: impl FnMut() -> Option<(u32, bool)>,
    mut inspect: impl FnMut() -> State,
    query: impl FnOnce(&mut dyn FnMut() -> Option<()>) -> Option<Report>,
    mut pause: impl FnMut(Duration) -> bool,
) -> Option<Value> {
    let target = selected.target;
    let mut seen = Observations::default();
    if !valid_label(target, &selected.label) {
        return seen.stopped(target, "invalidLabel");
    }
    let Ok(mut window) = stability::SigningWait::new(120, now()) else {
        return seen.stopped(target, "interrupted");
    };
    // After draining a queued cancellation, require another joint sample
    // inside the original deadline before handing off to the query.
    let mut confirming = false;
    loop {
        let result = window.step(&mut now, || {
            // Only a joint clear reading advances the existing stability timer.
            // An edge during the file read counts as a lock for this interval.
            let Some(before) = seen.lock(screen()) else {
                return State::Unavailable;
            };
            let file = inspect();
            seen.file_lock |= file == State::Locked;
            let Some(after) = seen.lock(screen()) else {
                return State::Unavailable;
            };
            match file {
                State::Unavailable | State::Invalid | State::NotSelected => {
                    seen.interruption = Some("keychainUnavailable");
                    file
                }
                State::Unlocked if before || after => State::Locked,
                state => state,
            }
        });
        match result {
            Ok(Some(delay)) if !pause(delay) => return None,
            Ok(Some(_)) => confirming = false,
            Err(stability::TIMEOUT) => return seen.stopped(target, "timeout"),
            Err(_) => return seen.stopped(target, "interrupted"),
            Ok(None) if confirming => break,
            Ok(None) => {
                if !pause(Duration::ZERO) {
                    return None;
                }
                confirming = true;
            }
        }
    }

    // The existing probe brackets the system query with pinned file checks.
    if !pause(Duration::ZERO) {
        return None;
    }
    let Some(mut previous) = now() else {
        return seen.stopped(target, "interrupted");
    };
    let mut end = previous;
    let mut sample = || {
        let start = now()?;
        if start < end {
            return None;
        }
        if seen.lock(screen())? {
            seen.interruption = Some("screenRelocked");
            return None;
        }
        end = now()?;
        if end < start || end.checked_sub(previous)? > Duration::from_secs(2) {
            return None;
        }
        previous = start;
        Some(())
    };
    let result = query(&mut sample);
    // Even a lookup that returned before the first tick needs a final
    // sample. Never turn an interrupted lookup into a fresh baseline.
    let continuous = result.is_some() && sample().is_some();
    if !pause(Duration::ZERO) {
        return None;
    }
    let Some(checked) = result else {
        return seen.stopped(target, "interrupted");
    };
    seen.file_lock |= checked.signing_keychain == State::Locked;
    if continuous {
        seen.interruption = match checked.signing_keychain {
            State::Unlocked => None,
            State::Locked => Some("keychainRelocked"),
            _ => Some("keychainUnavailable"),
        };
    }
    if !continuous || seen.interruption.is_some() {
        return seen.stopped(target, "interrupted");
    }
    Some(seen.report(target, "stable", checked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn fixture() -> Selection {
        Selection {
            target: "ios",
            label: "Apple Development: PRIVATE_CANARY".into(),
            chain: None,
            default_file: false,
        }
    }

    #[test]
    fn transient_relock_during_identity_lookup_discards_a_later_success() {
        let now = Cell::new(Duration::ZERO);
        let locked = Cell::new(false);
        let (release, gate) = mpsc::sync_channel(1);
        let result = observe(
            &fixture(),
            || Some(now.get()),
            || Some((4711, locked.get())),
            || State::Unlocked,
            |sample| {
                watched_lookup(
                    move || {
                        gate.recv_timeout(Duration::from_secs(10)).unwrap();
                        Report::new(State::Unlocked, Visibility::Visible)
                    },
                    &mut || {
                        locked.set(true);
                        let observation = sample();
                        locked.set(false);
                        release.send(()).unwrap();
                        observation
                    },
                )
            },
            |delay| {
                now.set(now.get() + delay);
                true
            },
        )
        .unwrap();
        assert!(!locked.get());
        assert_eq!(result["wait"], "interrupted");
        assert_eq!(result["interruption"], "screenRelocked");
        assert_eq!(result["screenLockObserved"], true);
        assert_eq!(result["identity"], "notChecked");
        assert_eq!(result["resumeAllowed"], false);
        assert!(!result.to_string().contains("4711"));
        assert!(!result.to_string().contains("PRIVATE_CANARY"));
    }

    #[test]
    fn lookup_sampling_requires_the_same_console_and_bounded_gaps() {
        for cause in ["clear", "switch", "missing", "gap", "backwards", "lost"] {
            let now = Cell::new(Duration::ZERO);
            let during = Cell::new(false);
            let result = observe(
                &fixture(),
                || Some(now.get()),
                || match (during.get(), cause) {
                    (true, "switch") => Some((2, false)),
                    (true, "missing") => None,
                    _ => Some((1, false)),
                },
                || State::Unlocked,
                |sample| {
                    if cause == "lost" {
                        return None;
                    }
                    for _ in 0..12 {
                        during.set(true);
                        now.set(match cause {
                            "gap" => now.get() + Duration::from_millis(2001),
                            "backwards" => Duration::ZERO,
                            _ => now.get() + Duration::from_millis(250),
                        });
                        let observation = sample();
                        during.set(false);
                        observation?;
                    }
                    Some(Report::new(State::Unlocked, Visibility::Visible))
                },
                |delay| {
                    now.set(now.get() + delay);
                    true
                },
            )
            .unwrap();
            assert_eq!(result["resumeAllowed"], false);
            if cause == "clear" {
                assert_eq!(result["wait"], "stable");
                assert_eq!(result["identity"], "visible");
                continue;
            }
            assert_eq!(result["wait"], "interrupted");
            assert_eq!(result["identity"], "notChecked");
            assert_eq!(
                result["interruption"],
                match cause {
                    "switch" => "sessionChanged",
                    "missing" => "consoleUnavailable",
                    _ => "samplingInterrupted",
                }
            );
        }
    }

    #[test]
    fn joint_window_restarts_on_either_lock_and_reports_only_redacted_observations() {
        let ms = Cell::new(0);
        let edge = Cell::new(false);
        let report = observe(
            &fixture(),
            || Some(Duration::from_millis(ms.get())),
            || {
                Some((
                    4711,
                    ms.get() == 0 || (ms.get() == 3000 && edge.replace(true)),
                ))
            },
            || {
                if ms.get() == 1500 {
                    State::Locked
                } else {
                    State::Unlocked
                }
            },
            |_| {
                // The second half of the 3000ms sample observed a relock.
                assert_eq!(ms.get(), 5500);
                Some(Report::new(State::Unlocked, Visibility::Visible))
            },
            |d| {
                ms.set(ms.get() + d.as_millis() as u64);
                true
            },
        )
        .unwrap();
        assert_eq!(
            report,
            json!({"target":"ios","wait":"stable","screen":"noLockSignal",
            "screenLockObserved":true,"keychainLockObserved":true,"signingKeychain":"unlocked",
            "identity":"visible","signingTested":false,"uiTested":false,"resumeAllowed":false})
        );
    }

    #[test]
    fn lost_console_file_deadline_or_cancel_prevents_identity_query() {
        for cause in [
            "timeout",
            "file",
            "missing",
            "switch",
            "clock",
            "cancel",
            "beforeLookup",
            "lateSwitch",
            "invalidLabel",
        ] {
            let mut selected = fixture();
            if cause == "invalidLabel" {
                selected.label.clear();
            }
            let at = Cell::new(Duration::ZERO);
            let confirming = Cell::new(false);
            let result = observe(
                &selected,
                || Some(at.get()),
                || match cause {
                    "missing" => None,
                    "switch" if !at.get().is_zero() => Some((2, false)),
                    "lateSwitch" if confirming.get() => Some((3, false)),
                    _ => Some((1, cause == "timeout")),
                },
                || {
                    if cause == "file" {
                        State::NotSelected
                    } else {
                        State::Unlocked
                    }
                },
                |_| panic!("unexpected lookup for {cause}"),
                |d| {
                    at.set(
                        at.get()
                            + if cause == "clock" {
                                Duration::from_secs(3)
                            } else {
                                d
                            },
                    );
                    confirming.set(d.is_zero());
                    cause != "cancel" && !(cause == "beforeLookup" && d.is_zero())
                },
            );
            if matches!(cause, "cancel" | "beforeLookup") {
                assert!(result.is_none());
                continue;
            }
            let r = result.unwrap();
            assert_eq!(r["identity"], "notChecked");
            assert_eq!(r["resumeAllowed"], false);
            assert_eq!(r["screen"], "unknown");
            if cause == "timeout" {
                assert_eq!(at.get(), Duration::from_secs(120));
                assert_eq!(r["wait"], "timeout");
                assert_eq!(r["screenLockObserved"], true);
            } else if cause == "invalidLabel" {
                assert_eq!(r["wait"], "invalidLabel");
            } else {
                assert_eq!(r["wait"], "interrupted");
                assert_eq!(
                    r["interruption"],
                    match cause {
                        "file" => "keychainUnavailable",
                        "missing" => "consoleUnavailable",
                        "clock" => "samplingInterrupted",
                        _ => "sessionChanged",
                    }
                );
            }
        }
    }

    #[test]
    fn session_changes_and_relocks_discard_the_lookup_even_after_success() {
        for cause in [
            "missing", "screen", "file", "switch", "sleep", "cancel", "blocked",
        ] {
            let queried = Cell::new(false);
            let at = Cell::new(Duration::ZERO);
            let result = observe(
                &fixture(),
                || (!(queried.get() && cause == "sleep")).then_some(at.get()),
                || match (queried.get(), cause) {
                    (true, "switch") => Some((3, false)),
                    (true, "missing") => None,
                    (true, "screen") => Some((1, true)),
                    _ => Some((1, false)),
                },
                || State::Unlocked,
                |_| {
                    queried.set(true);
                    Some(match cause {
                        "file" => Report::new(State::Locked, Visibility::NotChecked),
                        "blocked" => Report::new(State::Unlocked, Visibility::InteractionBlocked),
                        _ => Report::new(State::Unlocked, Visibility::Visible),
                    })
                },
                |d| {
                    at.set(at.get() + d);
                    !(queried.get() && cause == "cancel")
                },
            );
            assert!(queried.get());
            if cause == "cancel" {
                assert!(result.is_none());
                continue;
            }
            let r = result.unwrap();
            assert_eq!(r["resumeAllowed"], false);
            if cause == "blocked" {
                assert_eq!(r["wait"], "stable");
                assert_eq!(r["identity"], "interactionBlocked");
                continue;
            }
            assert_eq!(r["wait"], "interrupted");
            assert_eq!(r["identity"], "notChecked");
            assert_eq!(
                r["interruption"],
                match cause {
                    "missing" => "consoleUnavailable",
                    "screen" => "screenRelocked",
                    "file" => "keychainRelocked",
                    "switch" => "sessionChanged",
                    _ => "samplingInterrupted",
                }
            );
        }
    }
}
