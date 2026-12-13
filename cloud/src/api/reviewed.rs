//! Separate, disabled-by-default paid authority. Only the server can call the
//! private Worker. A spent request stays spent on cancellation or timeout.
use super::{
    catalog::{admit, receipt, timestamp},
    *,
};
use crate::grants::{self, Claim, Decision, Generation, Pickup, Target};
use devkey_catalog_routes::stream;
use futures_util::StreamExt;
use zeroize::Zeroizing;

const REQUEST: &str = "/v1/streams/request";
const NEXT: &str = "/v1/streams/next";
const DECIDE: &str = "/v1/streams/decide";
const COLLECT: &str = "/v1/streams/collect";
#[derive(Deserialize)]
struct Pending {
    owner: String,
    device: String,
    ticket: String,
    issued: u64,
    details: String,
}

fn scope(c: &Claim, origin: &str, target: &Target, model: &str) -> Option<String> {
    if &c.target != target || !c.valid(origin, timestamp()) || c.generation.as_ref()?.model != model
    {
        return None;
    }
    c.stream_resource(origin)
}
pub(super) async fn handle(
    mut req: Request,
    env: &Env,
    origin: &str,
    path: &str,
) -> Result<Response> {
    if !matches!(path, REQUEST | NEXT | DECIDE | COLLECT)
        || req.method() != Method::Post
        || req.url()?.as_str() != format!("{origin}{path}")
        || env
            .var("REVIEW_STATE")
            .ok()
            .is_none_or(|s| s.to_string() != "paid-once")
    {
        return Response::error("Not found", 404);
    }
    let (size, hash) = match admit(
        &req,
        env,
        origin,
        matches!(path, NEXT | DECIDE),
        4096,
        "REVIEW_LIMIT",
    )
    .await?
    {
        Ok(v) => v,
        Err(r) => return Ok(r),
    };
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
    let body = Zeroizing::new(req.bytes().await?);
    if size != body.len() {
        return denied();
    }
    if path != NEXT {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) else {
            return denied();
        };
        if !v["claim"]["generation"].is_object() || !v["claim"]["target"].is_object() {
            return denied();
        }
    }
    let db = env.d1("DB")?;
    match path {
        REQUEST => {
            let Ok(r) = serde_json::from_slice::<grants::Request>(&body) else {
                return denied();
            };
            let c = &r.claim;
            let Some(resource) = scope(c, origin, &target, &model) else {
                return denied();
            };
            if !r.valid(origin, timestamp()) {
                return denied();
            }
            let details = Zeroizing::new(serde_json::to_string(&c.generation)?);
            let added=db.prepare("INSERT INTO review_requests(owner,device,ticket,resource,issued,expires,state,details)
              SELECT d.owner,d.device,?3,?4,?5,?5+180,'pending',?7 FROM devices d JOIN accounts a ON a.id=d.owner
              JOIN review_access x ON x.owner=d.owner AND x.device=d.device
              WHERE d.owner=?1 AND d.device=?2 AND d.public_key=?6 AND x.enabled=1 AND a.disabled=0
              AND d.revoked=0 AND d.public_key<>a.public_key AND unixepoch() BETWEEN ?5 AND ?5+30
              ON CONFLICT(owner,device) DO UPDATE SET ticket=excluded.ticket,resource=excluded.resource,
                issued=excluded.issued,expires=excluded.expires,state='pending',details=excluded.details,approval_session=NULL,approved_until=NULL
              WHERE review_requests.expires<=unixepoch() RETURNING ticket")
              .bind(&[c.owner.as_str().into(),c.device.as_str().into(),c.ticket.as_str().into(),resource.as_str().into(),(c.issued as f64).into(),
                  r.public_key.as_str().into(),details.as_str().into()])?.first::<String>(Some("ticket")).await?;
            if added.as_ref() != Some(&c.ticket) {
                return denied();
            }
            receipt(c, "pending")
        }
        NEXT => {
            if *body != b"{}" {
                return denied();
            }
            let Some(p)=db.prepare("SELECT g.owner,g.device,g.ticket,g.issued,g.details FROM sessions s
              JOIN accounts a ON a.id=s.owner JOIN review_requests g ON g.owner=s.owner
              JOIN devices d ON d.owner=g.owner AND d.device=g.device JOIN review_access x ON x.owner=g.owner AND x.device=g.device
              WHERE s.session_hash=?1 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()
              AND a.disabled=0 AND d.revoked=0 AND x.enabled=1 AND g.state='pending' AND g.issued<=unixepoch()
              AND g.expires>unixepoch() ORDER BY g.issued,g.device LIMIT 1").bind(&[hash.as_str().into()])?.first::<Pending>(None).await? else{return denied()};
            let generation = serde_json::from_str::<Generation>(&p.details)?;
            let c = Claim {
                owner: p.owner,
                device: p.device,
                ticket: p.ticket,
                issued: p.issued,
                target: target.clone(),
                generation: Some(generation),
            };
            let Some(resource) = scope(&c, origin, &target, &model) else {
                return denied();
            };
            if !current(&db, &c, &resource, "pending").await? {
                return denied();
            }
            Response::from_json(&c)
        }
        DECIDE => {
            let Ok(d) = serde_json::from_slice::<Decision>(&body) else {
                return denied();
            };
            let c = &d.claim;
            let Some(resource) = scope(c, origin, &target, &model) else {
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
            if !d.valid(origin, &public, &label, timestamp()) {
                return denied();
            }
            let state = if d.approve { "approved" } else { "denied" };
            let saved=db.prepare("UPDATE review_requests SET state=?6,details=NULL,approval_session=?7,
               approved_until=MIN(expires,unixepoch()+60,(SELECT expires FROM sessions WHERE session_hash=?7))
               WHERE owner=?1 AND device=?2 AND ticket=?3 AND resource=?4 AND issued=?5 AND state='pending'
               AND issued<=unixepoch() AND expires>unixepoch()
               AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner JOIN sessions s ON s.owner=a.id
                 JOIN review_access x ON x.owner=d.owner AND x.device=d.device WHERE d.owner=?1 AND d.device=?2
                 AND d.revoked=0 AND x.enabled=1 AND a.disabled=0 AND a.public_key=?8 AND s.session_hash=?7
                 AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch()) RETURNING ticket")
              .bind(&[c.owner.as_str().into(),c.device.as_str().into(),c.ticket.as_str().into(),resource.as_str().into(),
               (c.issued as f64).into(),state.into(),hash.as_str().into(),public.as_str().into()])?.first::<String>(Some("ticket")).await?;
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
            let Some(resource) = scope(c, origin, &target, &model) else {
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
            let seed = Zeroizing::new(env.secret("REVIEW_SEED")?.to_string());
            let Some(key) = grants::key(&seed) else {
                return denied();
            };
            let gateway = env.service("REVIEW_GATEWAY_SERVICE")?;
            let Some(until)=db.prepare("UPDATE review_requests SET state='spent' WHERE owner=?1 AND device=?2 AND ticket=?3
              AND resource=?4 AND issued=?5 AND state='approved' AND issued<=unixepoch() AND expires>unixepoch()
              AND approved_until>unixepoch() AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner
                JOIN sessions s ON s.owner=d.owner JOIN review_access x ON x.owner=d.owner AND x.device=d.device
                WHERE d.owner=?1 AND d.device=?2 AND d.revoked=0 AND a.disabled=0 AND x.enabled=1
                AND s.session_hash=review_requests.approval_session AND s.revoked=0 AND s.issued<=unixepoch() AND s.expires>unixepoch())
              RETURNING approved_until")
              .bind(&[c.owner.as_str().into(),c.device.as_str().into(),c.ticket.as_str().into(),resource.as_str().into(),(c.issued as f64).into()])?
              .first::<u64>(Some("approved_until")).await? else{return denied()};
            let start = timestamp();
            let Some((token, wire)) = grants::stream_dispatch(origin, c, &key, start, until) else {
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
