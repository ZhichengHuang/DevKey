//! Separate, disabled-by-default paid authority. Only the server can call the
//! private Worker. A spent request stays spent on cancellation or timeout.
mod finance;
use super::{
    catalog::{Admission, admit, receipt, timestamp},
    *,
};
use crate::grants::{self, Claim, Decision, Pickup, Target};
use crate::inbox::Inbox;
use devkey_catalog_routes::stream;
use futures_util::StreamExt;
use grants::budget::Policy;
use zeroize::Zeroizing;

const REQUEST: &str = "/v1/streams/request";
const NEXT: &str = "/v1/streams/next";
const DECIDE: &str = "/v1/streams/decide";
const STATUS: &str = "/v1/streams/status";
const COLLECT: &str = "/v1/streams/collect";
#[derive(Deserialize)]
struct Pending {
    owner: String,
    device: String,
    ticket: String,
    issued: u64,
    details: String,
}

fn scope(c: &Claim, origin: &str, target: &Target, model: &str, inbox: &Inbox) -> Option<String> {
    if &c.target != target || !c.valid(origin, timestamp()) || c.generation.as_ref()?.model != model
    {
        return None;
    }
    inbox.resource(origin, c)
}
pub(super) async fn handle(
    mut req: Request,
    env: &Env,
    origin: &str,
    path: &str,
) -> Result<Response> {
    let mode = env.var("REVIEW_STATE").ok().map(|v| v.to_string());
    let dual = mode.as_deref() == Some("paid-once-dual");
    let (grant, budget) = match mode.as_deref() {
        Some("paid-once") => (stream::ReviewGrant::Legacy, false),
        Some("paid-once-scoped") => (stream::ReviewGrant::Scoped, false),
        Some("paid-once-budget" | "paid-once-dual") => (stream::ReviewGrant::Scoped, true),
        _ => return Response::error("Not found", 404),
    };
    let clients = path == grants::clients::Scope::PaidText.path();
    if (clients && env.var("REVIEW_CLIENT_MANAGERS").is_err())
        || (!clients && !matches!(path, REQUEST | NEXT | DECIDE | COLLECT | STATUS))
        || req.method() != Method::Post
        || req.url()?.as_str() != format!("{origin}{path}")
    {
        return Response::error("Not found", 404);
    }
    let (size, hash) = match admit(
        &req,
        env,
        origin,
        if clients || matches!(path, NEXT | DECIDE | STATUS) {
            Admission::Session
        } else {
            Admission::Public
        },
        4096,
        "REVIEW_LIMIT",
    )
    .await?
    {
        Ok(v) => v,
        Err(r) => return Ok(r),
    };
    let body = Zeroizing::new(req.bytes().await?);
    if size != body.len() {
        return denied();
    }
    // Status and withdrawal still work if a signing or encryption
    // credential is unavailable. Only the deciding session can use them.
    if path == STATUS {
        return status(env, &body, &hash, dual).await;
    }
    let target = Target {
        gateway: env.var("REVIEW_GATEWAY")?.to_string(),
        environment: env.var("REVIEW_ENVIRONMENT")?.to_string(),
        provider: env.var("REVIEW_PROVIDER")?.to_string(),
        issuer: env.var("REVIEW_PUBLIC_KEY")?.to_string(),
    };
    let model = env.var("REVIEW_MODEL")?.to_string();
    if !target.valid(origin)
        || env
            .var("GRANT_PUBLIC_KEY")
            .ok()
            .is_some_and(|k| k.to_string() == target.issuer)
    {
        return denied();
    }
    // Managing a device permission never opens a request or signs a grant.
    if clients {
        let Some(query) = grants::clients::Request::parse(&body) else {
            return denied();
        };
        return clients::handle(
            env,
            origin,
            &hash,
            &target.resource(origin),
            query,
            grants::clients::Scope::PaidText,
        )
        .await;
    }
    let reviewer = env.var("REVIEW_OWNER").ok().map(|s| s.to_string());
    if dual != reviewer.is_some() || reviewer.as_deref().is_some_and(|id| !grants::id(id)) {
        return denied();
    }
    let reviewer = reviewer.as_deref();
    // Storage and signing are separate authorities. Do not accept the
    // original plaintext configuration after an upgrade.
    let storage = Zeroizing::new(env.secret("REVIEW_STORE_KEY")?.to_string());
    let seed = Zeroizing::new(env.secret("REVIEW_SEED")?.to_string());
    if !sweeping(env)
        || storage == seed
        || storage.as_str() == target.issuer
        || env
            .secret("GRANT_SEED")
            .is_ok_and(|k| Zeroizing::new(k.to_string()) == storage)
        || env
            .var("GRANT_PUBLIC_KEY")
            .is_ok_and(|k| k.to_string() == storage.as_str())
    {
        return denied();
    }
    let Some(inbox) = Inbox::new(&storage) else {
        return denied();
    };
    let db = env.d1("DB")?;
    if let Some(owner) = reviewer
        && matches!(path, NEXT | DECIDE)
    {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else {
            return denied();
        };
        if v.get("finance_ticket").is_some() || v.get("offer").is_some() {
            return finance::Site {
                db: &db,
                origin,
                reviewer: owner,
                target: &target,
                model: &model,
            }
            .handle(&hash, path, &body)
            .await;
        }
    }
    if path != NEXT {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else {
            return denied();
        };
        if !grants::Generation::named_input(&v["claim"]["generation"])
            || !v["claim"]["target"].is_object()
        {
            return denied();
        }
    }
    match path {
        REQUEST => {
            let Ok(r) = serde_json::from_slice::<grants::Request>(&body) else {
                return denied();
            };
            let c = &r.claim;
            let Some(resource) = scope(c, origin, &target, &model, &inbox) else {
                return denied();
            };
            if !r.valid(origin, timestamp()) || reviewer == Some(c.owner.as_str()) {
                return denied();
            }
            let Some(details) = inbox.seal(origin, c) else {
                return denied();
            };
            let Some(policy) = Policy::for_claim(budget, c) else {
                return denied();
            };
            let clear = if dual {
                ",finance=NULL,finance_session=NULL"
            } else {
                ""
            };
            let added=db.prepare(format!("INSERT INTO review_requests(owner,device,ticket,resource,issued,expires,state,details)
              SELECT d.owner,d.device,?3,?4,?5,?5+180,'pending',?7 FROM devices d JOIN accounts a ON a.id=d.owner
              JOIN review_access x ON x.owner=d.owner AND x.device=d.device
              WHERE d.owner=?1 AND d.device=?2 AND d.public_key=?6 AND x.enabled=1 AND a.disabled=0
              AND d.revoked=0 AND d.public_key<>a.public_key AND unixepoch() BETWEEN ?5 AND ?5+30 AND {}
              ON CONFLICT(owner,device) DO UPDATE SET ticket=excluded.ticket,resource=excluded.resource,
                issued=excluded.issued,expires=excluded.expires,state='pending',details=excluded.details,approval_session=NULL,approved_until=NULL{clear}
              WHERE review_requests.expires<=unixepoch() RETURNING ticket",policy.admit(dual)))
              .bind(&[c.owner.as_str().into(),c.device.as_str().into(),c.ticket.as_str().into(),resource.as_str().into(),(c.issued as f64).into(),
                  r.public_key.as_str().into(),details.as_str().into()])?.first::<String>(Some("ticket")).await?;
            if added.as_ref() != Some(&c.ticket) {
                return denied();
            }
            receipt(c, "pending")
        }
        NEXT => {
            if let Some(query) = grants::history::Query::parse(&body) {
                return history::read(&db, origin, &hash, grants::summary::Queue::Paid, query)
                    .await;
            }
            if let Some(query) = grants::unclaimed::Query::parse(&body) {
                return summary::unclaimed(&db, origin, &hash, None, query).await;
            }
            if let Some(request) = grants::summary::ListRequest::parse(&body) {
                return summary::list(&db, origin, &hash, None, request).await;
            }
            if let Some(request) = grants::summary::CountRequest::parse(&body) {
                return summary::read(&db, origin, &hash, None, request).await;
            }
            let Some(ticket) = catalog::next_ticket(&body) else {
                return denied();
            };
            let Some(p)=db.prepare("SELECT g.owner,g.device,g.ticket,g.issued,g.details FROM sessions s
              JOIN accounts a ON a.id=s.owner JOIN review_requests g ON g.owner=s.owner
              JOIN devices d ON d.owner=g.owner AND d.device=g.device JOIN review_access x ON x.owner=g.owner AND x.device=g.device
              WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
              AND a.disabled=0 AND d.revoked=0 AND x.enabled=1 AND g.state='pending' AND g.issued<=unixepoch()
              AND g.expires>unixepoch() AND (?2='' OR g.ticket=?2) ORDER BY g.issued,g.device LIMIT 1").bind(&[hash.as_str().into(),ticket.as_str().into()])?.first::<Pending>(None).await? else{return denied()};
            let mut c = Claim {
                owner: p.owner,
                device: p.device,
                ticket: p.ticket,
                issued: p.issued,
                target: target.clone(),
                generation: None,
            };
            let Some(generation) = inbox.open(origin, &c, &p.details) else {
                return denied();
            };
            c.generation = Some(generation);
            let Some(resource) = scope(&c, origin, &target, &model, &inbox) else {
                return denied();
            };
            if !current(&db, &c, &resource, "pending").await? {
                return denied();
            }
            if let Some(owner) = reviewer {
                if owner == c.owner || Policy::for_claim(true, &c).is_none() {
                    return denied();
                }
                return Response::from_json(&grants::finance::Member {
                    claim: c,
                    finance_reviewer: owner.into(),
                });
            }
            Response::from_json(&c)
        }
        DECIDE => {
            let Ok(d) = serde_json::from_slice::<Decision>(&body) else {
                return denied();
            };
            let c = &d.claim;
            let Some(resource) = scope(c, origin, &target, &model, &inbox) else {
                return denied();
            };
            let Some(label) = sessions::session_id(origin, &hash) else {
                return denied();
            };
            let Some(public) = db
                .prepare("SELECT public_key FROM accounts WHERE id=?1 AND disabled=0")
                .bind(&[c.owner.as_str().into()])?
                .first::<String>(Some("public_key"))
                .await?
            else {
                return denied();
            };
            if d.finance_reviewer.as_deref() != reviewer
                || !d.valid(origin, &public, &label, timestamp())
            {
                return denied();
            }
            let state = if d.approve { "approved" } else { "denied" };
            let mut check = if d.approve {
                let Some(policy) = Policy::for_claim(budget, c) else {
                    return denied();
                };
                policy.admit(dual)
            } else {
                "1".into()
            };
            let mut args = vec![
                c.owner.as_str().into(),
                c.device.as_str().into(),
                c.ticket.as_str().into(),
                resource.as_str().into(),
                (c.issued as f64).into(),
                state.into(),
                hash.as_str().into(),
                public.as_str().into(),
            ];
            let release = if let Some(owner) = reviewer.filter(|_| d.approve) {
                let Some(summary) = grants::finance::Summary::from_claim(c, owner, &resource)
                else {
                    return denied();
                };
                args.push(serde_json::to_string(&summary)?.as_str().into());
                check.push_str(" AND EXISTS(SELECT 1 FROM accounts f JOIN devices d ON d.owner=?1 AND d.device=?2
                    WHERE f.id=json_extract(?9,'$.reviewer') AND f.disabled=0 AND f.public_key<>d.public_key AND f.id<>?1)");
                ",finance=?9,finance_session=NULL"
            } else {
                ""
            };
            let saved=db.prepare(format!("UPDATE review_requests SET state=?6,details=NULL,approval_session=?7{release},
               approved_until=MIN(expires,unixepoch()+60,(SELECT expires FROM sessions WHERE session_hash=?7))
               WHERE owner=?1 AND device=?2 AND ticket=?3 AND resource=?4 AND issued=?5 AND state='pending'
               AND issued<=unixepoch() AND expires>unixepoch() AND {check}
               AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner JOIN sessions s ON s.owner=a.id
                 JOIN review_access x ON x.owner=d.owner AND x.device=d.device WHERE d.owner=?1 AND d.device=?2
                 AND d.revoked=0 AND x.enabled=1 AND a.disabled=0 AND a.public_key=?8 AND s.session_hash=?7
                 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()) RETURNING ticket"))
              .bind(&args)?.first::<String>(Some("ticket")).await?;
            if saved.as_ref() != Some(&c.ticket) {
                return denied();
            }
            receipt(c, state)
        }
        COLLECT => {
            let Ok(p) = serde_json::from_slice::<Pickup>(&body) else {
                return denied();
            };
            let c = &p.claim;
            let Some(resource) = scope(c, origin, &target, &model, &inbox) else {
                return denied();
            };
            if grants::stream_ticket(origin, &p.secret).as_ref() != Some(&c.ticket) {
                return denied();
            }
            for state in ["pending", "denied"] {
                if current(&db, c, &resource, state).await? {
                    return receipt(c, state);
                }
            }
            let Some(key) = grants::key(&seed) else {
                return denied();
            };
            if URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes()) != target.issuer {
                return denied();
            }
            let gateway = env.service("REVIEW_GATEWAY_SERVICE")?;
            let Some(policy) = Policy::for_claim(budget, c) else {
                return denied();
            };
            let mut args = vec![
                c.owner.as_str().into(),
                c.device.as_str().into(),
                c.ticket.as_str().into(),
                resource.as_str().into(),
                (c.issued as f64).into(),
            ];
            if let Some(owner) = reviewer {
                let Some(summary) = grants::finance::Summary::from_claim(c, owner, &resource)
                else {
                    return denied();
                };
                let encoded = serde_json::to_string(&summary)?;
                if finance::waiting(&db, &c.ticket, &encoded).await?
                    && current(&db, c, &resource, "approved").await?
                {
                    return receipt(c, "pending");
                }
                args.push(encoded.as_str().into());
            }
            let Some(until) = db
                .prepare(policy.collect(dual))
                .bind(&args)?
                .first::<u64>(Some("approved_until"))
                .await?
            else {
                return denied();
            };
            let start = timestamp();
            let Some((token, wire)) = grants::stream_dispatch(origin, c, &key, start, until, grant)
            else {
                return denied();
            };
            let headers = Headers::new();
            headers.set("content-type", "application/json")?;
            headers.set(
                "authorization",
                &Zeroizing::new(format!("Bearer {}", token.as_str())),
            )?;
            let mut init = RequestInit::new();
            init.with_method(Method::Post)
                .with_headers(headers)
                .with_redirect(RequestRedirect::Manual)
                .with_body(Some(wire.as_str().into()));
            let req = Request::new_with_init(&c.audience(), &init)?;
            let mut res = gateway.fetch_request(req).await?;
            if res.status_code() != 200
                || res.headers().has("content-encoding")?
                || res.headers().get("content-type")?.as_deref()
                    != Some("text/event-stream; charset=utf-8")
            {
                return denied();
            }
            let mut chunks = res.stream()?;
            let mut bytes = Zeroizing::new(Vec::new());
            while let Some(chunk) = chunks.next().await {
                let chunk = chunk?;
                if chunk.len() > stream::MAX_STREAM - bytes.len() || timestamp() >= until {
                    return denied();
                }
                bytes.extend_from_slice(&chunk);
            }
            let Some(result) = stream::answer(&bytes, &model) else {
                return denied();
            };
            if !current(&db, c, &resource, "spent").await?
                || (dual && !finance::released(&db, &c.ticket).await?)
                || timestamp() < start
                || timestamp() >= until
            {
                return denied();
            }
            Response::from_json(
                &serde_json::json!({"ticket":c.ticket,"answer":serde_json::from_str::<serde_json::Value>(&result)?}),
            )
        }
        _ => denied(),
    }
}

async fn current(db: &D1Database, c: &Claim, resource: &str, state: &str) -> Result<bool> {
    let found=db.prepare("SELECT g.ticket FROM review_requests g JOIN devices d ON d.owner=g.owner AND d.device=g.device
      JOIN accounts a ON a.id=g.owner JOIN review_access x ON x.owner=g.owner AND x.device=g.device
      WHERE g.owner=?1 AND g.device=?2 AND g.ticket=?3 AND g.resource=?4 AND g.issued=?5 AND g.state=?6
      AND d.revoked=0 AND a.disabled=0 AND x.enabled=1 AND g.issued<=unixepoch() AND g.expires>unixepoch()
      AND (?6<>'spent' OR (g.approved_until>unixepoch() AND EXISTS(SELECT 1 FROM sessions s WHERE s.owner=g.owner
          AND s.session_hash=g.approval_session AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch())))")
      .bind(&[c.owner.as_str().into(),c.device.as_str().into(),c.ticket.as_str().into(),resource.into(),(c.issued as f64).into(),state.into()])?
      .first::<String>(Some("ticket")).await?;
    Ok(found.as_ref() == Some(&c.ticket))
}

pub(super) fn sweeping(env: &Env) -> bool {
    env.var("REVIEW_CLEANUP")
        .is_ok_and(|v| v.to_string() == "expired-only")
}

async fn status(env: &Env, body: &[u8], hash: &str, dual: bool) -> Result<Response> {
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
    ];
    if q.withdraw {
        // Same row and exclusive 'approved' transition as collect. No second
        // call may cancel or revive a spent request.
        let clear = if dual {
            ",finance=NULL,finance_session=NULL"
        } else {
            ""
        };
        let updated = db
            .prepare(format!(
                "UPDATE review_requests SET state='denied',details=NULL,approved_until=NULL{clear}
          WHERE ticket=?1 AND device=?2 AND issued=?3 AND approval_session=?4 AND state='approved'
          AND issued<=unixepoch() AND expires>unixepoch() AND approved_until>unixepoch()
          AND EXISTS (SELECT 1 FROM sessions s JOIN accounts a ON a.id=s.owner
          WHERE s.owner=review_requests.owner AND s.session_hash=?4 AND s.revoked=0 AND a.disabled=0
          AND s.issued<=unixepoch() AND s.expires>unixepoch()) RETURNING ticket"
            ))
            .bind(&args)?
            .first::<String>(Some("ticket"))
            .await?;
        if updated.as_ref() == Some(&q.ticket) {
            return Response::from_json(&grants::Receipt {
                ticket: q.ticket,
                state: "withdrawn".into(),
            });
        }
    }
    let progress = if dual {
        "CASE WHEN g.finance IS NULL THEN 'inactive'
            WHEN g.finance_session IS NULL THEN 'awaiting_owner'
            WHEN EXISTS(SELECT 1 FROM sessions f JOIN accounts r ON r.id=f.owner
            WHERE f.session_hash=g.finance_session AND f.owner=json_extract(g.finance,'$.reviewer')
            AND f.revoked=0 AND r.disabled=0 AND f.issued<=unixepoch() AND f.expires>unixepoch()) THEN 'released'
            ELSE 'inactive' END"
    } else {
        "'approved'"
    };
    let Some(state)=db.prepare(format!("SELECT CASE WHEN g.state='spent' THEN 'spent'
        WHEN g.state='denied' THEN 'denied'
        WHEN d.revoked=0 AND x.enabled=1 AND g.approved_until>unixepoch() THEN {progress}
        ELSE 'inactive' END AS status FROM review_requests g
        JOIN sessions s ON s.owner=g.owner AND s.session_hash=g.approval_session
        JOIN accounts a ON a.id=g.owner
        JOIN devices d ON d.owner=g.owner AND d.device=g.device
        JOIN review_access x ON x.owner=g.owner AND x.device=g.device
        WHERE g.ticket=?1 AND g.device=?2 AND g.issued=?3 AND g.approval_session=?4
        AND g.issued<=unixepoch() AND g.expires>unixepoch() AND g.state IN ('approved','denied','spent')
        AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch() AND a.disabled=0"))
        .bind(&args)?.first::<String>(Some("status")).await? else{return denied()};
    Response::from_json(&grants::Receipt {
        ticket: q.ticket,
        state,
    })
}
