use super::*;
use devkey_cloud::grants::{Claim, LIFETIME, Pickup, Provider, REVIEW, Receipt, Request};
use ed25519_dalek::{Signature as EdSignature, VerifyingKey};
use p256::ecdsa::{Signature, signature::Signer};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use ureq::{Agent, http::HeaderValue};
const DENIED: &str = "Request unavailable, expired or rejected. Check enrollment and current approval. No automatic retry.";
const LOST: &str = "Response unavailable. The operation may have reached the server. Check status before a new request.";
fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DENIED)?
        .as_secs())
}

#[derive(Default)]
pub(super) struct Transport {
    #[cfg(test)]
    pub loopback: Option<std::net::SocketAddr>,
}
impl Transport {
    fn call(
        &self,
        url: &str,
        body: Option<&[u8]>,
        token: Option<&str>,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let cfg = Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .max_response_header_size(16384)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(18)));
        #[cfg(test)]
        let (url, cfg) = match self.loopback {
            Some(a) if a.ip().is_loopback() => (
                format!("http://{a}/{}", url.strip_prefix("https://").ok_or(DENIED)?),
                cfg.https_only(false),
            ),
            Some(_) => return Err(DENIED),
            None => (url.to_string(), cfg),
        };
        let agent = Agent::new_with_config(cfg.build());
        let mut res = match (body, token) {
            (Some(bytes), None) => agent
                .post(url)
                .header("content-type", "application/json")
                .header("accept-encoding", "identity")
                .header("cache-control", "no-store")
                .send(bytes),
            (None, Some(token)) => {
                let mut value = HeaderValue::from_str(&Zeroizing::new(format!("Bearer {token}")))
                    .map_err(|_| DENIED)?;
                value.set_sensitive(true);
                agent
                    .get(url)
                    .header("authorization", value)
                    .header("accept-encoding", "identity")
                    .header("cache-control", "no-store")
                    .call()
            }
            _ => return Err(DENIED),
        }
        .map_err(|_| LOST)?;
        if res.status() != 200
            || res.headers().contains_key("content-encoding")
            || res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                != Some("application/json")
        {
            return Err(LOST);
        }
        let limit = if token.is_some() { 512 * 1024 } else { 4096 };
        Ok(Zeroizing::new(
            res.body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .map_err(|_| LOST)?,
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    v: u8,
    gid: String,
    p: Vec<String>,
    env: String,
    aud: String,
    iat: u64,
    exp: u64,
}
fn verify(token: &str, c: &Claim, at: u64) -> Result<()> {
    let (input, sig) = token.rsplit_once('.').ok_or(DENIED)?;
    let raw: [u8; 32] = B64
        .decode(&c.target.issuer)
        .map_err(|_| DENIED)?
        .try_into()
        .map_err(|_| DENIED)?;
    let key = VerifyingKey::from_bytes(&raw).map_err(|_| DENIED)?;
    let signature =
        EdSignature::from_slice(&B64.decode(sig).map_err(|_| DENIED)?).map_err(|_| DENIED)?;
    key.verify_strict(input.as_bytes(), &signature)
        .map_err(|_| DENIED)?;
    let body = B64
        .decode(input.strip_prefix("sk1.").ok_or(DENIED)?)
        .map_err(|_| DENIED)?;
    let a: Claims = decode(&body)?;
    if a.v != 1
        || a.gid != format!("cg-{}", c.ticket)
        || a.p != [c.target.provider.as_str()]
        || a.env != c.target.environment
        || a.aud != c.target.audience()
        || a.iat < c.issued
        || a.iat > at
        || a.exp <= at
        || a.exp - a.iat > LIFETIME
        || a.exp > c.issued + REVIEW
    {
        return Err(DENIED);
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    data: Vec<Model>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    id: String,
}
fn models(provider: Provider, body: &[u8]) -> Result<String> {
    // The response is bounded by Transport. Require objects, then let the
    // typed decoder reject duplicate keys as well as unknown fields.
    let shape: serde_json::Value = serde_json::from_slice(body).map_err(|_| LOST)?;
    let items = shape.get("data").and_then(|v| v.as_array()).ok_or(LOST)?;
    if items.len() > provider.model_limit() || !items.iter().all(|v| v.is_object()) {
        return Err(LOST);
    }
    drop(shape);
    let p: Page = serde_json::from_slice(body).map_err(|_| LOST)?;
    if p.data.len() > provider.model_limit() {
        return Err(LOST);
    }
    let mut ids = Vec::new();
    for m in p.data {
        let s = m.id;
        if !provider.valid_model(&s) {
            return Err(LOST);
        }
        ids.push(s);
    }
    serde_json::to_string(&ids).map_err(|_| LOST)
}
pub(super) fn execute(p: &Profile, key: &SigningKey, http: Transport) -> Result<String> {
    if !p.valid() {
        return Err(INVALID);
    }
    let client = Enrollment::new(p, key)?;
    let secret = random()?;
    let started = Instant::now();
    let c = Claim {
        owner: p.owner.clone(),
        device: client.device,
        ticket: grants::ticket(&p.site, &secret).ok_or(INVALID)?,
        issued: now()?.saturating_sub(1),
        target: p.target.clone(),
    };
    let sig: Signature = key.sign(c.message(&p.site).as_bytes());
    let request = Request {
        claim: c.clone(),
        public_key: client.public_key,
        signature: STANDARD.encode(sig.to_der()),
    };
    let encoded = serde_json::to_vec(&request).map_err(|_| INVALID)?;
    let reply = http.call(
        &format!("{}/v1/grants/request", p.site),
        Some(&encoded),
        None,
    )?;
    let receipt: Receipt = decode(&reply)?;
    if receipt.ticket != c.ticket || receipt.state != "pending" {
        return Err(DENIED);
    }
    eprintln!(
        "{}\n{} · {}\n核对码 {}\n客户端 {}\n授权编号 cg-{}\n请在 iPhone 查看云端模型申请。",
        p.site,
        c.target.audience(),
        c.target.environment,
        c.code(&p.site),
        c.device,
        c.ticket
    );
    let pickup = Pickup {
        claim: c.clone(),
        secret: secret.to_string(),
    };
    let data = Zeroizing::new(serde_json::to_vec(&pickup).map_err(|_| INVALID)?);
    let url = format!("{}/v1/grants/collect", p.site);
    while started.elapsed().as_secs() < REVIEW && c.valid(&p.site, now()?) {
        let result = http.call(&url, Some(&data), None)?;
        if result.first() == Some(&b'"') {
            let token =
                Zeroizing::new(serde_json::from_slice::<String>(&result).map_err(|_| DENIED)?);
            if started.elapsed().as_secs() >= REVIEW {
                return Err(DENIED);
            }
            verify(&token, &c, now()?)?;
            let page = http.call(&c.target.audience(), None, Some(&token))?;
            verify(&token, &c, now()?)?;
            return models(Provider::parse(&c.target.provider).ok_or(DENIED)?, &page);
        }
        let receipt: Receipt = decode(&result)?;
        if receipt.ticket != c.ticket || receipt.state != "pending" {
            return Err(DENIED);
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    Err(DENIED)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target() -> (Target, ed25519_dalek::SigningKey) {
        let key = grants::key(&B64.encode([1; 32])).unwrap();
        (
            Target {
                gateway: "health.example.com".into(),
                environment: "demo".into(),
                provider: "openai".into(),
                issuer: B64.encode(key.verifying_key().as_bytes()),
            },
            key,
        )
    }
    #[test]
    fn grant_client_rejects_mismatched_identity_audience_and_expiry() {
        let (target, k) = target();
        let mut c = Claim {
            owner: B64.encode([3; 32]),
            device: B64.encode([4; 32]),
            ticket: B64.encode([5; 32]),
            target,
            issued: 100,
        };
        let t = grants::token("https://account.example.com", &c, &k, 110, 150).unwrap();
        verify(&t, &c, 110).unwrap();
        assert!(verify(&t, &c, 109).is_err());
        assert!(verify(&t, &c, 150).is_err());
        assert!(verify(&format!("{}A", t.as_str()), &c, 120).is_err());
        c.target.gateway = "other.example.com".into();
        assert!(verify(&t, &c, 120).is_err());
        c.target.gateway = "health.example.com".into();
        c.ticket = B64.encode([7; 32]);
        assert!(verify(&t, &c, 120).is_err());
    }
    #[test]
    fn grant_client_never_echoes_provider_fields() {
        assert_eq!(
            models(Provider::Openai, br#"{"data":[{"id":"safe.v2"}]}"#).unwrap(),
            r#"["safe.v2"]"#
        );
        for value in [
            r#"{"data":[{"id":"sk-secret"}]}"#,
            r#"{"data":[{"id":"sk1.secret"}]}"#,
            r#"{"data":[{"id":"x","extra":"private"}]}"#,
            r#"{"data":[{"id":"x y"}]}"#,
            r#"[[{"id":"x"}]]"#,
            r#"{"data":[["x"]]}"#,
            r#"{"data":[{"id":"x","id":"y"}]}"#,
            r#"{"data":[],"data":[]}"#,
        ] {
            assert!(models(Provider::Openai, value.as_bytes()).is_err());
        }
    }
    #[test]
    fn grant_client_limits_qualified_models_to_reviewed_provider() {
        let page = br#"{"data":[{"id":"org/test:free"}]}"#;
        assert_eq!(
            models(Provider::Openrouter, page).unwrap(),
            r#"["org/test:free"]"#
        );
        for provider in [
            Provider::Openai,
            Provider::Anthropic,
            Provider::Xai,
            Provider::Deepseek,
            Provider::Gemini,
        ] {
            assert!(models(provider, page).is_err());
        }
        assert!(models(Provider::Gemini, br#"{"data":[{"id":"models/test"}]}"#).is_ok());
        for id in [
            "org/../test",
            "org/sk-secret",
            "plain",
            "org/",
            "/test",
            "a/b/c",
            "models/..",
        ] {
            let page = serde_json::to_vec(&serde_json::json!({"data":[{"id":id}]})).unwrap();
            assert!(models(Provider::Openrouter, &page).is_err());
            assert!(models(Provider::Gemini, &page).is_err());
        }
    }
    #[test]
    fn enrollment_requires_independently_pinned_owning_site_and_key() {
        let p = Profile {
            site: "https://account.example.com".into(),
            owner: B64.encode([2; 32]),
            target: target().0,
        };
        let key = SigningKey::random(&mut OsRng);
        let mut e = Enrollment::new(&p, &key).unwrap();
        let device = e.device.clone();
        assert!(
            e.statement(&p.site, &p.owner, &device, true)
                .unwrap()
                .starts_with("INSERT INTO devices")
        );
        assert!(
            e.statement(&p.site, &p.owner, &device, false)
                .unwrap()
                .starts_with("UPDATE devices")
        );
        assert!(
            e.statement(&p.site, &p.owner, &B64.encode([1; 32]), true)
                .is_err()
        );
        assert!(
            e.statement("https://other.example.com", &p.owner, &device, true)
                .is_err()
        );
        assert!(
            e.statement(&p.site, &B64.encode([0; 32]), &device, true)
                .is_err()
        );
        e.public_key = "' invalid".into();
        assert!(e.statement(&p.site, &p.owner, &device, true).is_err());
    }

    #[test]
    fn retirement_pins_the_full_catalog_ticket_and_enrollment() {
        let p = Profile {
            site: "https://accounts.example.org".into(),
            owner: B64.encode([2; 32]),
            target: target().0,
        };
        let e = Enrollment::new(&p, &SigningKey::random(&mut OsRng)).unwrap();
        let ticket = B64.encode([1; 32]);
        let gid = format!("cg-{ticket}");
        let retire = |id: &str| e.retire(&p.site, &p.owner, &e.device, id);
        let sql = retire(&gid).unwrap();
        assert!(sql.starts_with("UPDATE catalog_grants SET state='denied'"));
        assert!(sql.contains(&format!("ticket='{ticket}'")));
        assert!(!sql.contains("UPDATE sessions") && !sql.contains("UPDATE devices"));
        for bad in [
            "cg-",
            ticket.as_str(),
            &format!("pg-{ticket}"),
            &format!("{gid}="),
            &format!("{gid}'"),
        ] {
            assert!(retire(bad).is_err());
        }
        assert!(e.retire(&p.site, &e.device, &e.device, &gid).is_err());
        assert!(e.retire(&p.site, &p.owner, &ticket, &gid).is_err());
        assert!(
            e.retire("https://other.example.org", &p.owner, &e.device, &gid)
                .is_err()
        );
    }

    #[test]
    #[ignore = "requires two unpacked Workers and the isolated test bridge"]
    fn grant_client_with_packaged_workers() {
        let endpoint = std::env::var("DEVKEY_GRANT_TEST_ENDPOINT").unwrap();
        let addr: std::net::SocketAddr = endpoint.parse().unwrap();
        assert!(addr.ip().is_loopback());
        let profile: Profile = decode(
            std::env::var("DEVKEY_GRANT_TEST_PROFILE")
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let key = SigningKey::random(&mut OsRng);
        let ids = execute(
            &profile,
            &key,
            Transport {
                loopback: Some(addr),
            },
        );
        match std::env::var("DEVKEY_GRANT_TEST_CASE").as_deref() {
            Ok("deny") => assert_eq!(ids.unwrap_err(), DENIED),
            Ok("in-flight") => assert_eq!(ids.unwrap_err(), LOST),
            Ok("provider-gemini") => assert_eq!(ids.unwrap(), r#"["models/sample-v1"]"#),
            Ok("provider-openrouter") => assert_eq!(ids.unwrap(), r#"["org/sample-v1:free"]"#),
            Ok(
                "provider-xai" | "provider-deepseek" | "provider-anthropic" | "logout" | "account"
                | "device" | "snapshot" | "sessions" | "ticket",
            ) => {
                assert_eq!(ids.unwrap(), r#"["sample-v1"]"#)
            }
            _ => panic!("unknown test case"),
        }
        println!("Verified Rust client through both packaged Workers.");
    }
}
