//! Local desktop/helper contract. Existing formats stay unchanged.
//! Build windows opt in to one specific trigger, never both.
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Reminder {
    Quiet,
    Screen,
    File,
}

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

    fn tag(self, alert: Reminder, mut message: Value) -> Value {
        if self == Self::Hour {
            message["durationSeconds"] = json!(self.limit().as_secs());
        }
        if self == Self::Build {
            message["defaultFile"] = json!(true);
        }
        if self == Self::Selected {
            message["selectedFile"] = json!(true);
        }
        // Changing only the kind on a quiet window cannot enable alerts.
        if self.file_field().is_some() {
            match alert {
                Reminder::Quiet => (),
                Reminder::Screen => message["screenOnlyAlert"] = json!(true),
                Reminder::File => message["fileOnlyAlert"] = json!(true),
            }
        }
        message
    }

    pub(crate) fn begin(self, service: &str, phone: &str, alert: Reminder) -> Value {
        let kind = match alert {
            Reminder::Quiet => "begin-lock-hint",
            Reminder::Screen => "begin-lock-hint-alert",
            Reminder::File => "begin-file-lock-alert",
        };
        self.tag(
            alert,
            json!({"kind":kind,"service":service,"phoneId":phone}),
        )
    }

    pub(crate) fn ack(self, alert: Reminder) -> Value {
        self.tag(alert, json!({"accepted":true}))
    }
}
