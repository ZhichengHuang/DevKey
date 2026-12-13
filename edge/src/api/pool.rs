//! Dedicated single-read pool. No retry or fallback to another authority.
use super::{
    lease::{clock, within},
    *,
};
use crate::{Pinned, cooldown::Scope};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

use devkey_pool_rules::registry::{Head, Policy};

async fn current(env: &Env, route: &Route, registry: bool) -> Result<Option<Pinned>> {
    let paid = match env.var("POOL_ALLOW_PAID")?.to_string().as_str() {
        "false" => false,
        "true" => true,
        _ => return Ok(None),
    };
    let origin = match route.expected {
        devkey_gateway::Pool::Prod => "prod",
        devkey_gateway::Pool::Test => "test",
    };
    let signer = env.var("POOL_SIGNER_ED25519")?.to_string();
    if registry {
        let floor = env.var("POOL_MINIMUM_AT_MS")?.to_string();
        let Ok(minimum_at) = floor.parse::<u64>() else {
            return Ok(None);
        };
        if minimum_at.to_string() != floor {
            return Ok(None);
        }
        let policy = Policy {
            host: env.var("GATEWAY_HOST")?.to_string(),
            environment: route.environment.clone(),
            provider: route.provider.name().into(),
            origin: origin.into(),
            issuer: env.var("POOL_ISSUER_ED25519")?.to_string(),
            signer,
            paid,
            registry: env.var("POOL_REGISTRY_ID")?.to_string(),
            minimum_at,
        };
        // Primary read. Never skip an invalid, retired or mismatched head.
        let row = env
            .d1("POOL_DB")?
            .prepare(
                "SELECT scope, CAST(stamp AS TEXT) AS stamp, digest, payload \
             FROM pool_history ORDER BY pool_history.stamp DESC LIMIT 1",
            )
            .first::<Head>(None)
            .await?;
        return Ok(row.and_then(|h| h.verified(&policy, clock())));
    }
    let Some(data) = env.kv("POOL_STORE")?.get("pools").bytes().await? else {
        return Ok(None);
    };
    Ok(Pinned::load(
        &data,
        &signer,
        &env.var("POOL_DOCUMENT_SHA256")?.to_string(),
        route.provider.name(),
        origin,
        clock(),
        paid,
    ))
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
    health: Option<&Scope>,
) -> Option<(&'a str, Zeroizing<String>)> {
    for name in pool.candidates(gid, now)? {
        if health.is_some_and(|scope| scope.slot(name).cooling(now)) {
            continue;
        }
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

pub(super) enum Authority<'a> {
    Snapshot(&'a KvStore, u64),
    Account(&'a live::Service),
}
impl Authority<'_> {
    async fn recheck(
        &mut self,
        route: &Route,
        token: &str,
        min_time: u64,
    ) -> std::result::Result<u64, u16> {
        match self {
            Self::Account(service) => service.verify(route, token, min_time).await,
            Self::Snapshot(store, minimum) => {
                let (at, _, now) = within(2500, authorize(store, route, token))
                    .await
                    .ok_or(503u16)??;
                if at < *minimum || now < min_time {
                    return Err(503);
                }
                *minimum = at;
                Ok(now)
            }
        }
    }
}

pub(super) async fn fetch(
    env: &Env,
    mut authority: Authority<'_>,
    route: &Route,
    token: &str,
    admitted: u64,
    registry: bool,
) -> Result<Response> {
    let Some(Ok(Some(pool))) = within(2500, current(env, route, registry)).await else {
        return failure(503);
    };
    let now = clock();
    if now < admitted {
        return failure(503);
    }
    let Some(gid) = verified_gid(token) else {
        return failure(403);
    };
    let health = match env
        .var("POOL_COOLDOWN")
        .ok()
        .map(|v| v.to_string())
        .as_deref()
    {
        None | Some("off") => None,
        Some("isolate") => Some(Scope::new(
            pool.revision(),
            &[
                &route.path,
                &route.environment,
                &env.var("POOL_ISSUER_ED25519")?.to_string(),
                &env.var("POOL_SIGNER_ED25519")?.to_string(),
                &env.var("POOL_ORIGIN")?.to_string(),
                &env.var("POOL_ALLOW_PAID")?.to_string(),
                &if registry {
                    env.var("POOL_REGISTRY_ID")?.to_string()
                } else {
                    "static".into()
                },
            ],
        )),
        _ => return failure(503),
    };
    let start = match authority.recheck(route, token, now).await {
        Ok(t) => t,
        Err(code) => return failure(code),
    };
    let Some((name, key)) = select_member(env, &pool, &gid, start, health.as_ref()) else {
        return failure(503);
    };
    let page = match fetch_key(route.provider, &key, health.as_ref().map(|s| s.slot(name))).await? {
        Ok(page) => page,
        Err(error) => return Ok(error),
    };
    // A successful upstream response is insufficient. Re-read both stores
    // and re-evaluate the UTC credit date before releasing model IDs.
    let Some(Ok(Some(latest))) = within(2500, current(env, route, registry)).await else {
        return failure(503);
    };
    if !pool.same_revision(&latest) {
        return failure(503);
    }
    let end = match authority.recheck(route, token, start).await {
        Ok(t) => t,
        Err(code) => return failure(code),
    };
    let Some((still, active)) = select_member(env, &pool, &gid, end, health.as_ref()) else {
        return failure(503);
    };
    if name != still || active.as_str() != key.as_str() {
        return failure(503);
    }
    Response::from_json(&page)
}
