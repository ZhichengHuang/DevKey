//! A local hint for the named reviewer, never an authorization. Neither
//! the member's prompt digest nor a guessable amount belongs in a URL.
//! The client pin comes from an independent enrollment record.
use super::{Offer, REVIEW, id};
use crate::grants::{Decision, LIFETIME, client_fingerprint, digest, site};

const PREFIX: &str = "devkey-pair://finance/v1/";
pub const MAX_LEN: usize = 192;

#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    ticket: String,
    issued: u64,
    until: u64,
    client: String,
    account: String,
}

impl Link {
    fn client_tag(origin: &str, reviewer: &str, ticket: &str, pin: &str) -> String {
        digest(
            "devkey.finance.lookup.client.v1",
            &[origin, reviewer, ticket, pin],
        )
    }

    fn account_tag(&self, origin: &str, reviewer: &str) -> String {
        digest(
            "devkey.finance.lookup.owner.v1",
            &[
                origin,
                reviewer,
                &self.ticket,
                &self.issued.to_string(),
                &self.until.to_string(),
                &self.client,
            ],
        )
    }

    /// The member app may expose this only after the server acknowledged
    /// the signed decision. Start the local time limit before transmission.
    pub fn new(origin: &str, d: &Decision, sent: u64, session_expires: u64) -> Option<Self> {
        let reviewer = d.finance_reviewer.as_deref()?;
        let c = &d.claim;
        if !d.approve
            || !c.valid(origin, sent)
            || !id(reviewer)
            || reviewer == c.owner
            || session_expires <= sent
            || crate::grants::budget::Policy::for_claim(true, c).is_none()
        {
            return None;
        }
        let pin = client_fingerprint(&c.target.resource(origin), &c.owner, &c.device)?;
        let mut link = Self {
            ticket: c.ticket.clone(),
            issued: c.issued,
            until: session_expires.min(sent + LIFETIME).min(c.issued + REVIEW),
            client: Self::client_tag(origin, reviewer, &c.ticket, &pin),
            account: String::new(),
        };
        link.account = link.account_tag(origin, reviewer);
        Some(link)
    }

    pub fn ticket(&self) -> &str {
        &self.ticket
    }
    pub fn until(&self) -> u64 {
        self.until
    }

    pub fn url(&self) -> String {
        format!(
            "{PREFIX}{}/{}/{}/{}/{}",
            self.issued, self.until, self.ticket, self.client, self.account
        )
    }

    pub fn parse(input: &str) -> Option<Self> {
        if input.len() > MAX_LEN {
            return None;
        }
        let mut it = input.strip_prefix(PREFIX)?.split('/');
        let issued = it.next()?.parse::<u64>().ok()?;
        let until = it.next()?.parse::<u64>().ok()?;
        let ticket = it.next()?;
        let client = it.next()?;
        let account = it.next()?;
        if it.next().is_some()
            || !(1..9007199254740991).contains(&issued)
            || until <= issued
            || until > issued + REVIEW
            || ![ticket, client, account].into_iter().all(id)
        {
            return None;
        }
        let link = Self {
            issued,
            until,
            ticket: ticket.into(),
            client: client.into(),
            account: account.into(),
        };
        (link.url() == input).then_some(link)
    }

    pub fn for_account(&self, origin: &str, reviewer: &str, now: u64) -> bool {
        site(origin)
            && id(reviewer)
            && self.issued <= now
            && now < self.until
            && self.until - now <= LIFETIME
            && self.account == self.account_tag(origin, reviewer)
    }

    pub fn for_client(&self, origin: &str, reviewer: &str, pin: &str, now: u64) -> bool {
        self.for_account(origin, reviewer, now)
            && pin.strip_prefix("dc1-").is_some_and(id)
            && self.client == Self::client_tag(origin, reviewer, &self.ticket, pin)
    }

    pub fn matches(&self, origin: &str, offer: &Offer, now: u64) -> bool {
        let c = &offer.summary.claim;
        c.issued == self.issued
            && c.ticket == self.ticket
            && c.generation.is_none()
            && now < offer.until
            && client_fingerprint(&c.target.resource(origin), &c.owner, &c.device)
                .is_some_and(|pin| self.for_client(origin, &offer.summary.reviewer, &pin, now))
    }
}
