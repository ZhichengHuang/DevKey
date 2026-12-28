//! Local desktop/helper contract. The 15-minute wire format stays unchanged.
//! One hour needs an explicit request and matching acknowledgement.
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Window {
    Quarter,
    Hour,
    Build,
    Selected,
}

impl Window {
    pub(crate) fn limit(self) -> Duration {
        Duration::from_secs(match self {
            Self::Quarter | Self::Build | Self::Selected => 900,
            Self::Hour => 3600,
        })
    }

    // The local frame distinguishes the two sources without transmitting
    // the file name or accepting a path from a peer.
    pub(crate) fn file_field(self) -> Option<&'static str> {
        match self {
            Self::Build => Some("defaultFileLocked"),
            Self::Selected => Some("selectedFileLocked"),
            _ => None,
        }
    }

    fn tag(self, mut message: Value) -> Value {
        if self == Self::Hour {
            message["durationSeconds"] = json!(self.limit().as_secs());
        }
        if self == Self::Build {
            message["defaultFile"] = json!(true);
        }
        if self == Self::Selected {
            message["selectedFile"] = json!(true);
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
