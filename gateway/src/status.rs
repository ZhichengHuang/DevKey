//! Online status of a single preview token. No bearer, gid, provider, grant
//! contents or session identifier is transmitted. A signed answer is valid
//! only for the verifier's one outstanding nonce and the exact token digest.
use super::B64;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PATH: &str = "/devkey/grants/v1/status";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Challenge {
    token_hash: [u8; 32],
    nonce: [u8; 32],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    active: bool,
    signature: String,
}

pub fn token_hash(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

impl Challenge {
    fn message(&self, active: bool) -> Vec<u8> {
        let mut msg = b"devkey.grant.status.v1\0".to_vec();
        msg.extend_from_slice(&self.token_hash);
        msg.extend_from_slice(&self.nonce);
        msg.push(u8::from(active));
        msg
    }

    /// Called while the issuer holds its grant lock. The caller must consult
    /// live state for this exact digest, including grant and session expiry.
    pub fn answer(&self, key: &SigningKey, check: impl FnOnce(&[u8; 32]) -> bool) -> Proof {
        let active = check(&self.token_hash);
        let signature = key.sign(&self.message(active));
        Proof {
            active,
            signature: B64.encode(signature.to_bytes()),
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod native {
    use super::*;
    use crate::{Error, Gateway, Pool};
    use ed25519_dalek::Signature;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    const LIMIT: Duration = Duration::from_secs(5);

    fn now() -> Option<u64> {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis()
            .try_into()
            .ok()
    }

    impl Gateway {
        /// For a configured test gateway only. No cached answer or snapshot
        /// fallback. Only the original token signer can confirm live status.
        pub fn authorize_online(
            &self,
            token: &str,
            environment: &str,
            provider: &str,
            source: &str,
        ) -> Result<Pool, Error> {
            self.confirm(token, environment, provider, now, |c| fetch(source, c))
        }

        fn confirm(
            &self,
            token: &str,
            environment: &str,
            provider: &str,
            clock: impl Fn() -> Option<u64>,
            exchange: impl FnOnce(&Challenge) -> Option<Proof>,
        ) -> Result<Pool, Error> {
            use Error::RevocationsUnavailable as Unavailable;
            let start = Instant::now();
            let before = clock().ok_or(Unavailable)?;
            let (rule, claims, key) = self.verified(token, environment, provider, before)?;
            let pool = rule.origin;
            if pool != Pool::Test {
                return Err(Error::Denied);
            }
            let mut nonce = [0; 32];
            getrandom::getrandom(&mut nonce).map_err(|_| Unavailable)?;
            let challenge = Challenge {
                token_hash: token_hash(token),
                nonce,
            };
            let proof = exchange(&challenge).ok_or(Unavailable)?;
            let sig = B64
                .decode(proof.signature)
                .ok()
                .and_then(|b| Signature::from_slice(&b).ok())
                .ok_or(Unavailable)?;
            key.verify_strict(&challenge.message(proof.active), &sig)
                .map_err(|_| Unavailable)?;
            let after = clock().ok_or(Unavailable)?;
            if start.elapsed() >= LIMIT
                || after
                    .checked_sub(before)
                    .is_none_or(|ms| Duration::from_millis(ms) >= LIMIT)
            {
                return Err(Unavailable);
            }
            if after / 1000 >= claims.exp {
                return Err(Error::Denied);
            }
            if !proof.active {
                return Err(Error::Inactive);
            }
            Ok(pool)
        }
    }

    // This is deployment configuration, never an address supplied by a grant.
    // Only explicit IPv4 loopback can use HTTP. Remote hosts use port 443,
    // certificate verification and exactly one fixed route.
    fn endpoint(source: &str) -> Option<(String, bool)> {
        if let Some(p) = source.strip_prefix("127.0.0.1:") {
            let port = p.parse::<u16>().ok()?;
            if port == 0 || p != port.to_string() {
                return None;
            }
            return Some((format!("http://{source}{PATH}"), false));
        }
        if source.len() > 253
            || !source.contains('.')
            || !source
                .rsplit('.')
                .next()?
                .bytes()
                .any(|b| b.is_ascii_lowercase())
            || !source.split('.').all(|part| {
                (1..=63).contains(&part.len())
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
        {
            return None;
        }
        Some((format!("https://{source}{PATH}"), true))
    }

    fn fetch(source: &str, challenge: &Challenge) -> Option<Proof> {
        let (url, tls) = endpoint(source)?;
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .https_only(tls)
            .max_redirects(0)
            .max_response_header_size(8192)
            .timeout_connect(Some(Duration::from_secs(2)))
            .timeout_global(Some(LIMIT))
            .build();
        let mut response = ureq::Agent::new_with_config(config)
            .post(&url)
            .header("content-type", "application/json")
            .header("cache-control", "no-store")
            .header("accept-encoding", "identity")
            .send(serde_json::to_vec(challenge).ok()?)
            .ok()?;
        if response.status() != 200
            || response.headers().contains_key("content-encoding")
            || !response
                .headers()
                .get("content-type")?
                .to_str()
                .ok()?
                .split(';')
                .next()?
                .trim()
                .eq_ignore_ascii_case("application/json")
        {
            return None;
        }
        serde_json::from_slice(
            &response
                .body_mut()
                .with_config()
                .limit(512)
                .read_to_vec()
                .ok()?,
        )
        .ok()
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;
        use std::cell::Cell;

        fn grant(pool: &str) -> (Gateway, SigningKey, String) {
            let key = SigningKey::from_bytes(&[81; 32]);
            let rule = json!([{"key":B64.encode(key.verifying_key().as_bytes()), "gidPrefix":"cg-",
                "audience":"pinned","providers":["example"],"environments":["demo"],
                "maxSeconds":60,"origin":pool}]);
            let gateway = Gateway::from_policy(&serde_json::to_vec(&rule).unwrap()).unwrap();
            let claims = json!({"v":1,"gid":"cg-one","env":"demo","aud":"pinned","iat":100,"exp":120,"p":["example"]});
            let signed = format!("sk1.{}", B64.encode(serde_json::to_vec(&claims).unwrap()));
            let token = format!(
                "{signed}.{}",
                B64.encode(key.sign(signed.as_bytes()).to_bytes())
            );
            (gateway, key, token)
        }

        #[test]
        fn fresh_nonce_exact_token_decision_and_signer_are_all_required() {
            let (g, k, t) = grant("test");
            let rejected = Err(Error::RevocationsUnavailable);
            let check = |f: &mut dyn FnMut(&Challenge) -> Option<Proof>| {
                g.confirm(&t, "demo", "example", || Some(110000), f)
            };
            let mut old = None;
            assert_eq!(
                check(&mut |c| {
                    old = Some(c.answer(&k, |_| true));
                    Some(c.answer(&k, |d| *d == token_hash(&t)))
                }),
                Ok(Pool::Test)
            );
            assert_eq!(check(&mut |_| old.take()), rejected);
            assert_eq!(check(&mut |_| None), rejected);
            assert_eq!(
                check(&mut |c| Some(c.answer(&k, |_| false))),
                Err(Error::Inactive)
            );
            assert_eq!(
                check(&mut |c| {
                    let mut proof = c.answer(&k, |_| false);
                    proof.active = true;
                    Some(proof)
                }),
                rejected
            );
            assert_eq!(
                check(&mut |c| Some(
                    Challenge {
                        nonce: c.nonce,
                        token_hash: [8; 32]
                    }
                    .answer(&k, |_| true)
                )),
                rejected
            );
            assert_eq!(
                check(&mut |c| Some(c.answer(&SigningKey::from_bytes(&[73; 32]), |_| true))),
                rejected
            );
        }

        #[test]
        fn refuse_expiry_timeout_clock_errors_and_production_grants() {
            let (g, k, t) = grant("test");
            for (before, after, error) in [
                (119999, Some(120000), Error::Denied),
                (111000, Some(116000), Error::RevocationsUnavailable),
                (110000, Some(109999), Error::RevocationsUnavailable),
                (110000, None, Error::RevocationsUnavailable),
            ] {
                let first = Cell::new(Some(before));
                assert_eq!(
                    g.confirm(
                        &t,
                        "demo",
                        "example",
                        || first.replace(after),
                        |c| Some(c.answer(&k, |_| true))
                    ),
                    Err(error)
                );
            }
            let (prod, _, _) = grant("prod");
            for (gw, name) in [(&prod, "example"), (&g, "other")] {
                assert_eq!(
                    gw.confirm(
                        &t,
                        "demo",
                        name,
                        || Some(111000),
                        |_| panic!("invalid token reached network")
                    ),
                    Err(Error::Denied)
                );
            }
        }

        #[test]
        fn remote_status_sources_require_a_bare_host_and_a_fixed_https_path() {
            assert_eq!(
                endpoint("status.example.org"),
                Some((format!("https://status.example.org{PATH}"), true))
            );
            assert_eq!(
                endpoint("127.0.0.1:8793"),
                Some((format!("http://127.0.0.1:8793{PATH}"), false))
            );
            for bad in [
                "example",
                "127.0.0.1:0",
                "127.0.0.1:65536",
                "127.0.0.1:+80",
                "192.0.2.1:80",
                "192.0.2.1",
                "http://status.example",
                "status.example@other.example",
                "status.example/extra",
                "status.example:1234",
                "status.example?test",
                "status.example#fragment",
                "a..test",
                "status.EXAMPLE",
                "bad-.test",
            ] {
                assert!(endpoint(bad).is_none(), "{bad}");
            }
        }
    }
}
