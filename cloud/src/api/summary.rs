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
    use crate::grants::summary::{Entry, PAGE_SIZE, Page, Position, Window};
    #[derive(Deserialize)]
    struct Row {
        owner: String,
        device: String,
        ticket: String,
        issued: u64,
    }
    // Only fixed SQL fragments are selected here. All caller values are bound.
    let (queue, source, access, extra) = if resource.is_some() {
        (Queue::Catalog, "catalog_grants", "", "AND g.resource=?5")
    } else {
        (
            Queue::Paid,
            "review_requests",
            "JOIN review_access x ON x.owner=g.owner AND x.device=g.device",
            "AND x.enabled=1",
        )
    };
    let backwards = matches!(request.position, Position::Before { .. });
    let (comparison, order) = if backwards {
        ("<", "DESC")
    } else {
        (">", "ASC")
    };
    let (issued, device) = match &request.position {
        Position::First {} | Position::Legacy => (0, ""),
        Position::After { issued, device } | Position::Before { issued, device } => {
            (*issued, device.as_str())
        }
    };
    let sql = format!(
        "SELECT g.owner,g.device,g.ticket,g.issued FROM sessions s
         JOIN accounts a ON a.id=s.owner JOIN {source} g ON g.owner=s.owner {access}
         JOIN devices d ON d.owner=g.owner AND d.device=g.device
         WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
           AND a.disabled=0 AND d.revoked=0 AND g.state='pending' {extra}
           AND g.issued<=unixepoch() AND g.expires>unixepoch()
           AND (g.issued,g.device) {comparison} (?2,?3)
         ORDER BY g.issued {order},g.device {order} LIMIT ?4"
    );
    let mut params = vec![
        hash.into(),
        (issued as f64).into(),
        device.into(),
        ((PAGE_SIZE + 1) as f64).into(),
    ];
    if let Some(resource) = resource {
        params.push(resource.into())
    }
    let mut rows = db
        .prepare(&sql)
        .bind(&params)?
        .all()
        .await?
        .results::<Row>()?;
    let more = rows.len() > PAGE_SIZE;
    rows.truncate(PAGE_SIZE);
    if backwards {
        rows.reverse()
    }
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
    if request.position.legacy() {
        Response::from_json(&page)
    } else {
        Response::from_json(&Window {
            page,
            position: request.position,
            more,
        })
    }
}

// A left join distinguishes a valid empty inbox from an invalid login.
// Apply the same time, session and device gates as collection. Never select
// a grant from another session even when it belongs to the same owner.
pub(super) async fn unclaimed(
    db: &D1Database,
    origin: &str,
    hash: &str,
    target: Option<crate::grants::Target>,
    query: crate::grants::unclaimed::Query,
) -> Result<Response> {
    use crate::grants::{
        summary::Position,
        unclaimed::{Entry, Page, SIZE},
    };
    #[derive(Deserialize)]
    struct Row {
        owner: String,
        ticket: Option<String>,
        device: Option<String>,
        issued: Option<u64>,
        approved_until: Option<u64>,
    }
    let (issued, device) = match &query.position {
        Position::First {} => (0, ""),
        Position::After { issued, device } => (*issued, device.as_str()),
        _ => return denied(),
    };
    // Fixed SQL fragments only. Paid approval clears the encrypted prompt.
    // Never load the lookup tag or present the current model as the original.
    let (queue, table, scope) = match &target {
        Some(_) => (Queue::Catalog, "catalog_grants", "AND g.resource=?5"),
        None => (
            Queue::Paid,
            "review_requests",
            "AND EXISTS(SELECT 1 FROM review_access x WHERE x.owner=g.owner AND x.device=g.device AND x.enabled=1)",
        ),
    };
    let sql=format!(
        "SELECT s.owner,g.ticket,g.device,g.issued,g.approved_until
         FROM sessions s JOIN accounts a ON a.id=s.owner
         LEFT JOIN {table} g ON g.owner=s.owner AND g.approval_session=s.session_hash
           AND g.state='approved' {scope} AND g.issued<=unixepoch()
           AND g.expires>unixepoch() AND g.approved_until>unixepoch()
           AND (g.issued,g.device)>(?2,?3)
           AND EXISTS(SELECT 1 FROM devices d WHERE d.owner=g.owner AND d.device=g.device AND d.revoked=0)
         WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch()
           AND s.expires>unixepoch() AND a.disabled=0
         ORDER BY g.issued,g.device LIMIT ?4");
    let mut args = vec![
        hash.into(),
        (issued as f64).into(),
        device.into(),
        ((SIZE + 1) as f64).into(),
    ];
    if let Some(t) = &target {
        args.push(t.resource(origin).into());
    }
    let rows = db
        .prepare(&sql)
        .bind(&args)?
        .all()
        .await?
        .results::<Row>()?;
    let (Some(first), Some(session_id)) = (rows.first(), sessions::session_id(origin, hash)) else {
        return denied();
    };
    let owner = first.owner.clone();
    let more = rows.len() > SIZE;
    let mut entries = Vec::new();
    for row in rows.iter().take(SIZE) {
        match (&row.ticket, &row.device, row.issued, row.approved_until) {
            (Some(ticket), Some(device), Some(issued), Some(approved_until))
                if row.owner == owner =>
            {
                entries.push(Entry {
                    ticket: ticket.clone(),
                    device: device.clone(),
                    issued,
                    approved_until,
                })
            }
            (None, None, None, None) if rows.len() == 1 => {}
            _ => return denied(),
        }
    }
    let page = Page {
        owner,
        session_id,
        queue,
        target,
        unclaimed_nonce: query.unclaimed_nonce.clone(),
        position: query.position.clone(),
        entries,
        more,
    };
    if !page.matches(
        &query,
        queue,
        origin,
        &page.owner,
        &page.session_id,
        catalog::timestamp(),
    ) {
        return denied();
    }
    Response::from_json(&page)
}
