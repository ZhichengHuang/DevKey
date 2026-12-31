//! Time-limited registration for generic APNs alerts. No grant or execution data.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
pub const ACTION: &str = "alerts-v1";
pub const LIFETIME: u64 = 8 * 60 * 60;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub nonce: String,
    pub topic: String,
    pub environment: String,
    pub until: u64,
}

pub fn valid_topic(topic: &str, environment: &str) -> bool {
    matches!(environment, "development" | "production")
        && topic.len() <= 255
        && topic.contains('.')
        && topic
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}
pub fn valid_token(token: &str) -> bool {
    // APNs tokens are opaque, variable length bytes. Never infer an identity.
    (2..=1024).contains(&token.len())
        && token.len().is_multiple_of(2)
        && token
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl Offer {
    pub fn valid(&self) -> bool {
        valid_topic(&self.topic, &self.environment)
            && uuid::Uuid::parse_str(&self.nonce)
                .is_ok_and(|x| !x.is_nil() && x.to_string() == self.nonce)
    }

    pub fn message(&self, mac: &str, id: &str) -> Result<String> {
        ensure!(
            self.valid() && uuid::Uuid::parse_str(mac)?.to_string() == mac,
            "invalid alert offer"
        );
        let (at, token) = id
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("invalid alert update"))?;
        ensure!(
            at.parse::<u64>()?.to_string() == at && (token == "off" || valid_token(token)),
            "invalid alert update"
        );
        Ok(format!(
            "devkey.alerts.v1\n{mac}\n{}\n{}\n{}\n{id}",
            self.nonce, self.topic, self.environment
        ))
    }
}

/// Optional one-shot consent for a *current* desktop sharing session.
/// Never registers a token, changes the offer or extends a deadline.
pub const LOCK_ACTION: &str = "lock-alert-v1";

pub const DEFAULT_FILE_ACTION: &str = "default-file-alert-v1";
pub const SELECTED_FILE_ACTION: &str = "selected-file-alert-v1";

/// Separate signed domains keep file consent distinct from screen consent,
/// and the selected signing file distinct from the default keychain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Screen,
    DefaultFile,
    SelectedFile,
}

impl Trigger {
    pub fn action(self) -> &'static str {
        match self {
            Self::Screen => LOCK_ACTION,
            Self::DefaultFile => DEFAULT_FILE_ACTION,
            Self::SelectedFile => SELECTED_FILE_ACTION,
        }
    }

    pub fn from_action(action: &str) -> Option<Self> {
        match action {
            LOCK_ACTION => Some(Self::Screen),
            DEFAULT_FILE_ACTION => Some(Self::DefaultFile),
            SELECTED_FILE_ACTION => Some(Self::SelectedFile),
            _ => None,
        }
    }
}

impl Offer {
    pub fn lock_message(&self, mac: &str, id: &str) -> Result<String> {
        self.reminder_message(Trigger::Screen, mac, id)
    }

    pub fn reminder_message(&self, trigger: Trigger, mac: &str, id: &str) -> Result<String> {
        let (time, session) = id
            .split_once(':')
            .ok_or_else(|| anyhow::anyhow!("missing session"))?;
        let uuid =
            |s: &str| uuid::Uuid::parse_str(s).is_ok_and(|u| !u.is_nil() && u.to_string() == s);
        let sent = time.parse::<u64>()?;
        ensure!(
            self.valid()
                && uuid(mac)
                && uuid(session)
                && sent.to_string() == time
                && sent < self.until,
            "invalid lock reminder"
        );
        let domain = match trigger {
            Trigger::Screen => "devkey.lock-alert.v1",
            Trigger::DefaultFile => "devkey.default-file-alert.v1",
            Trigger::SelectedFile => "devkey.selected-file-alert.v1",
        };
        Ok(format!(
            "{domain}\n{mac}\n{}\n{}\n{}\n{}\n{id}",
            self.nonce, self.topic, self.environment, self.until
        ))
    }
}
