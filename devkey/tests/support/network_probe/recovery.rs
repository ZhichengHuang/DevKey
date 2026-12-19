//! Post-finish checks only. Keep the lookup values out of the acceptance
//! summary, error messages and Debug output.
use super::{End, MAX_NETWORK_ROUNDS};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::process::{Command, Output};

pub struct Recovery {
    pub(super) preview: bool,
    pub(super) operation: String,
    pub(super) end: End,
    pub(super) id: String,
    pub(super) code: String,
    pub(super) pins: Vec<String>,
}

pub(super) fn record(pins: &mut Vec<String>, live: &Value) -> Result<()> {
    let pin = live["roundCheck"].as_str().context("missing round check")?;
    let uuid = pin.strip_prefix("nr1-").context("invalid round check")?;
    ensure!(
        uuid::Uuid::parse_str(uuid)
            .is_ok_and(|v| v.get_version_num() == 4 && v.to_string() == uuid)
            && !pins.iter().any(|old| old == pin),
        "invalid or reused round check"
    );
    pins.push(pin.into());
    Ok(())
}

impl Recovery {
    pub fn verify(self, command: impl Fn() -> Command) -> Result<Value> {
        self.inspect(|pin| {
            let mut helper = command();
            if !self.preview {
                helper.arg("--system");
            }
            helper.args(["check-network-recovery", &self.id, &self.code]);
            if let Some(pin) = pin {
                helper.args(["--round", &self.operation, pin]);
            }
            helper.output().context("cannot query recovery evidence")
        })
    }

    fn expected(&self) -> Result<(u8, &'static str)> {
        let (count, state) = match self.end {
            End::Deny => (0, "denied"),
            End::Finish => (1, "finished"),
            End::Revoke | End::BetweenRevoke => (1, "revoked"),
            End::Rounds => (MAX_NETWORK_ROUNDS, "finished"),
        };
        ensure!(
            self.pins.len() == usize::from(count),
            "unexpected round count"
        );
        Ok((count, state))
    }

    // Check the originating connection before dropping it. A denied request
    // has no activation to pin, so only the ordinary finish lookup applies.
    pub fn verify_connection(&self, tool: &mut super::Tool<'_>, base: i32) -> Result<()> {
        let (count, state) = self.expected()?;
        let lookup = tool(base, "get_status", json!({"finishId":self.id}), true);
        let finish = &lookup["finishReceipt"];
        ensure!(
            finish["id"] == self.id
                && finish["preview"] == self.preview
                && finish["finished"] == true
                && finish["auditRecorded"] == true
                && lookup.get("networkRecovery").is_none(),
            "missing or incomplete finish lookup"
        );
        if count == 0 {
            ensure!(finish["stateBeforeFinish"] == "denied", "missing denial");
            return Ok(());
        }
        for (index, pin) in self.pins.iter().enumerate() {
            let last = index + 1 == self.pins.len();
            let query = json!({"recovery":{"id":self.id, "checkCode":self.code,
                "operation":self.operation, "roundCheck":pin}});
            let report = tool(base + 1 + index as i32, "get_status", query, last);
            if last {
                ensure!(
                    report["finishReceipt"] == *finish
                        && report["task"].is_null()
                        && report["liveGrants"] == 0
                        && report.get("requestGuard").is_none()
                        && report["networkRecovery"]
                            == json!({
                                "id":self.id, "preview":self.preview, "operation":self.operation,
                                "state":state, "progress":{"attempt":count,"recovery":"restored"},
                                "readiness":"ready","roundMatched":true,"confirmed":true
                            }),
                    "originating connection did not confirm the final round"
                );
            }
        }
        Ok(())
    }

    fn inspect(&self, mut run: impl FnMut(Option<&str>) -> Result<Output>) -> Result<Value> {
        let (count, state) = self.expected()?;
        let stale = self.pins.len().saturating_sub(1);
        for previous in &self.pins[..stale] {
            let reply = run(Some(previous))?;
            ensure!(
                reply.status.code() == Some(1)
                    && reply.stdout.is_empty()
                    && reply.stderr == b"Error: no matching recent network decision\n",
                "no explicit rejection of prior round"
            );
        }
        // Always end with a fresh positive service response, including a
        // denied request's zero-attempt report. An outage never counts.
        let result = run(self.pins.last().map(String::as_str))?;
        let applied = count > 0;
        ensure!(
            if applied {
                result.status.success() && result.stderr.is_empty()
            } else {
                result.status.code() == Some(1)
                    && result.stderr
                        == b"Error: recovery not confirmed, inspect status and network settings\n"
            },
            "unexpected recovery check exit"
        );
        let report: Value =
            serde_json::from_slice(&result.stdout).context("invalid recovery report")?;
        let mut expected = json!({
            "id":self.id, "preview":self.preview, "operation":self.operation,
            "state":state, "progress":{"attempt":count, "recovery":if applied {"restored"} else {"noRecord"}},
            "readiness":"ready", "stopped":false, "recoveryRequired":false,
            "confirmed":applied
        });
        if applied {
            expected["roundMatched"] = json!(true);
        }
        ensure!(
            report == expected && result.stdout == format!("{report}\n").as_bytes(),
            "recovery report did not match the reviewed task and final round"
        );
        Ok(
            json!({"attempts":count,"roundMatched":applied,"staleRoundsRejected":stale,"confirmed":applied}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

    fn output(exit: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(exit << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    fn evidence(end: End) -> Recovery {
        Recovery {
            preview: false,
            operation: "network.vpn".into(),
            end,
            id: devkey::random(),
            code: "1234-DCBA".into(),
            pins: Vec::new(),
        }
    }

    #[test]
    fn only_distinct_live_rounds_can_be_recorded() {
        let mut pins = vec![];
        let pin = format!("nr1-{}", devkey::random());
        let live = json!({"roundCheck":pin});
        record(&mut pins, &live).unwrap();
        for bad in [
            live,
            json!({}),
            json!({"roundCheck":null}),
            json!({"roundCheck":pin.to_uppercase()}),
            json!({"roundCheck":"nr1-00000000-0000-0000-0000-000000000000"}),
        ] {
            assert!(record(&mut pins, &bad).is_err());
        }
        assert_eq!(pins, [pin]);
    }

    #[test]
    fn stale_refusals_require_an_explicit_reply_and_a_matching_final_round() {
        let mut evidence = evidence(End::Rounds);
        for _ in 0..3 {
            record(
                &mut evidence.pins,
                &json!({"roundCheck":format!("nr1-{}",devkey::random())}),
            )
            .unwrap();
        }
        let ok = json!({"id":evidence.id,"preview":false,"operation":"network.vpn",
            "state":"finished","progress":{"attempt":3,"recovery":"restored"},
            "readiness":"ready","stopped":false,"recoveryRequired":false,"confirmed":true,"roundMatched":true});
        let stale = "Error: no matching recent network decision\n";
        let check = |previous: Output, last: Output| {
            let mut index = 0;
            let report = evidence.inspect(|pin| {
                assert_eq!(pin, Some(evidence.pins[index].as_str()));
                index += 1;
                Ok(if index < 3 {
                    previous.clone()
                } else {
                    last.clone()
                })
            });
            if report.is_ok() {
                assert_eq!(index, 3);
            }
            report
        };
        let refused = output(1, "", stale);
        let final_reply = output(0, &format!("{ok}\n"), "");
        assert_eq!(
            check(refused.clone(), final_reply.clone()).unwrap(),
            json!({"attempts":3,"roundMatched":true,"staleRoundsRejected":2,"confirmed":true})
        );
        for bad in [
            output(1, "", ""),
            output(1, "", "Error: connection lost\n"),
            output(2, "", stale),
            output(1, "{}", stale),
            final_reply.clone(),
        ] {
            assert!(check(bad, final_reply.clone()).is_err());
        }
        for (k, v) in [
            ("id", json!("other")),
            ("preview", json!(true)),
            ("roundMatched", json!(false)),
            ("state", json!("revoked")),
            ("progress", json!({"attempt":2,"recovery":"restored"})),
            ("extra", json!(true)),
        ] {
            let mut bad = ok.clone();
            bad[k] = v;
            assert!(check(refused.clone(), output(0, &format!("{bad}\n"), "")).is_err());
        }
        let duplicate = ok.to_string().replacen('{', "{\"confirmed\":false,", 1);
        assert!(check(refused.clone(), output(0, &format!("{duplicate}\n"), "")).is_err());
        assert!(check(refused.clone(), refused).is_err());
    }

    #[test]
    fn denial_requires_a_zero_attempt_report_without_a_round() {
        let mut evidence = evidence(End::Deny);
        let denied = json!({"id":evidence.id,"preview":false,"operation":"network.vpn",
            "state":"denied","progress":{"attempt":0,"recovery":"noRecord"},
            "readiness":"ready","stopped":false,"recoveryRequired":false,"confirmed":false});
        let reply = output(
            1,
            &format!("{denied}\n"),
            "Error: recovery not confirmed, inspect status and network settings\n",
        );
        assert_eq!(
            evidence
                .inspect(|pin| {
                    assert!(pin.is_none());
                    Ok(reply.clone())
                })
                .unwrap(),
            json!({"attempts":0,"roundMatched":false,"staleRoundsRejected":0,"confirmed":false})
        );
        assert!(evidence.inspect(|_| Ok(output(1, "", ""))).is_err());
        evidence.pins.push("unexpected".into());
        assert!(evidence.inspect(|_| panic!("unexpected command")).is_err());
    }
}
