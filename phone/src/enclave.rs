use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use core_foundation::{
    base::TCFType, boolean::CFBoolean, dictionary::CFDictionary, number::CFNumber, string::CFString,
};
use security_framework::{
    access_control::{ProtectionMode, SecAccessControl},
    item::{ItemSearchOptions, KeyClass, Reference, SearchResult},
    key::{Algorithm, SecKey},
};
use security_framework_sys::{
    access_control::{kSecAccessControlBiometryCurrentSet, kSecAccessControlPrivateKeyUsage},
    item::*,
};

fn key(decision: bool, create: bool) -> Result<SecKey> {
    let label = if decision {
        "dev.devkey.approver.v1"
    } else {
        "dev.devkey.reader.v1"
    };
    scoped_key(label, decision, create)
}
fn scoped_key(label: &str, decision: bool, create: bool) -> Result<SecKey> {
    match ItemSearchOptions::new()
        .key_class(KeyClass::private())
        .label(label)
        .load_refs(true)
        .search()
    {
        Ok(mut found) => match found.pop() {
            Some(SearchResult::Ref(Reference::Key(k))) => return Ok(k),
            _ => bail!("Unexpected Keychain entry"),
        },
        Err(e) if e.code() == -25300 && create => (),
        Err(e) => return Err(e.into()),
    }
    let flags = kSecAccessControlPrivateKeyUsage
        | if decision {
            kSecAccessControlBiometryCurrentSet
        } else {
            0
        };
    let acl = SecAccessControl::create_with_protection(
        Some(ProtectionMode::AccessibleWhenPasscodeSetThisDeviceOnly),
        flags,
    )?;
    // Security.framework constants are retained by the CF wrapper and dictionary.
    let attrs = unsafe {
        let string = |s| CFString::wrap_under_get_rule(s);
        let private = CFDictionary::from_CFType_pairs(&[
            (
                string(kSecAttrIsPermanent),
                CFBoolean::true_value().as_CFType(),
            ),
            (string(kSecAttrAccessControl), acl.as_CFType()),
            (string(kSecAttrLabel), CFString::new(label).as_CFType()),
        ]);
        CFDictionary::from_CFType_pairs(&[
            (
                string(kSecAttrKeyType),
                string(kSecAttrKeyTypeECSECPrimeRandom).as_CFType(),
            ),
            (
                string(kSecAttrKeySizeInBits),
                CFNumber::from(256i32).as_CFType(),
            ),
            (
                string(kSecAttrTokenID),
                string(kSecAttrTokenIDSecureEnclave).as_CFType(),
            ),
            (string(kSecPrivateKeyAttrs), private.as_CFType()),
        ])
    };
    // GenerateKeyOptions omits kSecPrivateKeyAttrs on iOS in security-framework 3.7.
    #[allow(deprecated)]
    SecKey::generate(attrs.to_untyped()).map_err(|_| anyhow!("Secure Enclave unavailable"))
}
pub fn pair() -> Result<String> {
    let public = |decision| -> Result<String> {
        let raw = key(decision, true)?
            .public_key()
            .and_then(|k| k.external_representation())
            .context("Public key unavailable")?;
        Ok(B64.encode(raw.bytes()))
    };
    Ok(format!("{}.{}", public(false)?, public(true)?))
}
pub fn sign(decision: bool, input: &[u8]) -> Result<Vec<u8>> {
    key(decision, false)?
        .create_signature(Algorithm::ECDSASignatureMessageX962SHA256, input)
        .map_err(|_| anyhow!("Signing cancelled or denied"))
}

// Only store the verified HTTPS host and public Mac pin. No Mac password or
// signing key is present in this record.
const PAIRING: &str = "dev.devkey.bridge.v2";
pub fn saved() -> Option<(String, String)> {
    let data = security_framework::passwords::get_generic_password(PAIRING, "mac").ok()?;
    serde_json::from_slice(&data).ok()
}
pub fn remember(host: &str, code: &str) -> Result<()> {
    let data = serde_json::to_vec(&(host, code))?;
    security_framework::passwords::set_generic_password(PAIRING, "mac", &data)?;
    Ok(())
}
pub fn forget() -> Result<()> {
    match security_framework::passwords::delete_generic_password(PAIRING, "mac") {
        Err(e) if e.code() != -25300 => Err(e.into()),
        _ => Ok(()),
    }
}

// The per-deployment account key can never sign a Mac decision.
pub fn login(
    origin: &str,
    timestamp: u64,
    session_hash: String,
    enroll: bool,
) -> Result<devkey_cloud::Login> {
    let key = scoped_key(&format!("dev.devkey.account.v1.{origin}"), true, enroll)?;
    let point = key
        .public_key()
        .and_then(|k| k.external_representation())
        .context("missing public key")?;
    let public_key = B64.encode(point.bytes());
    let mut proof = devkey_cloud::Login {
        public_key,
        timestamp,
        session_hash,
        enroll,
        signature: String::new(),
    };
    let message = proof.message(origin);
    let der = key
        .create_signature(
            Algorithm::ECDSASignatureMessageX962SHA256,
            message.as_bytes(),
        )
        .map_err(|_| anyhow!("account signature cancelled"))?;
    proof.signature = B64.encode(der);
    Ok(proof)
}
