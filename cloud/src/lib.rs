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
pub mod grants;
#[cfg(any(test, target_arch = "wasm32"))]
mod inbox;
pub mod readiness;
pub mod sessions;
#[cfg(not(target_arch = "wasm32"))]
pub mod site_link;
pub const SESSION_SECONDS: u64 = 900;

fn verified_id(
    origin: &str,
    public_key: &str,
    signature: &str,
    timestamp: u64,
    now: u64,
    text: &str,
) -> Option<String> {
    if now.abs_diff(timestamp) > 90 {
        return None;
    }
    let (key, id) = identity(origin, public_key)?;
    let sig = Signature::from_der(&STANDARD.decode(signature).ok()?).ok()?;
    key.verify(text.as_bytes(), &sig).ok()?;
    Some(id)
}

/// Public identifier for out-of-band enrollment. No login or proof of
/// possession follows from knowing an identifier.
pub fn enrollment_id(origin: &str, public_key: &str) -> Option<String> {
    identity(origin, public_key).map(|(_, id)| id)
}

fn identity(origin: &str, public_key: &str) -> Option<(VerifyingKey, String)> {
    if !origin.starts_with("https://") || origin.contains(char::is_whitespace) {
        return None;
    }
    let point = STANDARD.decode(public_key).ok()?;
    if point.len() != 65 || point[0] != 4 {
        return None;
    }
    let key = VerifyingKey::from_sec1_bytes(&point).ok()?;
    let mut h = Sha256::new();
    h.update(b"devkey.account.v1\0");
    h.update(origin);
    h.update([0]);
    h.update(point);
    Some((key, URL_SAFE_NO_PAD.encode(h.finalize())))
}
impl Registration {
    pub fn account_id(&self, origin: &str, now: u64) -> Option<String> {
        verified_id(
            origin,
            &self.public_key,
            &self.signature,
            self.timestamp,
            now,
            &message(origin, &self.public_key, self.timestamp),
        )
    }
}

/// The phone commits to an unpredictable per-login secret. A copy of the
/// signed proof does not give the holder the secret needed to use the session.
pub fn session_hash(origin: &str, secret: &str) -> Option<String> {
    let bytes = URL_SAFE_NO_PAD.decode(secret).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    let mut h = Sha256::new();
    h.update(b"devkey.session.secret.v1\0");
    h.update(origin);
    h.update([0]);
    h.update(bytes);
    Some(URL_SAFE_NO_PAD.encode(h.finalize()))
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Login {
    pub public_key: String,
    pub timestamp: u64,
    pub enroll: bool,
    pub session_hash: String,
    pub signature: String,
}
impl Login {
    pub fn message(&self, origin: &str) -> String {
        let intent = if self.enroll { "enroll" } else { "login" };
        format!(
            "devkey.session.v1\n{origin}\n{intent}\n{}\n{}\n{}",
            self.public_key, self.session_hash, self.timestamp
        )
    }
    pub fn account_id(&self, origin: &str, now: u64) -> Option<String> {
        if URL_SAFE_NO_PAD.decode(&self.session_hash).ok()?.len() != 32 {
            return None;
        }
        verified_id(
            origin,
            &self.public_key,
            &self.signature,
            self.timestamp,
            now,
            &self.message(origin),
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionInfo {
    pub account_id: String,
    pub expires: u64,
    pub active_sessions: u64,
}

#[cfg(target_arch = "wasm32")]
mod api;
#[cfg(any(test, target_arch = "wasm32"))]
mod limit;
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

    #[test]
    fn offline_enrollment_id_is_site_scoped_and_confers_no_authority() {
        let origin = "https://alpha.example";
        let mut a = request(1);
        let id = enrollment_id(origin, &a.public_key).unwrap();
        assert_eq!(id.len(), 43);
        assert_eq!(a.account_id(origin, 200).as_ref(), Some(&id));
        assert_ne!(
            enrollment_id("https://beta.example", &a.public_key).unwrap(),
            id
        );
        assert_ne!(enrollment_id(origin, &request(2).public_key).unwrap(), id);
        assert!(enrollment_id("http://alpha.example", &a.public_key).is_none());
        assert!(enrollment_id(origin, &STANDARD.encode([4; 65])).is_none());
        a.signature = id;
        assert!(a.account_id(origin, 200).is_none());
    }

    #[test]
    fn session_proof_cannot_be_retargeted_or_used_as_a_bearer_secret() {
        let origin = "https://alpha.example";
        let reg = request(7);
        let key = SigningKey::from_slice(&[7; 32]).unwrap();
        let secret = URL_SAFE_NO_PAD.encode([3; 32]);
        let hash = session_hash(origin, &secret).unwrap();
        assert_ne!(hash, session_hash(origin, &hash).unwrap());
        assert_ne!(hash, session_hash("https://beta.example", &secret).unwrap());
        let mut login = Login {
            public_key: reg.public_key.clone(),
            timestamp: 200,
            enroll: true,
            session_hash: hash,
            signature: reg.signature.clone(),
        };
        assert!(login.account_id(origin, 200).is_none());
        let signature: Signature = key.sign(login.message(origin).as_bytes());
        login.signature = STANDARD.encode(signature.to_der());
        assert_eq!(login.account_id(origin, 200), reg.account_id(origin, 200));
        assert!(login.account_id(origin, 291).is_none());
        assert!(login.account_id(origin, 109).is_none());
        assert!(login.account_id("https://beta.example", 200).is_none());
        login.enroll = false;
        assert!(login.account_id(origin, 200).is_none());
        login.enroll = true;
        login.session_hash = session_hash(origin, &URL_SAFE_NO_PAD.encode([4; 32])).unwrap();
        assert!(login.account_id(origin, 200).is_none());
    }
    #[test]
    fn only_canonical_256_bit_tokens_are_accepted() {
        for bad in [
            String::new(),
            URL_SAFE_NO_PAD.encode([1; 31]),
            URL_SAFE_NO_PAD.encode([2; 33]),
            STANDARD.encode([0; 32]),
            "a".repeat(43),
        ] {
            assert!(session_hash("https://test.example", &bad).is_none());
        }
    }
}
