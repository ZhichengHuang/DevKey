//! Mint ephemeral proofs for the local Wrangler integration test.
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use devkey_cloud::{Login, Registration, message, session_hash};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use rand_core::RngCore;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let mode = std::env::args().nth(1);
    if mode.as_deref() == Some("--restore-pair") {
        // A restore can take longer than a proof's lifetime. Keep both keys in
        // this process, then sign new proofs for the same two local accounts.
        let a = SigningKey::random(&mut rand_core::OsRng);
        let b = SigningKey::random(&mut rand_core::OsRng);
        emit(&a, true);
        emit(&b, true);
        let mut command = String::new();
        std::io::stdin().read_line(&mut command).unwrap();
        if command == "refresh\n" {
            emit(&a, false);
            emit(&b, false);
        }
        return;
    }
    emit(
        &SigningKey::random(&mut rand_core::OsRng),
        mode.as_deref() == Some("--sessions"),
    );
}

fn emit(key: &SigningKey, sessions: bool) {
    let origin = "https://127.0.0.1:8989";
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
    if sessions {
        // Local test harness only. No long-term secret is written to disk.
        let session = |enroll| {
            let mut bytes = [0; 32];
            rand_core::OsRng.fill_bytes(&mut bytes);
            let secret = URL_SAFE_NO_PAD.encode(bytes);
            let mut login = Login {
                public_key: proof.public_key.clone(),
                timestamp,
                enroll,
                session_hash: session_hash(origin, &secret).unwrap(),
                signature: String::new(),
            };
            let sig: Signature = key.sign(login.message(origin).as_bytes());
            login.signature = STANDARD.encode(sig.to_der());
            serde_json::json!({"login":login,"secret":secret})
        };
        println!(
            "{}",
            serde_json::json!({"account_id":proof.account_id(origin,timestamp).unwrap(),"registration":proof,"sessions":[session(true),session(false),session(false),session(false),session(false),session(false),session(false),session(false)]})
        );
    } else {
        println!("{}", serde_json::to_string(&proof).unwrap());
    }
}
