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
