//! Device-signed snapshot. Neither the server nor the local journal is
//! modified. Only the separate read-window operation can spend a use.
use super::*;
use grants::windows::{DURATION, MAX_USES, Query, Snapshot};
use serde_json::Value;

pub(super) fn inspect(client: &Client<'_>, http: Transport) -> Result<String> {
    let p = client.profile;
    let at = now()?;
    // Never contact the server when local evidence is corrupt.
    let original = client.read(at)?.map(|r| r.tag);
    let mut query = Query {
        owner: p.owner.clone(),
        device: client.enrollment.device.clone(),
        public_key: client.enrollment.public_key.clone(),
        resource: p.target.resource(&p.site),
        issued: at,
        nonce: random()?.to_string(),
        signature: String::new(),
    };
    let signature: Signature = client.key.sign(query.message().as_bytes());
    query.signature = STANDARD.encode(signature.to_der());
    let encoded = Zeroizing::new(serde_json::to_vec(&query).map_err(|_| INVALID)?);
    let reply = http
        .call(
            &format!("{}/v1/grants/window-status", p.site),
            Some(&encoded),
            None,
        )
        .map_err(
            |_| "Window status unavailable. Check device, clock, route and server settings.",
        )?;
    let snapshot: Snapshot = decode(&reply)?;
    // Do not hold the CLI lock across a network call or mix observations
    // from before and after a local submission.
    let _lock = lock(client.dir)?;
    let checked = now()?;
    let current = client.read(checked)?;
    if original.as_ref() != current.as_ref().map(|r| &r.tag)
        || !snapshot.matches(&query, checked)
        || checked < at
    {
        return Err(INVALID);
    }
    let local = current
        .map(|r| r.issued + REVIEW)
        .filter(|end| *end > checked);
    Ok(summary(&snapshot, checked, local, p).to_string())
}

fn summary(view: &Snapshot, checked: u64, local: Option<u64>, p: &Profile) -> Value {
    let end = view.opened + DURATION;
    let active = view.opened != 0 && checked < end;
    let remaining = if active { MAX_USES - view.uses } else { 0 };
    let server = (view.busy_until != 0).then_some(view.busy_until);
    let until = local.max(server);
    let earliest = until.unwrap_or(0).max(checked).max(view.at);
    let state = if !active {
        "inactive"
    } else if remaining == 0 {
        "exhausted"
    } else if view.at.abs_diff(checked) > 1 || checked < view.opened {
        "clockSkew"
    } else if earliest >= end {
        "blocked"
    } else if until.is_some() {
        "cooldown"
    } else {
        "available"
    };
    json!({
        "site":p.site,"environment":p.target.environment,"provider":p.target.provider,
        "audience":p.target.audience(),"windowState":state,"checkedAt":checked,"serverAt":view.at,
        "expiresAt":active.then_some(end),"remainingUses":remaining,
        "localBusyUntil":local,"serverBusyUntil":server,
        "earliestAt":matches!(state,"available"|"cooldown").then_some(earliest),
        "grantRequested":false,"readPerformed":false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn earliest_read_respects_both_clocks_and_both_cooldowns() {
        let p = super::super::tests::profile();
        let inspect = |opened, uses, busy_until, checked, local| {
            summary(
                &Snapshot {
                    binding: String::new(),
                    at: 1000,
                    opened,
                    uses,
                    busy_until,
                },
                checked,
                local,
                &p,
            )
        };
        let ready = inspect(990, 0, 0, 1000, None);
        assert_eq!(ready["windowState"], "available");
        assert_eq!(ready["remainingUses"], 2);
        assert_eq!(ready["earliestAt"], 1000);
        assert_eq!(ready["expiresAt"], 1290);
        for (local, remote, time) in [
            (Some(1150), 1100, 1150),
            (Some(1150), 1180, 1180),
            (None, 1170, 1170),
            (Some(1120), 0, 1120),
        ] {
            let v = inspect(990, 1, remote, 1000, local);
            assert_eq!(v["windowState"], "cooldown");
            assert_eq!(v["earliestAt"], time);
            assert_eq!(v["remainingUses"], 1);
        }
        for (state, view) in [
            ("inactive", inspect(0, 0, 0, 1000, None)),
            ("inactive", inspect(701, 1, 0, 1001, None)),
            ("blocked", inspect(880, 1, 1180, 1000, None)),
            ("blocked", inspect(880, 0, 0, 1000, Some(1180))),
            ("exhausted", inspect(900, 2, 0, 1000, None)),
            ("clockSkew", inspect(900, 0, 0, 1003, None)),
            ("clockSkew", inspect(1000, 0, 0, 999, None)),
        ] {
            assert_eq!(view["windowState"], state);
            assert!(view["earliestAt"].is_null());
            assert_eq!(view["readPerformed"], false);
            assert_eq!(view["grantRequested"], false);
        }
    }
}
