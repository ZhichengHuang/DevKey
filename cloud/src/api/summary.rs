use super::*;
use crate::grants::summary::{CountRequest, LIMIT, Queue, Snapshot};

// Select the live session first. COUNT on an invalid session must never
// manufacture an authenticated zero. Read only the pending index fields,
// counting up to the first 100 matches per queue. Paid counts are queue
// entries, not verified prompts: only the separate full review opens details.
pub(super) async fn read(
    db: &D1Database,
    origin: &str,
    hash: &str,
    resource: Option<&str>,
    request: CountRequest,
) -> Result<Response> {
    #[derive(Deserialize)]
    struct Row {
        owner: String,
        waiting: u32,
    }
    let (queue, stmt) = if let Some(resource) = resource {
        (
            Queue::Catalog,
            db.prepare(
                "SELECT s.owner,(SELECT count(*) FROM (
              SELECT 1 FROM catalog_grants g JOIN devices d ON d.owner=g.owner AND d.device=g.device
              WHERE g.owner=s.owner AND d.revoked=0 AND g.state='pending' AND g.resource=?2
                AND g.issued<=unixepoch() AND g.expires>unixepoch() LIMIT ?3
            )) AS waiting FROM sessions s JOIN accounts a ON a.id=s.owner
            WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch()
              AND s.expires>unixepoch() AND a.disabled=0",
            )
            .bind(&[hash.into(), resource.into(), LIMIT.into()])?,
        )
    } else {
        (
            Queue::Paid,
            db.prepare(
                "SELECT s.owner,(SELECT count(*) FROM (
              SELECT 1 FROM review_requests g JOIN devices d ON d.owner=g.owner AND d.device=g.device
              JOIN review_access x ON x.owner=g.owner AND x.device=g.device
              WHERE g.owner=s.owner AND d.revoked=0 AND x.enabled=1 AND g.state='pending'
                AND g.issued<=unixepoch() AND g.expires>unixepoch() LIMIT ?2
            )) AS waiting FROM sessions s JOIN accounts a ON a.id=s.owner
            WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch()
              AND s.expires>unixepoch() AND a.disabled=0",
            )
            .bind(&[hash.into(), LIMIT.into()])?,
        )
    };
    let Some(row) = stmt.first::<Row>(None).await? else {
        return denied();
    };
    let Some(session_id) = sessions::session_id(origin, hash) else {
        return denied();
    };
    Response::from_json(&Snapshot {
        owner: row.owner,
        session_id,
        queue,
        count_nonce: request.count_nonce,
        waiting: row.waiting,
    })
}

// No fallback to the head of the queue when there is no matching row.
// The phone must subsequently look up one exact ticket for full review.
pub(super) async fn list(
    db: &D1Database,
    origin: &str,
    hash: &str,
    resource: Option<&str>,
    request: crate::grants::summary::ListRequest,
) -> Result<Response> {
    use crate::grants::summary::{Entry, PAGE_SIZE, Page};
    #[derive(Deserialize)]
    struct Row {
        owner: String,
        device: String,
        ticket: String,
        issued: u64,
    }
    let limit = PAGE_SIZE as f64;
    let (queue, stmt) = if let Some(resource) = resource {
        (Queue::Catalog,db.prepare(
            "SELECT g.owner,g.device,g.ticket,g.issued FROM sessions s
             JOIN accounts a ON a.id=s.owner JOIN catalog_grants g ON g.owner=s.owner
             JOIN devices d ON d.owner=g.owner AND d.device=g.device
             WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
               AND a.disabled=0 AND d.revoked=0 AND g.state='pending' AND g.resource=?2
               AND g.issued<=unixepoch() AND g.expires>unixepoch()
             ORDER BY g.issued,g.device LIMIT ?3"
        ).bind(&[hash.into(),resource.into(),limit.into()])?)
    } else {
        (Queue::Paid,db.prepare(
            "SELECT g.owner,g.device,g.ticket,g.issued FROM sessions s
             JOIN accounts a ON a.id=s.owner JOIN review_requests g ON g.owner=s.owner
             JOIN devices d ON d.owner=g.owner AND d.device=g.device
             JOIN review_access x ON x.owner=g.owner AND x.device=g.device
             WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
               AND a.disabled=0 AND d.revoked=0 AND x.enabled=1 AND g.state='pending'
               AND g.issued<=unixepoch() AND g.expires>unixepoch()
             ORDER BY g.issued,g.device LIMIT ?2"
        ).bind(&[hash.into(),limit.into()])?)
    };
    let rows = stmt.all().await?.results::<Row>()?;
    let Some(first) = rows.first() else {
        return denied();
    };
    let Some(session_id) = sessions::session_id(origin, hash) else {
        return denied();
    };
    let page = Page {
        owner: first.owner.clone(),
        session_id,
        queue,
        list_nonce: request.list_nonce,
        entries: rows
            .into_iter()
            .map(|r| Entry {
                ticket: r.ticket,
                device: r.device,
                issued: r.issued,
            })
            .collect(),
    };
    if !page.valid(catalog::timestamp()) {
        return denied();
    }
    Response::from_json(&page)
}
