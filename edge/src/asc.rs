//! A single read-only App Store Connect resource. Nothing supplied by the
//! request selects an Apple account, host, key, path, field or bundle ID.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_gateway::{Error, Pool, Request, RequestGateway};
use serde::Deserialize;
use serde_json::json;

pub struct App {
    audience: String,
    path: String,
    environment: String,
    id: String,
    bundle: String,
    policy: RequestGateway,
}

impl App {
    pub fn new(
        host: &str,
        environment: &str,
        id: &str,
        bundle: &str,
        issuer: &str,
    ) -> Option<Self> {
        if !super::valid_host(host)
            || !host
                .rsplit('.')
                .next()?
                .bytes()
                .all(|b| b.is_ascii_lowercase())
            || !(1..=19).contains(&id.len())
            || id.starts_with('0')
            || !id.bytes().all(|b| b.is_ascii_digit())
            || bundle.len() > 255
            || !bundle.contains('.')
            || !bundle
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        {
            return None;
        }
        let path = format!("/v1/apps/{id}");
        let audience = format!("https://{host}/asc{path}");
        let policy = json!({
            "issuers":[{"key":issuer,"audience":audience,"gidPrefix":"asc-","maxSeconds":60,
                "providers":["asc"],"environments":[environment],"origin":"prod"}],
            "routes":[{"provider":"asc","allow":[{"path":path,"methods":["GET"]}],
                       "deny":[{"path":"/v1/users"},{"path":"/v1/userInvitations"}]}]
        });
        Some(Self {
            policy: RequestGateway::from_policy(&serde_json::to_vec(&policy).ok()?).ok()?,
            path,
            audience,
            id: id.into(),
            bundle: bundle.into(),
            environment: environment.into(),
        })
    }
    pub fn audience(&self) -> &str {
        &self.audience
    }
    pub fn endpoint(&self) -> String {
        format!(
            "https://api.appstoreconnect.apple.com{}?fields%5Bapps%5D=bundleId",
            self.path
        )
    }

    /// Extra shape checks on an already signature-verified payload. A local
    /// client cannot check the server's revocation feed.
    pub fn expiry(&self, payload: &[u8], at: u64) -> Option<u64> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Claims {
            v: u8,
            gid: String,
            env: String,
            p: [String; 1],
            aud: String,
            iat: u64,
            exp: u64,
            #[serde(rename = "kid")]
            _kid: Option<String>,
        }
        if payload.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return None;
        }
        let c: Claims = serde_json::from_slice(payload).ok()?;
        (c.v == 1
            && c.p == ["asc"]
            && c.aud == self.audience
            && c.env == self.environment
            && c.gid.starts_with("asc-")
            && (5..=128).contains(&c.gid.len())
            && c.gid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && c.iat <= at
            && at < c.exp
            && c.exp - c.iat <= 60)
            .then_some(c.exp)
    }

    pub fn check(&self, token: &str, snapshot: &[u8], now_ms: u64) -> Result<(), Error> {
        let req = Request {
            environment: &self.environment,
            provider: "asc",
            method: "GET",
            path: &self.path,
        };
        let pool = self.policy.authorize(token, req, Some(snapshot), now_ms)?;
        let body = token.split('.').nth(1).ok_or(Error::Denied)?;
        if pool != Pool::Prod
            || self
                .expiry(&B64.decode(body).map_err(|_| Error::Denied)?, now_ms / 1000)
                .is_none()
        {
            return Err(Error::Denied);
        }
        Ok(())
    }

    // Project only the two operator-configured identifiers. Never copy an
    // Apple response, relationship, diagnostic or URL into the result.
    pub fn report(&self) -> serde_json::Value {
        json!({"data":{"type":"apps","id":self.id,"attributes":{"bundleId":self.bundle}}})
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn matches(&self, bytes: &[u8]) -> bool {
        #[derive(Deserialize)]
        struct Resource {
            data: Data,
        }
        #[derive(Deserialize)]
        struct Data {
            r#type: String,
            id: String,
            attributes: Attributes,
        }
        #[derive(Deserialize)]
        struct Attributes {
            #[serde(rename = "bundleId")]
            bundle: String,
        }
        // Struct deserializers can accept arrays, so also require object
        // shapes at every level and a successful JSON:API document.
        let Ok(root) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return false;
        };
        if !root["data"]["attributes"].is_object() || root.get("errors").is_some() {
            return false;
        }
        serde_json::from_slice::<Resource>(bytes).is_ok_and(|r| {
            r.data.r#type == "apps"
                && r.data.id == self.id
                && r.data.attributes.bundle == self.bundle
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn exact_app_requires_one_audience_one_provider_and_current_snapshot() {
        let key = SigningKey::from_bytes(&[13; 32]);
        let issuer = B64.encode(key.verifying_key().to_bytes());
        let app = App::new(
            "asc.example.org",
            "demo",
            "123",
            "org.example.DevKey",
            &issuer,
        )
        .unwrap();
        let claims = json!({"v":1,"gid":"asc-fixture","aud":app.audience(),"p":["asc"],"env":"demo","iat":1,"exp":61});
        let token = |body: serde_json::Value| {
            let input = format!("sk1.{}", B64.encode(body.to_string()));
            format!(
                "{input}.{}",
                B64.encode(key.sign(input.as_bytes()).to_bytes())
            )
        };
        let current = br#"{"at":1000,"revoked":[]}"#;
        let valid = token(claims.clone());
        assert!(app.check(&valid, current, 5000).is_ok());
        assert!(app.check(&valid, current, 61000).is_err());
        assert!(
            app.check(&valid, br#"{"at":1000,"revoked":["asc-fixture"]}"#, 5000)
                .is_err()
        );
        for (field, v) in [
            ("aud", json!([app.audience()])),
            ("aud", json!("https://asc.example.org/asc/v1/apps/1234")),
            ("p", json!(["asc", "openai"])),
            ("exp", json!(62)),
            ("gid", json!("cg-other")),
            ("env", json!("prod")),
        ] {
            let mut bad = claims.clone();
            bad[field] = v;
            assert!(app.check(&token(bad), current, 5000).is_err());
        }
        for (host, id, bundle) in [
            ("a.com", "0", "a.b"),
            ("a.com", "01", "a.b"),
            ("a.com", "12/3", "a.b"),
            ("a.com", "1", "a.*"),
            ("a.com", "1", "a..b"),
            ("a.b@c.com", "1", "a.b"),
            ("127.0.0.1", "1", "a.b"),
        ] {
            assert!(App::new(host, "demo", id, bundle, &issuer).is_none());
        }
    }
}
