//! A paid owner only sees metadata explicitly released by the member.
//! The commitment is the per-ticket keyed inbox resource, never a public
//! digest that the owner could use to guess the prompt.
pub mod link;
use super::{Claim, Provider, REVIEW, id, signed};
use devkey_catalog_routes::stream;
use serde::{Deserialize, Serialize};

pub const TRIGGER: &str =
    "CREATE TRIGGER review_finance_required BEFORE UPDATE OF state ON review_requests
WHEN NEW.state='spent' AND NOT EXISTS(
    SELECT 1 FROM sessions s JOIN accounts a ON a.id=s.owner
    JOIN devices d ON d.owner=OLD.owner AND d.device=OLD.device
    WHERE s.session_hash=OLD.finance_session AND s.owner=json_extract(OLD.finance,'$.reviewer')
    AND s.owner<>OLD.owner AND a.public_key<>d.public_key AND a.disabled=0
    AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch())
BEGIN
    SELECT RAISE(ABORT,'Missing live owner decision');
END";

pub fn schema() -> String {
    format!(
        "ALTER TABLE review_requests ADD COLUMN finance TEXT;\nALTER TABLE review_requests ADD COLUMN finance_session TEXT;\n{TRIGGER};"
    )
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub claim: Claim,
    pub finance_reviewer: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    pub finance_ticket: String,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub claim: Claim,
    pub reviewer: String,
    pub commitment: String,
    pub cents: u32,
    pub model: String,
    pub max_tokens: u8,
}

impl Summary {
    pub fn from_claim(c: &Claim, reviewer: &str, commitment: &str) -> Option<Self> {
        let g = c.generation.as_ref()?;
        let cents = super::budget::Policy::for_claim(true, c)?.cents()?;
        Some(Self {
            claim: Claim {
                generation: None,
                owner: c.owner.clone(),
                device: c.device.clone(),
                ticket: c.ticket.clone(),
                issued: c.issued,
                target: c.target.clone(),
            },
            reviewer: reviewer.into(),
            commitment: commitment.into(),
            cents,
            model: g.model.clone(),
            max_tokens: g.max_tokens,
        })
    }

    pub fn audience(&self) -> Option<String> {
        let t = &self.claim.target;
        let path = stream::gateway_path(Provider::parse(&t.provider)?)?;
        Some(format!("https://{}{path}", t.gateway))
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub summary: Summary,
    pub until: u64,
    pub session_id: String,
}

impl Offer {
    pub fn valid(&self, site: &str, reviewer: &str, session: &str, now: u64) -> bool {
        let s = &self.summary;
        let c = &s.claim;
        c.generation.is_none()
            && c.valid(site, now)
            && id(reviewer)
            && s.reviewer == reviewer
            && c.owner != reviewer
            && id(&s.commitment)
            && self.session_id == session
            && crate::sessions::valid_id(session)
            && self.until > now
            && self.until <= c.issued + REVIEW
            && self.until - now <= super::LIFETIME
            && (1..=100_000_000).contains(&s.cents)
            && (1..=64).contains(&s.max_tokens)
            && s.audience().is_some()
            && Provider::parse(&c.target.provider).is_some_and(|p| stream::model_valid(p, &s.model))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Vote {
    pub offer: Offer,
    pub endorse: bool,
    pub signature: String,
}

impl Vote {
    pub fn message(&self, site: &str) -> String {
        let intent = if self.endorse {
            "release-paid-once"
        } else {
            "deny"
        };
        format!(
            "devkey.stream.finance.v1\n{site}\n{intent}\n{}",
            serde_json::to_string(&self.offer).expect("plain offer")
        )
    }

    pub fn valid(&self, site: &str, key: &str, session: &str, now: u64) -> bool {
        crate::enrollment_id(site, key).is_some_and(|reviewer| {
            self.offer.valid(site, &reviewer, session, now)
                && signed(site, key, &self.signature, &self.message(site))
        })
    }
}
