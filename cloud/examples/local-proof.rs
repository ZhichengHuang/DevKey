//! Mint a single ephemeral proof for the local Wrangler integration test.
use base64::{Engine, engine::general_purpose::STANDARD};
use devkey_cloud::{Registration, message};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let origin = "https://127.0.0.1:8989";
    let key = SigningKey::random(&mut rand_core::OsRng);
    let public_key = STANDARD.encode(key.verifying_key().to_encoded_point(false).as_bytes());
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sig: Signature = key.sign(message(origin, &public_key, timestamp).as_bytes());
    let proof = Registration {
        public_key,
        timestamp,
        signature: STANDARD.encode(sig.to_der()),
    };
    println!("{}", serde_json::to_string(&proof).unwrap());
}
