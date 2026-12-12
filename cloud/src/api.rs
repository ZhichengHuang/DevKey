use super::*;
use worker::*;

#[event(fetch)]
async fn main(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    // Do not return database exceptions or credential-bearing request data.
    let mut response = match route(req, env).await {
        Ok(response) => response,
        Err(_) => Response::error("Account service unavailable", 503)?,
    };
    response.headers_mut().set("Cache-Control", "no-store")?;
    Ok(response)
}

async fn route(mut req: Request, env: Env) -> Result<Response> {
    let origin = env.var("AUDIENCE")?.to_string();
    let url = req.url()?;
    if url.scheme() != "https" || url.origin().ascii_serialization() != origin {
        return Response::error("Wrong deployment", 403);
    }
    let path = req.path();
    if req.method() != Method::Post
        || url.query().is_some()
        || !matches!(
            path.as_str(),
            "/v1/register" | "/v1/session" | "/v1/me" | "/v1/logout" | "/v1/logout-all"
        )
    {
        return Response::error("Not found", 404);
    }
    // Share a budget across the old registration and new login endpoints.
    // Session inspection and revocation do not spend the login budget.
    if matches!(path.as_str(), "/v1/register" | "/v1/session") {
        let Some(key) = req
            .headers()
            .get("CF-Connecting-IP")?
            .and_then(|ip| limit::key(&origin, &ip))
        else {
            return Response::error("Account service unavailable", 503);
        };
        if !env.rate_limiter("AUTH_LIMIT")?.limit(key).await?.success {
            let mut response = Response::error("Too many sign-in attempts", 429)?;
            response.headers_mut().set("Retry-After", "60")?;
            return Ok(response);
        }
    }
    let size = req
        .headers()
        .get("content-length")?
        .and_then(|v| v.parse::<usize>().ok());
    if !matches!(size, Some(1..=2048)) || req.headers().get("content-encoding")?.is_some() {
        return Response::error("Supply a small, sized request", 413);
    }
    let body = req.bytes().await?;
    if Some(body.len()) != size {
        return Response::error("Invalid body size", 400);
    }
    let db = env.d1("DB")?;
    let policy = env
        .var("REGISTRATION")
        .map(|v| v.to_string())
        .unwrap_or_default();
    let now = Date::now().as_millis() / 1000;
    match path.as_str() {
        "/v1/register" => {
            let Ok(reg) = serde_json::from_slice::<Registration>(&body) else {
                return Response::error("Bad registration", 400);
            };
            let Some(id) = reg.account_id(&origin, now) else {
                return denied();
            };
            enroll(&db, &policy, &id, &reg.public_key, now).await?;
            let active = db
                .prepare("SELECT id FROM accounts WHERE id=?1 AND public_key=?2 AND disabled=0")
                .bind(&[id.as_str().into(), reg.public_key.as_str().into()])?
                .first::<String>(Some("id"))
                .await?;
            if active.as_deref() != Some(&id) {
                return denied();
            }
            Response::from_json(&serde_json::json!({"account_id":id}))
        }
        "/v1/session" => {
            let Ok(proof) = serde_json::from_slice::<Login>(&body) else {
                return Response::error("Bad login", 400);
            };
            let Some(id) = proof.account_id(&origin, now) else {
                return denied();
            };
            if proof.enroll {
                enroll(&db, &policy, &id, &proof.public_key, now).await?;
            }
            // One atomic insert verifies the owner is still active, and a UNIQUE
            // constraint consumes this signed commitment only once.
            let inserted = db
                .prepare(
                    "INSERT INTO sessions (session_hash,owner,issued,expires)
                SELECT ?1,id,?2,?3 FROM accounts WHERE id=?4 AND public_key=?5 AND disabled=0
                ON CONFLICT(session_hash) DO NOTHING RETURNING owner",
                )
                .bind(&[
                    proof.session_hash.as_str().into(),
                    (now as f64).into(),
                    ((now + SESSION_SECONDS) as f64).into(),
                    id.as_str().into(),
                    proof.public_key.as_str().into(),
                ])?
                .first::<String>(Some("owner"))
                .await?;
            if inserted.as_deref() != Some(&id) {
                return denied();
            }
            info(&db, &proof.session_hash).await
        }
        _ => {
            if body != b"{}" {
                return Response::error("No parameters accepted", 400);
            }
            let Some(hash) = req.headers().get("authorization")?.and_then(|value| {
                value
                    .strip_prefix("Bearer ")
                    .and_then(|token| session_hash(&origin, token))
            }) else {
                return denied();
            };
            if path == "/v1/me" {
                return info(&db, &hash).await;
            }
            // The owner is always derived from the current, live session. No
            // request parameter can choose another user's row or session.
            let result = db
                .prepare(
                    "UPDATE sessions SET revoked=1 WHERE revoked=0
                AND (?2=1 OR session_hash=?1) AND owner=(
                  SELECT s.owner FROM sessions s JOIN accounts a ON s.owner=a.id
                  WHERE s.session_hash=?1 AND s.revoked=0 AND s.expires>unixepoch() AND a.disabled=0
                )",
                )
                .bind(&[
                    hash.as_str().into(),
                    (if path == "/v1/logout-all" { 1.0 } else { 0.0 }).into(),
                ])?
                .run()
                .await?;
            if result.meta()?.and_then(|m| m.changes).unwrap_or(0) == 0 {
                return denied();
            }
            Response::from_json(&serde_json::json!({"signed_out":true}))
        }
    }
}

fn denied() -> Result<Response> {
    Response::error("Account or session unavailable", 403)
}

async fn enroll(db: &D1Database, policy: &str, id: &str, public_key: &str, now: u64) -> Result<()> {
    // The ID is derived exclusively from this deployment and the verified
    // key. Re-check time at the write, not when the HTTP request arrived.
    let statement = match policy {
        "open" => {
            "INSERT INTO accounts (id, public_key, created) VALUES (?1,?2,?3) ON CONFLICT DO NOTHING"
        }
        "approved" => {
            "INSERT INTO accounts (id, public_key, created)
            SELECT ?1,?2,?3 FROM registration_approvals
            WHERE account_id=?1 AND approved_at<=unixepoch() AND expires>unixepoch()
            ON CONFLICT DO NOTHING"
        }
        _ => return Ok(()),
    };
    db.prepare(statement)
        .bind(&[id.into(), public_key.into(), (now as f64).into()])?
        .run()
        .await?;
    Ok(())
}
async fn info(db: &D1Database, hash: &str) -> Result<Response> {
    let current=db.prepare("SELECT s.owner AS account_id, s.expires,
        (SELECT COUNT(*) FROM sessions r WHERE r.owner=s.owner AND r.revoked=0 AND r.expires>unixepoch()) AS active_sessions
        FROM sessions s JOIN accounts a ON a.id=s.owner
        WHERE s.session_hash=?1 AND s.revoked=0 AND s.expires>unixepoch() AND a.disabled=0")
        .bind(&[hash.into()])?.first::<SessionInfo>(None).await?;
    match current {
        Some(row) => Response::from_json(&row),
        None => denied(),
    }
}
