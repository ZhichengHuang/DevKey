//! Local desktop/helper contract. The 15-minute wire format stays unchanged.
//! One hour needs an explicit request and matching acknowledgement.
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Window {
    Quarter,
    Hour,
    Build,
}

impl Window {
    pub(crate) fn limit(self) -> Duration {
        Duration::from_secs(match self {
            Self::Quarter | Self::Build => 900,
            Self::Hour => 3600,
        })
    }

    fn tag(self, mut message: Value) -> Value {
        if self == Self::Hour {
            message["durationSeconds"] = json!(self.limit().as_secs());
        }
        if self == Self::Build {
            message["defaultFile"] = json!(true);
        }
        message
    }

    pub(crate) fn begin(self, service: &str, phone: &str, alert: bool) -> Value {
        let kind = if alert {
            "begin-lock-hint-alert"
        } else {
            "begin-lock-hint"
        };
        self.tag(json!({"kind":kind,"service":service,"phoneId":phone}))
    }

    pub(crate) fn ack(self) -> Value {
        self.tag(json!({"accepted":true}))
    }
}
