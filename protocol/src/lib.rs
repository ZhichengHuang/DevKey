use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub mac: String,
    pub id: String,
    pub session: String,
    pub uid: u32,
    pub project: String,
    pub operation: String,
    pub resource: String,
    pub reason: String,
    pub deadline: u64,
}
impl Scope {
    // Only ASCII labels, decimal integers, base64 and random UUIDs. No JSON reserialization.
    pub fn message(&self, decision: &str) -> String {
        format!(
            "devkey.mac.v1\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            decision,
            self.mac,
            self.id,
            self.session,
            self.uid,
            self.project,
            self.operation,
            self.resource,
            B64.encode(&self.reason),
            self.deadline
        )
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Phone {
    pub action: String,
    pub id: String,
    pub signature: String,
}

/// The administrator supplies an exact target. A caller can select a kind,
/// never an interface, command, resolver, proxy address or VPN configuration.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Network {
    Dns { service: String },
    Socks { service: String, port: u16 },
    Vpn { uuid: String },
}

pub const LEASE_SECONDS: u64 = 300;
impl Network {
    pub fn valid(&self) -> bool {
        fn service_ok(s: &str) -> bool {
            (1..=64).contains(&s.len())
                && s.as_bytes()[0].is_ascii_alphanumeric()
                && !s.ends_with(' ')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
        }
        match self {
            Self::Dns { service } => service_ok(service),
            Self::Socks { service, port } => service_ok(service) && *port >= 1024,
            Self::Vpn { uuid } => {
                uuid.len() == 36
                    && uuid.bytes().enumerate().all(|(i, b)| {
                        if matches!(i, 8 | 13 | 18 | 23) {
                            b == b'-'
                        } else {
                            b.is_ascii_hexdigit()
                        }
                    })
            }
        }
    }
    pub fn operation(&self) -> &'static str {
        match self {
            Self::Dns { .. } => "network.dns",
            Self::Socks { .. } => "network.socks",
            Self::Vpn { .. } => "network.vpn",
        }
    }
    pub fn resource(&self, preview: bool) -> String {
        let mode = if preview { "preview" } else { "system" };
        let target = match self {
            Self::Dns { service } => format!("{service}|127.0.0.1"),
            Self::Socks { service, port } => format!("{service}|127.0.0.1:{port}"),
            Self::Vpn { uuid } => uuid.clone(),
        };
        format!("{mode}|{target}|{LEASE_SECONDS}s")
    }
    // Reconstruct and compare the canonical resource before displaying or signing it.
    pub fn parse(op: &str, resource: &str) -> Option<(Self, bool)> {
        let mut parts = resource.split('|');
        let preview = parts.next()? == "preview";
        let target = parts.next()?.to_string();
        let profile = match op {
            "network.dns" => Self::Dns { service: target },
            "network.socks" => Self::Socks {
                service: target,
                port: parts.next()?.strip_prefix("127.0.0.1:")?.parse().ok()?,
            },
            "network.vpn" => Self::Vpn { uuid: target },
            _ => return None,
        };
        (profile.valid() && profile.resource(preview) == resource).then_some((profile, preview))
    }
}

pub mod wire;
