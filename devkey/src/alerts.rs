//! A local, unprivileged sender claims generic reminders, never approval
//! material. A missed heartbeat or service restart forgets the device.
use super::*;
use devkey_protocol::alerts::{LIFETIME, Offer, valid_topic};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sender {
    pub instance: String,
    pub topic: String,
    pub environment: String,
}

pub(super) struct Channel {
    sender: Sender,
    offer: Offer,
    token: Option<Zeroizing<String>>,
    alive_until: u64,
    notices: bool,
    next: u64,
    seen: HashMap<String, usize>,
}

impl<H: Handler> Manager<H> {
    pub(super) fn expire_alerts(&mut self, at: u64) {
        if self
            .alerts
            .as_ref()
            .is_some_and(|a| self.stopped || self.phone_revoked || at >= a.alive_until)
        {
            self.alerts = None;
        }
        if let Some(a) = &mut self.alerts
            && a.offer.until != 0
            && at >= a.offer.until
        {
            a.offer.until = 0;
            a.offer.nonce = random();
            a.token = None;
            a.seen.clear();
        }
    }
    pub(super) fn offer(&self) -> Option<&Offer> {
        self.alerts
            .as_ref()
            .filter(|_| !self.stopped && !self.phone_revoked)
            .map(|a| &a.offer)
    }

    pub(super) fn set_alerts(&mut self, p: Phone, at: u64) -> Result<Value> {
        ensure!(!self.stopped && !self.phone_revoked, "alerts stopped");
        let a = self.alerts.as_mut().context("no sender")?;
        let (sent, token) = p.id.split_once(':').context("invalid alert")?;
        ensure!(at.abs_diff(sent.parse()?) <= 30, "expired alert update");
        verify(
            &self.config.approver,
            &a.offer.message(&self.config.mac, &p.id)?,
            &p.signature,
        )?;
        let enabled = token != "off";
        let audit = self.handler.record(
            at,
            &a.offer.nonce,
            if enabled { "alerts_on" } else { "alerts_off" },
        );
        if enabled {
            audit?;
        }
        a.token = enabled.then(|| Zeroizing::new(token.to_owned()));
        a.offer.until = if enabled {
            at.saturating_add(LIFETIME)
        } else {
            0
        };
        let nonce = std::mem::replace(&mut a.offer.nonce, random());
        a.seen.clear();
        Ok(json!({"nonce":nonce,"until":a.offer.until,"mac":self.config.mac}))
    }

    pub fn supports_lock_alert(&self) -> bool {
        self.alerts.as_ref().is_some_and(|a| a.notices)
    }

    /// Existing callers can only verify the original screen reminder.
    pub fn verify_lock_alert(&mut self, p: &Phone, challenge: &str, at: u64) -> Result<String> {
        self.verify_window_alert(p, devkey_protocol::alerts::Trigger::Screen, challenge, at)
    }

    // Returns the enrollment identity. Changing/closing it invalidates the
    // separate consent kept by the ephemeral local publisher.
    pub fn verify_window_alert(
        &mut self,
        p: &Phone,
        trigger: devkey_protocol::alerts::Trigger,
        challenge: &str,
        at: u64,
    ) -> Result<String> {
        self.tick(at);
        ensure!(
            self.supports_lock_alert() && !self.recovery_required() && p.action == trigger.action(),
            "unavailable"
        );
        let offer = self
            .offer()
            .filter(|v| v.until > at)
            .context("not enrolled")?;
        let (time, session) = p.id.split_once(':').context("bad lock reminder")?;
        ensure!(
            session == challenge && at.abs_diff(time.parse()?) <= 30,
            "stale reminder"
        );
        verify(
            &self.config.approver,
            &offer.reminder_message(trigger, &self.config.mac, &p.id)?,
            &p.signature,
        )?;
        Ok(offer.nonce.clone())
    }

    /// Same sender check as the CLI. Only the helper receives delivery details.
    pub fn desktop_reminder(&mut self, sender: Sender, at: u64) -> Result<Value> {
        self.poll_reminder(sender, at, true, false, None)
    }

    /// Private Unix socket endpoint only. Never mounted on MCP or the phone bridge.
    pub fn reminder(&mut self, sender: Sender, at: u64) -> Result<Value> {
        self.poll_reminder(sender, at, false, false, None)
    }

    pub fn poll_reminder(
        &mut self,
        sender: Sender,
        at: u64,
        desktop: bool,
        notices: bool,
        lock_enrollment: Option<&str>,
    ) -> Result<Value> {
        let delivery = self.delivery(sender, at, notices, lock_enrollment)?;
        if !desktop {
            return Ok(delivery);
        }
        let enrolled = self.offer().is_some_and(|a| a.until > at);
        Ok(json!({"enrolled":enrolled, "delivery":delivery}))
    }

    fn delivery(
        &mut self,
        sender: Sender,
        at: u64,
        notices: bool,
        lock_enrollment: Option<&str>,
    ) -> Result<Value> {
        self.tick(at);
        ensure!(!self.stopped && !self.phone_revoked, "sender unavailable");
        let recovering = self.recovery_required();
        ensure!(
            Uuid::parse_str(&sender.instance)?.to_string() == sender.instance
                && valid_topic(&sender.topic, &sender.environment),
            "bad sender"
        );
        if let Some(a) = &self.alerts {
            ensure!(a.sender == sender, "another sender is running");
        }
        let a = self.alerts.get_or_insert_with(|| Channel {
            offer: Offer {
                nonce: random(),
                topic: sender.topic.clone(),
                environment: sender.environment.clone(),
                until: 0,
            },
            sender,
            alive_until: 0,
            token: None,
            notices,
            seen: HashMap::new(),
            next: 0,
        });
        a.notices = notices;
        a.alive_until = at.saturating_add(30);
        let Some(token) = &a.token else {
            return Ok(Value::Null);
        };
        if at < a.next {
            return Ok(Value::Null);
        }
        a.seen.retain(|id, _| self.grants.contains_key(id));
        // Coalesce concurrent changes. No request IDs, codes or reasons leave the service.
        let mut expiry = 0;
        for (id, g) in &self.grants {
            if g.state == "waiting"
                && g.until > at + 5
                && a.seen.get(id) != Some(&g.reason_revision)
            {
                expiry = expiry.max(g.until);
                a.seen.insert(id.clone(), g.reason_revision);
            }
        }
        if expiry == 0 {
            // Ordinary approval requests take priority and keep their own payload.
            if notices
                && !recovering
                && lock_enrollment == Some(a.offer.nonce.as_str())
                && a.offer.until > at
            {
                a.next = at.saturating_add(10);
                return Ok(
                    json!({"token":token.as_str(),"until":a.offer.until.min(at.saturating_add(8)), "notice":true}),
                );
            }
            return Ok(Value::Null);
        }
        a.next = at.saturating_add(10);
        Ok(json!({"token":token.as_str(),"until":expiry.min(a.offer.until)}))
    }
}
