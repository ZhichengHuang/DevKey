//! An owner's endorsement cannot substitute for the member's own decision.
use super::super::{Claim, id, signed};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    pub cosign_ticket: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub claim: Claim,
    pub reviewer: String,
    pub session_id: String,
}
impl Offer {
    pub fn valid(&self, site: &str, reviewer: &str, session_id: &str, now: u64) -> bool {
        self.claim.generation.is_none()
            && self.claim.valid(site, now)
            && id(reviewer)
            && self.reviewer == reviewer
            && self.claim.owner != reviewer
            && crate::sessions::valid_id(session_id)
            && self.session_id == session_id
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Vote {
    pub offer: Offer,
    pub endorse: bool,
    pub signature: String,
}
impl Vote {
    pub fn message(&self, site: &str) -> String {
        let action = if self.endorse { "endorse" } else { "deny" };
        format!(
            "devkey.cloud.catalog.cosign.v1\n{action}\n{}\n{}\n{}",
            self.offer.reviewer,
            self.offer.session_id,
            self.offer.claim.message(site)
        )
    }
    pub fn valid(&self, site: &str, key: &str, session: &str, now: u64) -> bool {
        crate::enrollment_id(site, key).is_some_and(|account| {
            self.offer.valid(site, &account, session, now)
                && signed(site, key, &self.signature, &self.message(site))
        })
    }
}

// The existing live gateway reads the member's session and approved_until.
// A reviewer logout cascades the revoked flag, and removing the reviewer
// role or pruning a session deletes the row. In each case the same D1
// transaction invalidates the original grant, including collected tokens.
const DEFINITIONS: [&str; 5] = [
    "CREATE UNIQUE INDEX devkey_cosign_session ON sessions(session_hash,revoked)",
    "CREATE TABLE catalog_cosigns (
    ticket TEXT PRIMARY KEY NOT NULL,
    resource TEXT NOT NULL,
    member TEXT NOT NULL,
    device TEXT NOT NULL,
    issued INTEGER NOT NULL,
    reviewer TEXT NOT NULL CHECK(reviewer<>member),
    scope TEXT NOT NULL DEFAULT 'owner' CHECK(scope='owner'),
    reviewer_session TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0,
    endorsed INTEGER NOT NULL CHECK(endorsed IN (0,1)),
    FOREIGN KEY(resource,reviewer,scope) REFERENCES catalog_team(resource,owner,scope) ON DELETE CASCADE,
    FOREIGN KEY(reviewer_session,revoked) REFERENCES sessions(session_hash,revoked) ON UPDATE CASCADE ON DELETE CASCADE
)",
    "CREATE TRIGGER catalog_cosign_denied AFTER INSERT ON catalog_cosigns WHEN NEW.endorsed=0
BEGIN
    UPDATE catalog_grants SET state='denied',approved_until=NULL
    WHERE owner=NEW.member AND device=NEW.device AND resource=NEW.resource AND ticket=NEW.ticket AND issued=NEW.issued;
END",
    "CREATE TRIGGER catalog_cosign_revoked AFTER UPDATE OF revoked ON catalog_cosigns WHEN NEW.revoked<>0
BEGIN
    DELETE FROM catalog_cosigns WHERE ticket=NEW.ticket;
END",
    "CREATE TRIGGER catalog_cosign_removed AFTER DELETE ON catalog_cosigns
BEGIN
    UPDATE catalog_grants SET state=CASE WHEN state='collected' THEN state ELSE 'denied' END,approved_until=NULL
    WHERE owner=OLD.member AND device=OLD.device AND resource=OLD.resource AND ticket=OLD.ticket AND issued=OLD.issued;
END",
];

pub fn schema() -> String {
    format!("{};", DEFINITIONS.join(";\n"))
}

pub fn schema_guard() -> String {
    let expected = super::super::definitions_sql(&DEFINITIONS);
    format!("(SELECT COUNT(*)=5 AND COUNT(CASE WHEN replace(sql,char(13)||char(10),char(10)) IN ({expected}) THEN 1 END)=5
        FROM sqlite_master WHERE (lower(tbl_name)='catalog_cosigns' AND type IN ('view','table','trigger'))
        OR lower(name)='devkey_cosign_session')")
}
pub const ABSENT: &str = "NOT EXISTS(SELECT 1 FROM sqlite_master WHERE lower(name) IN ('catalog_cosigns','devkey_cosign_session'))";
