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

// The verified host, public Mac pairing code and service mode share one
// local Keychain item. Never store passwords, grant state or signing keys.
const PAIRING: &str = "dev.devkey.bridge.v2";
pub fn saved() -> Result<Option<Vec<u8>>> {
    match security_framework::passwords::get_generic_password(PAIRING, "mac") {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.code() == -25300 => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub fn save(bytes: Option<&[u8]>) -> Result<()> {
    if let Some(data) = bytes {
        security_framework::passwords::set_generic_password(PAIRING, "mac", data)?;
    } else {
        security_framework::passwords::delete_generic_password(PAIRING, "mac")?;
    }
    Ok(())
}

// The per-deployment account key can never sign a Mac decision.
fn account_key(origin: &str, create: bool) -> Result<(SecKey, String)> {
    let key = scoped_key(&format!("dev.devkey.account.v1.{origin}"), true, create)?;
    let point = key
        .public_key()
        .and_then(|k| k.external_representation())
        .context("missing public key")?;
    Ok((key, B64.encode(point.bytes())))
}

pub fn enrollment_id(origin: &str) -> Result<String> {
    let (_, public_key) = account_key(origin, true)?;
    devkey_cloud::enrollment_id(origin, &public_key).context("invalid account key")
}

pub fn registration_check(
    origin: &str,
    timestamp: u64,
    readiness_nonce: String,
) -> Result<devkey_cloud::readiness::Query> {
    let (key, public_key) = account_key(origin, true)?;
    let mut proof = devkey_cloud::readiness::Query {
        public_key,
        timestamp,
        readiness_nonce,
        signature: String::new(),
    };
    let der = key
        .create_signature(
            Algorithm::ECDSASignatureMessageX962SHA256,
            proof.message(origin).as_bytes(),
        )
        .map_err(|_| anyhow!("registration check cancelled"))?;
    proof.signature = B64.encode(der);
    Ok(proof)
}

pub fn login(
    origin: &str,
    timestamp: u64,
    session_hash: String,
    enroll: bool,
) -> Result<devkey_cloud::Login> {
    let (key, public_key) = account_key(origin, enroll)?;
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

// Validate the site key and sign only the reviewed grant domain.
pub fn account_grant_decision(origin: &str, d: &mut devkey_cloud::grants::Decision) -> Result<()> {
    let (key, public) = account_key(origin, false)?;
    anyhow::ensure!(
        devkey_cloud::enrollment_id(origin, &public).as_ref() == Some(&d.claim.owner)
            && d.claim.valid(origin, super::now())
            && devkey_cloud::sessions::valid_id(&d.session_id),
        "invalid account grant review"
    );
    let der = key
        .create_signature(
            Algorithm::ECDSASignatureMessageX962SHA256,
            d.message(origin).as_bytes(),
        )
        .map_err(|_| anyhow!("catalog signature cancelled"))?;
    d.signature = B64.encode(der);
    anyhow::ensure!(
        d.valid(origin, &public, &d.session_id, super::now()),
        "invalid catalog signature"
    );
    Ok(())
}

// A distinct domain for endorsing a different account's read. Never
// reinterpret this as the member's authorization or a paid decision.
pub fn account_cosign(
    origin: &str,
    vote: &mut devkey_cloud::grants::team::cosign::Vote,
) -> Result<()> {
    let (key, public) = account_key(origin, false)?;
    let reviewer = devkey_cloud::enrollment_id(origin, &public).context("invalid reviewer")?;
    anyhow::ensure!(
        vote.offer
            .valid(origin, &reviewer, &vote.offer.session_id, super::now()),
        "invalid endorsement"
    );
    let der = key
        .create_signature(
            Algorithm::ECDSASignatureMessageX962SHA256,
            vote.message(origin).as_bytes(),
        )
        .map_err(|_| anyhow!("endorsement cancelled"))?;
    vote.signature = B64.encode(der);
    anyhow::ensure!(
        vote.valid(origin, &public, &vote.offer.session_id, super::now()),
        "invalid endorsement signature"
    );
    Ok(())
}

pub fn account_finance(origin: &str, vote: &mut devkey_cloud::grants::finance::Vote) -> Result<()> {
    let (key, public) = account_key(origin, false)?;
    let reviewer = devkey_cloud::enrollment_id(origin, &public).context("invalid reviewer")?;
    anyhow::ensure!(
        vote.offer
            .valid(origin, &reviewer, &vote.offer.session_id, super::now()),
        "invalid finance decision"
    );
    let der = key
        .create_signature(
            Algorithm::ECDSASignatureMessageX962SHA256,
            vote.message(origin).as_bytes(),
        )
        .map_err(|_| anyhow!("finance decision cancelled"))?;
    vote.signature = B64.encode(der);
    anyhow::ensure!(
        vote.valid(origin, &public, &vote.offer.session_id, super::now()),
        "invalid finance decision signature"
    );
    Ok(())
}

// A release reviewer must be enrolled separately from the Mac and login keys.
const RELEASE: &str = "dev.devkey.accounts-review.v1";

pub fn release_public(create: bool) -> Result<String> {
    let raw = scoped_key(RELEASE, true, create)?
        .public_key()
        .and_then(|k| k.external_representation())
        .context("Deployment key unavailable")?;
    devkey_protocol::deployment::public_key(raw.bytes())
}

pub fn release_sign(message: &[u8]) -> Result<Vec<u8>> {
    scoped_key(RELEASE, true, false)?
        .create_signature(Algorithm::ECDSASignatureMessageX962SHA256, message)
        .map_err(|_| anyhow!("Deployment signing cancelled or denied"))
}

// Sign a bounded invitation change with this site's biometric account
// key. Never expose the account signer to the Mac approval bridge.
pub fn account_invitation(
    origin: &str,
    c: &mut devkey_cloud::grants::invitations::Command,
) -> Result<()> {
    let (key, public) = account_key(origin, false)?;
    anyhow::ensure!(c.ready(origin, &public, super::now()), "invalid invitation");
    let der = key
        .create_signature(
            Algorithm::ECDSASignatureMessageX962SHA256,
            c.message(origin).as_bytes(),
        )
        .map_err(|_| anyhow!("invitation signature cancelled"))?;
    c.signature = B64.encode(der);
    anyhow::ensure!(
        c.valid(origin, &public, &c.session_id, &c.resource, super::now()),
        "invalid signature"
    );
    Ok(())
}

// The signature domain separates registration retirement from paid access.
pub fn account_client_revocation(
    origin: &str,
    scope: devkey_cloud::grants::clients::Scope,
    c: &mut devkey_cloud::grants::clients::Revocation,
) -> Result<()> {
    let (key, public) = account_key(origin, false)?;
    anyhow::ensure!(
        c.ready(origin, &public, super::now()),
        "invalid client revocation"
    );
    let der = key
        .create_signature(
            Algorithm::ECDSASignatureMessageX962SHA256,
            c.message(origin, scope).as_bytes(),
        )
        .map_err(|_| anyhow!("client revocation signature cancelled"))?;
    c.signature = B64.encode(der);
    anyhow::ensure!(
        c.valid(origin, &public, super::now(), scope),
        "invalid signature"
    );
    Ok(())
}

// Only an explicit, confirmed user gesture may export a code. Restrict
// the iOS pasteboard item to this device and limit its lifetime.
pub fn copy_invitation(code: &str, seconds: u64) -> Result<()> {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSArray, NSDate, NSDictionary, NSNumber, NSString};
    use objc2_ui_kit::{
        UIPasteboard, UIPasteboardOptionExpirationDate, UIPasteboardOptionLocalOnly,
    };
    anyhow::ensure!((1..=60).contains(&seconds), "expired code");
    let format = NSString::from_str("public.utf8-plain-text");
    let value = NSString::from_str(code);
    let item = NSDictionary::<NSString, AnyObject>::from_slices(&[&*format], &[value.as_ref()]);
    let items = NSArray::from_retained_slice(&[item]);
    let local = NSNumber::numberWithBool(true);
    let expires = NSDate::dateWithTimeIntervalSinceNow(seconds as f64);
    // SAFETY: Both platform constants are NSString keys. The documented
    // option values are NSNumber and NSDate, and the plain text is NSString.
    unsafe {
        let options = NSDictionary::<NSString, AnyObject>::from_slices(
            &[
                UIPasteboardOptionLocalOnly,
                UIPasteboardOptionExpirationDate,
            ],
            &[local.as_ref(), expires.as_ref()],
        );
        UIPasteboard::generalPasteboard().setItems_options(&items, &options);
    }
    Ok(())
}
