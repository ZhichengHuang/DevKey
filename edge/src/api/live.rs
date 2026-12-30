//! The public pool Worker has only a private Service Binding. The second
//! Worker has D1 access, no public route, issuer private key or provider key.
use super::{
    lease::{clock, within},
    *,
};
use crate::live::{Check, Registration, resource};
use devkey_gateway::Pool;

const ENDPOINT: &str = "https://devkey-status.invalid/v1/check";
const ACK: &str = "x-devkey-active";

pub(super) struct Service {
    binding: Fetcher,
    target: String,
}
impl Service {
    pub fn new(env: &Env, route: &Route) -> Result<Option<Self>> {
        if env.var("POOL_ALLOW_PAID")?.to_string() != "false" {
            return Ok(None);
        }
        let Some(target) = resource(
            &env.var("ACCOUNT_SITE")?.to_string(),
            route,
            &env.var("POOL_ISSUER_ED25519")?.to_string(),
        ) else {
            return Ok(None);
        };
        Ok(Some(Self {
            binding: env.service("GRANT_STATUS")?,
            target,
        }))
    }
    async fn query(&self, check: &Check) -> Result<u16> {
        let headers = Headers::new();
        headers.set("Content-Type", "application/json")?;
        headers.set("Cache-Control", "no-store")?;
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_redirect(RequestRedirect::Manual)
            .with_body(Some(serde_json::to_string(check)?.into()));
        let response = self.binding.fetch(ENDPOINT, Some(init)).await?;
        Ok(match response.status_code() {
            403 => 403,
            204 if response.headers().get(ACK)?.as_deref() == Some(check.receipt().as_str())
                && response.headers().get("cache-control")?.as_deref() == Some("no-store") =>
            {
                204
            }
            _ => 503,
        })
    }
    pub async fn verify(
        &self,
        route: &Route,
        token: &str,
        floor: u64,
    ) -> std::result::Result<u64, u16> {
        let now = clock();
        if now < floor {
            return Err(503);
        }
        let mut random = [0u8; 32];
        getrandom::getrandom(&mut random).map_err(|_| 503u16)?;
        let check = Check::prepare(route, token, &self.target, now, &random).ok_or(403u16)?;
        match within(2500, self.query(&check)).await {
            Some(Ok(204)) => {}
            Some(Ok(403)) => return Err(403),
            _ => return Err(503),
        }
        let end = clock();
        if end < now || end - now >= 2500 {
            return Err(503);
        }
        if !check.valid(&self.target, end) {
            return Err(403);
        }
        Ok(end)
    }
}

// Only an active collected ticket can pass. Check the current owner, device,
// session, signed resource and exact deadline in one primary database read.
// INDEXED BY makes a missing index fail closed instead of scanning all tenants.
const ACTIVE: &str =
    "SELECT g.ticket,g.owner,a.public_key AS owner_key,g.device,d.public_key AS device_key
    FROM catalog_grants AS g INDEXED BY devkey_live_ticket
    JOIN devices d ON d.owner=g.owner AND d.device=g.device
    JOIN accounts a ON a.id=g.owner
    JOIN sessions s ON s.owner=g.owner AND s.session_hash=g.approval_session
    WHERE g.ticket=?1 AND g.resource=?2 AND g.state='collected'
    AND g.issued<=?3 AND g.expires=g.issued+180 AND g.expires>=?4
    AND g.approved_until=?4 AND s.expires>=?4 AND s.issued<=?3
    AND unixepoch()>=?3 AND unixepoch()<?4 AND a.disabled=0 AND s.revoked=0
    AND d.revoked=0 AND d.public_key<>a.public_key
    AND typeof(g.owner)='text' AND length(CAST(g.owner AS BLOB))=43
    AND typeof(g.device)='text' AND length(CAST(g.device AS BLOB))=43
    AND typeof(a.public_key)='text' AND length(CAST(a.public_key AS BLOB))=88
    AND typeof(d.public_key)='text' AND length(CAST(d.public_key AS BLOB))=88
    AND (SELECT COUNT(*) FROM catalog_grants INDEXED BY devkey_live_ticket WHERE ticket=?1)=1";

pub(super) async fn serve(mut req: Request, env: &Env) -> Result<Response> {
    if req.method() != Method::Post || req.url()?.as_str() != ENDPOINT {
        return Response::error("not found", 404);
    }
    let headers = req.headers();
    for name in [
        "authorization",
        "cookie",
        "origin",
        "upgrade",
        "transfer-encoding",
        "content-encoding",
        "proxy-authorization",
        "x-api-key",
        "xi-api-key",
        "x-goog-api-key",
        "x-browser-use-api-key",
        "api-key",
    ] {
        if headers.has(name)? {
            return failure(403);
        }
    }
    let len = headers
        .get("content-length")?
        .and_then(|v| v.parse::<usize>().ok());
    if !matches!(len, Some(1..=512))
        || headers.get("content-type")?.as_deref() != Some("application/json")
    {
        return failure(403);
    }
    let issuer = env.var("POOL_ISSUER_ED25519")?.to_string();
    let Some(route) = Route::pooled(
        &env.var("GATEWAY_HOST")?.to_string(),
        &env.var("ENVIRONMENT")?.to_string(),
        &env.var("PROVIDER")?.to_string(),
        &issuer,
        Pool::Test,
    ) else {
        return failure(503);
    };
    let site = env.var("ACCOUNT_SITE")?.to_string();
    let Some(target) = resource(&site, &route, &issuer) else {
        return failure(503);
    };
    let bytes = req.bytes().await?;
    if Some(bytes.len()) != len || bytes.first() != Some(&b'{') {
        return failure(403);
    }
    let Ok(check) = serde_json::from_slice::<Check>(&bytes) else {
        return failure(403);
    };
    let before = clock();
    if !check.valid(&target, before) {
        return failure(403);
    }
    let active = env
        .d1("ACCOUNT_DB")?
        .prepare(ACTIVE)
        .bind(&[
            check.ticket.as_str().into(),
            target.as_str().into(),
            (check.iat as f64).into(),
            (check.exp as f64).into(),
        ])?
        .first::<Registration>(None)
        .await?;
    let now = clock();
    if !active.is_some_and(|row| row.matches(&site, &check.ticket))
        || now < before
        || !check.valid(&target, now)
    {
        return failure(403);
    }
    let mut reply = Response::empty()?.with_status(204);
    reply.headers_mut().set(ACK, &check.receipt())?;
    Ok(reply)
}
