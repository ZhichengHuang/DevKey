//! Dedicated single-read pool. No retry or fallback to another authority.
use super::{
    lease::{clock, within},
    *,
};
use crate::Pinned;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

async fn envelope(kv: &KvStore) -> Option<Vec<u8>> {
    within(2500, kv.get("pools").bytes()).await?.ok()?
}

// Read only after successful sk1 authorization. Use the signed gid solely
// for deterministic ranking, never to select an environment or a secret.
fn verified_gid(token: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Grant {
        gid: String,
    }
    let data = B64.decode(token.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Grant>(&data).ok().map(|g| g.gid)
}

fn select_member<'a>(
    env: &Env,
    pool: &'a Pinned,
    gid: &str,
    now: u64,
) -> Option<(&'a str, Zeroizing<String>)> {
    for name in pool.candidates(gid, now)? {
        if let Ok(secret) = env.secret(name) {
            let key = Zeroizing::new(secret.to_string());
            if !valid_key(&key) {
                return None;
            }
            return Some((name, key));
        }
    }
    None
}

async fn recheck(
    store: &KvStore,
    route: &Route,
    token: &str,
    min_snapshot: u64,
    min_time: u64,
) -> std::result::Result<(u64, u64), u16> {
    let (at, _, now) = within(2500, authorize(store, route, token))
        .await
        .ok_or(503u16)??;
    if at < min_snapshot || now < min_time {
        return Err(503);
    }
    Ok((at, now))
}

pub(super) async fn fetch(
    env: &Env,
    revoked: &KvStore,
    route: &Route,
    token: &str,
    first: u64,
    admitted: u64,
) -> Result<Response> {
    let kv = env.kv("POOL_STORE")?;
    let Some(data) = envelope(&kv).await else {
        return failure(503);
    };
    let paid = match env.var("POOL_ALLOW_PAID")?.to_string().as_str() {
        "false" => false,
        "true" => true,
        _ => return failure(503),
    };
    let origin = match route.expected {
        devkey_gateway::Pool::Prod => "prod",
        devkey_gateway::Pool::Test => "test",
    };
    let now = clock();
    if now < admitted {
        return failure(503);
    }
    let Some(pool) = Pinned::load(
        &data,
        &env.var("POOL_SIGNER_ED25519")?.to_string(),
        &env.var("POOL_DOCUMENT_SHA256")?.to_string(),
        route.provider.name(),
        origin,
        now,
        paid,
    ) else {
        return failure(503);
    };
    let Some(gid) = verified_gid(token) else {
        return failure(403);
    };
    let (at, start) = match recheck(revoked, route, token, first, now).await {
        Ok(t) => t,
        Err(code) => return failure(code),
    };
    let Some((name, key)) = select_member(env, &pool, &gid, start) else {
        return failure(503);
    };
    let page = match fetch_key(route.provider, &key).await? {
        Ok(page) => page,
        Err(error) => return Ok(error),
    };
    // A successful upstream response is insufficient. Re-read both stores
    // and re-evaluate the UTC credit date before releasing model IDs.
    let Some(current) = envelope(&kv).await else {
        return failure(503);
    };
    if !pool.unchanged(&current) {
        return failure(503);
    }
    let (_, end) = match recheck(revoked, route, token, at, start).await {
        Ok(t) => t,
        Err(code) => return failure(code),
    };
    let Some((still, active)) = select_member(env, &pool, &gid, end) else {
        return failure(503);
    };
    if name != still || active.as_str() != key.as_str() {
        return failure(503);
    }
    Response::from_json(&page)
}
