use super::*;
use crate::grants::invitations::history::{Browse, LIMIT, Page};
use crate::grants::{
    self, Target,
    invitations::{
        self, ActiveCount, Change, Command, DeviceReview, DeviceSet, InspectActive, InspectDevices,
        Lookup, Overview, Record,
    },
};

// Keep the preflight and INSERT predicates identical. A device can have
// several historical invitation rows, but is counted only once.
const ACTIVE: &str = "(SELECT COUNT(DISTINCT i.device) FROM catalog_invites i
    JOIN devices d ON d.owner=i.owner AND d.device=i.device
    WHERE i.owner=?1 AND i.resource=?2 AND i.state='used' AND d.revoked=0)";

// SQLite emits a deterministic [] for no rows. Read one extra entry so
// an oversized set fails closed instead of silently accepting a prefix.
// Only the two SQL parameters for owner and resource appear in this fragment.
fn members_sql() -> String {
    format!(
        "(SELECT json_group_array(device) FROM (
        SELECT DISTINCT i.device AS device FROM catalog_invites i
        JOIN devices d ON d.owner=i.owner AND d.device=i.device
        WHERE i.owner=?1 AND i.resource=?2 AND i.state='used' AND d.revoked=0
        ORDER BY i.device COLLATE BINARY LIMIT {}))",
        invitations::MAX_REVIEW + 1
    )
}

async fn members(
    db: &worker::D1Database,
    owner: &str,
    resource: &str,
    hash: &str,
) -> Result<Option<String>> {
    let sql = format!(
        "SELECT {} AS members FROM sessions s JOIN accounts a ON s.owner=a.id
        WHERE s.session_hash=?3 AND s.owner=?1 AND s.revoked=0 AND s.issued<=unixepoch()
          AND s.expires>unixepoch() AND a.disabled=0",
        members_sql()
    );
    db.prepare(&sql)
        .bind(&[owner.into(), resource.into(), hash.into()])?
        .first::<String>(Some("members"))
        .await
}

#[derive(Deserialize)]
pub(super) struct Account {
    pub(super) owner: String,
    pub(super) public_key: String,
}

pub(super) async fn handle(
    env: &Env,
    site: &str,
    hash: &str,
    target: Target,
    body: &[u8],
) -> Result<Response> {
    let Some(list) = env.var("GRANT_INVITERS").ok() else {
        return Response::error("Not found", 404);
    };
    let Some(session) = sessions::session_id(site, hash) else {
        return denied();
    };
    if body.first() != Some(&b'{') {
        return denied();
    }
    let db = env.d1("DB")?;
    let Some(a)=db.prepare(
        "SELECT a.id AS owner,a.public_key FROM sessions s JOIN accounts a ON s.owner=a.id
         WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch() AND a.disabled=0"
    ).bind(&[hash.into()])?.first::<Account>(None).await? else{return denied()};
    if !invitations::allowed(&list.to_string(), &a.owner) {
        return denied();
    }
    let resource = target.resource(site);
    if let Ok(q) = serde_json::from_slice::<InspectDevices>(body) {
        if q.review_for != resource || !grants::id(&q.nonce) {
            return denied();
        }
        let Some(rows) = members(&db, &a.owner, &resource, hash).await? else {
            return denied();
        };
        let Some(review) =
            DeviceReview::from_members(&a.owner, &session, &resource, &q.nonce, &rows)
        else {
            return denied();
        };
        return Response::from_json(&DeviceSet {
            owner: a.owner,
            session_id: session,
            resource,
            review,
        });
    }
    if let Ok(q) = serde_json::from_slice::<InspectActive>(body) {
        if q.active_for != resource || !grants::id(&q.nonce) {
            return denied();
        }
        #[derive(Deserialize)]
        struct Row {
            active: u32,
        }
        // No authenticated zero for a closed session or disabled account.
        let sql = format!(
            "SELECT {ACTIVE} AS active FROM sessions s JOIN accounts a ON s.owner=a.id
            WHERE s.session_hash=?3 AND s.owner=?1 AND s.revoked=0 AND s.issued<=unixepoch()
              AND s.expires>unixepoch() AND a.disabled=0"
        );
        let Some(row) = db
            .prepare(&sql)
            .bind(&[
                a.owner.as_str().into(),
                resource.as_str().into(),
                hash.into(),
            ])?
            .first::<Row>(None)
            .await?
        else {
            return denied();
        };
        return Response::from_json(&ActiveCount {
            owner: a.owner,
            session_id: session,
            resource,
            nonce: q.nonce,
            active: row.active,
        });
    }
    if let Ok(q) = serde_json::from_slice::<grants::windows::Inspect>(body) {
        return windows::manage(env, &a, &session, &resource, hash, q, None).await;
    }
    if let Ok(q) = serde_json::from_slice::<Browse>(body) {
        if !q.valid() {
            return denied();
        }
        // Anchor and result rows must belong to the very same resource and
        // account. Re-read session liveness in the statement returning data.
        // Equal timestamps are common with batch enrollment.
        let sql=format!(
            "SELECT i.invite,i.issued,i.expires,i.device,
             CASE WHEN d.revoked=1 THEN 'revoked' ELSE 'used' END AS state
             FROM catalog_invites i JOIN devices d ON d.owner=i.owner AND d.device=i.device
             JOIN accounts a ON a.id=i.owner JOIN sessions s ON s.owner=i.owner
             WHERE i.owner=?1 AND i.resource=?2 AND i.state='used'
             AND s.session_hash=?3 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
             AND a.disabled=0 AND (?4='' OR (i.issued,i.invite)<(
                SELECT j.issued,j.invite FROM catalog_invites j JOIN devices k ON k.owner=j.owner AND k.device=j.device
                WHERE j.owner=?1 AND j.resource=?2 AND j.state='used' AND j.invite=?4))
             ORDER BY i.issued DESC,i.invite DESC LIMIT {}",LIMIT+1);
        let mut devices = db
            .prepare(&sql)
            .bind(&[
                a.owner.as_str().into(),
                resource.as_str().into(),
                hash.into(),
                q.devices_after.as_str().into(),
            ])?
            .all()
            .await?
            .results::<Record>()?;
        if !q.devices_after.is_empty() && devices.is_empty() {
            return denied();
        }
        let more = devices.len() > LIMIT;
        devices.truncate(LIMIT);
        return Response::from_json(&Page {
            owner: a.owner,
            session_id: session,
            target,
            devices_after: q.devices_after,
            devices,
            more,
        });
    }
    let lookup = if body == b"{}" {
        String::new()
    } else if let Ok(q) = serde_json::from_slice::<Lookup>(body) {
        if !grants::id(&q.lookup) {
            return denied();
        }
        q.lookup
    } else {
        let Ok(cmd) = serde_json::from_slice::<Command>(body) else {
            return denied();
        };
        if cmd.owner != a.owner
            || !cmd.valid(
                site,
                &a.public_key,
                &session,
                &resource,
                catalog::timestamp(),
            )
        {
            return denied();
        }
        // Recheck the account, exact session and signature lifetime in the
        // write itself. Only constant SQL fragments are interpolated.
        let live="unixepoch() BETWEEN ?4 AND ?4+30 AND EXISTS(
             SELECT 1 FROM sessions s JOIN accounts a ON s.owner=a.id WHERE s.session_hash=?5 AND s.owner=?1
             AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch() AND a.disabled=0 AND a.public_key=?6)";
        let mut args = vec![
            a.owner.as_str().into(),
            resource.as_str().into(),
            cmd.invite.as_str().into(),
            (cmd.issued as f64).into(),
            hash.into(),
            a.public_key.as_str().into(),
        ];
        let sql=match cmd.change{
            Change::Open|Change::Stop(_)=>{
                let q=grants::windows::Inspect{window_for:cmd.invite.clone(),device:cmd.device.clone()};
                return windows::manage(env,&a,&session,&resource,hash,q,Some(&cmd)).await;
            },
            Change::Create | Change::CreateChecked(_) | Change::CreateReviewed(_) => {
                let check=match &cmd.change {
                    Change::CreateReviewed(review) => {
                        // Verify the signed tag, then compare those very same
                        // bytes again in the INSERT to close the read/write gap.
                        let Some(rows)=members(&db,&a.owner,&resource,hash).await? else {return denied()};
                        if DeviceReview::from_members(&a.owner,&session,&resource,&review.nonce,&rows).as_ref()!=Some(review){
                            return denied();
                        }
                        args.push(rows.as_str().into());
                        format!(" AND {}=?7",members_sql())
                    }
                    Change::CreateChecked(count) => {
                        args.push((*count as f64).into());
                        format!(" AND {ACTIVE}=?7")
                    }
                    Change::Create=>String::new(),
                    _=>return denied(),
                };
                format!(
                    "INSERT INTO catalog_invites(owner,resource,invite,issued,expires)
                     SELECT ?1,?2,?3,?4,?4+600 WHERE {live}{check}
                     AND NOT EXISTS(SELECT 1 FROM catalog_invites WHERE owner=?1 AND resource=?2
                       AND state='pending' AND expires>unixepoch())
                     ON CONFLICT(invite) DO NOTHING RETURNING invite")
            },
            Change::Cancel=>format!(
                "UPDATE catalog_invites SET state='cancelled'
                 WHERE owner=?1 AND resource=?2 AND invite=?3 AND state='pending' AND expires>unixepoch()
                 AND {live} RETURNING invite"),
            Change::Revoke=>{
                args.push(cmd.device.as_str().into());
                format!("UPDATE devices SET revoked=1 WHERE owner=?1 AND device=?7 AND revoked=0 AND {live}
                 AND EXISTS(SELECT 1 FROM catalog_invites WHERE owner=?1 AND resource=?2 AND invite=?3
                   AND state='used' AND device=?7) RETURNING ?3 AS invite")
            }
        };
        let changed = db
            .prepare(&sql)
            .bind(&args)?
            .first::<String>(Some("invite"))
            .await?;
        if changed.as_ref() != Some(&cmd.invite) {
            return denied();
        }
        cmd.invite
    };
    // On reopen, prefer an outstanding code. Its private seed cannot be
    // recovered here. Also allow inspection of the latest redeemed device.
    let current=db.prepare(
        "SELECT i.invite,i.issued,i.expires,coalesce(i.device,'') AS device,
         CASE WHEN i.state='pending' AND i.expires<=unixepoch() THEN 'expired'
              WHEN i.state='used' AND d.revoked=1 THEN 'revoked' ELSE i.state END AS state
         FROM catalog_invites i JOIN accounts a ON a.id=i.owner JOIN sessions s ON s.owner=i.owner
         LEFT JOIN devices d ON d.owner=i.owner AND d.device=i.device
         WHERE i.owner=?1 AND i.resource=?2 AND a.disabled=0 AND s.session_hash=?3
         AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
         AND ((?4='' AND ((i.state='pending' AND i.expires>unixepoch()) OR (i.state='used' AND d.revoked=0))) OR (i.invite=?4 AND (i.state<>'used' OR d.device IS NOT NULL)))
         ORDER BY (i.state='pending') DESC,i.issued DESC,i.invite LIMIT 1"
    ).bind(&[a.owner.as_str().into(),resource.as_str().into(),hash.into(),lookup.as_str().into()])?
        .first::<Record>(None).await?;
    if !lookup.is_empty() && current.is_none() {
        return denied();
    }
    Response::from_json(&Overview {
        owner: a.owner,
        session_id: session,
        target,
        current,
    })
}
