//! Account-backed, test-only read grants. No Mac or paid route can accept
//! the phone decision. All identifiers below are public, never bearer tokens.
use super::{STANDARD, URL_SAFE_NO_PAD as B64, identity};
use base64::Engine;
pub use devkey_catalog_routes::Provider;
use ed25519_dalek::{Signer, SigningKey};
use p256::ecdsa::{Signature, signature::Verifier};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const REVIEW: u64 = 180;
pub const LIFETIME: u64 = 60;

pub fn id(s: &str) -> bool {
    s.len() == 43 && B64.decode(s).is_ok_and(|v| v.len() == 32)
}
fn digest(domain: &str, parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    hash.update(domain.as_bytes());
    for p in parts {
        hash.update([0]);
        hash.update(p.as_bytes());
    }
    B64.encode(hash.finalize())
}
fn host(value: &str) -> bool {
    value.len() <= 200
        && value.contains('.')
        && value.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
pub fn site(value: &str) -> bool {
    value.strip_prefix("https://").is_some_and(host)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub gateway: String,
    pub provider: String,
    pub environment: String,
    pub issuer: String,
}
impl Target {
    pub fn valid(&self, origin: &str) -> bool {
        site(origin)
            && host(&self.gateway)
            && origin != format!("https://{}", self.gateway)
            && Provider::parse(&self.provider).is_some()
            && (1..=48).contains(&self.environment.len())
            && self
                .environment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && id(&self.issuer)
            && B64
                .decode(&self.issuer)
                .ok()
                .and_then(|bytes| {
                    ed25519_dalek::VerifyingKey::from_bytes(&bytes.try_into().ok()?).ok()
                })
                .is_some_and(|k| !k.is_weak())
    }
    pub fn audience(&self) -> String {
        Provider::parse(&self.provider)
            .map(|p| p.audience(&self.gateway))
            .unwrap_or_default()
    }
    pub fn resource(&self, origin: &str) -> String {
        digest(
            "devkey.cloud.catalog.test.v1",
            &[origin, &self.audience(), &self.environment, &self.issuer],
        )
    }
}

pub fn device(origin: &str, key: &str) -> Option<String> {
    identity(origin, key)?;
    Some(digest("devkey.cloud.client.v1", &[origin, key]))
}
pub fn ticket(origin: &str, secret: &str) -> Option<String> {
    id(secret).then(|| digest("devkey.cloud.pickup.v1", &[origin, secret]))
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub owner: String,
    pub device: String,
    pub ticket: String,
    pub issued: u64,
    pub target: Target,
}
impl Claim {
    pub fn valid(&self, origin: &str, now: u64) -> bool {
        self.target.valid(origin)
            && id(&self.owner)
            && id(&self.device)
            && id(&self.ticket)
            && self.issued > 0
            && self.issued < 9007199254740991
            && self.issued <= now
            && now - self.issued < REVIEW
    }
    pub fn message(&self, origin: &str) -> String {
        format!(
            "devkey.cloud.catalog.request.v1\n{origin}\n{}\n{}\n{}\n{}\n{}",
            self.owner,
            self.device,
            self.ticket,
            self.issued,
            self.target.resource(origin)
        )
    }
    pub fn code(&self, origin: &str) -> String {
        let text = digest("devkey.cloud.check.v1", &[&self.message(origin)]);
        format!("{}-{}", &text[..6], &text[6..12])
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub claim: Claim,
    pub public_key: String,
    pub signature: String,
}
fn signed(origin: &str, key: &str, signature: &str, message: &str) -> bool {
    let Some((key, _)) = identity(origin, key) else {
        return false;
    };
    let Ok(bytes) = STANDARD.decode(signature) else {
        return false;
    };
    let Ok(sig) = Signature::from_der(&bytes) else {
        return false;
    };
    key.verify(message.as_bytes(), &sig).is_ok()
}
impl Request {
    pub fn valid(&self, origin: &str, now: u64) -> bool {
        self.claim.valid(origin, now)
            && now - self.claim.issued <= 30
            && device(origin, &self.public_key).as_ref() == Some(&self.claim.device)
            && signed(
                origin,
                &self.public_key,
                &self.signature,
                &self.claim.message(origin),
            )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub claim: Claim,
    pub session_id: String,
    pub approve: bool,
    pub signature: String,
}
impl Decision {
    pub fn message(&self, origin: &str) -> String {
        let intent = if self.approve { "approve" } else { "deny" };
        format!(
            "devkey.cloud.catalog.decision.v1\n{intent}\n{}\n{}",
            self.session_id,
            self.claim.message(origin)
        )
    }
    pub fn valid(&self, origin: &str, key: &str, session_id: &str, now: u64) -> bool {
        self.claim.valid(origin, now)
            && self.session_id == session_id
            && super::sessions::valid_id(session_id)
            && super::enrollment_id(origin, key).as_ref() == Some(&self.claim.owner)
            && signed(origin, key, &self.signature, &self.message(origin))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pickup {
    pub claim: Claim,
    pub secret: String,
}
impl Drop for Pickup {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.secret);
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub ticket: String,
    pub state: String,
}
pub fn key(seed: &str) -> Option<SigningKey> {
    let bytes = Zeroizing::new(B64.decode(seed).ok()?);
    if bytes.iter().all(|v| *v == 0) {
        return None;
    }
    Some(SigningKey::from_bytes(bytes.as_slice().try_into().ok()?))
}
pub fn token(
    origin: &str,
    claim: &Claim,
    key: &SigningKey,
    now: u64,
    until: u64,
) -> Option<Zeroizing<String>> {
    if !claim.valid(origin, now)
        || claim.target.issuer != B64.encode(key.verifying_key().as_bytes())
        || until <= now
        || until - now > LIFETIME
        || until > claim.issued + REVIEW
    {
        return None;
    }
    let payload = serde_json::json!({"v":1,"gid":format!("cg-{}",claim.ticket),
        "env":claim.target.environment,"iat":now,"exp":until,"p":[claim.target.provider],
        "aud":claim.target.audience()});
    let input = format!("sk1.{}", B64.encode(serde_json::to_vec(&payload).ok()?));
    let signature = key.sign(input.as_bytes());
    Some(Zeroizing::new(format!(
        "{input}.{}",
        B64.encode(signature.to_bytes())
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::SigningKey as Phone;
    const ORIGIN: &str = "https://accounts.example.com";
    fn fixture() -> (Claim, SigningKey) {
        let k = key(&B64.encode([21; 32])).unwrap();
        (
            Claim {
                owner: B64.encode([2; 32]),
                device: B64.encode([3; 32]),
                ticket: B64.encode([4; 32]),
                issued: 1000,
                target: Target {
                    gateway: "models.example.com".into(),
                    environment: "demo".into(),
                    provider: "openai".into(),
                    issuer: B64.encode(k.verifying_key().as_bytes()),
                },
            },
            k,
        )
    }
    #[test]
    fn cloud_catalog_token_is_strictly_scoped_and_time_bounded() {
        let (mut c, k) = fixture();
        assert!(token(ORIGIN, &c, &k, 1000, 1060).is_some());
        for (at, end) in [
            (999, 1010),
            (1000, 1000),
            (1000, 1061),
            (1178, 1181),
            (1180, 1181),
        ] {
            assert!(token(ORIGIN, &c, &k, at, end).is_none());
        }
        assert!(token(ORIGIN, &c, &SigningKey::from_bytes(&[3; 32]), 1000, 1050).is_none());
        for bad in [
            "localhost",
            "-x.com",
            "x.org/evil",
            "accounts.example.com",
            "a.b:443",
            "a.b?x",
        ] {
            c.target.gateway = bad.into();
            assert!(!c.valid(ORIGIN, 1001));
        }
    }
    #[test]
    fn cloud_client_signature_and_pickup_cannot_cross_sites() {
        let (mut c, _) = fixture();
        let signer = Phone::from_slice(&[2; 32]).unwrap();
        let public = STANDARD.encode(signer.verifying_key().to_encoded_point(false).as_bytes());
        c.device = device(ORIGIN, &public).unwrap();
        let secret = B64.encode([18; 32]);
        c.ticket = ticket(ORIGIN, &secret).unwrap();
        assert_ne!(ticket("https://other.example", &secret).unwrap(), c.ticket);
        let sig: Signature = signer.sign(c.message(ORIGIN).as_bytes());
        let mut r = Request {
            claim: c,
            public_key: public,
            signature: STANDARD.encode(sig.to_der()),
        };
        assert!(r.valid(ORIGIN, 1030));
        assert!(!r.valid(ORIGIN, 1031));
        assert!(!r.valid("https://other.example", 1010));
        let code = r.claim.code(ORIGIN);
        r.claim.target.provider = "anthropic".into();
        assert!(!r.valid(ORIGIN, 1010));
        assert_ne!(r.claim.code(ORIGIN), code);
    }

    #[test]
    fn catalog_routes_have_distinct_scoped_approvals() {
        let (mut c, k) = fixture();
        let mut resources = std::collections::BTreeSet::new();
        for name in [
            "openai",
            "anthropic",
            "deepseek",
            "xai",
            "gemini",
            "openrouter",
        ] {
            c.target.provider = name.into();
            let version = if name == "gemini" { "v1beta" } else { "v1" };
            assert!(resources.insert(c.target.resource(ORIGIN)));
            assert_eq!(
                c.target.audience(),
                format!("https://models.example.com/{name}/{version}/models")
            );
            assert!(token(ORIGIN, &c, &k, 1000, 1060).is_some());
        }
        for name in ["Gemini", "xai/../openai", "other", "openrouter?key", ""] {
            c.target.provider = name.into();
            assert!(c.target.audience().is_empty());
            assert!(token(ORIGIN, &c, &k, 1000, 1060).is_none());
        }
    }
}
