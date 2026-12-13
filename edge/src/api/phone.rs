//! D1 is the authority for this route. A single conditional INSERT both
//! checks current enrollment and burns the request ID before provider I/O.
use super::*;
use crate::phone::{resource, valid};
use devkey_protocol::catalog::{CLOUD_PATH, Proof};

fn now() -> u64 {
    Date::now().as_millis() / 1000
}

async fn enrolled(db: &D1Database, proof: &Proof, target: &str) -> Result<Option<String>> {
    db.prepare("SELECT approver FROM phone_access WHERE binding=?1 AND resource=?2 AND enabled=1")
        .bind(&[proof.claim.binding.as_str().into(), target.into()])?
        .first::<String>(Some("approver"))
        .await
}

pub(super) async fn serve(mut req: Request, env: &Env) -> Result<Response> {
    let provider = match env.var("PROVIDER")?.to_string().as_str() {
        "openai" => Provider::Openai,
        "anthropic" => Provider::Anthropic,
        _ => return failure(503),
    };
    let host = env.var("GATEWAY_HOST")?.to_string();
    let Some(target) = resource(&env.var("ENVIRONMENT")?.to_string(), provider, &host) else {
        return failure(503);
    };
    let path = format!("https://{host}{CLOUD_PATH}");
    if req.method() != Method::Post || req.url()?.as_str() != path {
        return Response::error("not found", 404);
    }
    let h = req.headers();
    for name in [
        "cookie",
        "origin",
        "upgrade",
        "authorization",
        "proxy-authorization",
        "x-api-key",
        "api-key",
        "x-goog-api-key",
        "x-browser-use-api-key",
        "xi-api-key",
        "content-encoding",
        "transfer-encoding",
        "x-http-method-override",
        "x-http-method",
        "x-method-override",
    ] {
        if h.has(name)? {
            return Response::error("invalid request", 400);
        }
    }
    let size = h
        .get("content-length")?
        .and_then(|n| n.parse::<usize>().ok());
    if !matches!(size, Some(1..=1024))
        || h.get("content-type")?.as_deref() != Some("application/json")
    {
        return Response::error("invalid request", 400);
    }
    let Some(address) = h
        .get("cf-connecting-ip")?
        .and_then(|ip| crate::ingress_key(&path, &ip))
    else {
        return failure(503);
    };
    if !env
        .rate_limiter("INGRESS_LIMIT")?
        .limit(address)
        .await?
        .success
    {
        return Response::error("too many requests", 429);
    }
    let bytes = Zeroizing::new(req.bytes().await?);
    if Some(bytes.len()) != size {
        return Response::error("invalid request", 400);
    }
    let Ok(proof) = serde_json::from_slice::<Proof>(&bytes) else {
        return failure(403);
    };
    let start = now();
    if !proof.claim.valid_at(start) {
        return failure(403);
    }
    let db = env.d1("PHONE_DB")?;
    let Some(key) = enrolled(&db, &proof, &target).await? else {
        return failure(403);
    };
    if !valid(&proof, &target, &key, now()) {
        return failure(403);
    }
    if !env
        .rate_limiter("CATALOG_LIMIT")?
        .limit("catalog".into())
        .await?
        .success
    {
        return Response::error("too many requests", 429);
    }
    let claim = &proof.claim;
    let result = db
        .prepare(
            "INSERT INTO phone_used (id,deadline)
        SELECT ?1,?2 FROM phone_access WHERE binding=?3 AND resource=?4 AND approver=?5
        AND enabled=1 AND ?2>unixepoch() AND ?2<=unixepoch()+60
        ON CONFLICT(id) DO NOTHING",
        )
        .bind(&[
            claim.id.as_str().into(),
            (claim.deadline as f64).into(),
            claim.binding.as_str().into(),
            target.as_str().into(),
            key.as_str().into(),
        ])?
        .run()
        .await?;
    let dispatch = now();
    if result.meta()?.and_then(|m| m.changes) != Some(1)
        || dispatch < start
        || !claim.valid_at(dispatch)
    {
        return failure(403);
    }
    let page = match read_page(provider, env).await? {
        Ok(page) => page,
        Err(error) => return Ok(error),
    };
    let current = enrolled(&db, &proof, &target).await?;
    let end = now();
    if current.as_deref() != Some(key.as_str()) || end < dispatch || !claim.valid_at(end) {
        return failure(403);
    }
    Response::from_json(&serde_json::json!({"request_id":claim.id,"data":page.data}))
}
