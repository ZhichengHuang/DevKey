//! Point-in-time check for a local test runner. No command execution,
//! approval, lease renewal, session attachment or public bridge endpoint.
use super::{exchange, uid};
use anyhow::{Context, Result, ensure};
use devkey::{Handler, Manager, continuous_time, now};
use devkey_protocol::LEASE_SECONDS;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::{io::BufReader, net::UnixStream, time::timeout};

const KIND: &str = "check-network-round";
const USAGE: &str = "check-network-round OPERATION ROUND_CHECK MIN_SECONDS (1..299)";
const FAILED: &str = "network round not confirmed; stop tests and inspect mac_current_task";
const LIMIT: Duration = Duration::from_secs(5);

pub(super) fn validate_round(operation: &str, pin: &str) -> Result<()> {
    ensure!(
        matches!(
            operation,
            "network.dns" | "network.socks" | "network.http" | "network.https" | "network.vpn"
        ),
        USAGE
    );
    let id = pin.strip_prefix("nr1-").context(USAGE)?;
    ensure!(
        uuid::Uuid::parse_str(id).is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == id),
        USAGE
    );
    Ok(())
}

fn request(operation: &str, pin: &str, preview: bool) -> Result<Value> {
    validate_round(operation, pin)?;
    Ok(json!({"kind":KIND,"operation":operation,"roundCheck":pin,"preview":preview}))
}

fn parse(args: &[String], preview: bool) -> Result<(Value, u64)> {
    let [op, pin, seconds] = args else {
        anyhow::bail!(USAGE)
    };
    let minimum = seconds.parse::<u64>().context(USAGE)?;
    ensure!(
        (1..LEASE_SECONDS).contains(&minimum) && minimum.to_string() == *seconds,
        USAGE
    );
    Ok((request(op, pin, preview)?, minimum))
}

pub fn inspect<H: Handler>(manager: &mut Manager<H>, req: &Value, at: u64) -> Result<Value> {
    let operation = req["operation"].as_str().context(FAILED)?;
    let pin = req["roundCheck"].as_str().context(FAILED)?;
    let preview = req["preview"].as_bool().context(FAILED)?;
    ensure!(req == &request(operation, pin, preview)?, FAILED);
    let until = manager.check_network_round(operation, pin, preview, at)?;
    Ok(
        json!({"operation":operation,"roundCheck":pin,"preview":preview,"until":until,"networkConfirmed":true}),
    )
}

fn validate(req: &Value, reply: Value, minimum: u64, at: u64) -> Result<Value> {
    let until = reply["result"]["until"].as_u64().context(FAILED)?;
    ensure!(
        reply
            == json!({"result":{"operation":req["operation"],"roundCheck":req["roundCheck"],
        "preview":req["preview"],"until":until,"networkConfirmed":true}}),
        FAILED
    );
    let left = until.saturating_sub(at);
    // The wall clock is floored to whole seconds. Reserve the fractional
    // second so the requested budget is still available at this sample.
    ensure!(
        left <= LEASE_SECONDS && left > minimum,
        "insufficient time or invalid deadline; stop tests"
    );
    Ok(
        json!({"operation":req["operation"],"preview":req["preview"],"networkConfirmed":true,
        "until":until,"secondsLeft":left}),
    )
}

pub async fn run(sock: &Path, system: bool, args: &[String]) -> Result<Value> {
    let (req, minimum) = parse(args, !system)?;
    let (reply, at) = checked_exchange(sock, system, &req, FAILED).await?;
    validate(&req, reply, minimum, at)
}

pub(super) async fn checked_exchange(
    sock: &Path,
    system: bool,
    req: &Value,
    failed: &'static str,
) -> Result<(Value, u64)> {
    timed(
        async {
            let mut peer = BufReader::new(UnixStream::connect(sock).await?);
            ensure!(
                peer.get_ref().peer_cred()?.uid() == if system { 0 } else { uid() },
                failed
            );
            exchange(&mut peer, req.clone()).await
        },
        failed,
    )
    .await
}

// Bound both local readbacks and account for system sleep during a getter.
pub(super) async fn timed(
    exchange: impl Future<Output = Result<Value>>,
    failed: &'static str,
) -> Result<(Value, u64)> {
    let start = continuous_time()?;
    let before = now();
    let reply = timeout(LIMIT, exchange).await.context(failed)??;
    let at = now();
    let elapsed = continuous_time()?.checked_sub(start).context(failed)?;
    ensure!(
        elapsed <= LIMIT && at >= before && (at - before).abs_diff(elapsed.as_secs()) <= 1,
        failed
    );
    Ok((reply, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_round_requires_a_specific_operation_activation_and_budget() {
        let pin = "nr1-c4b149a8-8336-4285-87cd-34285e5aad8a".to_owned();
        let args = |s: &str| ["network.http".into(), pin.clone(), s.into()];
        for seconds in [
            "",
            "0",
            "-1",
            "01",
            "+2",
            "300",
            "1.5",
            "1 ",
            "18446744073709551616",
        ] {
            assert!(parse(&args(seconds), true).is_err());
        }
        for seconds in ["1", "299"] {
            parse(&args(seconds), false).unwrap();
        }
        assert!(parse(&args("5")[..2], true).is_err());
        assert!(request("network.*", &pin, true).is_err());
        for bad in [
            &pin[4..],
            &pin.to_uppercase(),
            &format!("{pin} "),
            "nr1-00000000-0000-0000-0000-000000000000",
        ] {
            assert!(request("network.dns", bad, true).is_err());
        }
    }

    #[test]
    fn network_round_rejects_mismatched_or_stale_replies_and_redacts_pin() {
        let pin = format!("nr1-{}", devkey::random());
        let req = request("network.https", &pin, false).unwrap();
        let reply = json!({"result":{"operation":"network.https","preview":false,"roundCheck":pin,
            "networkConfirmed":true,"until":400}});
        for at in [99, 390, 400, 401] {
            assert!(validate(&req, reply.clone(), 10, at).is_err());
        }
        let result = validate(&req, reply.clone(), 10, 389).unwrap();
        assert_eq!(
            result,
            json!({"operation":"network.https","preview":false,"networkConfirmed":true,"until":400,"secondsLeft":11})
        );
        for (k, v) in [
            ("preview", json!(true)),
            ("operation", json!("network.http")),
            ("roundCheck", json!("other")),
            ("networkConfirmed", json!(false)),
            ("receipts", json!({})),
            ("until", json!("400")),
        ] {
            let mut bad = reply.clone();
            bad["result"][k] = v;
            assert!(validate(&req, bad, 10, 100).is_err());
        }
        let mut bad = reply;
        bad["error"] = json!("busy");
        assert!(validate(&req, bad, 10, 100).is_err());
    }
}
