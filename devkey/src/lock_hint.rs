//! Volatile, advisory input from the same user's desktop on the local socket.
//! Never part of authority state, audit, MCP status, receipts or push messages.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(900);
const FRESH: Duration = Duration::from_secs(5);

struct Session {
    owner: String,
    start: Duration,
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
            .is_some_and(|s| at < s.last || at - s.last >= FRESH || at - s.start >= LIMIT)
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
        if req["kind"] == "begin-lock-hint" {
            ensure!(
                self.0.is_none()
                    && state["phoneId"].is_string()
                    && matches!(state["service"].as_str(), Some("preview" | "system"))
                    && req
                        == &json!({"kind":"begin-lock-hint","phoneId":state["phoneId"],"service":state["service"]}),
                "cannot start lock hint"
            );
            self.0 = Some(Session {
                owner: owner.into(),
                start: at,
                last: at,
                hint: None,
            });
        } else {
            let Some(s) = self.0.as_mut().filter(|s| s.owner == owner) else {
                anyhow::bail!("no lock hint session")
            };
            let Some(locked) = req["locked"].as_bool() else {
                anyhow::bail!("invalid lock hint")
            };
            ensure!(
                req == &json!({"kind":"lock-hint","locked":locked}),
                "invalid lock hint"
            );
            // The desktop samples after the preceding acknowledgment. Bound
            // freshness by that earlier instant, including transport stalls.
            s.hint = Some((s.last, locked));
            s.last = at;
        }
        Ok(json!({"accepted":true}))
    }

    // Called only after a successful signed inbox read, before encryption.
    pub fn attach(&mut self, inbox: &mut Value, at: Duration) {
        self.expire(at);
        if inbox["stopped"] != false
            || inbox["phoneRevoked"] != false
            || inbox["recoveryRequired"] != false
        {
            self.0 = None;
            return;
        }
        if let Some((start, locked)) = self.0.as_ref().and_then(|s| s.hint)
            && at - start < FRESH
        {
            // Equal-length values avoid disclosing the bit via packet length.
            inbox["screenLockHint"] = json!(if locked { "locked" } else { "absent" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_hint_requires_bound_live_publisher_and_never_extends_its_window() {
        let state = json!({"phoneId":"A","service":"system","phoneRevoked":false,"stopped":false,"recoveryRequired":false});
        let begin = json!({"kind":"begin-lock-hint","phoneId":"A","service":"system"});
        let hint = json!({"kind":"lock-hint","locked":true});
        let mut p = Publisher::default();
        let at = Duration::from_secs;
        let view = |p: &mut Publisher, t| {
            let mut v = state.clone();
            p.attach(&mut v, at(t));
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
            p.attach(&mut stale, at(2));
            assert!(stale.get("screenLockHint").is_none());
            assert!(view(&mut p, 2).is_null());
        }
        p.accept("a", &begin, &state, at(3)).unwrap();
        p.accept("a", &hint, &state, at(4)).unwrap();
        assert!(view(&mut p, 3).is_null());
    }
}
