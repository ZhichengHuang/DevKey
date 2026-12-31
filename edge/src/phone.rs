//! A signed single read is a distinct authority. It cannot mint or redeem sk1.
use base64::{Engine, engine::general_purpose::STANDARD};
use devkey_protocol::catalog::{self, Proof};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};

pub fn resource(environment: &str, provider: crate::Provider, host: &str) -> Option<String> {
    let target = match provider {
        crate::Provider::Openai => catalog::Provider::Openai,
        crate::Provider::Anthropic => catalog::Provider::Anthropic,
        _ => return None,
    };
    catalog::cloud_resource(environment, target, host)
}
pub fn valid(proof: &Proof, target: &str, key: &str, now: u64) -> bool {
    if !proof.claim.valid_at(now)
        || (catalog::cloud(target).is_none() && catalog::asc(target).is_none())
        || proof.signature.len() > 96
    {
        return false;
    }
    let (Ok(point), Ok(der)) = (STANDARD.decode(key), STANDARD.decode(&proof.signature)) else {
        return false;
    };
    if point.len() != 65 || point[0] != 4 {
        return false;
    }
    let (Ok(public), Ok(signature)) = (
        VerifyingKey::from_sec1_bytes(&point),
        Signature::from_der(&der),
    ) else {
        return false;
    };
    public
        .verify(proof.claim.message(target).as_bytes(), &signature)
        .is_ok()
}
