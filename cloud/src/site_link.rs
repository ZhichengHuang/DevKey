//! Offline hint for the hostname of a self-hosted account service.
//! Public and forgeable. It conveys neither enrollment nor trust.
use sha2::{Digest, Sha256};

const PREFIX: &str = "devkey-pair://accounts/v1/";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountSite(String);

impl AccountSite {
    // Use only canonical, plain DNS names. Do not normalize URL syntax or
    // accept an IP address, encoded label, service path or caller action.
    pub fn new(host: &str) -> Option<Self> {
        let (_, last) = host.rsplit_once('.')?;
        if host.len() > 253
            || last.len() < 2
            || !last.bytes().all(|c| c.is_ascii_lowercase())
            || !host.split('.').all(|part| {
                (1..=63).contains(&part.len())
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && !part.starts_with("xn--")
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            })
        {
            return None;
        }
        Some(Self(host.to_owned()))
    }

    pub fn parse(input: &str) -> Option<Self> {
        Self::new(input.strip_prefix(PREFIX)?)
    }

    pub fn host(&self) -> &str {
        &self.0
    }

    pub fn url(&self) -> String {
        format!("{PREFIX}{}", self.0)
    }

    pub fn origin(&self) -> String {
        format!("https://{}", self.0)
    }

    // Human comparison aid only. Anyone can compute this value.
    pub fn code(&self) -> String {
        let hash = Sha256::digest(format!("devkey.account.site.v1\0{}", self.origin()));
        format!(
            "{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}",
            hash[0], hash[1], hash[2], hash[3], hash[4], hash[5]
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_site_links_only_carry_a_canonical_dns_host() {
        let site = AccountSite::new("devkey-accounts.example.org").unwrap();
        assert_eq!(site.code(), "F343-7C88-0253");
        assert_eq!(site.origin(), "https://devkey-accounts.example.org");
        assert_eq!(
            site.url(),
            "devkey-pair://accounts/v1/devkey-accounts.example.org"
        );
        assert_eq!(AccountSite::parse(&site.url()), Some(site.clone()));
        assert_ne!(
            site.code(),
            AccountSite::new("accounts.example.org").unwrap().code()
        );
        for host in [
            "",
            "localhost",
            "127.1",
            "0x7f.0.0.1",
            "a.example.0x7f",
            "a.example.123",
            "a.b",
            "a.Example.org",
            "a..org",
            "a.org.",
            "a.org:443",
            "u@a.org",
            "https://a.org",
            "a.org?login",
            "a.org/path",
            "a.org#x",
            "a%2eorg",
            "a.org\n",
            "xn--abc.org",
            "a.例子.org",
            "-a.org",
            "a-.org",
            &format!("{}.org", "a".repeat(64)),
            &format!("{}org", "a.".repeat(126)),
        ] {
            assert!(
                AccountSite::parse(&format!("{PREFIX}{host}")).is_none(),
                "{host}"
            );
        }
        for wrong in [
            "pair",
            "catalog",
            "generation",
            "review",
            "Accounts",
            "account",
        ] {
            assert!(
                AccountSite::parse(&site.url().replace("://accounts/", &format!("://{wrong}/")))
                    .is_none()
            );
        }
    }
}
