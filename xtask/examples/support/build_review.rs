//! Explicit desktop-dependent build review. The normal identity wait stays
//! usable by background builders without any console inspection.
use super::{Report, Selection, State, Visibility, clock, console, stability, valid_label};
use serde_json::{Value, json};
use std::time::Duration;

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
        || selected.check(),
        pause,
    )
}

fn observe(
    selected: &Selection,
    mut now: impl FnMut() -> Option<Duration>,
    mut screen: impl FnMut() -> Option<(u32, bool)>,
    mut inspect: impl FnMut() -> State,
    query: impl FnOnce() -> Report,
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
    let checked = query();
    seen.file_lock |= checked.signing_keychain == State::Locked;
    let last = seen.lock(screen());
    if last == Some(true) {
        seen.interruption = Some("screenRelocked");
    } else if last == Some(false) {
        seen.interruption = match checked.signing_keychain {
            State::Unlocked => None,
            State::Locked => Some("keychainRelocked"),
            _ => Some("keychainUnavailable"),
        };
    }
    let clear = seen.interruption.is_none() && now().is_some();
    if !pause(Duration::ZERO) {
        return None;
    }
    if !clear {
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
            || {
                // The second half of the 3000ms sample observed a relock.
                assert_eq!(ms.get(), 5500);
                Report::new(State::Unlocked, Visibility::Visible)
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
                || panic!("unexpected lookup for {cause}"),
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
                || {
                    queried.set(true);
                    match cause {
                        "file" => Report::new(State::Locked, Visibility::NotChecked),
                        "blocked" => Report::new(State::Unlocked, Visibility::InteractionBlocked),
                        _ => Report::new(State::Unlocked, Visibility::Visible),
                    }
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
