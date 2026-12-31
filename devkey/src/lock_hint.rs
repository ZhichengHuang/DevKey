//! Volatile, advisory input from the same user's desktop on the local socket.
//! Never part of authority state, audit, MCP status, receipts or push messages.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::Duration;

#[path = "../lock_window.rs"]
mod lock_window;
use devkey_protocol::alerts::Trigger;
use lock_window::{Reminder, Window};

const FRESH: Duration = Duration::from_secs(5);

enum Alert {
    Off,
    Offered(String),
    Armed(String),
}

// Only present for the two opt-in file windows. A new lock carries no
// event count, timestamp, path or stable file identifier.
struct FileSample {
    locked_since: Option<Duration>,
    episode: String,
}

struct Session {
    // Opaque, fixed-width comparison values. The phone can distinguish a
    // new sharing window from a lock sampled between two inbox reads.
    window: String,
    episode: String,
    alert: Alert,
    trigger: Trigger,
    locked_since: Option<Duration>,
    owner: String,
    start: Duration,
    mode: Window,
    file: Option<FileSample>,
    last: Duration,
    hint: Option<(Duration, bool)>,
}

#[derive(Default)]
pub(super) struct Publisher(Option<Session>);

impl Publisher {
    pub fn close(&mut self, owner: &str) {
        if self.0.as_ref().is_some_and(|s| s.owner == owner) {
            self.0 = None;
        }
    }

    fn expire(&mut self, at: Duration) {
        if self
            .0
            .as_ref()
            .is_some_and(|s| at < s.last || at - s.last >= FRESH || at - s.start >= s.mode.limit())
        {
            self.0 = None;
        }
    }

    pub fn accept(
        &mut self,
        owner: &str,
        req: &Value,
        state: &Value,
        at: Duration,
    ) -> Result<Value> {
        self.expire(at);
        ensure!(
            state["phoneRevoked"] == false
                && state["stopped"] == false
                && state["recoveryRequired"] == false,
            "service not ready"
        );
        let alert = match req["kind"].as_str() {
            Some("begin-lock-hint") => Some(Reminder::Quiet),
            Some("begin-lock-hint-alert") => Some(Reminder::Screen),
            Some("begin-file-lock-alert") => Some(Reminder::File),
            _ => None,
        };
        if let Some(alert) = alert {
            let mode = match state["service"]
                .as_str()
                .and_then(devkey_protocol::pairing::system_service)
            {
                Some(true) => "system",
                Some(false) => "preview",
                None => anyhow::bail!("invalid service"),
            };
            ensure!(self.0.is_none(), "cannot start lock hint");
            let Some(phone) = state["phoneId"].as_str().filter(|id| !id.is_empty()) else {
                anyhow::bail!("no paired phone")
            };
            // Never accept an arbitrary lifetime or an implicit extension.
            let Some(window) = [
                Window::Quarter,
                Window::Hour,
                Window::Build,
                Window::Selected,
            ]
            .into_iter()
            .find(|window| req == &window.begin(mode, phone, alert)) else {
                anyhow::bail!("cannot start lock hint")
            };
            let trigger = match (alert, window) {
                (Reminder::File, Window::Build) => Trigger::DefaultFile,
                (Reminder::File, Window::Selected) => Trigger::SelectedFile,
                (Reminder::File, _) => anyhow::bail!("missing file consent"),
                _ => Trigger::Screen,
            };
            self.0 = Some(Session {
                trigger,
                window: devkey::random(),
                episode: devkey::random(),
                alert: if alert != Reminder::Quiet {
                    Alert::Offered(devkey::random())
                } else {
                    Alert::Off
                },
                locked_since: None,
                owner: owner.into(),
                start: at,
                mode: window,
                file: None,
                last: at,
                hint: None,
            });
            return Ok(window.ack(alert));
        } else {
            let Some(s) = self.0.as_mut().filter(|s| s.owner == owner) else {
                anyhow::bail!("no lock hint session")
            };
            let Some(locked) = req["locked"].as_bool() else {
                anyhow::bail!("invalid lock hint")
            };
            let mut expected = json!({"kind":"lock-hint","locked":locked});
            let file = if let Some(field) = s.mode.file_field() {
                let Some(value) = req[field].as_bool() else {
                    anyhow::bail!("invalid build hint")
                };
                expected[field] = json!(value);
                Some(value)
            } else {
                None
            };
            ensure!(req == &expected, "invalid lock hint");
            if let Some(locked) = file {
                let sample = s.file.get_or_insert_with(|| FileSample {
                    locked_since: None,
                    episode: devkey::random(),
                });
                if !locked {
                    sample.locked_since = None;
                } else if sample.locked_since.is_none() {
                    sample.episode = devkey::random();
                    sample.locked_since = Some(at);
                }
            }
            // The desktop samples after the preceding acknowledgment. Bound
            // freshness by that earlier instant, including transport stalls.
            if locked {
                if s.locked_since.is_none() {
                    s.episode = devkey::random();
                    s.locked_since = Some(at);
                }
            } else {
                s.locked_since = None;
            }
            s.hint = Some((s.last, locked));
            s.last = at;
        }
        Ok(json!({"accepted":true}))
    }

    // The signed request must match this Mac sharing window and the
    // current registration. A second request never rearms a spent notice.
    pub fn arm(
        &mut self,
        at: Duration,
        verify: impl FnOnce(Trigger, &str) -> Result<String>,
    ) -> Result<String> {
        self.expire(at);
        let Some(s) = self.0.as_mut() else {
            anyhow::bail!("no session")
        };
        let Alert::Offered(challenge) = &s.alert else {
            anyhow::bail!("not offered")
        };
        ensure!(
            matches!(s.hint,Some((time,false)) if at-time<FRESH),
            "need fresh baseline"
        );
        if s.trigger != Trigger::Screen {
            ensure!(
                s.file.as_ref().is_some_and(|f| f.locked_since.is_none()),
                "need unlocked file baseline"
            );
        }
        let enrollment = verify(s.trigger, challenge)?;
        s.alert = Alert::Armed(enrollment.clone());
        Ok(enrollment)
    }

    pub fn eligible(&mut self, at: Duration) -> Option<&str> {
        self.expire(at);
        let s = self.0.as_ref()?;
        let since = match s.trigger {
            Trigger::Screen => s.locked_since?,
            Trigger::DefaultFile | Trigger::SelectedFile => s.file.as_ref()?.locked_since?,
        };
        if let Alert::Armed(nonce) = &s.alert
            && at - s.hint?.0 < FRESH
            && s.last - since >= Duration::from_secs(2)
        {
            return Some(nonce);
        }
        None
    }

    pub fn spend(&mut self) {
        if let Some(s) = &mut self.0 {
            s.alert = Alert::Off;
        }
    }

    // Called only after a successful signed inbox read, before encryption.
    pub fn attach(&mut self, inbox: &mut Value, at: Duration, notices: bool) {
        self.expire(at);
        if inbox["stopped"] != false
            || inbox["phoneRevoked"] != false
            || inbox["recoveryRequired"] != false
        {
            self.0 = None;
            return;
        }
        if let Some(s) = &self.0
            && let Some((start, locked)) = s.hint
            && at - start < FRESH
        {
            if notices && inbox["alerts"]["until"].as_u64().is_some_and(|t| t > 0) {
                let (offer, armed) = match s.trigger {
                    Trigger::Screen => ("lockAlertChallenge", "lockAlertArmed"),
                    _ => ("fileAlertChallenge", "fileAlertArmed"),
                };
                match &s.alert {
                    Alert::Offered(challenge) => inbox[offer] = json!(challenge),
                    Alert::Armed(nonce) if inbox["alerts"]["nonce"] == nonce.as_str() => {
                        inbox[armed] = json!(true);
                    }
                    _ => (),
                }
            }
            // Equal-length values avoid disclosing the bit via packet length.
            inbox["screenLockHint"] = json!(if locked { "locked" } else { "absent" });
            if let Some(file) = &s.file {
                let key = match s.mode {
                    Window::Selected => "selectedFileLock",
                    Window::Build => "defaultFileLock",
                    _ => return,
                };
                inbox[key] = json!(if file.locked_since.is_some() {
                    "L"
                } else {
                    "U"
                });
                inbox["fileLockEpisode"] = json!(file.episode);
            }
            inbox["screenLockContinuity"] = json!({"window":s.window,"episode":s.episode});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_notice_needs_distinct_consent_and_continuous_file_lock() {
        let state = json!({"phoneId":"A","service":"preview","phoneRevoked":false,"stopped":false,"recoveryRequired":false,
            "alerts":{"until":1,"nonce":"reg"}});
        let at = Duration::from_secs;
        for (mode, trigger) in [
            (Window::Build, Trigger::DefaultFile),
            (Window::Selected, Trigger::SelectedFile),
        ] {
            let mut p = Publisher::default();
            let begin = mode.begin("preview", "A", Reminder::File);
            for bad in [
                Window::Quarter.begin("preview", "A", Reminder::File),
                Window::Hour.begin("preview", "A", Reminder::File),
                {
                    let mut v = begin.clone();
                    v["screenOnlyAlert"] = json!(true);
                    v
                },
                {
                    let mut v = begin.clone();
                    v["kind"] = json!("begin-lock-hint-alert");
                    v
                },
                {
                    let mut v = begin.clone();
                    v.as_object_mut().unwrap().remove("fileOnlyAlert");
                    v
                },
            ] {
                assert!(p.accept("a", &bad, &state, at(0)).is_err());
            }
            assert_eq!(
                p.accept("a", &begin, &state, at(0)).unwrap(),
                mode.ack(Reminder::File)
            );
            let write = |p: &mut Publisher, t, screen, file| {
                p.accept(
                    "a",
                    &json!({"kind":"lock-hint","locked":screen,(mode.file_field().unwrap()):file}),
                    &state,
                    at(t),
                )
                .unwrap();
            };
            write(&mut p, 0, false, true);
            assert!(p.arm(at(0), |_, _| unreachable!()).is_err());
            write(&mut p, 1, true, false);
            assert!(p.arm(at(1), |_, _| unreachable!()).is_err());
            write(&mut p, 2, false, false);
            let mut view = state.clone();
            p.attach(&mut view, at(2), false);
            assert!(view.get("fileAlertChallenge").is_none());
            p.attach(&mut view, at(2), true);
            p.arm(at(2), |actual, id| {
                assert_eq!(actual, trigger);
                assert_eq!(id, view["fileAlertChallenge"]);
                Ok("reg".into())
            })
            .unwrap();
            write(&mut p, 3, false, true);
            assert!(p.eligible(at(5)).is_none());
            write(&mut p, 5, false, false);
            write(&mut p, 6, true, true);
            write(&mut p, 7, false, true);
            assert!(p.eligible(at(7)).is_none());
            write(&mut p, 8, false, true);
            assert_eq!(p.eligible(at(8)), Some("reg"));
            write(&mut p, 9, false, false);
            assert!(p.eligible(at(9)).is_none());
            write(&mut p, 10, true, true);
            write(&mut p, 12, true, true);
            assert_eq!(p.eligible(at(12)), Some("reg"));
            assert!(p.eligible(at(15)).is_none());
            assert!(p.eligible(at(17)).is_none());
            assert!(
                p.accept(
                    "a",
                    &json!({"kind":"lock-hint","locked":false,(mode.file_field().unwrap()):true}),
                    &state,
                    at(17)
                )
                .is_err()
            );
        }
    }

    #[test]
    fn quiet_selected_file_rejects_default_samples_paths_alerts_and_long_sessions() {
        let state = json!({"phoneId":"A","service":"preview","phoneRevoked":false,"stopped":false,"recoveryRequired":false,
            "alerts":{"until":1,"nonce":"reg"}});
        let at = Duration::from_secs;
        let mut p = Publisher::default();
        let begin = Window::Selected.begin("preview", "A", Reminder::Quiet);
        let frame = json!({"kind":"lock-hint","locked":false,"selectedFileLocked":false});
        let default = json!({"kind":"lock-hint","locked":false,"defaultFileLocked":false});
        for (key, value) in [
            ("durationSeconds", json!(3600)),
            ("kind", json!("begin-lock-hint-alert")),
            ("defaultFile", json!(true)),
            ("path", json!("PRIVATE_CANARY")),
        ] {
            let mut bad = begin.clone();
            bad[key] = value;
            assert!(p.accept("a", &bad, &state, at(0)).is_err());
        }
        for mode in [Window::Build, Window::Hour, Window::Quarter] {
            p.accept(
                "a",
                &mode.begin("preview", "A", Reminder::Quiet),
                &state,
                at(0),
            )
            .unwrap();
            assert!(p.accept("a", &frame, &state, at(0)).is_err());
            p.close("a");
        }
        assert_eq!(
            p.accept("a", &begin, &state, at(0)).unwrap(),
            json!({"accepted":true,"selectedFile":true})
        );
        assert!(p.accept("b", &frame, &state, at(0)).is_err());
        assert!(p.accept("a", &default, &state, at(0)).is_err());
        for (key, value) in [
            ("defaultFileLocked", json!(true)),
            ("selectedFileLocked", json!("bad")),
            ("path", json!("PRIVATE_CANARY")),
        ] {
            let mut bad = frame.clone();
            bad[key] = value;
            assert!(p.accept("a", &bad, &state, at(0)).is_err());
        }
        for t in (0..900).step_by(2) {
            p.accept("a", &frame, &state, at(t)).unwrap();
        }
        assert!(p.arm(at(899), |_, _| unreachable!()).is_err());
        let mut last = state.clone();
        p.attach(&mut last, at(899), true);
        assert_eq!(last["selectedFileLock"], "U");
        assert!(last.get("defaultFileLock").is_none() && last.get("lockAlertChallenge").is_none());
        let mut end = state.clone();
        p.attach(&mut end, at(900), true);
        assert_eq!(end, state);
    }

    #[test]
    fn quiet_build_hint_never_extends_or_mixes_with_ordinary_sharing_or_alerts() {
        let state = json!({"phoneId":"A","service":"network-only","phoneRevoked":false,"stopped":false,"recoveryRequired":false,
            "alerts":{"until":1,"nonce":"reg"}});
        let at = Duration::from_secs;
        let mut p = Publisher::default();
        let begin = Window::Build.begin("system", "A", Reminder::Quiet);
        let ordinary = json!({"kind":"lock-hint","locked":false});
        let paired = json!({"kind":"lock-hint","locked":false,"defaultFileLocked":true});
        for (key, v) in [
            ("defaultFile", json!(false)),
            ("durationSeconds", json!(3600)),
            ("kind", json!("begin-lock-hint-alert")),
            ("phoneId", json!("other")),
        ] {
            let mut bad = begin.clone();
            bad[key] = v;
            assert!(p.accept("a", &bad, &state, at(0)).is_err());
        }
        for mode in [Window::Quarter, Window::Hour] {
            p.accept(
                "a",
                &mode.begin("system", "A", Reminder::Quiet),
                &state,
                at(0),
            )
            .unwrap();
            assert!(p.accept("a", &paired, &state, at(0)).is_err());
            p.accept("a", &ordinary, &state, at(0)).unwrap();
            let mut read = state.clone();
            p.attach(&mut read, at(0), true);
            assert!(read.get("defaultFileLock").is_none());
            p.close("a");
        }
        assert_eq!(
            p.accept("a", &begin, &state, at(0)).unwrap(),
            json!({"accepted":true,"defaultFile":true})
        );
        assert!(p.accept("b", &paired, &state, at(0)).is_err());
        assert!(p.accept("a", &ordinary, &state, at(0)).is_err());
        for (key, v) in [
            ("defaultFileLocked", json!("yes")),
            ("file", json!("private")),
            ("defaultFileLocked", json!(null)),
        ] {
            let mut bad = paired.clone();
            bad[key] = v;
            assert!(p.accept("a", &bad, &state, at(0)).is_err());
        }
        for t in (0..900).step_by(2) {
            p.accept("a", &paired, &state, at(t)).unwrap();
        }
        assert!(p.arm(at(899), |_, _| unreachable!()).is_err());
        let mut last = state.clone();
        p.attach(&mut last, at(899), true);
        assert_eq!(last["defaultFileLock"], "L");
        assert!(last.get("lockAlertChallenge").is_none());
        let mut end = state.clone();
        p.attach(&mut end, at(900), true);
        assert_eq!(end, state);
    }

    #[test]
    fn build_alert_only_tracks_screen_after_both_opt_ins_and_expires_with_file() {
        let state = json!({"phoneId":"A","service":"network-only","phoneRevoked":false,"stopped":false,"recoveryRequired":false,
            "alerts":{"until":1,"nonce":"reg"}});
        let at = Duration::from_secs;
        for (mode, source, other, field) in [
            (
                Window::Build,
                "defaultFile",
                "selectedFile",
                "defaultFileLock",
            ),
            (
                Window::Selected,
                "selectedFile",
                "defaultFile",
                "selectedFileLock",
            ),
        ] {
            let mut p = Publisher::default();
            let begin = mode.begin("system", "A", Reminder::Screen);
            assert_eq!(
                begin,
                json!({"kind":"begin-lock-hint-alert","service":"system","phoneId":"A",(source):true,"screenOnlyAlert":true})
            );
            for (key, value) in [
                ("durationSeconds", json!(3600)),
                ("phoneId", json!("B")),
                ("service", json!("preview")),
                ("kind", json!("begin-lock-hint")),
                ("screenOnlyAlert", json!(false)),
                (other, json!(true)),
                ("onFileLock", json!(true)),
                ("path", json!("PRIVATE")),
            ] {
                let mut bad = begin.clone();
                bad[key] = value;
                assert!(p.accept("a", &bad, &state, at(0)).is_err());
            }
            let sample = |screen, file| json!({"kind":"lock-hint","locked":screen,(mode.file_field().unwrap()):file});
            assert_eq!(
                p.accept("a", &begin, &state, at(0)).unwrap(),
                json!({"accepted":true,(source):true,"screenOnlyAlert":true})
            );
            assert!(p.arm(at(0), |_, _| unreachable!()).is_err());
            assert!(
                p.accept(
                    "a",
                    &json!({"kind":"lock-hint","locked":false}),
                    &state,
                    at(0)
                )
                .is_err()
            );
            assert!(p.accept("b", &sample(false, false), &state, at(0)).is_err());
            for t in [0, 2] {
                p.accept("a", &sample(true, true), &state, at(t)).unwrap();
                assert!(p.eligible(at(t)).is_none());
            }
            assert!(p.arm(at(2), |_, _| unreachable!()).is_err());
            p.accept("a", &sample(false, false), &state, at(4)).unwrap();
            let mut first = state.clone();
            p.attach(&mut first, at(4), true);
            let challenge = first["lockAlertChallenge"].as_str().unwrap();
            p.arm(at(4), |_, value| {
                assert_eq!(value, challenge);
                Ok("reg".into())
            })
            .unwrap();
            for t in [6, 8] {
                p.accept("a", &sample(false, true), &state, at(t)).unwrap();
                assert!(p.eligible(at(t)).is_none());
            }
            let mut file = state.clone();
            p.attach(&mut file, at(8), true);
            assert_eq!(file["lockAlertArmed"], true);
            assert_eq!(file[field], "L");
            assert_eq!(first["screenLockContinuity"], file["screenLockContinuity"]);
            assert_ne!(first["fileLockEpisode"], file["fileLockEpisode"]);
            p.accept("a", &sample(true, true), &state, at(10)).unwrap();
            assert!(p.eligible(at(10)).is_none());
            p.accept("a", &sample(true, false), &state, at(12)).unwrap();
            assert_eq!(p.eligible(at(12)), Some("reg"));
            p.spend();
            assert!(p.arm(at(12), |_, _| unreachable!()).is_err());
            for t in (14..900).step_by(2) {
                p.accept("a", &sample(true, false), &state, at(t)).unwrap();
                assert!(p.eligible(at(t)).is_none());
            }
            let mut last = state.clone();
            p.attach(&mut last, at(899), true);
            assert_eq!(last[field], "U");
            assert!(
                last.get("lockAlertArmed").is_none() && last.get("lockAlertChallenge").is_none()
            );
            let mut end = state.clone();
            p.attach(&mut end, at(900), true);
            assert_eq!(end, state);
        }
    }

    #[test]
    fn hour_requires_exact_opt_in_expires_and_never_rearms_or_extends() {
        let state = json!({"phoneId":"A","service":"preview","phoneRevoked":false,"stopped":false,"recoveryRequired":false,
            "alerts":{"until":1,"nonce":"reg"}});
        let at = Duration::from_secs;
        let mut p = Publisher::default();
        let begin = json!({"kind":"begin-lock-hint-alert","service":"preview","phoneId":"A","durationSeconds":3600});
        for duration in [
            json!(null),
            json!(true),
            json!(900),
            json!(3599),
            json!(3601),
            json!("3600"),
            json!(3600.0),
        ] {
            let mut bad = begin.clone();
            bad["durationSeconds"] = duration;
            assert!(p.accept("a", &bad, &state, at(0)).is_err());
        }
        for (key, value) in [
            ("service", "system"),
            ("phoneId", "B"),
            ("extra", "not-allowed"),
        ] {
            let mut bad = begin.clone();
            bad[key] = json!(value);
            assert!(p.accept("a", &bad, &state, at(0)).is_err());
        }
        let sample = |locked: bool| json!({"kind":"lock-hint","locked":locked});
        assert_eq!(
            p.accept("a", &begin, &state, at(10)).unwrap(),
            json!({"accepted":true,"durationSeconds":3600})
        );
        let mut challenge = None;
        for t in (10..3610).step_by(2) {
            let locked = (912..920).contains(&t);
            p.accept("a", &sample(locked), &state, at(t)).unwrap();
            let mut inbox = state.clone();
            p.attach(&mut inbox, at(t), true);
            assert_eq!(
                inbox["screenLockHint"],
                if locked { "locked" } else { "absent" }
            );
            assert!(inbox.get("durationSeconds").is_none());
            if t == 10 {
                challenge = Some(inbox["lockAlertChallenge"].as_str().unwrap().to_owned());
            }
            if t == 910 {
                assert!(p.accept("a", &begin, &state, at(t)).is_err());
                assert!(p.accept("b", &begin, &state, at(t)).is_err());
                assert!(p.accept("b", &sample(true), &state, at(t)).is_err());
                assert!(
                    p.accept(
                        "a",
                        &json!({"kind":"lock-hint","locked":false,"durationSeconds":3600}),
                        &state,
                        at(t)
                    )
                    .is_err()
                );
                p.arm(at(t), |_, id| {
                    assert_eq!(Some(id), challenge.as_deref());
                    Ok("reg".into())
                })
                .unwrap();
            }
            if t == 914 {
                assert_eq!(p.eligible(at(t)), Some("reg"));
                p.spend();
            } else if t > 914 {
                assert!(p.eligible(at(t)).is_none());
                assert!(
                    inbox.get("lockAlertArmed").is_none()
                        && inbox.get("lockAlertChallenge").is_none()
                );
            }
        }
        let mut last = state.clone();
        p.attach(&mut last, at(3609), true);
        assert_eq!(last["screenLockHint"], "absent");
        assert!(p.arm(at(3609), |_, _| unreachable!()).is_err());
        assert!(p.accept("a", &sample(true), &state, at(3610)).is_err());
        let mut expired = state.clone();
        p.attach(&mut expired, at(3610), true);
        assert_eq!(expired, state);
        p.accept("a", &begin, &state, at(3611)).unwrap();
        assert!(p.accept("a", &sample(true), &state, at(3616)).is_err());
    }

    #[test]
    fn file_locks_are_independent_of_desktop_locks_and_do_not_outlive_sharing() {
        let state = json!({"phoneId":"A","service":"preview","phoneRevoked":false,
            "stopped":false,"recoveryRequired":false});
        let at = Duration::from_secs;
        for mode in [Window::Build, Window::Selected] {
            let mut p = Publisher::default();
            let begin = mode.begin("preview", "A", Reminder::Quiet);
            let read = |p: &mut Publisher, t| {
                let mut v = state.clone();
                p.attach(&mut v, at(t), true);
                v
            };
            let sample = |p: &mut Publisher, t, screen: bool, locked: bool| {
                let frame =
                    json!({"kind":"lock-hint","locked":screen,(mode.file_field().unwrap()):locked});
                p.accept("a", &frame, &state, at(t)).unwrap();
            };
            p.accept("a", &begin, &state, at(0)).unwrap();
            let key = "fileLockEpisode";
            assert!(read(&mut p, 0).get(key).is_none());
            sample(&mut p, 1, false, false);
            let before = read(&mut p, 1);
            assert_eq!(
                uuid::Uuid::parse_str(before[key].as_str().unwrap())
                    .unwrap()
                    .get_version_num(),
                4
            );
            sample(&mut p, 2, false, true);
            sample(&mut p, 3, false, false);
            let after = read(&mut p, 3);
            assert_ne!(before[key], after[key]);
            assert_eq!(
                before["screenLockContinuity"],
                after["screenLockContinuity"]
            );
            assert_eq!(before.to_string().len(), after.to_string().len());
            sample(&mut p, 4, true, false);
            assert_eq!(after[key], read(&mut p, 4)[key]);
            sample(&mut p, 5, true, true);
            let locked = read(&mut p, 5);
            assert_ne!(after[key], locked[key]);
            sample(&mut p, 6, false, true);
            assert_eq!(locked[key], read(&mut p, 6)[key]);
            sample(&mut p, 7, false, false);
            assert_eq!(locked[key], read(&mut p, 7)[key]);
            assert!(read(&mut p, 12).get(key).is_none());
            p.accept("a", &begin, &state, at(13)).unwrap();
            sample(&mut p, 14, false, false);
            assert_ne!(locked[key], read(&mut p, 14)[key]);
            p.close("a");
            assert!(read(&mut p, 14).get(key).is_none());
            p.accept(
                "a",
                &Window::Quarter.begin("preview", "A", Reminder::Quiet),
                &state,
                at(15),
            )
            .unwrap();
            p.accept(
                "a",
                &json!({"kind":"lock-hint","locked":true}),
                &state,
                at(16),
            )
            .unwrap();
            assert!(read(&mut p, 16).get(key).is_none());
        }
    }

    #[test]
    fn lock_hint_continuity_rotates_only_on_new_lock_or_sharing_window() {
        let state = json!({"phoneId":"A","service":"network-only","phoneRevoked":false,"stopped":false,"recoveryRequired":false});
        let begin = json!({"kind":"begin-lock-hint","phoneId":"A","service":"system"});
        let mut p = Publisher::default();
        let at = Duration::from_secs;
        let read = |p: &mut Publisher, t| {
            let mut v = state.clone();
            p.attach(&mut v, at(t), false);
            assert_eq!(
                v.get("screenLockHint").is_some(),
                v.get("screenLockContinuity").is_some()
            );
            v["screenLockContinuity"].clone()
        };
        let publish = |p: &mut Publisher, t, locked: bool| {
            p.accept(
                "a",
                &json!({"kind":"lock-hint","locked":locked}),
                &state,
                at(t),
            )
            .unwrap();
            read(p, t)
        };
        p.accept("a", &begin, &state, at(0)).unwrap();
        assert!(read(&mut p, 0).is_null());
        let first = publish(&mut p, 1, false);
        for k in ["window", "episode"] {
            let text = first[k].as_str().unwrap();
            assert_eq!(uuid::Uuid::parse_str(text).unwrap().get_version_num(), 4);
        }
        assert_ne!(first["window"], first["episode"]);
        assert_eq!(first, publish(&mut p, 2, false));
        let lock = publish(&mut p, 3, true);
        assert_eq!(first["window"], lock["window"]);
        assert_ne!(first["episode"], lock["episode"]);
        assert_eq!(lock, publish(&mut p, 4, true));
        assert_eq!(lock, publish(&mut p, 5, false));
        let again = publish(&mut p, 6, true);
        assert_eq!(lock["window"], again["window"]);
        assert_ne!(lock["episode"], again["episode"]);
        assert!(read(&mut p, 10).is_null());
        assert!(read(&mut p, 11).is_null());
        p.accept("a", &begin, &state, at(12)).unwrap();
        let replacement = publish(&mut p, 13, false);
        assert_ne!(again["window"], replacement["window"]);
        assert_ne!(again["episode"], replacement["episode"]);
    }

    #[test]
    fn lock_notice_requires_fresh_baseline_and_continuous_samples() {
        let state = json!({"phoneId":"A","service":"network-only","phoneRevoked":false,"stopped":false,"recoveryRequired":false});
        let begin = json!({"kind":"begin-lock-hint-alert","phoneId":"A","service":"system"});
        let at = Duration::from_secs;
        let mut p = Publisher::default();
        p.accept("test", &begin, &state, at(0)).unwrap();
        let sample = |p: &mut Publisher, t, locked: bool| {
            p.accept(
                "test",
                &json!({"kind":"lock-hint","locked":locked}),
                &state,
                at(t),
            )
            .unwrap();
        };
        assert!(p.arm(at(0), |_, _| unreachable!()).is_err());
        sample(&mut p, 3, false);
        assert!(p.arm(at(5), |_, _| unreachable!()).is_err());
        sample(&mut p, 5, false);
        p.arm(at(5), |_, _| Ok("enrollment".into())).unwrap();
        sample(&mut p, 6, true);
        assert_eq!(p.eligible(at(8)), None); // elapsed time alone is insufficient
        sample(&mut p, 8, false);
        sample(&mut p, 9, true);
        sample(&mut p, 10, true);
        assert_eq!(p.eligible(at(10)), None);
        sample(&mut p, 11, true);
        assert_eq!(p.eligible(at(11)), Some("enrollment"));
        assert_eq!(p.eligible(at(15)), None);
        assert_eq!(p.eligible(at(16)), None);
        assert!(p.0.is_none());
    }

    #[test]
    fn lock_hint_accepts_only_the_matching_real_service_mode() {
        for (service, expected) in [
            ("network-only", Some("system")),
            ("devkey.test.local-server", Some("system")),
            ("preview", Some("preview")),
            ("system", None),
            ("devkey.test.", None),
            ("devkey.test.a/b", None),
            ("other", None),
            ("", None),
        ] {
            let state = json!({"phoneId":"A","service":service,"phoneRevoked":false,"stopped":false,"recoveryRequired":false});
            for mode in [
                "preview",
                "system",
                "network-only",
                "devkey.test.local-server",
            ] {
                let begin = json!({"kind":"begin-lock-hint","phoneId":"A","service":mode});
                let accepted = Publisher::default()
                    .accept("test", &begin, &state, Duration::ZERO)
                    .is_ok();
                assert_eq!(accepted, Some(mode) == expected, "{service}/{mode}");
            }
        }
    }

    #[test]
    fn lock_hint_requires_bound_live_publisher_and_never_extends_its_window() {
        let state = json!({"phoneId":"A","service":"network-only","phoneRevoked":false,"stopped":false,"recoveryRequired":false});
        let begin = json!({"kind":"begin-lock-hint","phoneId":"A","service":"system"});
        let hint = json!({"kind":"lock-hint","locked":true});
        let mut p = Publisher::default();
        let at = Duration::from_secs;
        let view = |p: &mut Publisher, t| {
            let mut v = state.clone();
            p.attach(&mut v, at(t), false);
            v["screenLockHint"].clone()
        };
        for (field, value) in [
            ("phoneId", json!("B")),
            ("service", json!("preview")),
            ("extra", json!(true)),
        ] {
            let mut bad = begin.clone();
            bad[field] = value;
            assert!(p.accept("a", &bad, &state, at(0)).is_err());
        }
        assert!(p.accept("a", &hint, &state, at(0)).is_err());
        p.accept("a", &begin, &state, at(0)).unwrap();
        assert!(view(&mut p, 0).is_null());
        assert!(p.accept("b", &begin, &state, at(0)).is_err());
        assert!(p.accept("b", &hint, &state, at(0)).is_err());
        p.accept("a", &hint, &state, at(2)).unwrap();
        p.close("b");
        assert_eq!(view(&mut p, 4), "locked");
        assert!(view(&mut p, 5).is_null());
        assert!(p.accept("a", &hint, &state, at(7)).is_err());
        p.accept("a", &begin, &state, at(10)).unwrap();
        for t in (10..910).step_by(2) {
            p.accept("a", &hint, &state, at(t)).unwrap();
        }
        assert_eq!(view(&mut p, 909), "locked");
        assert!(view(&mut p, 910).is_null());
        for key in ["phoneRevoked", "stopped", "recoveryRequired"] {
            let mut stale = state.clone();
            stale[key] = json!(true);
            assert!(p.accept("a", &begin, &stale, at(1)).is_err());
            p.accept("a", &begin, &state, at(1)).unwrap();
            p.accept("a", &hint, &state, at(1)).unwrap();
            p.attach(&mut stale, at(2), false);
            assert!(stale.get("screenLockHint").is_none());
            assert!(view(&mut p, 2).is_null());
        }
        p.accept("a", &begin, &state, at(3)).unwrap();
        p.accept("a", &hint, &state, at(4)).unwrap();
        assert!(view(&mut p, 3).is_null());
    }
}
