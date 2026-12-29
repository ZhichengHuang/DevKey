//! A public locator for one pending claim, never proof of authorization.
//! The URL carries no address. Resolve only against the current signed-in
//! account, after a user gesture, and compare the entire returned claim.
use super::{Claim, REVIEW, digest, id, site};

const CATALOG: &str = "devkey-pair://catalog/v1/";
const PAID: &str = "devkey-pair://generation/v1/";

// Issuers must explicitly opt in to the billable route. Preserve the
// catalog-only constructors and parser for existing clients and MCP.
pub type CatalogLink = ScopedLink<false>;
pub type GenerationLink = ScopedLink<true>;

#[derive(Clone, PartialEq, Eq)]
pub struct ScopedLink<const GENERATION: bool>(LookupLink);

impl<const GENERATION: bool> ScopedLink<GENERATION> {
    pub fn new(origin: &str, c: &Claim, now: u64) -> Option<Self> {
        if c.generation.is_some() != GENERATION {
            return None;
        }
        LookupLink::new(origin, c, now).map(Self)
    }
    pub fn parse(input: &str) -> Option<Self> {
        LookupLink::parse(input)
            .filter(|link| link.paid() == GENERATION)
            .map(Self)
    }
}

impl<const GENERATION: bool> std::ops::Deref for ScopedLink<GENERATION> {
    type Target = LookupLink;
    fn deref(&self) -> &LookupLink {
        &self.0
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct LookupLink {
    paid: bool,
    ticket: String,
    issued: u64,
    request: String,
    account: String,
}

impl LookupLink {
    pub fn paid(&self) -> bool {
        self.paid
    }

    fn binding(
        paid: bool,
        origin: &str,
        owner: &str,
        ticket: &str,
        issued: u64,
        request: &str,
    ) -> String {
        digest(
            if paid {
                "devkey.generation.lookup.account.v1"
            } else {
                "devkey.catalog.lookup.account.v1"
            },
            &[origin, owner, ticket, &issued.to_string(), request],
        )
    }

    fn new(origin: &str, c: &Claim, now: u64) -> Option<Self> {
        let paid = c.generation.is_some();
        if !c.valid(origin, now) {
            return None;
        }
        let request = digest(
            if paid {
                "devkey.generation.lookup.claim.v1"
            } else {
                "devkey.catalog.lookup.claim.v1"
            },
            &[&c.message(origin)],
        );
        Some(Self {
            paid,
            account: Self::binding(paid, origin, &c.owner, &c.ticket, c.issued, &request),
            ticket: c.ticket.clone(),
            issued: c.issued,
            request,
        })
    }

    pub fn url(&self) -> String {
        let prefix = if self.paid { PAID } else { CATALOG };
        format!(
            "{prefix}{}/{}/{}/{}",
            self.issued, self.ticket, self.request, self.account
        )
    }

    pub fn parse(input: &str) -> Option<Self> {
        if input.len() > 180 {
            return None;
        }
        let (paid, tail) = if let Some(tail) = input.strip_prefix(CATALOG) {
            (false, tail)
        } else {
            (true, input.strip_prefix(PAID)?)
        };
        let mut parts = tail.split('/');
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
            paid,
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
                == Self::binding(
                    self.paid,
                    origin,
                    owner,
                    &self.ticket,
                    self.issued,
                    &self.request,
                )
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
            details: None,
            model: "demo".into(),
            text: "private".into(),
            max_tokens: 12,
        });
        assert!(other.valid(site, 1201));
        assert!(CatalogLink::new(site, &other, 1201).is_none());
        assert!(GenerationLink::new(site, &c, 1201).is_none());
        let paid = GenerationLink::new(site, &other, 1201).unwrap();
        let raw = paid.url();
        assert!(raw.starts_with(PAID) && raw.len() <= 180);
        assert!(GenerationLink::parse(&raw).as_ref() == Some(&paid));
        assert!(CatalogLink::parse(&raw).is_none() && GenerationLink::parse(&url).is_none());
        for hidden in [
            "private",
            "demo",
            site,
            &c.owner,
            &c.device,
            &c.target.gateway,
            &c.target.issuer,
        ] {
            assert!(!raw.contains(hidden));
        }
        assert!(paid.for_account(site, &c.owner, 1201));
        assert!(!paid.for_account(site, &c.owner, 1200 + REVIEW));
        assert!(paid.matches(site, &other, 1201));
        for switched in [raw.replace(PAID, CATALOG), url.replace(CATALOG, PAID)] {
            let link = LookupLink::parse(&switched).unwrap();
            assert!(!link.for_account(site, &c.owner, 1201));
            assert!(!link.matches(site, &other, 1201) && !link.matches(site, &c, 1201));
        }
        other.generation.as_mut().unwrap().text.push('x');
        assert!(!paid.matches(site, &other, 1201));
    }
}
