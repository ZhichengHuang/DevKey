//! A deployment owns exactly one D1 history. Policy comes from trusted
//! configuration, never the database or an HTTP request.
use super::{B64, Deserialize, Digest, Engine, Pinned, Sha256, VerifyingKey};

pub const REGISTRY_LIMIT: usize = 49152;
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Policy {
    pub host: String,
    pub environment: String,
    pub provider: String,
    pub origin: String,
    pub issuer: String,
    pub signer: String,
    pub paid: bool,
    pub registry: String,
    pub minimum_at: u64,
}

pub fn hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn strong(key: &str) -> Option<VerifyingKey> {
    let key = VerifyingKey::from_bytes(&B64.decode(key).ok()?.try_into().ok()?).ok()?;
    (!key.is_weak()).then_some(key)
}

impl Policy {
    /// The recovery floor can be raised without changing deployment identity.
    pub fn scope(&self) -> Option<String> {
        if self.host.len() > 253
            || !self.host.contains('.')
            || self.host.split('.').any(|s| {
                !(1..=63).contains(&s.len())
                    || s.starts_with('-')
                    || s.ends_with('-')
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            || !(1..=128).contains(&self.environment.len())
            || !self
                .environment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || devkey_catalog_routes::Provider::parse(&self.provider).is_none()
            || !matches!(self.origin.as_str(), "test" | "prod")
            || !hex_digest(&self.registry)
            || self.registry.bytes().all(|b| b == b'0')
            || !(1..=9007199254740991).contains(&self.minimum_at)
            || strong(&self.issuer)? == strong(&self.signer)?
        {
            return None;
        }
        let input = [
            "devkey.pool-registry.v1",
            &self.host,
            &self.environment,
            &self.provider,
            &self.origin,
            &self.issuer,
            &self.signer,
            if self.paid { "true" } else { "false" },
            &self.registry,
        ]
        .join("\n");
        Some(format!("{:x}", Sha256::digest(input.as_bytes())))
    }

    pub fn verify(&self, bytes: &[u8], digest: &str, now: u64) -> Option<Pinned> {
        self.scope()?;
        if bytes.len() > REGISTRY_LIMIT {
            return None;
        }
        let pool = Pinned::load(
            bytes,
            &self.signer,
            digest,
            &self.provider,
            &self.origin,
            now,
            self.paid,
        )?;
        (pool.timestamp() >= self.minimum_at).then_some(pool)
    }
}

#[derive(Deserialize)]
pub struct Head {
    pub scope: String,
    pub stamp: String,
    pub digest: String,
    pub payload: String,
}

impl Head {
    pub fn verified(self, policy: &Policy, now: u64) -> Option<Pinned> {
        if self.payload.len() > 65536 || self.scope != policy.scope()? || !hex_digest(&self.digest)
        {
            return None;
        }
        let bytes = B64.decode(self.payload).ok()?;
        let pool = policy.verify(&bytes, &self.digest, now)?;
        (self.stamp == pool.timestamp().to_string()).then_some(pool)
    }
}
