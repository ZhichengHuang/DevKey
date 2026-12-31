use super::*;
use crate::grants::{
    history::{Entry, Page, Query, SIZE},
    summary::Queue,
};

/// Optional tables are deliberately not part of the default migrations.
/// Only the authenticated session selects the owner, even on empty pages.
pub(super) async fn read(
    db: &D1Database,
    origin: &str,
    hash: &str,
    queue: Queue,
    query: Query,
) -> Result<Response> {
    #[derive(Deserialize)]
    struct Row {
        owner: String,
        observed: u64,
        seq: Option<u64>,
        recorded: Option<u64>,
        ticket_prefix: Option<String>,
        device_prefix: Option<String>,
        decision: Option<crate::grants::history::Decision>,
    }
    let table = match queue {
        Queue::Catalog => "decision_catalog",
        Queue::Paid => "decision_paid",
    };
    let trigger = format!("record_{table}");
    if db
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND name=?1")
        .bind(&[trigger.as_str().into()])?
        .first::<String>(Some("name"))
        .await?
        .is_none()
    {
        return Response::error("Not found", 404);
    }
    let sql=format!("SELECT s.owner,unixepoch() AS observed,h.seq,h.recorded,h.ticket_prefix,h.device_prefix,h.decision
        FROM sessions s JOIN accounts a ON a.id=s.owner
        LEFT JOIN {table} h ON h.owner=s.owner AND (?2=0 OR h.seq<?2)
          AND h.recorded>unixepoch()-604800 AND h.recorded<=unixepoch()
        WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch()
          AND s.expires>unixepoch() AND a.disabled=0
        ORDER BY h.seq DESC LIMIT ?3");
    let rows = db
        .prepare(&sql)
        .bind(&[
            hash.into(),
            (query.before as f64).into(),
            ((SIZE + 1) as f64).into(),
        ])?
        .all()
        .await?
        .results::<Row>()?;
    let (Some(first), Some(session_id)) = (rows.first(), sessions::session_id(origin, hash)) else {
        return denied();
    };
    let mut entries = Vec::new();
    for row in rows.iter().take(SIZE) {
        match (
            row.seq,
            row.recorded,
            &row.ticket_prefix,
            &row.device_prefix,
            row.decision,
        ) {
            (Some(seq), Some(recorded), Some(ticket), Some(device), Some(decision))
                if row.owner == first.owner =>
            {
                entries.push(Entry {
                    seq,
                    recorded,
                    ticket_prefix: ticket.clone(),
                    device_prefix: device.clone(),
                    decision,
                });
            }
            (None, None, None, None, None) if rows.len() == 1 => (),
            _ => return denied(),
        }
    }
    let page = Page {
        owner: first.owner.clone(),
        session_id: session_id.clone(),
        queue,
        history_nonce: query.history_nonce.clone(),
        before: query.before,
        observed: first.observed,
        more: rows.len() > SIZE,
        entries,
    };
    if !page.matches(
        &query,
        queue,
        &first.owner,
        &session_id,
        catalog::timestamp(),
    ) {
        return denied();
    }
    Response::from_json(&page)
}
