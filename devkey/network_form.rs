//! Private pipe between the Mac settings page and its bundled, ordinary-user
//! helper. No target comes from a script or a running authority.
use devkey_protocol::Network;
use serde::{Deserialize, Serialize};

pub const KINDS: [&str; 5] = ["dns", "http", "https", "socks", "vpn"];

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Form {
    pub version: u8,
    pub project: String,
    pub keys: String,
    pub phone_id: String,
    pub services: [String; 5],
}

impl Form {
    pub fn selected(&self) -> impl Iterator<Item = (&'static str, &str)> {
        KINDS
            .into_iter()
            .zip(self.services.iter().map(String::as_str))
            .filter(|(_, name)| !name.is_empty())
    }

    pub fn valid(&self) -> bool {
        self.version == 1
            && self.selected().next().is_some()
            && self.selected().all(|(kind, name)| {
                if kind == "vpn" {
                    name != "00000000-0000-4000-8000-000000000001"
                        && (Network::Vpn { uuid: name.into() }).valid()
                } else {
                    (Network::Dns {
                        service: name.into(),
                    })
                    .valid()
                }
            })
    }

    pub fn matches(&self, targets: &[Network]) -> bool {
        self.valid()
            && self.selected().count() == targets.len()
            && self.selected().zip(targets).all(|((kind, name), target)| {
                target.valid()
                    && target.operation().strip_prefix("network.") == Some(kind)
                    && match target {
                        Network::Dns { service }
                        | Network::Http { service, .. }
                        | Network::Https { service, .. }
                        | Network::Socks { service, .. } => service == name,
                        Network::Vpn { uuid } => uuid == name,
                    }
            })
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub version: u8,
    pub uid: u32,
    pub mac: String,
    pub project: String,
    pub phone_id: String,
    pub targets: Vec<Network>,
    pub config_sha256: String,
    pub network_sha256: String,
}

/// States are in the same order as candidate.targets. Absent for offline review.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkState {
    Baseline,
    Active,
    Unknown,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Handoff {
    pub candidate: Receipt,
    pub service: String,
    pub observations: Option<Vec<NetworkState>>,
}
