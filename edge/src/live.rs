//! Private account status contract. Never send the bearer or provider key.
//! The service binding is trusted. The per-check random challenge prevents
//! cached, late or unrelated positive responses from authorizing a read.
use super::Route;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use devkey_gateway::Pool;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn digest(domain: &str, parts: &[&str]) -> String {
    let mut h = Sha256::new();
    h.update(domain);
    for p in parts {
        h.update([0]);
        h.update(p);
    }
    B64.encode(h.finalize())
}

fn id(s: &str) -> bool {
    s.len() == 43 && B64.decode(s).is_ok_and(|b| b.len() == 32)
}

pub(crate) fn resource(site: &str, route: &Route, issuer: &str) -> Option<String> {
    let host = site.strip_prefix("https://")?;
    if host.len() > 200
        || !host.contains('.')
        || !host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        || route.path.starts_with(&format!("{site}/"))
        || route.expected != Pool::Test
        || !id(issuer)
    {
        return None;
    }
    Some(digest(
        "devkey.cloud.catalog.test.v1",
        &[site, &route.path, &route.environment, issuer],
    ))
}

// Private to the status Worker. Only a fresh acknowledgment may cross
// the service binding. Never serialize a database row or return either key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Registration {
    ticket: String,
    owner: String,
    owner_key: String,
    device: String,
    device_key: String,
}

fn point(key: &str) -> Option<[u8; 65]> {
    if key.len() != 88 {
        return None;
    }
    let bytes: [u8; 65] = STANDARD.decode(key).ok()?.try_into().ok()?;
    if bytes[0] != 4 || STANDARD.encode(bytes) != key {
        return None;
    }
    p256::ecdsa::VerifyingKey::from_sec1_bytes(&bytes).ok()?;
    Some(bytes)
}

impl Registration {
    pub(crate) fn matches(&self, site: &str, ticket: &str) -> bool {
        if self.ticket != ticket || self.owner_key == self.device_key {
            return false;
        }
        // Mirror the issuer's two distinct enrollment formats. Account
        // IDs bind the raw uncompressed point, client IDs the base64 text.
        let Some(owner) = point(&self.owner_key) else {
            return false;
        };
        let mut hash = Sha256::new();
        hash.update(b"devkey.account.v1\0");
        hash.update(site);
        hash.update([0]);
        hash.update(owner);
        self.owner == B64.encode(hash.finalize())
            && point(&self.device_key).is_some()
            && self.device == digest("devkey.cloud.client.v1", &[site, &self.device_key])
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    v: u8,
    gid: String,
    env: String,
    iat: u64,
    exp: u64,
    aud: String,
    p: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Check {
    pub ticket: String,
    pub resource: String,
    pub iat: u64,
    pub exp: u64,
    nonce: String,
}

impl Check {
    pub fn prepare(
        route: &Route,
        token: &str,
        target: &str,
        now: u64,
        nonce: &[u8; 32],
    ) -> Option<Self> {
        // Validate the signature before asking the private service about any ticket.
        let mut signed = None;
        let super::Authority::Standard(gateway) = &route.gateway else {
            return None;
        };
        let verified = gateway
            .authorize_live(
                token,
                &route.environment,
                route.provider.name(),
                now,
                |gid| {
                    let data = B64.decode(token.split('.').nth(1)?).ok()?;
                    let p: Payload = serde_json::from_slice(&data).ok()?;
                    if p.v != 1
                        || p.env != route.environment
                        || p.aud != route.path
                        || p.gid != gid
                        || p.p != [route.provider.name()]
                    {
                        return Some(false);
                    }
                    let check = Self {
                        ticket: gid.strip_prefix("cg-")?.to_owned(),
                        resource: target.to_owned(),
                        iat: p.iat,
                        exp: p.exp,
                        nonce: B64.encode(nonce),
                    };
                    if !check.valid(target, now) {
                        return Some(false);
                    }
                    signed = Some(check);
                    Some(true)
                },
            )
            .ok()?;
        if verified != Pool::Test || route.expected != Pool::Test {
            return None;
        }
        signed
    }
    pub fn valid(&self, target: &str, now: u64) -> bool {
        self.resource == target
            && id(target)
            && id(&self.ticket)
            && id(&self.nonce)
            && self.iat > 0
            && self.iat <= now / 1000
            && self.exp > now / 1000
            && self.exp - self.iat <= 60
    }
    pub fn receipt(&self) -> String {
        digest(
            "devkey.cloud.catalog.active.v1",
            &[
                &self.resource,
                &self.ticket,
                &self.iat.to_string(),
                &self.exp.to_string(),
                &self.nonce,
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    #[test]
    fn live_registration_binds_both_site_keys_and_rejects_inconsistent_rows() {
        let site = "https://devkey-accounts.example.org";
        let valid = json!({
            "ticket":B64.encode([8;32]),
            "owner":"zE7OwLWMbZsic8vPfCpwTjpRqQLhBKwwmSEEOpaBuog",
            "owner_key":"BGsX0fLhLEJH+Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT+NC4v4af5uO5+tKfA+eFivOM1drMV7Oy7ZAaDe/UfU=",
            "device":"BxX0wC8qiSvkp0H3ZPJKXpvaguZxfrTTDUcHZMfWPgo",
            "device_key":"BHzyexiNA09+ilI4AwS1GsPAiWnid/IbNaYLSPxHZpl4B3dVENuO0EApPZrGn3Qw27p9reY86YIpngS3nSJ4c9E="
        });
        let ticket = valid["ticket"].as_str().unwrap();
        let matches = |row| {
            serde_json::from_value::<Registration>(row).is_ok_and(|r| r.matches(site, ticket))
        };
        assert!(matches(valid.clone()));
        let registration: Registration = serde_json::from_value(valid.clone()).unwrap();
        assert!(!registration.matches("https://other.example.org", ticket));
        for field in [
            "ticket",
            "owner",
            "device",
            "owner_key",
            "device_key",
            "extra",
        ] {
            let mut row = valid.clone();
            row[field] = json!(B64.encode([9; 32]));
            assert!(!matches(row));
        }
        // Even a matching digest cannot turn an invalid point or the
        // account's own key into an independent device registration.
        let mut invalid = [0; 65];
        invalid[0] = 4;
        for key in [
            valid["owner_key"].as_str().unwrap().to_owned(),
            STANDARD.encode(invalid),
            STANDARD.encode([3; 65]),
            valid["device_key"]
                .as_str()
                .unwrap()
                .trim_end_matches('=')
                .to_owned(),
        ] {
            let mut row = valid.clone();
            row["device"] = json!(digest("devkey.cloud.client.v1", &[site, &key]));
            row["device_key"] = json!(key);
            assert!(!matches(row));
        }
    }

    #[test]
    fn live_bindings_are_test_only_and_site_specific() {
        let public = B64.encode(SigningKey::from_bytes(&[5; 32]).verifying_key().as_bytes());
        let route = |origin| {
            Route::pooled("models.example.org", "demo", "openai", &public, origin).unwrap()
        };
        let r = route(Pool::Test);
        let target = resource("https://accounts.example.org", &r, &public).unwrap();
        assert_ne!(
            target,
            resource("https://accounts.example.com", &r, &public).unwrap()
        );
        assert!(resource("https://accounts.example.org", &route(Pool::Prod), &public).is_none());
        for site in [
            "http://accounts.example.org",
            "https://models.example.org",
            "https://x.test/",
            "https://x.test:443",
            "https://x..test",
        ] {
            assert!(resource(site, &r, &public).is_none());
        }
    }

    #[test]
    fn live_checks_require_exact_signed_scope_deadline_and_fresh_challenge() {
        let key = SigningKey::from_bytes(&[11; 32]);
        let public = B64.encode(key.verifying_key().as_bytes());
        let r = Route::pooled("models.example.org", "demo", "openai", &public, Pool::Test).unwrap();
        let target = resource("https://accounts.example.org", &r, &public).unwrap();
        let claims = json!({"v":1,"iat":10,"exp":70,"env":"demo","aud":r.path,"gid":format!("cg-{}",B64.encode([8;32])),"p":["openai"]});
        let issue = |doc: &serde_json::Value| {
            let msg = format!("sk1.{}", B64.encode(doc.to_string()));
            format!(
                "{}.{}",
                msg,
                B64.encode(key.sign(msg.as_bytes()).to_bytes())
            )
        };
        let token = issue(&claims);
        let challenge = |nonce| Check::prepare(&r, &token, &target, 10000, &[nonce; 32]).unwrap();
        let c = challenge(1);
        assert_ne!(c.receipt(), challenge(2).receipt());
        assert!(!c.valid(&B64.encode([6; 32]), 12000));
        assert!(c.valid(&target, 69999));
        assert!(!c.valid(&target, 70000));
        assert!(!c.valid(&target, 9999));
        assert!(Check::prepare(&r, &format!("{token}x"), &target, 11000, &[0; 32]).is_none());
        for (field, value) in [
            ("exp", json!(71)),
            ("gid", json!("cg-x")),
            ("p", json!(["openai", "anthropic"])),
            ("aud", json!([r.path])),
            ("kid", json!("other")),
        ] {
            let mut doc = claims.clone();
            doc[field] = value;
            assert!(
                Check::prepare(&r, &issue(&doc), &target, 10000, &[2; 32]).is_none(),
                "{field}"
            );
        }
    }
}
