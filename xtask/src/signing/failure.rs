//! Recognize a small set of codesign stderr diagnostics. Never publish the
//! input (which can include paths and identity names) or infer a screen lock.
pub(crate) const LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Diagnostic {
    InteractionBlocked,
    Cancelled,
    AuthenticationFailed,
    IdentityNotFound,
    CertificateTrust,
    TimestampUnavailable,
    BundleMetadata,
    InternalComponent,
    Conflicting,
    Unknown,
}

impl Diagnostic {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InteractionBlocked => {
                "codesign requires user interaction or could not display it. Check the build user's keychain and private key access from the original Mac session."
            }
            Self::Cancelled => "codesign was cancelled. No automatic retry.",
            Self::AuthenticationFailed => {
                "codesign reported authentication failure. Check the signing identity and access conditions in the original build session."
            }
            Self::IdentityNotFound => {
                "codesign cannot locate the identity. Verify the selected keychain, certificate and private key."
            }
            Self::CertificateTrust => {
                "codesign reported certificate trust or validity problems. Check the certificate chain, expiry and clock."
            }
            Self::TimestampUnavailable => {
                "codesign could not reach the timestamp service. Check network and proxy settings."
            }
            Self::BundleMetadata => {
                "codesign rejected resource fork or Finder metadata. Inspect the staged bundle and its source files."
            }
            Self::InternalComponent => {
                "codesign returned errSecInternalComponent. Check certificate trust and private key access. This alone does not establish a locked keychain."
            }
            Self::Conflicting => {
                "codesign reported multiple diagnostic categories. Inspect the original error locally before rebuilding."
            }
            Self::Unknown => {
                "codesign failed. Verify signing settings and the original Mac session."
            }
        }
    }
}

// A signer can itself contain ": ". Match this warning only at the
// beginning of a line and never examine its quoted signer as a diagnostic.
fn line(text: &str) -> Option<Diagnostic> {
    use Diagnostic::*;
    let lower = text.trim().to_ascii_lowercase();
    let chain = "warning: unable to build chain to self-signed root";
    if let Some(rest) = lower.strip_prefix(chain) {
        return (rest.is_empty()
            || rest
                .strip_prefix(" for signer \"")
                .and_then(|v| v.strip_suffix('"'))
                .is_some_and(|name| !name.is_empty() && !name.contains('"')))
        .then_some(CertificateTrust);
    }
    // codesign commonly prefixes a message with a filename or identity.
    // Match only the complete final field, never a substring of the prefix.
    let field = lower.rsplit_once(": ").map_or(lower.as_str(), |(_, v)| v);
    match field.strip_suffix('.').unwrap_or(field) {
        "errsecinteractionnotallowed"
        | "user interaction is not allowed"
        | "user interaction is not permitted"
        | "cssmerr_csp_no_user_interaction" => Some(InteractionBlocked),
        "errsecusercanceled"
        | "user canceled"
        | "user cancelled"
        | "user canceled the operation"
        | "user cancelled the operation"
        | "the operation was canceled by the user" => Some(Cancelled),
        "errsecauthfailed" | "authorization/authentication failed" => Some(AuthenticationFailed),
        "no identity found"
        | "errsecitemnotfound"
        | "the specified item could not be found in the keychain" => Some(IdentityNotFound),
        "unable to build chain to self-signed root"
        | "cssmerr_tp_cert_expired"
        | "cssmerr_tp_not_trusted"
        | "errseccertificateexpired"
        | "errsecnottrusted" => Some(CertificateTrust),
        "the timestamp service is not available"
        | "the timestamp service is unavailable"
        | "timestamp service is not available"
        | "timestamp service is unavailable" => Some(TimestampUnavailable),
        "resource fork, finder information, or similar detritus not allowed" => {
            Some(BundleMetadata)
        }
        "errsecinternalcomponent" => Some(InternalComponent),
        _ => None,
    }
}

pub(crate) fn classify(raw: &[u8]) -> Diagnostic {
    use Diagnostic::*;
    let Ok(text) = std::str::from_utf8(raw) else {
        return Unknown;
    };
    if raw.len() > LIMIT
        || text
            .lines()
            .any(|s| s.chars().any(|c| c.is_control() && c != '\t'))
    {
        return Unknown;
    }
    // The generic component error often follows a more specific warning.
    // Specific causes must agree. Order must not choose between them.
    let mut found = Unknown;
    for next in text.lines().filter_map(line) {
        match (found, next) {
            (Unknown | InternalComponent, _) => found = next,
            (_, InternalComponent) => {}
            _ if found == next => {}
            _ => return Conflicting,
        }
    }
    found
}
