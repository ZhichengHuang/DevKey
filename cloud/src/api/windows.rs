//! Issuance uses the existing grant and live-revocation path. A private
//! random tag links statements inside each D1 transaction. A losing
//! request must not inherit the winner's ticket or close a later window.
use super::*;
use crate::grants::{
    self, Target,
    invitations::{Change, Command, allowed},
    windows::{self, Info, Inspect},
};

fn enabled(env: &Env, owner: &str) -> bool {
    ["GRANT_INVITERS", "GRANT_WINDOWS"].iter().all(|name| {
        env.var(name)
            .ok()
            .is_some_and(|list| allowed(&list.to_string(), owner))
    })
}
fn marker() -> Option<String> {
    let mut buf = [0; 32];
    getrandom::getrandom(&mut buf).ok()?;
    Some(URL_SAFE_NO_PAD.encode(buf))
}
#[derive(Deserialize)]
struct Stamp {
    opened: u64,
    uses: u8,
}
const ADMIN: &str = "SELECT 1 FROM accounts a JOIN sessions s ON a.id=s.owner
    JOIN devices d ON d.owner=a.id JOIN catalog_invites i ON i.owner=d.owner AND i.device=d.device
    WHERE a.id=?1 AND d.device=?2 AND i.resource=?3 AND i.invite=?4 AND s.session_hash=?5
    AND a.public_key=?6 AND s.issued<=unixepoch() AND s.expires>unixepoch()
    AND a.disabled=0 AND s.revoked=0 AND d.revoked=0 AND i.state='used'";
pub(super) async fn manage(
    env: &Env,
    account: &super::invitations::Account,
    session: &str,
    resource: &str,
    hash: &str,
    q: Inspect,
    cmd: Option<&Command>,
) -> Result<Response> {
    let owner = account.owner.as_str();
    if !enabled(env, owner) || !grants::id(&q.window_for) || !grants::id(&q.device) {
        return denied();
    }
    let db = env.d1("DB")?;
    let mut args = vec![
        owner.into(),
        q.device.as_str().into(),
        resource.into(),
        q.window_for.as_str().into(),
        hash.into(),
        account.public_key.as_str().into(),
    ];
    if let Some(c) = cmd {
        args.push((c.issued as f64).into());
        match c.change {
            Change::Open => {
                // Require the entire signed window to fit the approving
                // session. A replacement can never roll the clock back.
                let sql=format!("INSERT INTO catalog_windows(owner,device,resource,invite,approval_session,opened)
                  SELECT ?1,?2,?3,?4,?5,?7 WHERE unixepoch() BETWEEN ?7 AND ?7+30
                  AND EXISTS({ADMIN} AND s.expires>=?7+300)
                  ON CONFLICT(owner,device,resource) DO UPDATE SET invite=?4,approval_session=?5,opened=?7,
                    closed=0,uses=0,ticket=NULL,marker=NULL
                  WHERE ?7>catalog_windows.opened AND ?7>catalog_windows.closed
                    AND (catalog_windows.closed>0 OR catalog_windows.opened+300<=?7 OR NOT EXISTS(
                      SELECT 1 FROM sessions WHERE session_hash=catalog_windows.approval_session
                      AND owner=?1 AND revoked=0 AND expires>unixepoch()))
                  RETURNING opened");
                if db
                    .prepare(&sql)
                    .bind(&args)?
                    .first::<u64>(Some("opened"))
                    .await?
                    != Some(c.issued)
                {
                    return denied();
                }
            }
            Change::Stop(at) => {
                let Some(tag) = marker() else { return denied() };
                args.push((at as f64).into());
                args.push(tag.as_str().into());
                let sql=format!("UPDATE catalog_windows SET closed=?7,marker=?9
                   WHERE owner=?1 AND device=?2 AND resource=?3 AND invite=?4 AND opened=?8 AND closed=0
                   AND unixepoch() BETWEEN ?7 AND ?7+30 AND opened+300>unixepoch()
                   AND EXISTS({ADMIN}) RETURNING opened,uses");
                let stop = db.prepare(&sql).bind(&args)?;
                let retire=db.prepare("UPDATE catalog_grants SET state='denied',approved_until=NULL,approval_session=NULL
                   WHERE owner=?1 AND device=?2 AND resource=?3 AND state IN ('approved','collected')
                   AND EXISTS(SELECT 1 FROM catalog_windows w WHERE w.owner=?1 AND w.device=?2 AND w.resource=?3
                     AND w.marker=?4 AND w.closed>0 AND w.ticket=catalog_grants.ticket
                     AND w.approval_session=catalog_grants.approval_session AND catalog_grants.issued>=w.opened)")
                    .bind(&[owner.into(),q.device.as_str().into(),resource.into(),tag.as_str().into()])?;
                let rows = db.batch(vec![stop, retire]).await?;
                if rows.len() != 2 || rows[0].results::<Stamp>()?.len() != 1 {
                    return denied();
                }
            }
            _ => return denied(),
        }
        args.truncate(6);
    }
    let sql=format!("SELECT coalesce(w.opened,0) AS opened,coalesce(w.uses,0) AS uses
      FROM (SELECT 1) LEFT JOIN catalog_windows w ON w.owner=?1 AND w.device=?2 AND w.resource=?3 AND w.invite=?4
      AND w.closed=0 AND unixepoch()>=w.opened AND w.opened+300>unixepoch()
      AND EXISTS(SELECT 1 FROM sessions x WHERE x.session_hash=w.approval_session AND x.owner=?1
        AND x.revoked=0 AND x.issued<=unixepoch() AND x.expires>=w.opened+300)
      WHERE EXISTS({ADMIN})");
    let Some(stamp) = db.prepare(&sql).bind(&args)?.first::<Stamp>(None).await? else {
        return denied();
    };
    Response::from_json(&Info {
        owner: owner.into(),
        session_id: session.into(),
        resource: resource.into(),
        invite: q.window_for,
        device: q.device,
        opened: stamp.opened,
        uses: stamp.uses,
    })
}

// Check eligibility and the device-wide cooldown in the same D1 snapshot.
// A missing or closed window is normal. A revoked enrollment is not.
pub(super) async fn status(
    env: &Env,
    origin: &str,
    resource: &str,
    body: &[u8],
) -> Result<Response> {
    let Ok(q) = serde_json::from_slice::<windows::Query>(body) else {
        return denied();
    };
    if body.first() != Some(&b'{')
        || !q.valid(origin, resource, catalog::timestamp())
        || !enabled(env, &q.owner)
    {
        return denied();
    }
    #[derive(Deserialize)]
    struct Row {
        at: u64,
        opened: u64,
        uses: u8,
        busy_until: u64,
    }
    let Some(row)=env.d1("DB")?.prepare(
        "SELECT unixepoch() AS at,coalesce(w.opened,0) AS opened,coalesce(w.uses,0) AS uses,
                coalesce(g.expires,0) AS busy_until
         FROM devices d JOIN accounts a ON a.id=d.owner
         LEFT JOIN catalog_grants g ON g.owner=d.owner AND g.device=d.device AND g.expires>unixepoch()
         LEFT JOIN catalog_windows w ON w.owner=d.owner AND w.device=d.device AND w.resource=?3
           AND w.closed=0 AND w.opened<=unixepoch() AND unixepoch()<w.opened+300
           AND EXISTS(SELECT 1 FROM sessions s WHERE s.owner=w.owner AND s.session_hash=w.approval_session
             AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>=w.opened+300)
           AND EXISTS(SELECT 1 FROM catalog_invites i WHERE i.owner=w.owner AND i.device=w.device
             AND i.resource=w.resource AND i.invite=w.invite AND i.state='used')
         WHERE d.owner=?1 AND d.device=?2 AND d.public_key=?4 AND d.revoked=0
           AND a.disabled=0 AND a.public_key<>d.public_key
           AND EXISTS(SELECT 1 FROM catalog_invites i WHERE i.owner=d.owner AND i.device=d.device
             AND i.resource=?3 AND i.state='used')"
    ).bind(&[q.owner.as_str().into(),q.device.as_str().into(),resource.into(),q.public_key.as_str().into()])?
     .first::<Row>(None).await? else {return denied()};
    let view = windows::Snapshot {
        binding: q.binding(),
        at: row.at,
        opened: row.opened,
        uses: row.uses,
        busy_until: row.busy_until,
    };
    if !view.matches(&q, catalog::timestamp()) {
        return denied();
    }
    Response::from_json(&view)
}

pub(super) async fn request(
    env: &Env,
    origin: &str,
    target: &Target,
    body: &[u8],
) -> Result<Response> {
    if env.var("GRANT_WINDOWS").is_err() {
        return Response::error("Not found", 404);
    }
    let Ok(shape) = serde_json::from_slice::<serde_json::Value>(body) else {
        return denied();
    };
    if !shape.is_object()
        || !shape["claim"].is_object()
        || !shape["claim"]["target"].is_object()
        || shape["claim"].get("generation").is_some()
    {
        return denied();
    }
    let at = catalog::timestamp();
    let (c, public, opened, uses) = if shape.get("opened").is_some() || shape.get("uses").is_some()
    {
        let Ok(r) = serde_json::from_slice::<windows::BoundRequest>(body) else {
            return denied();
        };
        if env
            .var("GRANT_WINDOW_STATUS")
            .ok()
            .is_none_or(|v| v.to_string() != "catalog-test")
            || !r.valid(origin, at)
        {
            return denied();
        }
        (r.claim, r.public_key, r.opened, r.uses)
    } else {
        let Ok(r) = serde_json::from_slice::<grants::Request>(body) else {
            return denied();
        };
        if !windows::valid(origin, &r, at) {
            return denied();
        }
        (r.claim, r.public_key, 0, 0)
    };
    if c.target != *target || !enabled(env, &c.owner) {
        return denied();
    }
    let db = env.d1("DB")?;
    let resource = target.resource(origin);
    let Some(tag) = marker() else { return denied() };
    let args = [
        c.owner.as_str().into(),
        c.device.as_str().into(),
        resource.as_str().into(),
        c.ticket.as_str().into(),
        (c.issued as f64).into(),
        tag.as_str().into(),
        public.as_str().into(),
        (opened as f64).into(),
        (uses as f64).into(),
    ];
    let spend=db.prepare("UPDATE catalog_windows SET ticket=?4,marker=?6,uses=uses+1
      WHERE owner=?1 AND device=?2 AND resource=?3 AND closed=0 AND uses<2 AND (ticket IS NULL OR ticket<>?4)
      AND (?8=0 OR (opened=?8 AND uses=?9 AND unixepoch()<?5+15))
      AND unixepoch() BETWEEN ?5 AND ?5+30 AND ?5>=opened AND unixepoch()<opened+300
      AND NOT EXISTS(SELECT 1 FROM catalog_grants WHERE owner=?1 AND device=?2 AND expires>unixepoch())
      AND EXISTS(SELECT 1 FROM accounts a JOIN sessions s ON s.owner=a.id JOIN devices d ON d.owner=a.id
        JOIN catalog_invites i ON i.owner=d.owner AND i.device=d.device
        WHERE a.id=?1 AND d.device=?2 AND i.resource=?3 AND i.state='used' AND i.invite=catalog_windows.invite
        AND s.session_hash=catalog_windows.approval_session AND d.public_key=?7 AND a.public_key<>?7
        AND s.issued<=unixepoch() AND s.expires>=catalog_windows.opened+300
        AND s.revoked=0 AND a.disabled=0 AND d.revoked=0)").bind(&args)?;
    let grant=db.prepare("INSERT INTO catalog_grants(owner,device,ticket,resource,issued,expires,state,approval_session,approved_until)
        SELECT owner,device,?4,resource,?5,?5+180,'approved',approval_session,MIN(opened+300,unixepoch()+60)
        FROM catalog_windows WHERE owner=?1 AND device=?2 AND resource=?3 AND ticket=?4 AND marker=?6 AND closed=0
        ON CONFLICT(owner,device) DO UPDATE SET ticket=?4,resource=?3,issued=?5,expires=?5+180,state='approved',
          approval_session=excluded.approval_session,approved_until=excluded.approved_until
        WHERE catalog_grants.expires<=unixepoch() RETURNING ticket").bind(&args[..6])?;
    #[derive(Deserialize)]
    struct Saved {
        ticket: String,
    }
    let rows = db.batch(vec![spend, grant]).await?;
    if rows.len() != 2 {
        return denied();
    }
    let saved = rows[1].results::<Saved>()?;
    if saved.len() != 1 || saved[0].ticket != c.ticket {
        return denied();
    }
    catalog::receipt(&c, "approved")
}
