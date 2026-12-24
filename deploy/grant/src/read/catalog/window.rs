//! Device-signed snapshot. Neither the server nor the local journal is
//! modified. Only a separate explicit operation can spend a use.
use super::*;
use grants::windows::{DURATION, MAX_USES, Query, Snapshot};
use serde_json::Value;

// Held in memory by one local MCP connection. No field comes from tool input.
pub(crate) struct Permit {
    issued: u64,
    opened: u64,
    uses: u8,
    prior: Option<String>,
}

pub(crate) fn offer(
    dir: &Path,
    p: &Profile,
    key: &SigningKey,
    http: Transport,
) -> Result<(Value, Option<Permit>)> {
    inspect(&Client::new(dir, p, key)?, http)
}

pub(super) fn inspect(client: &Client<'_>, http: Transport) -> Result<(Value, Option<Permit>)> {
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
        .as_ref()
        .map(|r| r.issued + REVIEW)
        .filter(|end| *end > checked);
    let report = summary(&snapshot, checked, local, p);
    let permit =
        (report["windowState"] == "available" && snapshot.at <= checked).then_some(Permit {
            issued: snapshot.at,
            opened: snapshot.opened,
            uses: snapshot.uses,
            prior: original,
        });
    Ok((
        report,
        permit.filter(|p| p.check(checked, current.as_ref()).is_ok()),
    ))
}

impl Permit {
    #[cfg(test)]
    pub(crate) fn fixture(issued: u64) -> Self {
        Self {
            issued,
            opened: issued - 1,
            uses: 0,
            prior: None,
        }
    }

    fn check(&self, at: u64, old: Option<&Record>) -> Result<()> {
        if at < self.issued
            || at - self.issued >= 15
            || at >= self.opened + DURATION
            || old.map(|r| &r.tag) != self.prior.as_ref()
            || old.is_some_and(|r| self.issued.saturating_sub(r.issued) < REVIEW)
        {
            return Err(MISMATCH);
        }
        Ok(())
    }

    pub(crate) fn read_once(
        self,
        dir: &Path,
        p: &Profile,
        key: &SigningKey,
        http: Transport,
    ) -> Result<(String, Vec<String>)> {
        let lock = lock(dir)?;
        let client = Client::new(dir, p, key)?;
        let started = Instant::now();
        let old = client.read(now()?)?;
        self.check(now()?, old.as_ref())?;
        // Bind the exact window and use count, even if the next window
        // is opened with a phone clock slightly behind the server clock.
        let mut record = Record {
            issued: self.issued,
            nonce: random()?.to_string(),
            stage: Stage::Unconfirmed,
            tag: String::new(),
        };
        let (claim, secret) = client.recover(&record)?;
        client.publish(&lock, &mut record, Stage::Unconfirmed)?;
        self.check(now()?, old.as_ref())?;
        let mut proof = grants::windows::BoundRequest {
            claim: claim.clone(),
            public_key: client.enrollment.public_key.clone(),
            opened: self.opened,
            uses: self.uses,
            signature: String::new(),
        };
        let signature: Signature = key.sign(proof.message(&p.site).as_bytes());
        proof.signature = STANDARD.encode(signature.to_der());
        let body = Zeroizing::new(serde_json::to_vec(&proof).map_err(|_| INVALID)?);
        let reply = http.call(
            &format!("{}/v1/grants/window-request", p.site),
            Some(&body),
            None,
        )?;
        let receipt: Receipt = decode(&reply)?;
        if receipt.ticket != claim.ticket || receipt.state != "approved" {
            return Err(DENIED);
        }
        client.publish(&lock, &mut record, Stage::Submitted)?;
        client.publish(&lock, &mut record, Stage::Waiting)?;
        let ids = poll(p, &http, &claim, &secret, started, Poll::Once, |stage| {
            client.publish(&lock, &mut record, stage)
        })?;
        Ok((
            format!("cg-{}", claim.ticket),
            serde_json::from_str(&ids).map_err(|_| LOST)?,
        ))
    }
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
    fn one_shot_read_rejects_clock_changes_expiry_and_changed_journal() {
        let mut permit = Permit::fixture(1000);
        assert!(permit.check(1000, None).is_ok());
        assert!(permit.check(1014, None).is_ok());
        assert!(permit.check(1015, None).is_err());
        assert!(permit.check(999, None).is_err());
        permit.opened = 708;
        assert!(permit.check(1007, None).is_ok());
        assert!(permit.check(1008, None).is_err());
        let mut prior = Record {
            issued: 820,
            tag: "original".into(),
            nonce: String::new(),
            stage: Stage::Read,
        };
        assert!(permit.check(1000, Some(&prior)).is_err());
        permit.prior = Some(prior.tag.clone());
        assert!(permit.check(1000, None).is_err());
        assert!(permit.check(1000, Some(&prior)).is_ok());
        prior.issued += 1;
        assert!(permit.check(1001, Some(&prior)).is_err());
        prior.issued -= 1;
        prior.tag = "replaced".into();
        assert!(permit.check(1000, Some(&prior)).is_err());
    }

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
