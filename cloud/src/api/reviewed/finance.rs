//! No new routes or account-wide inbox. Only the named owner with the
//! complete ticket can open metadata released by a member signature.
use super::*;
use grants::finance::{Lookup, Offer, Summary, Vote};

const ELIGIBLE: &str = "FROM review_requests g
 JOIN accounts m ON m.id=g.owner JOIN devices d ON d.owner=g.owner AND d.device=g.device
 JOIN review_access x ON x.owner=g.owner AND x.device=g.device
 JOIN sessions p ON p.session_hash=g.approval_session AND p.owner=g.owner
 JOIN accounts a ON a.id=?2 JOIN sessions s ON s.owner=a.id AND s.session_hash=?1
 WHERE g.ticket=?3 AND g.state='approved' AND g.finance IS NOT NULL AND g.finance_session IS NULL
 AND g.issued<=unixepoch() AND g.expires>unixepoch() AND g.approved_until>unixepoch()
 AND p.revoked=0 AND p.issued<=unixepoch() AND p.expires>unixepoch()
 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
 AND m.disabled=0 AND a.disabled=0 AND d.revoked=0 AND x.enabled=1 AND m.id<>a.id
 AND a.public_key<>m.public_key AND a.public_key<>d.public_key AND m.public_key<>d.public_key";

#[derive(Deserialize)]
struct Row {
    owner: String,
    device: String,
    issued: u64,
    resource: String,
    finance: String,
    approved_until: u64,
    public_key: String,
}

pub(super) struct Site<'a> {
    pub db: &'a D1Database,
    pub origin: &'a str,
    pub reviewer: &'a str,
    pub target: &'a Target,
    pub model: &'a str,
}

impl Site<'_> {
    pub(super) async fn handle(&self, hash: &str, path: &str, body: &[u8]) -> Result<Response> {
        let (ticket, vote) = if path == NEXT {
            let Ok(q) = serde_json::from_slice::<Lookup>(body) else {
                return denied();
            };
            (q.finance_ticket, None)
        } else {
            let Ok(v) = serde_json::from_slice::<Vote>(body) else {
                return denied();
            };
            (v.offer.summary.claim.ticket.clone(), Some(v))
        };
        let Some(session_id) = sessions::session_id(self.origin, hash) else {
            return denied();
        };
        if !grants::id(&ticket) {
            return denied();
        }
        let Some(row)=self.db.prepare(format!("SELECT g.owner,g.device,g.issued,g.resource,g.finance,g.approved_until,a.public_key {ELIGIBLE}"))
            .bind(&[hash.into(),self.reviewer.into(),ticket.as_str().into()])?.first::<Row>(None).await? else{return denied()};
        let Ok(summary) = serde_json::from_str::<Summary>(&row.finance) else {
            return denied();
        };
        let c = &summary.claim;
        if c.ticket != ticket
            || c.owner != row.owner
            || c.device != row.device
            || c.issued != row.issued
            || summary.commitment != row.resource
            || &c.target != self.target
            || summary.model != self.model
            || crate::enrollment_id(self.origin, &row.public_key).as_deref() != Some(self.reviewer)
        {
            return denied();
        }
        let offer = Offer {
            summary,
            session_id,
            until: row.approved_until,
        };
        if !offer.valid(self.origin, self.reviewer, &offer.session_id, timestamp()) {
            return denied();
        }
        let Some(v) = vote else {
            return Response::from_json(&offer);
        };
        if v.offer != offer
            || !v.valid(self.origin, &row.public_key, &offer.session_id, timestamp())
        {
            return denied();
        }
        // Repeat both session checks in the same write that competes with
        // withdrawal. A refusal is final and releases no grant.
        let assignment = if v.endorse {
            "finance_session=?1"
        } else {
            "state='denied',approved_until=NULL,finance=NULL"
        };
        let saved=self.db.prepare(format!("UPDATE review_requests SET {assignment}
            WHERE ticket IN (SELECT g.ticket {ELIGIBLE} AND g.finance=?4 AND g.approved_until=?5
            AND a.public_key=?6 AND g.resource=?7 AND g.owner=?8 AND g.device=?9 AND g.issued=?10) RETURNING ticket"))
            .bind(&[hash.into(),self.reviewer.into(),ticket.as_str().into(),row.finance.as_str().into(),(row.approved_until as f64).into(),
                row.public_key.as_str().into(),row.resource.as_str().into(),row.owner.as_str().into(),row.device.as_str().into(),(row.issued as f64).into()])?.first::<String>(Some("ticket")).await?;
        if saved.as_ref() != Some(&ticket) {
            return denied();
        }
        receipt(
            &offer.summary.claim,
            if v.endorse { "released" } else { "denied" },
        )
    }
}

pub(super) async fn waiting(db: &D1Database, ticket: &str, summary: &str) -> Result<bool> {
    Ok(db.prepare("SELECT g.ticket FROM review_requests g JOIN sessions s ON s.session_hash=g.approval_session AND s.owner=g.owner
       WHERE g.ticket=?1 AND g.finance=?2 AND g.state='approved' AND g.finance_session IS NULL
       AND g.approved_until>unixepoch() AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()")
       .bind(&[ticket.into(),summary.into()])?.first::<String>(Some("ticket")).await?.is_some())
}

pub(super) async fn released(db: &D1Database, ticket: &str) -> Result<bool> {
    Ok(db.prepare("SELECT g.ticket FROM review_requests g JOIN sessions s ON s.session_hash=g.finance_session
        JOIN accounts a ON a.id=s.owner WHERE g.ticket=?1 AND g.state='spent' AND s.owner=json_extract(g.finance,'$.reviewer')
        AND s.revoked=0 AND a.disabled=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()")
        .bind(&[ticket.into()])?.first::<String>(Some("ticket")).await?.is_some())
}
