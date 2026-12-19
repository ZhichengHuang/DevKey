mod catalog;
mod enrollment;
mod invitations;
mod oauth;
mod reviewed;
mod summary;
mod windows;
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
    if path.starts_with("/v1/streams/") {
        if env.var("GRANT_WAG").is_ok()
            || env.var("GRANT_STATE").is_ok_and(|v| {
                matches!(
                    v.to_string().as_str(),
                    "catalog-wag-test" | "catalog-oauth-test"
                )
            })
        {
            return Response::error("Not found", 404);
        }
        return reviewed::handle(req, &env, &origin, &path).await;
    }
    if path.starts_with("/v1/grants/")
        || matches!(
            path.as_str(),
            grants::workload::TOKEN_PATH | oauth::METADATA | oauth::RESOURCE
        )
    {
        return catalog::handle(req, &env, &origin, &path).await;
    }
    if req.method() != Method::Post
        || url.query().is_some()
        || !matches!(
            path.as_str(),
            "/v1/register"
                | "/v1/session"
                | "/v1/me"
                | "/v1/logout"
                | "/v1/logout-all"
                | "/v1/sessions"
                | "/v1/revoke-session"
                | "/v1/logout-others"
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
            if path != "/v1/revoke-session" && body != b"{}" {
                return Response::error("No parameters accepted", 400);
            }
            let Some(hash) = req.headers().get("authorization")?.and_then(|value| {
                value
                    .strip_prefix("Bearer ")
                    .and_then(|token| session_hash(&origin, token))
            }) else {
                return denied();
            };
            if path == "/v1/sessions" {
                return inventory(&db, &origin, &hash).await;
            }
            if path == "/v1/revoke-session" {
                let Ok(target) = serde_json::from_slice::<sessions::Revoke>(&body) else {
                    return Response::error("Invalid selection", 400);
                };
                if !sessions::valid_id(&target.session_id) {
                    return Response::error("Invalid selection", 400);
                }
                let active = rows(&db, &hash).await?;
                if active.is_empty() {
                    return denied();
                }
                let Some(row) = active.iter().find(|r| {
                    r.session_hash != hash
                        && sessions::session_id(&origin, &r.session_hash).as_ref()
                            == Some(&target.session_id)
                }) else {
                    return stale();
                };
                if !revoke_others(&db, &hash, Some(&row.session_hash)).await? {
                    return stale();
                }
                return inventory(&db, &origin, &hash).await;
            }
            if path == "/v1/logout-others" {
                revoke_others(&db, &hash, None).await?;
                return inventory(&db, &origin, &hash).await;
            }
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

fn stale() -> Result<Response> {
    Response::error("Refresh session list", 409)
}

#[derive(Deserialize)]
struct Row {
    owner: String,
    session_hash: String,
    issued: u64,
    expires: u64,
    active_sessions: u64,
}

// One snapshot, bounded output, current row first. Never serialize a Row.
async fn rows(db: &D1Database, hash: &str) -> Result<Vec<Row>> {
    db.prepare(
        "SELECT r.owner,r.session_hash,r.issued,r.expires,COUNT(*) OVER () AS active_sessions
        FROM sessions s JOIN accounts a ON s.owner=a.id JOIN sessions r ON r.owner=s.owner
        WHERE s.session_hash=?1 AND s.revoked=0 AND s.expires>unixepoch() AND a.disabled=0
        AND r.revoked=0 AND r.expires>unixepoch()
        ORDER BY (r.session_hash=?1) DESC,r.issued DESC,r.session_hash LIMIT ?2",
    )
    .bind(&[hash.into(), ((sessions::OTHER_LIMIT + 1) as f64).into()])?
    .all()
    .await?
    .results()
}

async fn inventory(db: &D1Database, origin: &str, hash: &str) -> Result<Response> {
    let active = rows(db, hash).await?;
    let Some((first, others)) = active.split_first() else {
        return denied();
    };
    if first.session_hash != hash {
        return denied();
    }
    let entry = |r: &Row| -> Result<sessions::Entry> {
        let session_id = sessions::session_id(origin, &r.session_hash)
            .ok_or_else(|| Error::RustError("Invalid session".into()))?;
        Ok(sessions::Entry {
            session_id,
            issued: r.issued,
            expires: r.expires,
        })
    };
    Response::from_json(&sessions::Inventory {
        account_id: first.owner.clone(),
        active_sessions: first.active_sessions,
        current: entry(first)?,
        others: others.iter().map(entry).collect::<Result<_>>()?,
    })
}

// Selection never authorizes a write. Re-check caller and target in one
// statement, even if either changed after reading the previous inventory.
async fn revoke_others(db: &D1Database, hash: &str, target: Option<&str>) -> Result<bool> {
    let result = db
        .prepare(
            "UPDATE sessions SET revoked=1
        WHERE revoked=0 AND expires>unixepoch() AND session_hash<>?1
        AND (?2='' OR session_hash=?2) AND owner=(
          SELECT s.owner FROM sessions s JOIN accounts a ON s.owner=a.id
          WHERE s.session_hash=?1 AND s.revoked=0 AND s.expires>unixepoch() AND a.disabled=0
        )",
        )
        .bind(&[hash.into(), target.unwrap_or_default().into()])?
        .run()
        .await?;
    Ok(result.meta()?.and_then(|m| m.changes).unwrap_or(0) > 0)
}

// Keep cleanup independent of new traffic, signing keys and the paid switch.
// D1 time, never an event or request timestamp, controls replay retention.
#[event(scheduled)]
async fn expire_reviews(event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    if event.cron() != "* * * * *" || !reviewed::sweeping(&env) {
        return;
    }
    let sweep = async {
        env.d1("DB")?.prepare("DELETE FROM review_requests WHERE expires<=unixepoch() AND ticket IN
          (SELECT ticket FROM review_requests WHERE expires<=unixepoch() ORDER BY expires LIMIT 500)")
          .run().await
    };
    if !sweep.await.is_ok_and(|result| result.success()) {
        worker::wasm_bindgen::throw_str("review cleanup failed")
    }
}
