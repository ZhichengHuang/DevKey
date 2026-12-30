//! Public connection hints only. Anyone can construct a link. Compare the
//! displayed fingerprint out of band, then authenticate the Noise peer.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

pub const SCHEME: &str = "devkey-pair";
const PREFIX: &str = "devkey-pair://mac/v1/";

/// Visual correlation only. Never a credential or a request check code.
pub fn valid_refresh_code(code: &str) -> bool {
    code.len() == 14
        && code.bytes().enumerate().all(|(i, b)| match i {
            4 | 9 => b == b'-',
            _ => b.is_ascii_digit() || (b'A'..=b'F').contains(&b),
        })
}

/// Map an actual configured service name to its wire mode. "system"
/// itself is a mode label, never a valid network or launchd target.
pub fn system_service(service: &str) -> Option<bool> {
    match service {
        "preview" => Some(false),
        "network-only" => Some(true),
        s if s.starts_with("devkey.test.")
            && (13..=90).contains(&s.len())
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)) =>
        {
            Some(true)
        }
        _ => None,
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Pairing {
    host: String,
    code: String,
    system: bool,
}

impl Pairing {
    pub fn new(host: &str, code: &str, system: bool) -> Result<Self> {
        ensure!(
            host.len() <= 253
                && host.contains('.')
                && host
                    .rsplit('.')
                    .next()
                    .is_some_and(|tld| tld.bytes().any(|c| c.is_ascii_lowercase()))
                && host.split('.').all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                }),
            "expected canonical DNS name"
        );
        let (id, public) = code.split_once('.').context("missing public key")?;
        let parsed = uuid::Uuid::parse_str(id)?;
        ensure!(
            !parsed.is_nil() && parsed.to_string() == id,
            "invalid Mac ID"
        );
        crate::wire::pin(public)?;
        Ok(Self {
            host: host.into(),
            code: code.into(),
            system,
        })
    }

    pub fn parse(url: &str) -> Result<Self> {
        ensure!(url.len() <= 384, "oversize link");
        let tail = url.strip_prefix(PREFIX).context("unsupported link")?;
        let (mode, rest) = tail.split_once('/').context("missing mode")?;
        let system = match mode {
            "preview" => false,
            "system" => true,
            _ => anyhow::bail!("invalid mode"),
        };
        let (host, code) = rest.split_once('/').context("missing host")?;
        Self::new(host, code, system)
    }

    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn code(&self) -> &str {
        &self.code
    }
    pub fn system(&self) -> bool {
        self.system
    }
    pub fn url(&self) -> String {
        let mode = if self.system { "system" } else { "preview" };
        format!("{PREFIX}{mode}/{}/{}", self.host, self.code)
    }
    pub fn fingerprint(&self) -> String {
        let hash = Sha256::digest(self.url().as_bytes());
        hash[..12]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| format!("{:02X}{:02X}", p[0], p[1]))
            .collect::<Vec<_>>()
            .join("-")
    }
    pub fn summary(&self) -> String {
        let mode = if self.system {
            "系统服务"
        } else {
            "预览服务"
        };
        let id = self.code.split_once('.').unwrap().0;
        format!(
            "{mode} · {}\nMac ID · {id}\n连接指纹\n{}",
            self.host,
            self.fingerprint()
        )
    }
}

/// Untrusted filter for the paired Mac's authenticated inbox. This is not
/// an address, a pairing secret, a grant or a signature. It deliberately
/// uses a separate digest domain from the short check code and all decisions.
#[derive(Clone, PartialEq, Eq)]
pub struct ReviewLink(String);

impl ReviewLink {
    const PREFIX: &'static str = "devkey-pair://review/v1/";

    pub fn new(scope: &crate::Scope, preview: bool) -> Self {
        let mode = if preview { "preview" } else { "system" };
        let mut hash = Sha256::new();
        hash.update(b"devkey.inbox.review.v1\0");
        hash.update(mode.as_bytes());
        hash.update([0]);
        hash.update(scope.message("review-link").as_bytes());
        Self(format!("{}{:x}", Self::PREFIX, hash.finalize()))
    }

    pub fn parse(url: &str) -> Option<Self> {
        let tag = url.strip_prefix(Self::PREFIX)?;
        (tag.len() == 64
            && tag
                .bytes()
                .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')))
        .then(|| Self(url.to_owned()))
    }

    pub fn url(&self) -> &str {
        &self.0
    }
}
