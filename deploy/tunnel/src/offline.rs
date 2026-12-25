//! Validate a single operator-selected bridge. No subprocess or network I/O.
use super::{PrivateFile, UNSAFE, USAGE, trusted, user};
use base64::{Engine, engine::general_purpose::STANDARD};
use devkey_site::site::{Bridge, verify_bridge};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::os::unix::fs::MetadataExt;
use std::process::ExitCode;
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Issue {
    User,
    Plan,
    Home,
    CredentialDirectory,
    CredentialFile,
    CredentialFormat,
    TunnelId,
    Endpoint,
    AccountTag,
    TunnelSecret,
}

type Check<T> = Result<T, (Issue, &'static str)>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials<'a> {
    #[serde(rename = "TunnelID")]
    id: &'a str,
    #[serde(rename = "TunnelSecret")]
    secret: &'a str,
    #[serde(rename = "AccountTag")]
    account: &'a str,
    #[serde(rename = "TunnelName")]
    _name: Option<&'a str>,
    // Current cloudflared serializes this field even on the default network.
    #[serde(rename = "Endpoint", default)]
    endpoint: &'a str,
}

fn validate(data: &[u8], uuid: &str) -> Check<()> {
    let c: Credentials<'_> = serde_json::from_slice(data).map_err(|_| {
        (
            Issue::CredentialFormat,
            "Expected the original locally managed tunnel JSON file.",
        )
    })?;
    if !c.id.eq_ignore_ascii_case(uuid) {
        return Err((
            Issue::TunnelId,
            "The credential does not match the planned tunnel UUID.",
        ));
    }
    if !c.endpoint.is_empty() {
        return Err((
            Issue::Endpoint,
            "Only default Cloudflare endpoints are supported. Do not edit the credential.",
        ));
    }
    if c.account.len() != 32 || !c.account.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err((
            Issue::AccountTag,
            "Expected a 32-digit hexadecimal Cloudflare account ID.",
        ));
    }
    // Verify the same minimum as cloudflared tunnel create. Decode directly
    // into a bounded, wiped buffer. Never include decoding errors in output.
    let mut decoded = Zeroizing::new(vec![0; c.secret.len()]);
    if !matches!(STANDARD.decode_slice(c.secret, &mut decoded), Ok(n) if n >= 32) {
        return Err((
            Issue::TunnelSecret,
            "Invalid tunnel secret format. Check the original cloudflared credential file.",
        ));
    }
    Ok(())
}

pub(super) fn inspect(args: &[OsString]) -> Check<Bridge> {
    let uid = user().map_err(|e| (Issue::User, e))?;
    let plan = args.get(1).ok_or((Issue::Plan, USAGE))?;
    if trusted(Path::new(plan), uid)
        .map_err(|e| (Issue::Plan, e))?
        .uid()
        != uid
    {
        return Err((Issue::Plan, UNSAFE));
    }
    let bridge = verify_bridge(args).map_err(|e| (Issue::Plan, e))?;
    let home = PathBuf::from(env::var_os("HOME").ok_or((Issue::Home, UNSAFE))?);
    let expected = home.join(".devkey-bridge").join(if bridge.system {
        "system.sock"
    } else {
        "preview.sock"
    });
    if bridge.socket.as_ref() != Some(&expected) {
        return Err((
            Issue::Home,
            "Rebuild a dedicated plan with --private-home set to your login home. TCP plans are not supported by this connector.",
        ));
    }
    let dir_error = (
        Issue::CredentialDirectory,
        "Use a private credential directory owned by the login user with mode 0700.",
    );
    let dir = trusted(bridge.credentials.parent().ok_or(dir_error)?, uid).map_err(|_| dir_error)?;
    if !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o7777 != 0o700 {
        return Err(dir_error);
    }
    let data = PrivateFile::Credential.read(&bridge.credentials, uid, 16384)
        .map_err(|_| (Issue::CredentialFile, "Expected a private, unlinked tunnel credential with mode 0400 or 0600, up to 16 KiB."))?;
    validate(&data, &bridge.uuid)?;
    Ok(bridge)
}

pub(super) fn report(args: &[OsString]) -> ExitCode {
    let (status, mode, issue, exit) = match inspect(args) {
        Ok(b) => (
            "passed",
            Some(if b.system { "system" } else { "preview" }),
            None,
            ExitCode::SUCCESS,
        ),
        Err((issue, _)) => ("failed", None, Some(issue), ExitCode::FAILURE),
    };
    println!(
        "{}",
        json!({"schema":1,"status":status,"mode":mode,"issue":issue,
        "networkChecked":false,"bridgeChecked":false,"tunnelStarted":false})
    );
    exit
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2";

    fn credential() -> serde_json::Value {
        json!({"AccountTag": "1234567890abcdef1234567890abcdef",
            "TunnelSecret": STANDARD.encode([0xfb;32]), "TunnelID":ID, "Endpoint":""})
    }

    #[test]
    fn accepts_cloudflared_default_and_legacy_shapes() {
        for length in [32, 33, 64] {
            let mut value = credential();
            value["TunnelSecret"] = json!(STANDARD.encode(vec![0xff; length]));
            assert!(validate(value.to_string().as_bytes(), ID).is_ok());
            value.as_object_mut().unwrap().remove("Endpoint");
            assert!(validate(value.to_string().as_bytes(), ID).is_ok());
            value["TunnelName"] = json!("legacy");
            value["TunnelID"] = json!(ID.to_ascii_uppercase());
            assert!(validate(value.to_string().as_bytes(), ID).is_ok());
        }
    }

    #[test]
    fn rejects_duplicate_or_unknown_fields_and_invalid_credentials_without_echoing() {
        for (field, input, issue) in [
            (
                "TunnelSecret",
                json!(STANDARD.encode([1; 31])),
                Issue::TunnelSecret,
            ),
            ("TunnelSecret", json!("PRIVATE_CANARY"), Issue::TunnelSecret),
            ("TunnelID", json!("PRIVATE_CANARY"), Issue::TunnelId),
            ("AccountTag", json!("z".repeat(32)), Issue::AccountTag),
            ("AccountTag", json!("PRIVATE_CANARY"), Issue::AccountTag),
            ("Endpoint", json!("https://PRIVATE_CANARY"), Issue::Endpoint),
            ("Endpoint", json!(null), Issue::CredentialFormat),
            ("token", json!("PRIVATE_CANARY"), Issue::CredentialFormat),
        ] {
            let mut value = credential();
            value[field] = input;
            let failure = validate(value.to_string().as_bytes(), ID).unwrap_err();
            assert_eq!(failure.0, issue);
            assert!(!failure.1.contains("PRIVATE_CANARY"));
        }
        let duplicate = credential()
            .to_string()
            .replacen('{', r#"{"Endpoint":"","#, 1);
        assert_eq!(
            validate(duplicate.as_bytes(), ID).unwrap_err().0,
            Issue::CredentialFormat
        );
    }
}
