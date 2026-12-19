//! Restricted oauth-wag+jwt admission for one enrolled catalog client.
//! No key discovery, wildcard subject or approval by assertion.
use super::{B64, Claim, device, digest, id, signed, site};
use base64::Engine;
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const SCHEMA: &str = "CREATE TABLE catalog_workloads(
    replay TEXT PRIMARY KEY NOT NULL CHECK(length(replay)=43),
    binding TEXT UNIQUE NOT NULL CHECK(length(binding)=43),
    retain_until INTEGER NOT NULL
);";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Trust {
    issuer: String,
    tenant_id: String,
    subject: String,
    kid: String,
    alg: String,
    public_key: String,
    owner: String,
    device: String,
    resource: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    typ: String,
    alg: String,
    kid: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Single([String; 1]),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    iss: String,
    tenant_id: String,
    sub: String,
    aud: Audience,
    jti: String,
    iat: u64,
    #[serde(default)]
    nbf: u64,
    exp: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Proof<'a> {
    pub claim: Claim,
    pub public_key: String,
    pub signature: String,
    pub assertion: &'a str,
}

pub struct Reservation {
    pub replay: String,
    pub signer: String,
    pub binding: String,
    pub expires: u64,
}

struct Jwt<'a> {
    header: Header,
    claims: Claims,
    payload: &'a [u8],
    signature: [u8; 64],
}

fn field(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.bytes().all(|c| c.is_ascii_graphic() && c != b'*')
}

fn object<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    if bytes.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

fn parse<'a>(origin: &str, raw: &'a str, now: u64, path: &str) -> Option<Jwt<'a>> {
    if !site(origin) || raw.len() > 4096 {
        return None;
    }
    let (payload, sig) = raw.rsplit_once('.')?;
    let (head, body) = payload.split_once('.')?;
    let header: Header = object(&B64.decode(head).ok()?)?;
    let claims: Claims = object(&Zeroizing::new(B64.decode(body).ok()?))?;
    let signature = B64.decode(sig).ok()?.try_into().ok()?;
    let audience = match &claims.aud {
        Audience::One(s) | Audience::Single([s]) => s,
    };
    if !(header.typ.eq_ignore_ascii_case("oauth-wag+jwt")
        || header.typ.eq_ignore_ascii_case("application/oauth-wag+jwt"))
        || !matches!(header.alg.as_str(), "ES256" | "EdDSA")
        || !field(&header.kid, 128)
        || !site(&claims.iss)
        || claims.iss == origin
        || !field(&claims.tenant_id, 128)
        || !field(&claims.sub, 512)
        || !field(&claims.jti, 256)
        || *audience != format!("{origin}{path}")
        || claims.iat == 0
        || claims.iat > now
        || claims.nbf > now
        || now >= claims.exp
        || claims.exp - claims.iat > 300
    {
        return None;
    }
    Some(Jwt {
        header,
        claims,
        payload: payload.as_bytes(),
        signature,
    })
}

/// Client-side shape and destination check only. The Worker verifies both signatures.
pub fn addressed_to(origin: &str, raw: &str, now: u64) -> bool {
    parse(origin, raw, now, "/v1/grants/request").is_some()
}

pub fn message(origin: &str, c: &Claim, raw: &str) -> String {
    format!(
        "devkey.catalog.workload.v1\n{}\n{}",
        digest("devkey.wag.jwt.v1", &[raw]),
        c.message(origin)
    )
}

pub fn binding(origin: &str, c: &Claim, policy: &str) -> String {
    digest("devkey.wag.receipt.v1", &[policy, &c.message(origin)])
}

impl Trust {
    fn verifies(&self, jwt: &Jwt<'_>) -> bool {
        let Ok(bytes) = B64.decode(&self.public_key) else {
            return false;
        };
        match self.alg.as_str() {
            "ES256" if bytes.len() == 65 && bytes[0] == 4 => {
                let (Ok(k), Ok(sig)) = (
                    VerifyingKey::from_sec1_bytes(&bytes),
                    Signature::from_slice(&jwt.signature),
                ) else {
                    return false;
                };
                k.verify(jwt.payload, &sig).is_ok()
            }
            "EdDSA" => {
                let Ok(bytes) = bytes.try_into() else {
                    return false;
                };
                let Ok(k) = ed25519_dalek::VerifyingKey::from_bytes(&bytes) else {
                    return false;
                };
                k.verify_strict(
                    jwt.payload,
                    &ed25519_dalek::Signature::from_bytes(&jwt.signature),
                )
                .is_ok()
            }
            _ => false,
        }
    }
}

pub const TOKEN_PATH: &str = "/oauth/token";
pub const JWT_BEARER: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
pub const ACCESS_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";

pub fn exchange_destination(origin: &str, raw: &str, now: u64) -> bool {
    parse(origin, raw, now, TOKEN_PATH).is_some()
}

pub fn access_id(token: &str) -> Option<String> {
    id(token.strip_prefix("dkw1.")?).then(|| digest("devkey.oauth.token.v1", &[token]))
}

pub fn access_message(origin: &str, c: &Claim, hash: &str) -> String {
    format!("devkey.catalog.oauth.v1\n{hash}\n{}", c.message(origin))
}

pub fn access_binding(origin: &str, c: &Claim, policy: &str) -> String {
    digest("devkey.oauth.receipt.v1", &[policy, &c.message(origin)])
}

pub fn use_access(
    origin: &str,
    p: &super::Request,
    policy: &str,
    hash: &str,
    now: u64,
) -> Option<String> {
    let c = &p.claim;
    let trust: Trust = object(policy.as_bytes())?;
    if !id(hash)
        || !c.valid(origin, now)
        || c.generation.is_some()
        || now - c.issued > 30
        || c.owner != trust.owner
        || c.device != trust.device
        || c.target.resource(origin) != trust.resource
        || device(origin, &p.public_key).as_ref() != Some(&c.device)
        || !signed(
            origin,
            &p.public_key,
            &p.signature,
            &access_message(origin, c, hash),
        )
    {
        return None;
    }
    Some(digest("devkey.oauth.pending.v1", &[origin, policy, hash]))
}

pub struct Exchange {
    pub owner: String,
    pub device: String,
    pub stamp: Reservation,
}

pub fn exchange(
    origin: &str,
    policy: &str,
    target: &super::Target,
    raw: &str,
    hash: &str,
    now: u64,
) -> Option<Exchange> {
    let trust: Trust = object(policy.as_bytes())?;
    if !target.valid(origin)
        || !id(hash)
        || !id(&trust.owner)
        || !id(&trust.device)
        || trust.resource != target.resource(origin)
        || trust.public_key == target.issuer
    {
        return None;
    }
    let jwt = parse(origin, raw, now, TOKEN_PATH)?;
    let stamp = trust.verify_jwt(
        &jwt,
        digest("devkey.oauth.pending.v1", &[origin, policy, hash]),
    )?;
    Some(Exchange {
        owner: trust.owner,
        device: trust.device,
        stamp,
    })
}

impl Trust {
    fn verify_jwt(&self, jwt: &Jwt<'_>, binding: String) -> Option<Reservation> {
        let j = &jwt.claims;
        if self.issuer != j.iss
            || self.tenant_id != j.tenant_id
            || self.subject != j.sub
            || self.kid != jwt.header.kid
            || self.alg != jwt.header.alg
            || !self.verifies(jwt)
        {
            return None;
        }
        Some(Reservation {
            signer: super::STANDARD.encode(B64.decode(&self.public_key).ok()?),
            replay: digest("devkey.wag.replay.v1", &[&j.iss, &j.tenant_id, &j.jti]),
            binding,
            expires: j.exp,
        })
    }
}

impl Proof<'_> {
    pub fn verify(&self, origin: &str, policy: &str, now: u64) -> Option<Reservation> {
        let c = &self.claim;
        let trust: Trust = object(policy.as_bytes())?;
        if !c.valid(origin, now)
            || c.generation.is_some()
            || now - c.issued > 30
            || c.owner != trust.owner
            || c.device != trust.device
            || c.target.resource(origin) != trust.resource
            || !id(&trust.resource)
            || trust.public_key == c.target.issuer
            || device(origin, &self.public_key).as_ref() != Some(&c.device)
            || super::STANDARD.decode(&self.public_key).ok()?
                == B64.decode(&trust.public_key).ok()?
        {
            return None;
        }
        let jwt = parse(origin, self.assertion, now, "/v1/grants/request")?;
        if !signed(
            origin,
            &self.public_key,
            &self.signature,
            &message(origin, c, self.assertion),
        ) {
            return None;
        }
        trust.verify_jwt(&jwt, binding(origin, c, policy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grants::{Request, STANDARD, Target};
    use p256::ecdsa::{SigningKey, signature::Signer};
    use serde_json::json;
    const SITE: &str = "https://accounts.example.org";

    fn token(key: &SigningKey, header: &str, claims: &str) -> String {
        let text = format!("{}.{}", B64.encode(header), B64.encode(claims));
        let signature: Signature = key.sign(text.as_bytes());
        format!("{text}.{}", B64.encode(signature.to_bytes()))
    }

    fn claims() -> serde_json::Value {
        json!({"iss":"https://issuer.example.org","tenant_id":"org-A","sub":"project/1",
        "aud":[format!("{SITE}/v1/grants/request")],"iat":990,"exp":1290,"jti":"one"})
    }
    const HEAD: &str = r#"{"alg":"ES256","typ":"Application/OAuth-WAG+JWT","kid":"one"}"#;

    #[test]
    fn exchange_rejects_direct_audience_and_binds_the_token_device_and_policy() {
        let platform = SigningKey::from_slice(&[7; 32]).unwrap();
        let client = SigningKey::from_slice(&[9; 32]).unwrap();
        let public_key = STANDARD.encode(client.verifying_key().to_encoded_point(false));
        let target = Target {
            gateway: "models.example.org".into(),
            provider: "openai".into(),
            environment: "demo".into(),
            issuer: "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo".into(),
        };
        let claim = Claim {
            owner: B64.encode([1; 32]),
            device: device(SITE, &public_key).unwrap(),
            ticket: B64.encode([2; 32]),
            issued: 999,
            generation: None,
            target: target.clone(),
        };
        let trust=json!({"issuer":"https://issuer.example.org","tenant_id":"org-A","subject":"project/1",
            "kid":"one","alg":"ES256","public_key":B64.encode(platform.verifying_key().to_encoded_point(false)),
            "owner":claim.owner,"device":claim.device,"resource":target.resource(SITE)}).to_string();
        let hash = access_id(&format!("dkw1.{}", B64.encode([5; 32]))).unwrap();
        let direct = token(&platform, HEAD, &claims().to_string());
        assert!(exchange(SITE, &trust, &target, &direct, &hash, 1000).is_none());
        let mut data = claims();
        data["aud"] = json!(format!("{SITE}/oauth/token"));
        let jwt = token(&platform, HEAD, &data.to_string());
        assert!(!addressed_to(SITE, &jwt, 1000));
        let r = exchange(SITE, &trust, &target, &jwt, &hash, 1000).unwrap();
        assert_eq!(r.stamp.expires, 1290);
        assert!(exchange(SITE, &trust, &target, &jwt, &hash, 1290).is_none());
        let sig: Signature = client.sign(access_message(SITE, &claim, &hash).as_bytes());
        let mut p = Request {
            claim,
            public_key,
            signature: STANDARD.encode(sig.to_der()),
        };
        assert!(!p.valid(SITE, 1000));
        assert_eq!(
            use_access(SITE, &p, &trust, &hash, 1000).unwrap(),
            r.stamp.binding
        );
        assert_ne!(
            access_binding(SITE, &p.claim, &trust),
            binding(SITE, &p.claim, &trust)
        );
        assert_ne!(
            use_access(SITE, &p, &format!("{trust} "), &hash, 1000).unwrap(),
            r.stamp.binding
        );
        assert!(use_access(SITE, &p, &trust, &B64.encode([1; 32]), 1000).is_none());
        p.claim.ticket = B64.encode([3; 32]);
        assert!(use_access(SITE, &p, &trust, &hash, 1000).is_none());
    }

    #[test]
    fn es256_requires_two_keys_and_the_exact_registration() {
        let platform = SigningKey::from_slice(&[7; 32]).unwrap();
        let client = SigningKey::from_slice(&[9; 32]).unwrap();
        let public = STANDARD.encode(client.verifying_key().to_encoded_point(false));
        let jwt = token(&platform, HEAD, &claims().to_string());
        let c = Claim {
            owner: B64.encode([1; 32]),
            device: device(SITE, &public).unwrap(),
            ticket: B64.encode([2; 32]),
            issued: 999,
            generation: None,
            target: Target {
                gateway: "models.example.org".into(),
                provider: "openai".into(),
                environment: "demo".into(),
                issuer: "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo".into(),
            },
        };
        let trust = json!({"issuer":"https://issuer.example.org","tenant_id":"org-A","subject":"project/1",
            "kid":"one","alg":"ES256","public_key":B64.encode(platform.verifying_key().to_encoded_point(false)),
            "owner":c.owner,"device":c.device,"resource":c.target.resource(SITE)});
        let sign = |msg: &str| {
            let s: Signature = client.sign(msg.as_bytes());
            STANDARD.encode(s.to_der())
        };
        let mut p = Proof {
            claim: c.clone(),
            public_key: public.clone(),
            signature: sign(&message(SITE, &c, &jwt)),
            assertion: &jwt,
        };
        let result = p.verify(SITE, &trust.to_string(), 1000).unwrap();
        assert_eq!(result.expires, 1290);
        assert!(id(&result.replay) && id(&result.binding));
        assert_ne!(result.binding, binding(SITE, &c, &format!("{} ", trust)));
        assert!(p.verify(SITE, &trust.to_string(), 1030).is_none());
        for k in [
            "issuer",
            "tenant_id",
            "subject",
            "kid",
            "alg",
            "public_key",
            "owner",
            "device",
            "resource",
            "extra",
        ] {
            let mut other = trust.clone();
            other[k] = json!("other");
            assert!(p.verify(SITE, &other.to_string(), 1000).is_none());
        }
        assert!(
            !Request {
                claim: c.clone(),
                public_key: public.clone(),
                signature: p.signature.clone()
            }
            .valid(SITE, 1000)
        );
        p.signature = sign(&c.message(SITE));
        assert!(p.verify(SITE, &trust.to_string(), 1000).is_none());
        let same = token(&client, HEAD, &claims().to_string());
        let mut single = trust.clone();
        single["public_key"] = json!(B64.encode(client.verifying_key().to_encoded_point(false)));
        p.assertion = &same;
        p.signature = sign(&message(SITE, &c, &same));
        assert!(p.verify(SITE, &single.to_string(), 1000).is_none());
    }

    #[test]
    fn compact_tokens_fail_closed_on_ambiguity_time_and_destination() {
        let key = SigningKey::from_slice(&[7; 32]).unwrap();
        let body = claims().to_string();
        let jwt = token(&key, HEAD, &body);
        assert!(addressed_to(SITE, &jwt, 990));
        assert!(addressed_to(SITE, &jwt, 1289));
        assert!(!addressed_to(SITE, &jwt, 989));
        assert!(!addressed_to(SITE, &jwt, 1290));
        assert!(!addressed_to("https://other.example.org", &jwt, 1000));
        for changed in [
            format!("{jwt}="),
            format!("{jwt}.extra"),
            format!(" {jwt}"),
            token(&key, &HEAD.replace("{", r#"{"alg":"ES256","#), &body),
            token(&key, &HEAD.replace("ES256", "none"), &body),
            token(&key, HEAD, &body.replace("{", r#"{"sub":"another","#)),
            token(&key, HEAD, &body.replace("{", r#"{"nbf":null,"#)),
            token(&key, HEAD, &body.replace("1290", "1291")),
            token(&key, HEAD, &body.replace("1290", "1e18")),
            token(&key, HEAD, &body.replace("org-A", "*")),
            token(&key, HEAD, &body.replace("project/1", "project/*")),
            token(&key, HEAD, &body.replace("project/1", &"a".repeat(513))),
            token(&key, HEAD, &body.replace("project/1", &"a".repeat(4096))),
            token(&key, HEAD, &body.replace("one", "")),
        ] {
            assert!(!addressed_to(SITE, &changed, 1000));
        }
    }
}
