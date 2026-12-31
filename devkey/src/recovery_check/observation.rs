//! A read-only follow-up on a single, already authenticated local connection.
//! No lookup by task alone, no reconnect and no attempt to drive cleanup.
use super::{FAILED, validate};
use anyhow::{Result, ensure};
use devkey::round_guard::Sample;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::BufReader,
    net::UnixStream,
    time::{sleep, timeout},
};

const MAX_PENDING: u8 = 3;
const REQUIRED: u8 = 3;
const BUDGET: Duration = Duration::from_secs(12);
const MAX_GAP: Duration = Duration::from_secs(4);

#[derive(Default)]
struct History {
    attempt: Option<u64>,
    pending: u8,
    good: u8,
    first: Option<Value>,
}

impl History {
    // Only an applied, still occupied original round can lead into the
    // observation. Once restoration has been observed, never start over.
    fn push(&mut self, mut report: Value) -> Result<Option<Value>> {
        let attempt = report["progress"]["attempt"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!(FAILED))?;
        ensure!(*self.attempt.get_or_insert(attempt) == attempt, FAILED);
        let stable = report["confirmed"] == true;
        if stable {
            ensure!(
                self.first.get_or_insert_with(|| report.clone()) == &report,
                FAILED
            );
            self.good += 1;
            if self.good < REQUIRED {
                return Ok(None);
            }
        } else if self.good == 0
            && self.pending < MAX_PENDING
            && report["state"] == "applied"
            && report["progress"]["recovery"] == "pending"
            && report["readiness"] == "busy"
            && report["stopped"] == false
            && report["recoveryRequired"] == false
        {
            self.pending += 1;
            return Ok(None);
        }
        report["observation"] = json!({"samples":self.pending+self.good+u8::from(!stable),
            "confirmedSamples":self.good,"stable":stable});
        report["resumeAllowed"] = json!(false);
        report["finishReceiptChecked"] = json!(false);
        Ok(Some(report))
    }
}

fn clock() -> Result<Sample> {
    Sample::read().map_err(|_| anyhow::anyhow!(FAILED))
}
fn elapsed(start: &Sample, previous: &Sample, now: &Sample) -> Result<()> {
    ensure!(
        now.since(start).is_ok_and(|age| age < BUDGET)
            && now.since(previous).is_ok_and(|age| age < MAX_GAP),
        FAILED
    );
    Ok(())
}

// An invalid report may be hidden from MCP without poisoning the socket.
// An interrupted transport, timeout or clock failure must drop that socket.
pub(super) enum Outcome {
    Cancelled,
    Completed(Result<Value>),
}

pub(super) async fn run(
    peer: &mut BufReader<UnixStream>,
    req: &Value,
    interrupt: impl Future<Output = Result<()>>,
) -> Result<Outcome> {
    ensure!(req.get("roundCheck").is_some(), FAILED);
    let start = clock()?;
    let mut previous = clock()?;
    let mut history = History::default();
    tokio::pin!(interrupt);
    let observe = async {
        loop {
            elapsed(&start, &previous, &clock()?)?;
            let started = std::cell::Cell::new(false);
            let fetch = crate::round_check::timed(
                async {
                    started.set(true);
                    crate::exchange(peer, req.clone()).await
                },
                FAILED,
            );
            tokio::pin!(fetch);
            let (reply, _) = tokio::select! {
                biased;
                stop=&mut interrupt=>{
                    stop?;
                    // Drain only this in-flight read. Never send cancellation RPCs
                    // to the daemon, or let a late reply satisfy another check.
                    if started.get() { fetch.await.map_err(|_|anyhow::anyhow!(FAILED))?; }
                    return Ok(Outcome::Cancelled);
                }
                result=&mut fetch=>result.map_err(|_|anyhow::anyhow!(FAILED))?,
            };
            let now = clock()?;
            elapsed(&start, &previous, &now)?;
            previous = now;
            match validate(req, reply).and_then(|value| history.push(value)) {
                Ok(Some(report)) => return Ok(Outcome::Completed(Ok(report))),
                Err(e) => return Ok(Outcome::Completed(Err(e))),
                Ok(None) => {}
            }
            tokio::select! {
                biased;
                stop=&mut interrupt=>{stop?;return Ok(Outcome::Cancelled);}
                _=sleep(Duration::from_secs(1))=>{}
            }
        }
    };
    timeout(BUDGET, observe)
        .await
        .map_err(|_| anyhow::anyhow!(FAILED))?
}

#[cfg(test)]
mod tests {
    use super::super::{TOOL, call, lookup, unavailable};
    use super::*;

    fn params() -> Value {
        json!({"name":TOOL,"arguments":{"id":devkey::random(),"checkCode":"ABCD-1234",
            "operation":"network.https","roundCheck":format!("nr1-{}",devkey::random())}})
    }

    fn reply(req: &Value) -> Value {
        json!({"result":{"id":req["id"],"checkCode":req["checkCode"],"roundCheck":req["roundCheck"],
            "operation":req["operation"],"preview":true,"state":"finished",
            "progress":{"attempt":1,"recovery":"restored"},"readiness":"ready",
            "stopped":false,"recoveryRequired":false}})
    }

    #[test]
    fn pending_is_bounded_and_never_restarts_after_confirmation() {
        let req = lookup(&params(), true).unwrap();
        let restored = validate(&req, reply(&req)).unwrap();
        let mut busy = reply(&req);
        busy["result"]["state"] = json!("applied");
        busy["result"]["progress"]["recovery"] = json!("pending");
        busy["result"]["readiness"] = json!("busy");
        let pending = validate(&req, busy).unwrap();
        for n in 0..=MAX_PENDING {
            let mut history = History::default();
            for _ in 0..n {
                assert!(history.push(pending.clone()).unwrap().is_none());
            }
            for _ in 1..REQUIRED {
                assert!(history.push(restored.clone()).unwrap().is_none());
            }
            let end = history.push(restored.clone()).unwrap().unwrap();
            assert_eq!(
                end["observation"],
                json!({"samples":n+3,"confirmedSamples":3,"stable":true})
            );
            assert_eq!(end["confirmed"], true);
            assert_eq!(end["resumeAllowed"], false);
            assert!(!end.to_string().contains("ABCD-1234"));
            assert!(
                !end.to_string()
                    .contains(req["roundCheck"].as_str().unwrap())
            );
        }
        for good in 0..REQUIRED {
            let mut history = History::default();
            for _ in 0..MAX_PENDING {
                assert!(history.push(pending.clone()).unwrap().is_none());
            }
            for _ in 0..good {
                assert!(history.push(restored.clone()).unwrap().is_none());
            }
            let end = history.push(pending.clone()).unwrap().unwrap();
            assert_eq!(
                end["observation"],
                json!({"samples":4+good,"confirmedSamples":good,"stable":false})
            );
            assert_eq!(end["confirmed"], false);
        }
        for key in ["stopped", "recoveryRequired"] {
            let mut blocked = pending.clone();
            blocked[key] = json!(true);
            let end = History::default().push(blocked).unwrap().unwrap();
            assert_eq!(end["observation"]["samples"], 1);
            assert_eq!(end["confirmed"], false);
        }
    }

    #[test]
    fn inconsistent_round_or_terminal_state_cannot_give_a_positive_result() {
        let req = lookup(&params(), true).unwrap();
        let restored = validate(&req, reply(&req)).unwrap();
        for state_change in [true, false] {
            let mut changed = reply(&req);
            let mut history = History::default();
            assert!(history.push(restored.clone()).unwrap().is_none());
            if state_change {
                changed["result"]["state"] = json!("spent");
            } else {
                changed["result"]["progress"]["attempt"] = json!(2);
            }
            let next = validate(&req, changed).unwrap();
            assert_eq!(next["confirmed"], true);
            assert!(history.push(next).is_err());
        }
    }

    #[tokio::test]
    async fn pre_cancel_and_invalid_options_never_send_a_request() {
        let (peer, other) = UnixStream::pair().unwrap();
        let mut peer = BufReader::new(peer);
        let mut p = params();
        for invalid in [json!(false), json!(null), json!(1), json!("true")] {
            p["arguments"]["observe"] = invalid;
            assert_eq!(
                call(&mut peer, true, &p, std::future::ready(Ok(())))
                    .await
                    .unwrap(),
                Some(unavailable())
            );
        }
        p["arguments"]["observe"] = json!(true);
        assert!(
            call(&mut peer, true, &p, std::future::ready(Ok(())))
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            other.try_read(&mut [0; 1]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[tokio::test]
    async fn cancel_drains_only_the_current_reply_before_reuse() {
        let (peer, other) = UnixStream::pair().unwrap();
        let mut peer = BufReader::new(peer);
        let mut p = params();
        let first = lookup(&p, true).unwrap();
        p["arguments"]["observe"] = json!(true);
        let second = params();
        let next = lookup(&second, true).unwrap();
        let (send, recv) = tokio::sync::oneshot::channel();
        let server = async {
            let mut other = BufReader::new(other);
            assert_eq!(crate::line(&mut other, 4096).await.unwrap().unwrap(), first);
            send.send(()).unwrap();
            tokio::task::yield_now().await;
            crate::send(other.get_mut(), &reply(&first)).await.unwrap();
            assert_eq!(crate::line(&mut other, 4096).await.unwrap().unwrap(), next);
            crate::send(other.get_mut(), &reply(&next)).await.unwrap();
        };
        let client = async {
            assert!(
                call(&mut peer, true, &p, async {
                    recv.await?;
                    Ok(())
                })
                .await
                .unwrap()
                .is_none()
            );
            let out = call(&mut peer, true, &second, std::future::pending())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(out["structuredContent"]["id"], next["id"]);
            assert_eq!(out["structuredContent"]["confirmed"], true);
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(server, client);
        })
        .await
        .unwrap();
    }
}
