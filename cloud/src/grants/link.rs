//! A public locator for a catalog claim, never proof of authorization.
//! The URL carries no address. Resolve only against the current signed-in
//! account, after a user gesture, and compare the entire returned claim.
use super::{Claim, REVIEW, digest, id, site};

const PREFIX: &str = "devkey-pair://catalog/v1/";

#[derive(Clone, PartialEq, Eq)]
pub struct CatalogLink {
    ticket: String,
    issued: u64,
    request: String,
    account: String,
}

impl CatalogLink {
    fn binding(origin: &str, owner: &str, ticket: &str, issued: u64, request: &str) -> String {
        digest(
            "devkey.catalog.lookup.account.v1",
            &[origin, owner, ticket, &issued.to_string(), request],
        )
    }

    pub fn new(origin: &str, c: &Claim, now: u64) -> Option<Self> {
        if c.generation.is_some() || !c.valid(origin, now) {
            return None;
        }
        let request = digest("devkey.catalog.lookup.claim.v1", &[&c.message(origin)]);
        Some(Self {
            account: Self::binding(origin, &c.owner, &c.ticket, c.issued, &request),
            ticket: c.ticket.clone(),
            issued: c.issued,
            request,
        })
    }

    pub fn url(&self) -> String {
        format!(
            "{PREFIX}{}/{}/{}/{}",
            self.issued, self.ticket, self.request, self.account
        )
    }

    pub fn parse(input: &str) -> Option<Self> {
        if input.len() > 180 {
            return None;
        }
        let mut parts = input.strip_prefix(PREFIX)?.split('/');
        let raw = parts.next()?;
        let issued = raw.parse::<u64>().ok()?;
        let ticket = parts.next()?;
        let request = parts.next()?;
        let account = parts.next()?;
        if parts.next().is_some()
            || ![ticket, request, account].into_iter().all(id)
            || !(1..9007199254740991).contains(&issued)
            || raw != issued.to_string()
        {
            return None;
        }
        Some(Self {
            issued,
            ticket: ticket.into(),
            request: request.into(),
            account: account.into(),
        })
    }

    pub fn ticket(&self) -> &str {
        &self.ticket
    }

    pub fn for_account(&self, origin: &str, owner: &str, now: u64) -> bool {
        site(origin)
            && id(owner)
            && self.issued <= now
            && now - self.issued < REVIEW
            && self.account
                == Self::binding(origin, owner, &self.ticket, self.issued, &self.request)
    }

    pub fn matches(&self, origin: &str, claim: &Claim, now: u64) -> bool {
        Self::new(origin, claim, now).as_ref() == Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grants::{B64, Target, key};
    use base64::Engine;

    #[test]
    fn catalog_links_are_canonical_account_specific_untrusted_filters() {
        let site = "https://accounts.example.org";
        let c = Claim {
            issued: 1200,
            owner: B64.encode([1; 32]),
            device: B64.encode([2; 32]),
            ticket: B64.encode([3; 32]),
            generation: None,
            target: Target {
                gateway: "catalog.example.org".into(),
                environment: "demo".into(),
                issuer: B64.encode(
                    key(&B64.encode([4; 32]))
                        .unwrap()
                        .verifying_key()
                        .as_bytes(),
                ),
                provider: "openai".into(),
            },
        };
        let link = CatalogLink::new(site, &c, 1200).unwrap();
        let url = link.url();
        assert!(CatalogLink::parse(&url).as_ref() == Some(&link));
        assert_eq!(link.ticket(), c.ticket);
        for hidden in [
            site,
            &c.device,
            &c.owner,
            &c.target.issuer,
            &c.target.gateway,
        ] {
            assert!(!url.contains(hidden));
        }
        for bad in [
            format!(" {url}"),
            format!("{url}/"),
            format!("{url}?approve"),
            format!("{url}#x"),
            url.replace("1200", "01200"),
            url.replace("1200", "1200%2f"),
            url.replace("v1/", "v2/"),
            url.replace("catalog/", "review/"),
            url.replace(&c.ticket, "bad"),
            url.replace("1200", "+1200"),
        ] {
            assert!(CatalogLink::parse(&bad).is_none());
        }
        assert!(link.for_account(site, &c.owner, 1200 + REVIEW - 1));
        assert!(!link.for_account(site, &c.device, 1200));
        assert!(!link.for_account("https://other.example.org", &c.owner, 1200));
        for at in [1199, 1200 + REVIEW] {
            assert!(!link.for_account(site, &c.owner, at));
            assert!(!link.matches(site, &c, at));
        }
        let changed = CatalogLink::parse(&url.replace(&c.ticket, &c.device)).unwrap();
        assert!(!changed.for_account(site, &c.owner, 1200));
        assert!(link.matches(site, &c, 1201));
        let mut other = c.clone();
        other.target.environment = "different".into();
        assert!(!link.matches(site, &other, 1201));
        other.generation = Some(crate::grants::Generation {
            model: "demo".into(),
            text: "private".into(),
            max_tokens: 12,
        });
        assert!(other.valid(site, 1201));
        assert!(CatalogLink::new(site, &other, 1201).is_none());
    }
}
