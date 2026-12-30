//! Dedicated two-person catalog. Require the complete ticket from a separate
//! channel. Never offer the reviewer another user's queue or pickup secret.
use super::*;
use grants::team::cosign::{Lookup, Offer, Vote};

// The client-generated ticket must be unique across accounts. The approved
// member and the reviewing owner must both still have the correct roles.
const ELIGIBLE: &str = "FROM catalog_grants g
    JOIN devices d ON d.owner=g.owner AND d.device=g.device
    JOIN accounts m ON m.id=g.owner
    JOIN catalog_team t ON t.resource=g.resource AND t.owner=g.owner AND t.scope=g.device
    JOIN catalog_team r ON r.resource=g.resource AND r.scope='owner' AND r.owner<>g.owner
    JOIN sessions s ON s.owner=r.owner JOIN accounts a ON a.id=r.owner
    WHERE s.session_hash=?1 AND g.resource=?2 AND g.ticket=?3 AND g.state='pending'
    AND g.issued<=unixepoch() AND g.expires>unixepoch()
    AND d.revoked=0 AND m.disabled=0 AND a.disabled=0 AND s.revoked=0
    AND s.issued<=unixepoch() AND s.expires>unixepoch()
    AND d.public_key<>a.public_key AND d.public_key<>m.public_key AND a.public_key<>m.public_key
    AND (SELECT COUNT(*) FROM catalog_grants WHERE ticket=?3)=1
    AND NOT EXISTS(SELECT 1 FROM catalog_cosigns WHERE ticket=?3)";

#[derive(Deserialize)]
struct Row {
    owner: String,
    device: String,
    issued: u64,
    reviewer: String,
    public_key: String,
}

pub(super) async fn handle(
    db: &D1Database,
    site: &str,
    target: &Target,
    hash: &str,
    path: &str,
    body: &[u8],
) -> Result<Response> {
    let Some(session_id) = sessions::session_id(site, hash) else {
        return denied();
    };
    let (ticket, vote) = if path == NEXT {
        let Ok(q) = serde_json::from_slice::<Lookup>(body) else {
            return denied();
        };
        (q.cosign_ticket, None)
    } else {
        let Ok(v) = serde_json::from_slice::<Vote>(body) else {
            return denied();
        };
        (v.offer.claim.ticket.clone(), Some(v))
    };
    if !grants::id(&ticket) {
        return denied();
    }
    let resource = target.resource(site);
    let guard = format!(
        "{} AND {}",
        grants::team::schema_guard(),
        grants::team::cosign::schema_guard()
    );
    let Some(row) = db
        .prepare(format!(
            "SELECT g.owner,g.device,g.issued,a.id AS reviewer,a.public_key {ELIGIBLE} AND {guard}"
        ))
        .bind(&[
            hash.into(),
            resource.as_str().into(),
            ticket.as_str().into(),
        ])?
        .first::<Row>(None)
        .await?
    else {
        return denied();
    };
    let claim = Claim {
        owner: row.owner,
        device: row.device,
        ticket,
        issued: row.issued,
        target: target.clone(),
        generation: None,
    };
    let offer = Offer {
        claim,
        reviewer: row.reviewer,
        session_id,
    };
    if !offer.valid(site, &offer.reviewer, &offer.session_id, timestamp())
        || crate::enrollment_id(site, &row.public_key).as_ref() != Some(&offer.reviewer)
    {
        return denied();
    }
    let Some(v) = vote else {
        return Response::from_json(&offer);
    };
    if v.offer != offer || !v.valid(site, &row.public_key, &offer.session_id, timestamp()) {
        return denied();
    }
    let c = &offer.claim;
    // A stale row cannot invalidate a later ticket on the same device.
    db.prepare("DELETE FROM catalog_cosigns WHERE issued<=unixepoch()-180")
        .run()
        .await?;
    let saved=db.prepare(format!("INSERT INTO catalog_cosigns(ticket,resource,member,device,issued,reviewer,reviewer_session,endorsed)
        SELECT g.ticket,g.resource,g.owner,g.device,g.issued,a.id,s.session_hash,?9 {ELIGIBLE}
        AND g.owner=?4 AND g.device=?5 AND g.issued=?6 AND a.id=?7 AND a.public_key=?8 AND {guard}
        ON CONFLICT DO NOTHING RETURNING ticket"))
        .bind(&[hash.into(),resource.as_str().into(),c.ticket.as_str().into(),c.owner.as_str().into(),c.device.as_str().into(),
            (c.issued as f64).into(),offer.reviewer.as_str().into(),row.public_key.as_str().into(),i32::from(v.endorse).into()])?
        .first::<String>(Some("ticket")).await?;
    if saved.as_ref() != Some(&c.ticket) {
        return denied();
    }
    receipt(c, if v.endorse { "endorsed" } else { "denied" })
}

// Bind all five fields of the original request again at member approval
// and collection. The same deadline also limits every live gateway read.
pub(super) const DEADLINE:&str="(SELECT s.expires FROM catalog_cosigns e
    JOIN sessions s ON s.session_hash=e.reviewer_session AND s.owner=e.reviewer
    JOIN accounts a ON a.id=s.owner JOIN catalog_team r ON r.resource=e.resource AND r.owner=e.reviewer AND r.scope='owner'
    WHERE e.member=?1 AND e.device=?2 AND e.ticket=?3 AND e.resource=?4 AND e.issued=?5
    AND e.endorsed=1 AND e.revoked=0 AND s.revoked=0 AND a.disabled=0
    AND s.issued<=unixepoch() AND s.expires>unixepoch())";
