use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
pub mod details;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<details::Details>,
    pub deadline: u64,
}
/// A signed, deny-only action on a live grant or catalog request.
pub const PAUSE_ENVIRONMENT: &str = "pause-environment";

/// Pending requests can be clarified without resetting their approval window.
pub const MAX_REASON_REVISIONS: usize = 3;

pub fn valid_reason(reason: &str) -> bool {
    !reason.trim().is_empty() && reason.len() <= 240 && details::single_line(reason)
}

impl Scope {
    pub fn valid_details(&self) -> bool {
        // Only verification-only MCP grants can carry a declaration.
        // Private-pipe issuance and renewal keep their original scope.
        self.details.as_ref().is_none_or(|d| {
            d.valid()
                && (self.operation != grant::OPERATION
                    || grant::parse_verification(&self.resource).is_some())
        })
    }

    /// A display hint shared by the requester and reviewer. This reserved
    /// label is never a decision. Sign and verify the full scope as usual.
    pub fn check_code(&self) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(self.message("check-code").as_bytes());
        format!(
            "{:02X}{:02X}-{:02X}{:02X}",
            digest[0], digest[1], digest[2], digest[3]
        )
    }

    pub fn environment(&self) -> Option<&str> {
        match self.operation.as_str() {
            grant::OPERATION => grant::parse(&self.resource)
                .or_else(|| grant::parse_verification(&self.resource))
                .map(|(env, _, _)| env),
            catalog::ASC_OPERATION => catalog::asc(&self.resource).map(|(_, env, _)| env),
            catalog::OPERATION => catalog::parse_any(&self.resource).map(|(_, env)| env),
            _ => None,
        }
    }

    pub fn message(&self, decision: &str) -> String {
        if catalog::cloud_action(&self.operation, &self.resource) == Some(decision)
            && let Some(claim) = catalog::Claim::from_scope(self)
        {
            return claim.message(&self.resource);
        }
        self.local_message(decision)
    }

    // Only ASCII labels, decimal integers, base64 and random UUIDs. No JSON reserialization.
    fn local_message(&self, decision: &str) -> String {
        let legacy = format!(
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
        );
        match &self.details {
            None => legacy,
            Some(details) => format!("devkey.mac.v2\n{legacy}\n{}", details.canonical()),
        }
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
    Http { service: String, port: u16 },
    Https { service: String, port: u16 },
    Vpn { uuid: String },
}

pub const LEASE_SECONDS: u64 = 300;
/// Separate signed choice. All rounds share a single, non-sliding deadline.
pub const NETWORK_ROUNDS: &str = "network-rounds";
pub const MAX_NETWORK_ROUNDS: u8 = 3;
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
            Self::Socks { service, port }
            | Self::Http { service, port }
            | Self::Https { service, port } => service_ok(service) && *port >= 1024,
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
            Self::Http { .. } => "network.http",
            Self::Https { .. } => "network.https",
            Self::Vpn { .. } => "network.vpn",
        }
    }
    pub fn resource(&self, preview: bool) -> String {
        let mode = if preview { "preview" } else { "system" };
        let target = match self {
            Self::Dns { service } => format!("{service}|127.0.0.1"),
            Self::Socks { service, port }
            | Self::Http { service, port }
            | Self::Https { service, port } => format!("{service}|127.0.0.1:{port}"),
            Self::Vpn { uuid } => uuid.clone(),
        };
        format!("{mode}|{target}|{LEASE_SECONDS}s")
    }
    // Reconstruct and compare the canonical resource before displaying or signing it.
    pub fn parse(op: &str, resource: &str) -> Option<(Self, bool)> {
        let mut parts = resource.split('|');
        let preview = parts.next()? == "preview";
        let target = parts.next()?.to_string();
        let proxy = parts.next();
        let port = || proxy?.strip_prefix("127.0.0.1:")?.parse::<u16>().ok();
        let profile = match op {
            "network.dns" => Self::Dns { service: target },
            "network.socks" => Self::Socks {
                service: target,
                port: port()?,
            },
            "network.http" => Self::Http {
                service: target,
                port: port()?,
            },
            "network.https" => Self::Https {
                service: target,
                port: port()?,
            },
            "network.vpn" => Self::Vpn { uuid: target },
            _ => return None,
        };
        (profile.valid() && profile.resource(preview) == resource).then_some((profile, preview))
    }
}

pub mod alerts;
#[cfg(not(target_family = "wasm"))]
pub mod wire;

/// Stable fingerprints of canonical, uncompressed P-256 public keys. Key
/// fingerprints deliberately exclude the role so a retired reader cannot
/// later be enrolled as an approver. The pair fingerprint includes role order.
pub fn phone_keys(reader: &str, approver: &str) -> anyhow::Result<([String; 2], String)> {
    use sha2::{Digest, Sha256};
    let point = |encoded: &str| -> anyhow::Result<Vec<u8>> {
        let raw = B64.decode(encoded)?;
        anyhow::ensure!(
            raw.len() == 65 && raw[0] == 4,
            "expected uncompressed P-256 key"
        );
        Ok(raw)
    };
    let a = point(reader)?;
    let b = point(approver)?;
    anyhow::ensure!(a != b, "use separate phone keys");
    let key = |bytes: &[u8]| {
        let mut digest = Sha256::new();
        digest.update(b"devkey.phone.key.v1\0");
        digest.update(bytes);
        format!("{:x}", digest.finalize())
    };
    let mut pair = Sha256::new();
    pair.update(b"devkey.phone.pair.v1\0");
    pair.update(&a);
    pair.update(&b);
    let hash = format!("{:x}", pair.finalize());
    let id = format!(
        "{}-{}-{}-{}",
        &hash[..8],
        &hash[8..16],
        &hash[16..24],
        &hash[24..32]
    );
    Ok(([key(&a), key(&b)], id))
}
pub mod catalog;
pub mod deployment;
pub mod grant;
#[cfg(not(target_family = "wasm"))]
pub mod pairing;
pub mod receipt;
