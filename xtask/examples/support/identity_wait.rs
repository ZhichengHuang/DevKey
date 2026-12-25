//! Wait on one pinned file, then make at most one exact identity lookup.
//! No screen access. A currently locked desktop need not block a build.
use super::{Report, Selection, State, Visibility, clock, stability, valid_label};
use serde_json::{Value, json};
use std::time::Duration;

const SECONDS: u64 = 120;

fn report(target: &str, wait: &str, probe: Report) -> Value {
    json!({"target":target,"wait":wait,"signingKeychain":probe.signing_keychain,
           "identity":probe.identity,"signingTested":false,"resumeAllowed":false})
}

pub(super) fn run(selected: &Selection, pause: impl FnMut(Duration) -> bool) -> Option<Value> {
    observe(
        selected.target,
        &selected.label,
        || clock::continuous_time().ok(),
        || selected.inspect(),
        || selected.check(),
        pause,
    )
}

fn observe(
    target: &str,
    label: &str,
    mut now: impl FnMut() -> Option<Duration>,
    mut inspect: impl FnMut() -> State,
    query: impl FnOnce() -> Report,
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
    loop {
        let mut sampled = State::Unavailable;
        let result = window.step(&mut now, || {
            sampled = inspect();
            sampled
        });
        match result {
            Ok(Some(delay)) if !pause(delay) => return None,
            Ok(Some(_)) => {}
            Ok(None) => break,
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
    let checked = query();
    // A relock or file replacement during lookup must end this session.
    let status = if checked.signing_keychain == State::Unlocked {
        "stable"
    } else {
        "interrupted"
    };
    pause(Duration::ZERO).then(|| report(target, status, checked))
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
            || {
                assert_eq!(ms.get(), 4500);
                Report::new(State::Unlocked, Visibility::Visible)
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
                || panic!("must not query"),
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
    fn cancellation_during_lookup_discards_the_result() {
        let at = Cell::new(Duration::ZERO);
        let cancelled = Cell::new(false);
        let result = observe(
            "mac",
            NAME,
            || Some(at.get()),
            || State::Unlocked,
            || {
                cancelled.set(true);
                Report::new(State::Unlocked, Visibility::Visible)
            },
            |delay| {
                at.set(at.get() + delay);
                !cancelled.get()
            },
        );
        assert!(cancelled.get() && result.is_none());
    }
}
