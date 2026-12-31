//! Optional issuer for a single read-only pool. D1 selects the owner from
//! a live session for both review and decision. No bearer token is stored.
mod cosign;
use super::*;
use crate::grants::{self, Claim, Decision, Pickup, Receipt, Target, workload};
use zeroize::Zeroizing;
const WINDOW_STATUS: &str = "/v1/grants/window-status";
const WINDOW: &str = "/v1/grants/window-request";
const CLIENTS: &str = "/v1/grants/clients";
const INVITE: &str = "/v1/grants/invite";
const ENROLL: &str = "/v1/grants/enroll";
const REQUEST: &str = "/v1/grants/request";
const NEXT: &str = "/v1/grants/next";
const DECIDE: &str = "/v1/grants/decide";
const STATUS: &str = "/v1/grants/status";
const WATCH: &str = "/v1/grants/watch";
const PICKUP: &str = "/v1/grants/collect";

// Keep the legacy empty request distinct. Malformed lookups must
// never degrade to showing an unrelated request at the head of the queue.
pub(super) fn next_ticket(body: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Lookup {
        ticket: String,
    }
    if body == b"{}" {
        return Some(String::new());
    }
    if !body.starts_with(b"{") {
        return None;
    }
    let lookup = serde_json::from_slice::<Lookup>(body).ok()?;
    grants::id(&lookup.ticket).then_some(lookup.ticket)
}

#[derive(Deserialize)]
struct Pending {
    owner: String,
    device: String,
    ticket: String,
    issued: u64,
}
pub(super) fn receipt(claim: &Claim, state: &str) -> Result<Response> {
    Response::from_json(&Receipt {
        ticket: claim.ticket.clone(),
        state: state.into(),
    })
}
pub(super) fn timestamp() -> u64 {
    Date::now().as_millis() / 1000
}

// WAG is a second factor at submission. A change to the pinned trust
// document must also stop an in-flight approval or pickup.
async fn admitted(
    db: &D1Database,
    site: &str,
    c: &Claim,
    policy: Option<&str>,
    exchange: bool,
) -> Result<bool> {
    let Some(config) = policy else {
        return Ok(true);
    };
    let expected = if exchange {
        workload::access_binding(site, c, config)
    } else {
        workload::binding(site, c, config)
    };
    Ok(db
        .prepare(
            "SELECT binding FROM catalog_workloads WHERE binding=?1 AND retain_until>unixepoch()",
        )
        .bind(&[expected.as_str().into()])?
        .first::<String>(Some("binding"))
        .await?
        == Some(expected))
}

async fn reserve(
    db: &D1Database,
    p: &workload::Proof<'_>,
    stamp: &workload::Reservation,
) -> Result<bool> {
    let c = &p.claim;
    // Spend the assertion before creating any authority. A lost reply or
    // failed second write may burn an assertion but never enable replay.
    db.prepare("DELETE FROM catalog_workloads WHERE retain_until<=unixepoch()")
        .run()
        .await?;
    let reserved=db.prepare("INSERT INTO catalog_workloads(replay,binding,retain_until)
        SELECT ?1,?2,MAX(?3,?4+180) FROM devices d JOIN accounts a ON a.id=d.owner
        WHERE d.owner=?5 AND d.device=?6 AND d.public_key=?7 AND d.revoked=0
        AND a.disabled=0 AND a.public_key<>d.public_key AND a.public_key<>?8
        AND unixepoch() BETWEEN ?4 AND ?4+30 AND unixepoch()<?3
        AND NOT EXISTS(SELECT 1 FROM catalog_grants g WHERE g.owner=d.owner AND g.device=d.device AND g.expires>unixepoch())
        ON CONFLICT DO NOTHING RETURNING replay")
        .bind(&[stamp.replay.as_str().into(),stamp.binding.as_str().into(),(stamp.expires as f64).into(),
            (c.issued as f64).into(),c.owner.as_str().into(),c.device.as_str().into(),p.public_key.as_str().into(),stamp.signer.as_str().into()])?
        .first::<String>(Some("replay")).await?;
    Ok(reserved.as_ref() == Some(&stamp.replay))
}

pub(super) async fn handle(
    mut req: Request,
    env: &Env,
    origin: &str,
    path: &str,
) -> Result<Response> {
    let mode = env.var("GRANT_STATE").ok().map(|v| v.to_string());
    let trust = env.var("GRANT_WAG").ok().map(|v| v.to_string());
    let dual = mode.as_deref() == Some("catalog-team-dual-test");
    let team = dual || mode.as_deref() == Some("catalog-team-test");
    let pin = env.var("GRANT_TEAM").ok().map(|v| v.to_string());
    if team != pin.is_some()
        || (team
            && (!matches!(path, REQUEST | NEXT | DECIDE | STATUS | WATCH | PICKUP)
                || [
                    "GRANT_ENROLLMENT",
                    "GRANT_WINDOWS",
                    "GRANT_INVITERS",
                    "GRANT_CLIENT_MANAGERS",
                    "REVIEW_STATE",
                ]
                .iter()
                .any(|name| env.var(name).is_ok())))
    {
        return Response::error("Not found", 404);
    }
    let exchange = mode.as_deref() == Some("catalog-oauth-test");
    let policy = match (mode.as_deref(), trust.as_deref()) {
        (Some("catalog-test" | "catalog-team-test" | "catalog-team-dual-test"), None) => None,
        (Some("catalog-wag-test" | "catalog-oauth-test"), Some(s))
            if !s.is_empty()
                && s.len() <= 4096
                && !matches!(path, WINDOW | WINDOW_STATUS | INVITE | CLIENTS) =>
        {
            Some(s)
        }
        _ => return Response::error("Not found", 404),
    };
    if exchange && matches!(path, oauth::METADATA | oauth::RESOURCE) {
        return oauth::metadata(&req, origin, path);
    }
    if (path == workload::TOKEN_PATH && !exchange)
        || !matches!(
            path,
            workload::TOKEN_PATH
                | WINDOW_STATUS
                | WINDOW
                | INVITE
                | CLIENTS
                | ENROLL
                | REQUEST
                | NEXT
                | DECIDE
                | STATUS
                | WATCH
                | PICKUP
        )
        || (path == CLIENTS && env.var("GRANT_CLIENT_MANAGERS").is_err())
        || (matches!(path, ENROLL | INVITE | WINDOW | WINDOW_STATUS)
            && env
                .var("GRANT_ENROLLMENT")
                .ok()
                .is_none_or(|s| s.to_string() != "invite-test"))
        || (matches!(path, WINDOW | WINDOW_STATUS)
            && (env.var("GRANT_WINDOWS").is_err() || env.var("GRANT_INVITERS").is_err()))
        || (path == WINDOW_STATUS
            && env
                .var("GRANT_WINDOW_STATUS")
                .ok()
                .is_none_or(|s| s.to_string() != "catalog-test"))
        || (path == WATCH
            && env
                .var("GRANT_WATCH")
                .ok()
                .is_none_or(|s| s.to_string() != "catalog-test"))
        || req.method() != Method::Post
        || req.url()?.as_str() != format!("{origin}{path}")
    {
        return Response::error("Not found", 404);
    }
    let (size, hash) = match admit(
        &req,
        env,
        origin,
        match path {
            CLIENTS | INVITE | NEXT | DECIDE | STATUS => Admission::Session,
            workload::TOKEN_PATH => Admission::Form,
            REQUEST if exchange => Admission::Access,
            _ => Admission::Public,
        },
        if path == workload::TOKEN_PATH || (policy.is_some() && path == REQUEST) {
            6144
        } else {
            2048
        },
        "GRANT_LIMIT",
    )
    .await?
    {
        Ok(v) => v,
        Err(r) => return Ok(r),
    };
    let target = Target {
        gateway: env.var("GRANT_GATEWAY")?.to_string(),
        provider: env.var("GRANT_PROVIDER")?.to_string(),
        environment: env.var("GRANT_ENVIRONMENT")?.to_string(),
        issuer: env.var("GRANT_PUBLIC_KEY")?.to_string(),
    };
    if !target.valid(origin) {
        return Response::error("Issuer unavailable", 503);
    }
    let resource = target.resource(origin);
    if pin.as_ref().is_some_and(|v| v != &resource) {
        return Response::error("Issuer unavailable", 503);
    }
    // All three writes bind ?1=account, ?2=device and ?4=resource.
    // Check membership inside the statement that grants authority, in
    // the same D1 serialization order as the roster deletion trigger.
    let access = if dual {
        let mut sql = format!(
            "AND {} AND {} AND EXISTS(SELECT 1 FROM catalog_team WHERE resource=?4 AND owner=?1 AND scope=?2)",
            grants::team::schema_guard(),
            grants::team::cosign::schema_guard()
        );
        if path != REQUEST {
            sql.push_str(&format!(" AND {} IS NOT NULL", cosign::DEADLINE));
        }
        sql
    } else if team {
        format!(
            "AND {} AND {} AND EXISTS(SELECT 1 FROM catalog_team WHERE resource=?4 AND owner=?1 AND scope IN ('owner',?2))",
            grants::team::cosign::ABSENT,
            grants::team::schema_guard()
        )
    } else {
        format!("AND {}", grants::team::cosign::ABSENT)
    };
    let body = Zeroizing::new(req.bytes().await?);
    if body.len() != size {
        return denied();
    }
    if path == workload::TOKEN_PATH {
        let Some(config) = policy else {
            return denied();
        };
        return oauth::issue(&env.d1("DB")?, origin, &target, config, &body).await;
    }
    if path == WINDOW_STATUS {
        return windows::status(env, origin, &resource, &body).await;
    }
    if path == WINDOW {
        return windows::request(env, origin, &target, &body).await;
    }
    if path == CLIENTS {
        if let Some(query) = grants::clients::Request::parse(&body) {
            return clients::handle(
                env,
                origin,
                &hash,
                &resource,
                query,
                grants::clients::Scope::Registration,
            )
            .await;
        }
        return denied();
    }
    if path == INVITE {
        return invitations::handle(env, origin, &hash, target, &body).await;
    }
    if path == ENROLL {
        return enrollment::handle(env, &body, origin, &resource).await;
    }
    if path == STATUS {
        return status(env, &body, &hash, &resource).await;
    }
    if dual && matches!(path, NEXT | DECIDE) {
        let Ok(shape) = serde_json::from_slice::<serde_json::Value>(&body) else {
            return denied();
        };
        if !shape.is_object() {
            return denied();
        }
        if (path == NEXT && shape.get("cosign_ticket").is_some())
            || (path == DECIDE && shape.get("offer").is_some())
        {
            if path == DECIDE
                && (!shape["offer"]["claim"]["target"].is_object()
                    || shape["offer"]["claim"].get("generation").is_some())
            {
                return denied();
            }
            return cosign::handle(&env.d1("DB")?, origin, &target, &hash, path, &body).await;
        }
    }
    // Serde also accepts positional structs. Reject arrays on the wire.
    if path != NEXT {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else {
            return denied();
        };
        if v["claim"].get("generation").is_some() || !v["claim"]["target"].is_object() {
            return denied();
        }
    }
    let db = env.d1("DB")?;
    match path {
        WATCH => {
            let Ok(proof) = serde_json::from_slice::<grants::Watch>(&body) else {
                return denied();
            };
            let c = &proof.claim;
            if c.target != target || !proof.valid(origin, timestamp()) {
                return denied();
            }
            // One snapshot, no state transition. A subsequent pickup must
            // still check the deciding session, target, device and expiry.
            let Some(state) = db
                .prepare(
                    "SELECT CASE WHEN g.state IN ('pending','denied','collected') THEN g.state
                    WHEN g.state='approved' AND g.approved_until>unixepoch() AND s.revoked=0
                      AND s.issued<=unixepoch() AND s.expires>unixepoch() THEN 'approved'
                    ELSE 'inactive' END AS status
                 FROM catalog_grants g JOIN devices d ON d.owner=g.owner AND d.device=g.device
                 JOIN accounts a ON a.id=g.owner
                 LEFT JOIN sessions s ON s.owner=g.owner AND s.session_hash=g.approval_session
                 WHERE g.owner=?1 AND g.device=?2 AND g.ticket=?3 AND g.resource=?4 AND g.issued=?5
                 AND d.public_key=?6 AND d.revoked=0 AND a.disabled=0 AND a.public_key<>d.public_key
                 AND g.issued<=unixepoch() AND g.expires>unixepoch()",
                )
                .bind(&[
                    c.owner.as_str().into(),
                    c.device.as_str().into(),
                    c.ticket.as_str().into(),
                    resource.as_str().into(),
                    (c.issued as f64).into(),
                    proof.public_key.as_str().into(),
                ])?
                .first::<String>(Some("status"))
                .await?
            else {
                return denied();
            };
            Response::from_json(&grants::WatchReceipt {
                ticket: c.ticket.clone(),
                nonce: proof.nonce,
                state,
            })
        }
        REQUEST => {
            let (c, public_key, deadline) = if exchange {
                let (Some(config), Ok(p)) =
                    (policy, serde_json::from_slice::<grants::Request>(&body))
                else {
                    return denied();
                };
                if p.claim.target != target
                    || !oauth::consume(&db, origin, config, &p, &hash).await?
                {
                    return denied();
                }
                (p.claim, p.public_key, 0)
            } else if let Some(config) = policy {
                let Ok(p) = serde_json::from_slice::<workload::Proof<'_>>(&body) else {
                    return denied();
                };
                let Some(stamp) = p.verify(origin, config, timestamp()) else {
                    return denied();
                };
                if p.claim.target != target || !reserve(&db, &p, &stamp).await? {
                    return denied();
                }
                (p.claim, p.public_key, stamp.expires)
            } else {
                let Ok(proof) = serde_json::from_slice::<grants::Request>(&body) else {
                    return denied();
                };
                if proof.claim.target != target || !proof.valid(origin, timestamp()) {
                    return denied();
                }
                (proof.claim, proof.public_key, 0)
            };
            let added=db.prepare(format!(
                "INSERT INTO catalog_grants(owner,device,ticket,resource,issued,expires,state)
                 SELECT d.owner,d.device,?3,?4,?5,?5+180,'pending'
                 FROM devices d JOIN accounts a ON a.id=d.owner
                 WHERE d.owner=?1 AND d.device=?2 AND d.public_key=?6 AND d.revoked=0 AND a.disabled=0
                 AND a.public_key<>d.public_key AND unixepoch() BETWEEN ?5 AND ?5+30
                 AND (?7=0 OR unixepoch()<?7) {access}
                 ON CONFLICT(owner,device) DO UPDATE SET ticket=excluded.ticket,resource=excluded.resource,
                    issued=excluded.issued,expires=excluded.expires,state='pending',approval_session=NULL,approved_until=NULL
                 WHERE catalog_grants.expires<=unixepoch() RETURNING ticket"
            )).bind(&[c.owner.as_str().into(),c.device.as_str().into(),c.ticket.as_str().into(),
                resource.as_str().into(),(c.issued as f64).into(),public_key.as_str().into(),(deadline as f64).into()])?
              .first::<String>(Some("ticket")).await?;
            if added.as_ref() != Some(&c.ticket) {
                return denied();
            }
            receipt(&c, "pending")
        }
        NEXT => {
            if let Some(query) = grants::history::Query::parse(&body) {
                return history::read(&db, origin, &hash, grants::summary::Queue::Catalog, query)
                    .await;
            }
            if let Some(query) = grants::unclaimed::Query::parse(&body) {
                return summary::unclaimed(&db, origin, &hash, Some(target), query).await;
            }
            if let Some(request) = grants::summary::ListRequest::parse(&body) {
                return summary::list(&db, origin, &hash, Some(&resource), request).await;
            }
            if let Some(request) = grants::summary::CountRequest::parse(&body) {
                return summary::read(&db, origin, &hash, Some(&resource), request).await;
            }
            let Some(ticket) = next_ticket(&body) else {
                return denied();
            };
            let ready = if dual {
                "AND EXISTS(SELECT 1 FROM catalog_cosigns e JOIN sessions rs ON rs.session_hash=e.reviewer_session AND rs.owner=e.reviewer
                 WHERE e.member=g.owner AND e.device=g.device AND e.resource=g.resource AND e.ticket=g.ticket AND e.issued=g.issued
                 AND e.endorsed=1 AND e.revoked=0 AND rs.revoked=0 AND rs.expires>unixepoch())"
            } else {
                ""
            };
            let row=db.prepare(format!(
                "SELECT g.owner,g.device,g.ticket,g.issued FROM sessions s JOIN accounts a ON s.owner=a.id
                 JOIN catalog_grants g ON g.owner=s.owner JOIN devices d ON d.owner=g.owner AND d.device=g.device
                 WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
                 AND a.disabled=0 AND d.revoked=0 AND g.state='pending' AND g.resource=?2 {ready}
                 AND g.issued<=unixepoch() AND g.expires>unixepoch() AND (?3='' OR
                   (g.ticket=?3 AND NOT EXISTS (SELECT 1 FROM catalog_grants other
                    WHERE other.owner=g.owner AND other.ticket=?3 AND other.device<>g.device)))
                 ORDER BY g.issued,g.device LIMIT 1"
            )).bind(&[hash.as_str().into(),resource.as_str().into(),ticket.as_str().into()])?.first::<Pending>(None).await?;
            let Some(p) = row else { return denied() };
            let claim = Claim {
                owner: p.owner,
                device: p.device,
                ticket: p.ticket,
                issued: p.issued,
                generation: None,
                target,
            };
            if !claim.valid(origin, timestamp()) {
                return denied();
            }
            Response::from_json(&claim)
        }
        DECIDE => {
            let Ok(d) = serde_json::from_slice::<Decision>(&body) else {
                return denied();
            };
            let c = &d.claim;
            if c.target != target || !c.valid(origin, timestamp()) {
                return denied();
            }
            let Some(session_id) = sessions::session_id(origin, &hash) else {
                return denied();
            };
            let Some(public)=db.prepare(
                "SELECT a.public_key FROM accounts a JOIN sessions s ON a.id=s.owner
                 WHERE s.session_hash=?1 AND s.owner=?2 AND s.revoked=0 AND s.expires>unixepoch() AND a.disabled=0"
            ).bind(&[hash.as_str().into(),c.owner.as_str().into()])?.first::<String>(Some("public_key")).await? else{return denied()};
            if !d.valid(origin, &public, &session_id, timestamp())
                || (d.approve && !admitted(&db, origin, c, policy, exchange).await?)
            {
                return denied();
            }
            let state = if d.approve { "approved" } else { "denied" };
            let deadline = if dual { cosign::DEADLINE } else { "expires" };
            let saved=db.prepare(format!(
                "UPDATE catalog_grants SET state=?6,approval_session=?7,
                    approved_until=MIN(expires,unixepoch()+60,{deadline},(SELECT expires FROM sessions WHERE session_hash=?7))
                 WHERE owner=?1 AND device=?2 AND ticket=?3 AND resource=?4 AND issued=?5
                 AND state='pending' {access} AND issued<=unixepoch() AND expires>unixepoch()
                 AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner JOIN sessions s ON s.owner=d.owner
                    WHERE d.owner=?1 AND d.device=?2 AND d.revoked=0 AND a.public_key=?8 AND a.disabled=0
                    AND s.session_hash=?7 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch())
                 RETURNING ticket"
            )).bind(&[c.owner.as_str().into(),c.device.as_str().into(),c.ticket.as_str().into(),resource.as_str().into(),
                (c.issued as f64).into(),state.into(),hash.as_str().into(),public.as_str().into()])?
                .first::<String>(Some("ticket")).await?;
            if saved.as_ref() != Some(&c.ticket) {
                return denied();
            }
            receipt(c, state)
        }
        PICKUP => {
            let Ok(p) = serde_json::from_slice::<Pickup>(&body) else {
                return denied();
            };
            let c = &p.claim;
            if c.target != target
                || !c.valid(origin, timestamp())
                || grants::ticket(origin, &p.secret).as_ref() != Some(&c.ticket)
                || !admitted(&db, origin, c, policy, exchange).await?
            {
                return denied();
            }
            let args = [
                c.owner.as_str().into(),
                c.device.as_str().into(),
                c.ticket.as_str().into(),
                resource.as_str().into(),
                (c.issued as f64).into(),
            ];
            let Some(state)=db.prepare(
                "SELECT g.state FROM catalog_grants g JOIN devices d ON d.owner=g.owner AND d.device=g.device
                 JOIN accounts a ON a.id=g.owner WHERE g.owner=?1 AND g.device=?2 AND g.ticket=?3 AND g.resource=?4 AND g.issued=?5
                 AND d.revoked=0 AND a.disabled=0 AND g.issued<=unixepoch() AND g.expires>unixepoch()"
            ).bind(&args)?.first::<String>(Some("state")).await? else{return denied()};
            match state.as_str() {
                "pending" | "denied" => return receipt(c, &state),
                "approved" => {}
                _ => return denied(),
            }
            let seed = Zeroizing::new(env.secret("GRANT_SEED")?.to_string());
            let Some(key) = grants::key(&seed) else {
                return denied();
            };
            if URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes()) != target.issuer {
                return denied();
            }
            // Only the sole winner of this transition may mint the token.
            let Some(until)=db.prepare(format!(
                "UPDATE catalog_grants SET state='collected'
                 WHERE owner=?1 AND device=?2 AND ticket=?3 AND resource=?4 AND issued=?5 AND state='approved' {access}
                 AND issued<=unixepoch() AND expires>unixepoch() AND approved_until>unixepoch()
                 AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner JOIN sessions s ON s.owner=d.owner
                   WHERE d.owner=?1 AND d.device=?2 AND d.revoked=0 AND a.disabled=0 AND s.revoked=0
                   AND s.session_hash=catalog_grants.approval_session AND s.issued<=unixepoch() AND s.expires>unixepoch())
                 RETURNING approved_until"
            )).bind(&args)?.first::<u64>(Some("approved_until")).await? else{return denied()};
            let Some(token) = grants::token(origin, c, &key, timestamp(), until) else {
                return denied();
            };
            Response::from_json(&token.as_str())
        }
        _ => denied(),
    }
}

// Only the deciding session may inspect this receipt. Withdrawal and
// pickup compete for the same approved row. A collected token can remain
// usable on snapshot gateways, so never claim it has been cancelled.
async fn status(env: &Env, body: &[u8], hash: &str, resource: &str) -> Result<Response> {
    let Ok(q) = serde_json::from_slice::<grants::ReviewStatus>(body) else {
        return denied();
    };
    if body.first() != Some(&b'{') || !q.current(timestamp()) {
        return denied();
    }
    let db = env.d1("DB")?;
    let args = [
        q.ticket.as_str().into(),
        q.device.as_str().into(),
        (q.issued as f64).into(),
        hash.into(),
        resource.into(),
    ];
    if q.withdraw {
        let changed = db.prepare(
            "UPDATE catalog_grants SET state='denied',approved_until=NULL
             WHERE ticket=?1 AND device=?2 AND issued=?3 AND approval_session=?4 AND resource=?5
             AND state='approved' AND issued<=unixepoch() AND expires>unixepoch() AND approved_until>unixepoch()
             AND EXISTS(SELECT 1 FROM sessions s JOIN accounts a ON a.id=s.owner
               WHERE s.owner=catalog_grants.owner AND s.session_hash=?4 AND s.revoked=0 AND a.disabled=0
               AND s.issued<=unixepoch() AND s.expires>unixepoch()) RETURNING ticket"
        ).bind(&args)?.first::<String>(Some("ticket")).await?;
        if changed.as_ref() == Some(&q.ticket) {
            return Response::from_json(&Receipt {
                ticket: q.ticket,
                state: "withdrawn".into(),
            });
        }
    }
    let Some(state) = db.prepare(
        "SELECT CASE WHEN g.state='collected' THEN 'collected'
           WHEN g.state='denied' THEN 'denied'
           WHEN d.revoked=0 AND g.approved_until>unixepoch() THEN 'approved'
           ELSE 'inactive' END AS status FROM catalog_grants g
         JOIN sessions s ON s.owner=g.owner AND s.session_hash=g.approval_session
         JOIN accounts a ON a.id=g.owner JOIN devices d ON d.owner=g.owner AND d.device=g.device
         WHERE g.ticket=?1 AND g.device=?2 AND g.issued=?3 AND g.approval_session=?4 AND g.resource=?5
         AND g.issued<=unixepoch() AND g.expires>unixepoch() AND g.state IN ('approved','denied','collected')
         AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch() AND a.disabled=0"
    ).bind(&args)?.first::<String>(Some("status")).await? else {return denied()};
    Response::from_json(&Receipt {
        ticket: q.ticket,
        state,
    })
}

pub(super) enum Admission {
    Public,
    Session,
    Form,
    Access,
}

pub(super) async fn admit(
    req: &Request,
    env: &Env,
    origin: &str,
    admission: Admission,
    limit_size: usize,
    rate: &str,
) -> Result<std::result::Result<(usize, String), Response>> {
    let headers = req.headers();
    for h in [
        "origin",
        "cookie",
        "proxy-authorization",
        "content-encoding",
        "transfer-encoding",
        "upgrade",
        "x-http-method-override",
    ] {
        if headers.has(h)? {
            return Ok(Err(denied()?));
        }
    }
    let size = headers
        .get("content-length")?
        .and_then(|n| n.parse::<usize>().ok());
    if !size.is_some_and(|n| (1..=limit_size).contains(&n))
        || headers.get("content-type")?.as_deref()
            != Some(if matches!(admission, Admission::Form) {
                "application/x-www-form-urlencoded"
            } else {
                "application/json"
            })
    {
        return Ok(Err(denied()?));
    }
    let Some(ip) = headers
        .get("cf-connecting-ip")?
        .and_then(|v| limit::key(origin, &v))
    else {
        return Ok(Err(denied()?));
    };
    if !env.rate_limiter(rate)?.limit(ip).await?.success {
        return Ok(Err(Response::error("Rate limited", 429)?));
    }
    let hash = if matches!(admission, Admission::Session | Admission::Access) {
        let raw = Zeroizing::new(headers.get("authorization")?.unwrap_or_default());
        let Some(hash) = raw.strip_prefix("Bearer ").and_then(|s| {
            if matches!(admission, Admission::Access) {
                workload::access_id(s)
            } else {
                session_hash(origin, s)
            }
        }) else {
            return Ok(Err(denied()?));
        };
        hash
    } else {
        if headers.has("authorization")? {
            return Ok(Err(denied()?));
        }
        String::new()
    };
    Ok(Ok((size.unwrap_or_default(), hash)))
}
