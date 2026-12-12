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

    /// Same sender check as the CLI. Only the helper receives delivery details.
    pub fn desktop_reminder(&mut self, sender: Sender, at: u64) -> Result<Value> {
        let delivery = self.reminder(sender, at)?;
        let enrolled = self.offer().is_some_and(|a| a.until > at);
        Ok(json!({"enrolled":enrolled, "delivery":delivery}))
    }

    /// Private Unix socket endpoint only. Never mounted on MCP or the phone bridge.
    pub fn reminder(&mut self, sender: Sender, at: u64) -> Result<Value> {
        self.tick(at);
        ensure!(!self.stopped && !self.phone_revoked, "sender unavailable");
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
            seen: HashMap::new(),
            next: 0,
        });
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
            return Ok(Value::Null);
        }
        a.next = at.saturating_add(10);
        Ok(json!({"token":token.as_str(),"until":expiry.min(a.offer.until)}))
    }
}
