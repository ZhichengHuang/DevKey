use super::*;
#[path = "../../history/schema.rs"]
mod schema;
use crate::grants::{
    history::{Entry, Page, Query, SIZE},
    summary::Queue,
};
use schema::HistoryTable;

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
    let history = match queue {
        Queue::Catalog => HistoryTable::Catalog,
        Queue::Paid => HistoryTable::Paid,
    };
    let table = history.name();
    if db
        .prepare(format!("SELECT {} AS installed", history.guard(false)))
        .first::<u32>(Some("installed"))
        .await?
        != Some(1)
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

// Only the dedicated hourly trigger calls this. Never derive a table, age
// or clock from the event, the request body, or an operator-supplied string.
pub(super) async fn expire(env: &Env) -> Result<bool> {
    use HistoryTable::{Catalog, Paid};
    let Ok(setting) = env.var("HISTORY_CLEANUP") else {
        return Ok(true);
    };
    let tables: &[HistoryTable] = match setting.to_string().as_str() {
        "expired-catalog" => &[Catalog],
        "expired-paid" => &[Paid],
        "expired-both" => &[Catalog, Paid],
        "off" => return Ok(true),
        _ => return Ok(false),
    };
    let db = env.d1("DB")?;
    let installed = tables
        .iter()
        .map(|t| t.guard(false))
        .collect::<Vec<_>>()
        .join(" AND ");
    // All statements run in one D1 transaction. A partial or altered
    // installation makes the entire batch a no-op, reported as a failure.
    let mut statements = vec![db.prepare(format!("SELECT {installed} AS ready"))];
    for table in tables {
        let name = table.name();
        let expired = table.expired(grants::history::MAX_AGE, false);
        statements.push(db.prepare(format!(
            "DELETE FROM {name} WHERE {installed} AND rowid IN ({expired})"
        )));
    }
    #[derive(Deserialize)]
    struct Check {
        ready: u32,
    }
    let results = db.batch(statements).await?;
    Ok(results.len() == tables.len() + 1
        && results.iter().all(|r| r.success())
        && matches!(
            results[0].results::<Check>()?.as_slice(),
            [Check { ready: 1 }]
        ))
}
