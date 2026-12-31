//! Account-backed read grants and separately signed one-shot paid decisions.
//! The reviewed bearer stays within the private service binding.
use super::{STANDARD, URL_SAFE_NO_PAD as B64, identity};
use base64::Engine;
pub use devkey_catalog_routes::{Provider, details::Details, stream::Generation};
use ed25519_dalek::{Signer, SigningKey};
use p256::ecdsa::{Signature, signature::Verifier};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub mod budget;
pub mod clients;
pub mod enrollment;
pub mod finance;
pub mod history;
pub mod invitations;
pub mod link;
pub mod summary;
pub mod team;
pub mod unclaimed;
pub mod windows;
pub mod workload;

/// One uncorrelated expression inside each conditional write. Include only
/// trusted DDL, never request data. Keep literal semicolons out of the
/// generated statement so Wrangler's SQL splitter sees a single query.
fn definitions_sql(definitions: &[&str]) -> String {
    definitions
        .iter()
        .map(|sql| {
            format!(
                "'{}'",
                sql.replace('\'', "''").replace(';', "'||char(59)||'")
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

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

/// Public comparison value for a previously enrolled catalog client.
/// Keep the trailing separator of the original devkey-grant cloud-pin format.
/// This is not an authentication credential or proof of registration.
pub fn client_fingerprint(resource: &str, owner: &str, device: &str) -> Option<String> {
    if ![resource, owner, device].into_iter().all(id) {
        return None;
    }
    let encoded = digest("devkey.cloud.client.v1", &[resource, owner, device, ""]);
    Some(format!("dc1-{encoded}"))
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<Generation>,
}
impl Claim {
    pub fn valid(&self, origin: &str, now: u64) -> bool {
        self.target.valid(origin)
            && self.generation.as_ref().is_none_or(|g| {
                let t = &self.target;
                t.gateway.len() <= 128
                    && t.gateway
                        .split('.')
                        .all(|part| part.as_bytes()[0].is_ascii_alphanumeric())
                    && t.environment.len() <= 48
                    && t.environment.as_bytes()[0].is_ascii_alphanumeric()
                    && !t.environment.ends_with('-')
                    && t.environment
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    && Provider::parse(&t.provider)
                        .and_then(|p| g.wire(p))
                        .is_some()
            })
            && id(&self.owner)
            && id(&self.device)
            && id(&self.ticket)
            && self.issued > 0
            && self.issued < 9007199254740991
            && self.issued <= now
            && now - self.issued < REVIEW
    }
    pub fn audience(&self) -> String {
        if self.generation.is_some() {
            Provider::parse(&self.target.provider)
                .and_then(devkey_catalog_routes::stream::gateway_path)
                .map(|path| format!("https://{}{path}", self.target.gateway))
                .unwrap_or_default()
        } else {
            self.target.audience()
        }
    }
    pub fn stream_resource(&self, origin: &str) -> Option<String> {
        let generation = self.generation.as_ref()?;
        let wire = Zeroizing::new(generation.wire(Provider::parse(&self.target.provider)?)?);
        let base = digest(
            "devkey.stream.resource.v1",
            &[
                origin,
                &self.audience(),
                &self.target.environment,
                &self.target.issuer,
                &wire,
            ],
        );
        // Bind the declaration to request, locator, decision and pickup.
        // Keep it out of the provider payload and the private bearer.
        Some(match &generation.details {
            None => base,
            Some(d) => digest("devkey.stream.resource.v2", &[&base, &d.canonical()]),
        })
    }
    pub fn message(&self, origin: &str) -> String {
        if self.generation.is_some() {
            return format!(
                "devkey.stream.request.v1\n{origin}\n{}\n{}\n{}\n{}\n{}",
                self.owner,
                self.device,
                self.ticket,
                self.issued,
                self.stream_resource(origin).unwrap_or_default()
            );
        }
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

/// A separate device signature for read-only queries. This proof cannot
/// create a request or collect, approve, or withdraw one.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    pub claim: Claim,
    pub public_key: String,
    pub timestamp: u64,
    pub nonce: String,
    pub signature: String,
}

impl Watch {
    pub fn message(&self, origin: &str) -> String {
        format!(
            "devkey.cloud.catalog.watch.v1\n{}\n{}\n{}",
            self.timestamp,
            self.nonce,
            self.claim.message(origin)
        )
    }
    pub fn valid(&self, origin: &str, now: u64) -> bool {
        self.claim.generation.is_none()
            && self.claim.valid(origin, now)
            && self.timestamp >= self.claim.issued
            && self.timestamp.abs_diff(now) <= 15
            && id(&self.nonce)
            && device(origin, &self.public_key).as_ref() == Some(&self.claim.device)
            && signed(
                origin,
                &self.public_key,
                &self.signature,
                &self.message(origin),
            )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchReceipt {
    pub ticket: String,
    pub nonce: String,
    pub state: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finance_reviewer: Option<String>,
    pub claim: Claim,
    pub session_id: String,
    pub approve: bool,
    pub signature: String,
}
impl Decision {
    pub fn message(&self, origin: &str) -> String {
        if self.claim.generation.is_some() {
            let intent = if self.approve {
                "approve-paid-once"
            } else {
                "deny"
            };
            if let Some(reviewer) = &self.finance_reviewer {
                return format!(
                    "devkey.stream.member.v1\n{intent}\n{reviewer}\n{}\n{}",
                    self.session_id,
                    self.claim.message(origin)
                );
            }
            return format!(
                "devkey.stream.decision.v1\n{intent}\n{}\n{}",
                self.session_id,
                self.claim.message(origin)
            );
        }
        let intent = if self.approve { "approve" } else { "deny" };
        format!(
            "devkey.cloud.catalog.decision.v1\n{intent}\n{}\n{}",
            self.session_id,
            self.claim.message(origin)
        )
    }
    pub fn valid(&self, origin: &str, key: &str, session_id: &str, now: u64) -> bool {
        self.claim.valid(origin, now)
            && self
                .finance_reviewer
                .as_ref()
                .is_none_or(|r| self.claim.generation.is_some() && id(r) && r != &self.claim.owner)
            && self.session_id == session_id
            && super::sessions::valid_id(session_id)
            && super::enrollment_id(origin, key).as_ref() == Some(&self.claim.owner)
            && signed(origin, key, &self.signature, &self.message(origin))
    }
}

/// Volatile negative authority for a phone's own decision. No prompt,
/// pickup secret, reusable grant or client signing key is required.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewStatus {
    pub ticket: String,
    pub device: String,
    pub issued: u64,
    pub withdraw: bool,
}
impl ReviewStatus {
    pub fn current(&self, now: u64) -> bool {
        id(&self.ticket)
            && id(&self.device)
            && self.issued > 0
            && self.issued < 9007199254740991
            && self.issued <= now
            && now - self.issued < REVIEW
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
    if claim.generation.is_some()
        || !claim.valid(origin, now)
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

pub fn stream_ticket(origin: &str, secret: &str) -> Option<String> {
    id(secret).then(|| digest("devkey.stream.pickup.v1", &[origin, secret]))
}

/// Never expose this signed bearer to the client. It covers exactly one
/// canonical request, one ticket, one environment and one private endpoint.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn stream_dispatch(
    origin: &str,
    c: &Claim,
    key: &SigningKey,
    now: u64,
    until: u64,
    grant: devkey_catalog_routes::stream::ReviewGrant,
) -> Option<(Zeroizing<String>, Zeroizing<String>)> {
    if !c.valid(origin, now)
        || c.target.issuer != B64.encode(key.verifying_key().as_bytes())
        || until <= now
        || until - now > LIFETIME
        || until > c.issued + REVIEW
    {
        return None;
    }
    let body = Zeroizing::new(
        c.generation
            .as_ref()?
            .wire(Provider::parse(&c.target.provider)?)?,
    );
    let gid = devkey_catalog_routes::stream::grant_id(&c.ticket, &body)?;
    let claims = serde_json::json!({"v":1,"gid":gid,"env":c.target.environment,"p":grant.providers(&c.target.provider),"aud":c.audience(),"iat":now,"exp":until});
    let input = format!("sk1.{}", B64.encode(serde_json::to_vec(&claims).ok()?));
    let sig = key.sign(input.as_bytes());
    Some((
        Zeroizing::new(format!("{input}.{}", B64.encode(sig.to_bytes()))),
        body,
    ))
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
                generation: None,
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
    fn client_fingerprint_preserves_the_original_cli_format() {
        let [resource, owner, device] = [1u8, 2, 3].map(|n| B64.encode([n; 32]));
        let pin = client_fingerprint(&resource, &owner, &device);
        // Independently computed from the original NUL-terminated v1 fields.
        assert_eq!(
            pin.as_deref(),
            Some("dc1-WUXuZpxvenz1g06-5etMmYLnIEGwf7MH_qGSIr0SYUI")
        );
        assert_ne!(pin, client_fingerprint(&resource, &device, &owner));
        for invalid in ["", "test", "dc1-abc"] {
            assert!(client_fingerprint(invalid, &owner, &device).is_none());
            assert!(client_fingerprint(&resource, invalid, &device).is_none());
            assert!(client_fingerprint(&resource, &owner, invalid).is_none());
        }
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
    fn paid_declaration_binds_both_signers_but_never_changes_dispatch() {
        let (mut c, key) = fixture();
        let cli = Phone::from_slice(&[2; 32]).unwrap();
        let phone = Phone::from_slice(&[3; 32]).unwrap();
        let public =
            |k: &Phone| STANDARD.encode(k.verifying_key().to_encoded_point(false).as_bytes());
        let sign = |k: &Phone, m: String| {
            let sig: Signature = k.sign(m.as_bytes());
            STANDARD.encode(sig.to_der())
        };
        c.device = device(ORIGIN, &public(&cli)).unwrap();
        c.owner = crate::enrollment_id(ORIGIN, &public(&phone)).unwrap();
        c.generation = Some(serde_json::from_value(serde_json::json!({
            "model":"demo-model","text":"test","max_tokens":32,
            "details":{"title":"核对费用","spend":{"limitUsd":1.25,"estimateUsd":0.03,"services":["openai","ark"]}}
        })).unwrap());
        let session = B64.encode([6; 16]);
        let mut request = Request {
            claim: c.clone(),
            public_key: public(&cli),
            signature: sign(&cli, c.message(ORIGIN)),
        };
        let mut decision = Decision {
            finance_reviewer: None,
            claim: c.clone(),
            session_id: session.clone(),
            approve: true,
            signature: String::new(),
        };
        decision.signature = sign(&phone, decision.message(ORIGIN));
        assert!(request.valid(ORIGIN, 1001));
        assert!(decision.valid(ORIGIN, &public(&phone), &session, 1001));
        let dispatch = |claim: &Claim| {
            stream_dispatch(
                ORIGIN,
                claim,
                &key,
                1001,
                1061,
                devkey_catalog_routes::stream::ReviewGrant::Scoped,
            )
            .unwrap()
        };
        for details in [
            None,
            Some(
                serde_json::json!({"title":"核对费用","spend":{"limitUsd":1.25,"estimateUsd":0.03,"services":["ark","openai"]}}),
            ),
            Some(
                serde_json::json!({"title":"核对费用","spend":{"limitUsd":1.25,"estimateUsd":0,"services":["openai","ark"]}}),
            ),
            Some(
                serde_json::json!({"title":"核对任务","spend":{"limitUsd":1.25,"estimateUsd":0.03,"services":["openai","ark"]}}),
            ),
        ] {
            let mut changed = c.clone();
            changed.generation.as_mut().unwrap().details =
                details.map(|v| serde_json::from_value(v).unwrap());
            assert!(changed.valid(ORIGIN, 1001));
            assert_ne!(changed.code(ORIGIN), c.code(ORIGIN));
            assert_eq!(dispatch(&changed), dispatch(&c));
            request.claim = changed.clone();
            decision.claim = changed;
            assert!(!request.valid(ORIGIN, 1001));
            assert!(!decision.valid(ORIGIN, &public(&phone), &session, 1001));
        }
    }

    #[test]
    fn reviewed_request_binds_prompt_budget_and_purpose() {
        use devkey_catalog_routes::stream::ReviewGrant::{Legacy, Scoped};
        let (mut c, k) = fixture();
        let secret = B64.encode([1; 32]);
        c.ticket = stream_ticket(ORIGIN, &secret).unwrap();
        assert_ne!(ticket(ORIGIN, &secret).unwrap(), c.ticket);
        assert!(stream_dispatch(ORIGIN, &c, &k, 1001, 1061, Legacy).is_none());
        c.generation = Some(Generation {
            details: None,
            model: "example-text".into(),
            text: "只回复 OK".into(),
            max_tokens: 32,
        });
        assert!(token(ORIGIN, &c, &k, 1001, 1061).is_none());
        assert!(stream_dispatch(ORIGIN, &c, &k, 1001, 1062, Legacy).is_none());
        let (bearer, wire) = stream_dispatch(ORIGIN, &c, &k, 1001, 1061, Legacy).unwrap();
        let (scoped, same) = stream_dispatch(ORIGIN, &c, &k, 1001, 1061, Scoped).unwrap();
        assert_eq!(wire, same);
        let payload = |token: &str| {
            let data = B64.decode(token.split('.').nth(1).unwrap()).unwrap();
            serde_json::from_slice::<serde_json::Value>(&data).unwrap()
        };
        let mut expected = payload(&bearer);
        assert_eq!(expected["p"], serde_json::json!(["openai"]));
        expected["p"] = serde_json::json!(["openai", "devkey-reviewed-text-v1"]);
        assert_eq!(payload(&scoped), expected);
        assert!(wire.contains("max_completion_tokens"));
        let original = c.code(ORIGIN);
        for bad in [
            "",
            " x",
            "x ",
            "two\nlines",
            "x\u{202e}",
            "x\u{200d}",
            "sk1.exposed",
            "xxsk-secret",
            &"a".repeat(241),
        ] {
            c.generation.as_mut().unwrap().text = bad.into();
            assert!(stream_dispatch(ORIGIN, &c, &k, 1001, 1061, Legacy).is_none());
        }
        c.generation.as_mut().unwrap().text = "只回复 NO".into();
        assert_ne!(c.code(ORIGIN), original);
        assert_ne!(
            stream_dispatch(ORIGIN, &c, &k, 1001, 1061, Legacy)
                .unwrap()
                .0,
            bearer
        );
        c.generation.as_mut().unwrap().text = "只回复 OK".into();
        for limit in [0, 1, 64, 65] {
            c.generation.as_mut().unwrap().max_tokens = limit;
            assert_ne!(c.code(ORIGIN), original);
            assert_eq!(c.valid(ORIGIN, 1001), matches!(limit, 1 | 64));
        }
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
            "elevenlabs",
            "ark",
            "fish",
            "openrouter",
        ] {
            c.target.provider = name.into();
            let path = match name {
                "gemini" => "v1beta/models",
                "ark" => "api/v3/models",
                "fish" => "model",
                _ => "v1/models",
            };
            assert!(resources.insert(c.target.resource(ORIGIN)));
            assert_eq!(
                c.target.audience(),
                format!("https://models.example.com/{name}/{path}")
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
