//! One opt-in registration query per process. Both the offer and the
//! resulting short-lived observation belong to one negotiated MCP channel.
use super::*;

pub(super) const FAILURE: &str = "Device and gateway check not confirmed. Check the original client, enrollment and site. Do not automatically retry, enroll or submit.";

#[derive(Default)]
pub(super) struct Gate {
    attempted: bool,
    pub(super) channel: Channel,
}

#[derive(Default)]
pub(super) enum Channel {
    #[default]
    Idle,
    Offered(Guard),
    Confirmed(Guard),
}

pub(super) fn tool() -> Value {
    json!({
        "name":"check_enrollment",
        "description":"Only on explicit user request. Copy probeGuard from get_deployment within 60 seconds. Send a signed registration query to the pinned site, then check the public gateway marker only for an active device. One attempt. No grant, pickup or model call. Never retry or automatically enroll.",
        "inputSchema":{"type":"object","properties":{"probeGuard":{"type":"string","pattern":"^[A-Za-z0-9_-]{43}$"}},"required":["probeGuard"],"additionalProperties":false},
        "annotations":{"readOnlyHint":true,"openWorldHint":true,"idempotentHint":false,"destructiveHint":false}
    })
}

impl Gate {
    pub(super) fn offer(&mut self, view: &mut Value) -> Result<()> {
        if self.attempted {
            return Ok(());
        }
        if !matches!(&self.channel, Channel::Offered(g) if g.matches(view)) {
            self.channel = Channel::Offered(Guard::new(view.clone())?);
        }
        if let Channel::Offered(g) = &self.channel {
            view["probeGuard"] = json!(g.token);
        }
        Ok(())
    }

    pub(super) fn fresh(&self) -> bool {
        matches!(&self.channel, Channel::Confirmed(g) if g.fresh(60))
    }

    // Consume the process-wide budget before argument checks or file I/O.
    pub(super) fn take(&mut self) -> Result<Guard> {
        if std::mem::replace(&mut self.attempted, true) {
            return Err(FAILED);
        }
        match std::mem::take(&mut self.channel) {
            Channel::Offered(g) => Ok(g),
            _ => Err(FAILED),
        }
    }

    pub(super) fn check(
        &mut self,
        offer: Guard,
        profile: &Profile,
        key: &SigningKey,
        pin: &str,
        http: read::Transport,
    ) -> Result<Value> {
        if !offer.matches(&deployment(profile)) {
            return Err(FAILED);
        }
        // Start the freshness clock before either remote observation.
        let confirmed = Guard::new(Value::Null)?;
        let result = cloud_setup::probe(profile, key, pin, http)?;
        let report = decode(result.as_bytes())?;
        if !confirmed.fresh(60) {
            return Err(FAILED);
        }
        self.channel = Channel::Confirmed(confirmed);
        Ok(report)
    }
}
