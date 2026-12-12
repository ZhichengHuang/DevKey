//! Self-hosted, opt-in key-based registration. This service cannot authorize a Mac operation.
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub public_key: String,
    pub timestamp: u64,
    pub signature: String,
}
pub fn message(origin: &str, public_key: &str, timestamp: u64) -> String {
    format!("devkey.register.v1\n{origin}\n{public_key}\n{timestamp}")
}
impl Registration {
    pub fn account_id(&self, origin: &str, now: u64) -> Option<String> {
        if !origin.starts_with("https://")
            || origin.contains(char::is_whitespace)
            || now.abs_diff(self.timestamp) > 90
        {
            return None;
        }
        let point = STANDARD.decode(&self.public_key).ok()?;
        if point.len() != 65 || point[0] != 4 {
            return None;
        }
        let key = VerifyingKey::from_sec1_bytes(&point).ok()?;
        let sig = Signature::from_der(&STANDARD.decode(&self.signature).ok()?).ok()?;
        let text = message(origin, &self.public_key, self.timestamp);
        key.verify(text.as_bytes(), &sig).ok()?;
        let mut h = Sha256::new();
        h.update(b"devkey.account.v1\0");
        h.update(origin);
        h.update([0]);
        h.update(point);
        Some(URL_SAFE_NO_PAD.encode(h.finalize()))
    }
}

#[cfg(target_arch = "wasm32")]
mod api {
    use super::*;
    use worker::*;
    #[event(fetch)]
    async fn main(mut req: Request, env: Env, _ctx: Context) -> Result<Response> {
        let origin = env.var("AUDIENCE")?.to_string();
        if req.url()?.origin().ascii_serialization() != origin {
            return Response::error("Wrong deployment", 403);
        }
        if req.path() != "/v1/register" || req.method() != Method::Post {
            return Response::error("Not found", 404);
        }
        let open = env
            .var("REGISTRATION")
            .is_ok_and(|v| v.to_string() == "open");
        let size = req
            .headers()
            .get("content-length")?
            .and_then(|v| v.parse::<usize>().ok());
        if !matches!(size, Some(1..=2048)) {
            return Response::error("Supply a small, sized request", 413);
        }
        let Ok(reg) = req.json::<Registration>().await else {
            return Response::error("Bad registration", 400);
        };
        let now = Date::now().as_millis() / 1000;
        let Some(id) = reg.account_id(&origin, now) else {
            return Response::error("Signature or time invalid", 403);
        };
        let db = env.d1("DB")?;
        // Enrollment is optional. Existing users can still verify their key
        // when new registrations have been closed. Never reset disabled.
        if open {
            db.prepare("INSERT INTO accounts (id, public_key, created) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING")
                .bind(&[id.as_str().into(),reg.public_key.as_str().into(),(now as f64).into()])?
                .run().await?;
        }
        let active = db
            .prepare("SELECT id FROM accounts WHERE id=?1 AND public_key=?2 AND disabled=0")
            .bind(&[id.as_str().into(), reg.public_key.as_str().into()])?
            .first::<String>(Some("id"))
            .await?;
        if active.as_deref() != Some(&id) {
            return Response::error("Enrollment unavailable", 403);
        }
        Response::from_json(&serde_json::json!({"account_id":id}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::{SigningKey, signature::Signer};
    fn request(n: u8) -> Registration {
        let sk = SigningKey::from_slice(&[n; 32]).unwrap();
        let public_key = STANDARD.encode(sk.verifying_key().to_encoded_point(false).as_bytes());
        let sig: Signature = sk.sign(message("https://alpha.example", &public_key, 200).as_bytes());
        Registration {
            public_key,
            timestamp: 200,
            signature: STANDARD.encode(sig.to_der()),
        }
    }
    #[test]
    fn independent_origins_and_accounts() {
        let a = request(1);
        let b = request(2);
        let origin = "https://alpha.example";
        assert!(a.account_id(origin, 200).is_some());
        assert_ne!(a.account_id(origin, 200), b.account_id(origin, 200));
        assert!(a.account_id("https://beta.example", 200).is_none());
        assert!(a.account_id(origin, 291).is_none());
        let mut bad = request(1);
        bad.public_key = b.public_key;
        assert!(bad.account_id(origin, 200).is_none());
    }
}
