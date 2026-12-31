use super::{Page, Provider, Route, body_limit, filter_page, valid_key};
use futures_util::{
    StreamExt,
    future::{Either, select},
};
use std::time::Duration;
use worker::*;
use zeroize::Zeroizing;

#[event(fetch)]
async fn main(req: Request, env: Env, ctx: Context) -> Result<Response> {
    let mut reply = match serve(req, &env, &ctx).await {
        Ok(reply) => reply,
        Err(_) => Response::error("unavailable", 503)?,
    };
    reply.headers_mut().set("Cache-Control", "no-store")?;
    reply
        .headers_mut()
        .set("X-Content-Type-Options", "nosniff")?;
    Ok(reply)
}

async fn serve(req: Request, env: &Env, ctx: &Context) -> Result<Response> {
    let mode = env.var("CATALOG_STATE")?.to_string();
    if mode == "asc-app" {
        return asc::serve(req, env).await;
    }
    use devkey_catalog_routes::stream::ReviewGrant;
    let (name, grant) = if let Some(name) = mode.strip_prefix("scoped-review-") {
        (name, Some(ReviewGrant::Scoped))
    } else if let Some(name) = mode.strip_prefix("review-") {
        (name, Some(ReviewGrant::Legacy))
    } else {
        (mode.as_str(), None)
    };
    if let Some(target) = crate::chat::Target::from_mode(name) {
        return stream::serve(req, env, target, grant).await;
    }
    let pooled = match mode.as_str() {
        "realtime-text" => return realtime::serve(req, env, ctx).await,
        "phone" | "asc-phone" => return phone::serve(req, env, mode == "asc-phone").await,
        "grant-status" => return live::serve(req, env).await,
        "enabled" | "federated-catalog" => false,
        "pool-catalog" | "pool-registry" | "account-pool" | "account-registry" => true,
        _ => return failure(503),
    };
    let host = env.var("GATEWAY_HOST")?.to_string();
    let environment = env.var("ENVIRONMENT")?.to_string();
    let provider = env.var("PROVIDER")?.to_string();
    let route = if pooled {
        let origin = match env.var("POOL_ORIGIN")?.to_string().as_str() {
            "prod" => devkey_gateway::Pool::Prod,
            "test" => devkey_gateway::Pool::Test,
            _ => return failure(503),
        };
        let issuer = env.var("POOL_ISSUER_ED25519")?.to_string();
        if issuer == env.var("POOL_SIGNER_ED25519")?.to_string() {
            return failure(503);
        }
        Route::pooled(&host, &environment, &provider, &issuer, origin)
    } else {
        Route::new(
            &host,
            &environment,
            &provider,
            &env.var("ISSUER_ED25519")?.to_string(),
        )
    };
    let Some(route) = route else {
        return Response::error("unavailable", 503);
    };
    let federated = if mode == "federated-catalog" {
        let Some(binding) = Federated::new(env, route.provider) else {
            return failure(503);
        };
        Some(binding)
    } else {
        None
    };
    // Public liveness only for the test catalog pools. Never invoke the
    // private status service, select a secret or contact a provider here.
    let url = req.url()?;
    let health = pooled
        && route.expected == devkey_gateway::Pool::Test
        && url.as_str() == format!("https://{host}/healthz");
    if req.method() != Method::Get || !(health || route.matches(url.as_str())) {
        return Response::error("not found", 404);
    }
    let h = req.headers();
    for name in [
        "cookie",
        "origin",
        "upgrade",
        "content-encoding",
        "transfer-encoding",
        "proxy-authorization",
        "x-goog-api-key",
        "x-browser-use-api-key",
        "api-key",
        "x-http-method-override",
        "x-method-override",
        "x-http-method",
    ] {
        if h.has(name)? {
            return Response::error("invalid request", 400);
        }
    }
    if h.get("content-length")?.is_some_and(|n| n != "0") {
        return Response::error("invalid request", 400);
    }
    let auth = Zeroizing::new(h.get("authorization")?);
    let api = Zeroizing::new(h.get("x-api-key")?);
    let xi = Zeroizing::new(h.get("xi-api-key")?);
    let token = if health {
        if auth.is_some() || api.is_some() || xi.is_some() {
            return Response::error("invalid request", 400);
        }
        None
    } else {
        let Some(token) =
            route
                .provider
                .catalog_credential(auth.as_deref(), api.as_deref(), xi.as_deref())
        else {
            return Response::error("denied", 403);
        };
        Some(token)
    };
    let Some(address) = h
        .get("cf-connecting-ip")?
        .and_then(|ip| route.ingress_key(&ip))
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
    let Some(token) = token else {
        return Response::from_json(&serde_json::json!({"service":"devkey-gateway","version":1}));
    };
    // Admission never selects a key or provider from untrusted claims.
    if matches!(mode.as_str(), "account-pool" | "account-registry") {
        let Some(service) = live::Service::new(env, &route)? else {
            return failure(503);
        };
        let admitted = match service.verify(&route, token, 0).await {
            Ok(t) => t,
            Err(code) => return failure(code),
        };
        if !env
            .rate_limiter("CATALOG_LIMIT")?
            .limit("catalog".into())
            .await?
            .success
        {
            return Response::error("too many requests", 429);
        }
        return pool::fetch(
            env,
            pool::Authority::Account(&service),
            &route,
            token,
            admitted,
            mode == "account-registry",
        )
        .await;
    }
    let store = env.kv("REVOCATIONS")?;
    let (first, snapshot, admitted) = match authorize(&store, &route, token).await {
        Ok(at) => at,
        Err(status) => return failure(status),
    };
    if !env
        .rate_limiter("CATALOG_LIMIT")?
        .limit("catalog".into())
        .await?
        .success
    {
        return Response::error("too many requests", 429);
    }
    // The asynchronous quota call can straddle a token or snapshot deadline.
    let now = Date::now().as_millis();
    if now < admitted {
        return failure(503);
    }
    if now != admitted
        && let Err(error) = route.check(token, Some(&snapshot), now)
    {
        return failure(status(error));
    }
    drop(snapshot);
    if pooled {
        return pool::fetch(
            env,
            pool::Authority::Snapshot(&store, first),
            &route,
            token,
            now,
            mode == "pool-registry",
        )
        .await;
    }
    let provider = route.provider;
    let result = match federated {
        Some(binding) => fetch_catalog(provider, Source::Federated(binding), None).await?,
        None => read_page(provider, env).await?,
    };
    let page = match result {
        Ok(page) => page,
        Err(error) => return Ok(error),
    };
    // Don't release IDs on expiry, revocation, loss of the store or a
    // snapshot moving backwards within this one request.
    match authorize(&store, &route, token).await {
        Ok((at, _, end)) if at >= first && end >= now => Response::from_json(&page),
        Ok(_) => failure(503),
        Err(status) => failure(status),
    }
}

fn failure(status: u16) -> Result<Response> {
    Response::error(
        if status == 403 {
            "denied"
        } else {
            "unavailable"
        },
        status,
    )
}

fn status(error: devkey_gateway::Error) -> u16 {
    match error {
        devkey_gateway::Error::Denied => 403,
        _ => 503,
    }
}

async fn authorize(
    store: &KvStore,
    route: &Route,
    token: &str,
) -> std::result::Result<(u64, Vec<u8>, u64), u16> {
    checked_snapshot(store, |bytes, now| route.check(token, Some(bytes), now)).await
}

async fn checked_snapshot(
    store: &KvStore,
    check: impl FnOnce(&[u8], u64) -> std::result::Result<(), devkey_gateway::Error>,
) -> std::result::Result<(u64, Vec<u8>, u64), u16> {
    #[derive(serde::Deserialize)]
    struct Time {
        at: u64,
    }
    let bytes = store
        .get("revoked")
        .bytes()
        .await
        .map_err(|_| 503u16)?
        .ok_or(503u16)?;
    let now = Date::now().as_millis();
    check(&bytes, now).map_err(status)?;
    serde_json::from_slice::<Time>(&bytes)
        .map(|t| (t.at, bytes, now))
        .map_err(|_| 503u16)
}

// Never forward a provider diagnostic. Inspect a bounded, uncompressed prefix
// only when a reviewed pool explicitly enabled isolate-local health.
async fn error_prefix(response: &mut Response) -> Result<Zeroizing<Vec<u8>>> {
    let mut body = Zeroizing::new(Vec::new());
    let mut chunks = response.stream()?;
    while let Some(chunk) = chunks.next().await {
        let chunk = Zeroizing::new(chunk?);
        let n = chunk.len().min(4096 - body.len());
        body.extend_from_slice(&chunk[..n]);
        if body.len() == 4096 {
            break;
        }
    }
    Ok(body)
}

// The Workers Rust SDK has no typed federated_credentials binding. Use
// only its documented fetch(url, init) surface, never raw token exchange.
struct Federated {
    binding: wasm_bindgen::JsValue,
    fetch: js_sys::Function,
}

impl Federated {
    fn new(env: &Env, provider: Provider) -> Option<Self> {
        use wasm_bindgen::JsCast;
        let name = match provider {
            Provider::Openai => "OPENAI_FEDERATED",
            Provider::Anthropic => "ANTHROPIC_FEDERATED",
            _ => return None,
        };
        let binding = js_sys::Reflect::get(env, &name.into()).ok()?;
        let fetch = js_sys::Reflect::get(&binding, &"fetch".into())
            .ok()?
            .dyn_into()
            .ok()?;
        Some(Self { binding, fetch })
    }

    async fn send(
        &self,
        provider: Provider,
        init: &RequestInit,
        signal: &AbortSignal,
    ) -> Result<Response> {
        use wasm_bindgen::JsCast;
        let options = web_sys::RequestInit::from(init);
        options.set_signal(Some(signal));
        let promise = self
            .fetch
            .call2(&self.binding, &provider.endpoint().into(), &options)?
            .dyn_into::<js_sys::Promise>()?;
        let response = wasm_bindgen_futures::JsFuture::from(promise).await?;
        Ok(Response::from(response.dyn_into::<web_sys::Response>()?))
    }
}

enum Source<'a> {
    Static(&'a str),
    Federated(Federated),
}

async fn upstream(
    provider: Provider,
    source: Source<'_>,
    signal: &AbortSignal,
    tag: Option<crate::cooldown::Tag>,
) -> Result<Option<Page>> {
    let headers = Headers::new();
    headers.set("accept", "application/json")?;
    headers.set("accept-encoding", "identity")?;
    if provider == Provider::Anthropic {
        headers.set("anthropic-version", "2023-06-01")?;
    }
    let key = match &source {
        Source::Static(key) => {
            match provider {
                Provider::Elevenlabs => headers.set("xi-api-key", key)?,
                Provider::Gemini => headers.set("x-goog-api-key", key)?,
                Provider::Openai
                | Provider::Xai
                | Provider::Deepseek
                | Provider::Openrouter
                | Provider::Fish
                | Provider::Ark => {
                    headers.set("authorization", &Zeroizing::new(format!("Bearer {key}")))?
                }
                Provider::Anthropic => headers.set("x-api-key", key)?,
            }
            Some(*key)
        }
        Source::Federated(_) => None,
    };
    let mut init = RequestInit::new();
    init.with_method(Method::Get)
        .with_headers(headers)
        .with_redirect(RequestRedirect::Manual)
        .with_cache(CacheMode::NoStore);
    let mut response = match source {
        Source::Static(_) => {
            let request = Request::new_with_init(provider.endpoint(), &init)?;
            Fetch::Request(request).send_with_signal(signal).await?
        }
        Source::Federated(binding) => binding.send(provider, &init, signal).await?,
    };
    let status = response.status_code();
    if status != 200 {
        if let Some(tag) = tag
            && matches!(status, 400 | 401 | 402 | 403 | 429)
        {
            let now = lease::clock();
            let body = if matches!(status, 400 | 403 | 429)
                && !response.headers().has("content-encoding")?
            {
                lease::within(750, error_prefix(&mut response))
                    .await
                    .and_then(Result::ok)
                    .unwrap_or_default()
            } else {
                Zeroizing::new(Vec::new())
            };
            if let Some(delay) =
                crate::cooldown::seconds(status, response.headers().entries(), &body, now)
            {
                tag.record(now, delay);
            }
        }
        return Ok(None);
    }
    let Some(body) = json_body(&mut response, body_limit(provider)).await? else {
        return Ok(None);
    };
    Ok(filter_page(provider, &body, key))
}

async fn json_body(response: &mut Response, limit: usize) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let h = response.headers();
    if h.has("content-encoding")?
        || !h.get("content-type")?.is_some_and(|v| {
            !v.contains(',')
                && v.split(';')
                    .next()
                    .is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return Ok(None);
    }
    let expected = match h.get("content-length")? {
        Some(value) => match value.parse::<usize>() {
            Ok(n) if n <= limit => Some(n),
            _ => return Ok(None),
        },
        None => None,
    };
    let mut body = Zeroizing::new(Vec::new());
    let mut chunks = response.stream()?;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        if chunk.len() > limit - body.len() {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    if expected.is_some_and(|n| n != body.len()) {
        return Ok(None);
    }
    Ok(Some(body))
}

mod asc;
mod live;
mod phone;
mod pool;
async fn read_page(provider: Provider, env: &Env) -> Result<std::result::Result<Page, Response>> {
    let key = Zeroizing::new(env.secret(provider.secret())?.to_string());
    fetch_key(provider, &key, None).await
}
async fn fetch_key(
    provider: Provider,
    key: &str,
    tag: Option<crate::cooldown::Tag>,
) -> Result<std::result::Result<Page, Response>> {
    if !valid_key(key) {
        return Ok(Err(failure(503)?));
    }
    fetch_catalog(provider, Source::Static(key), tag).await
}

async fn fetch_catalog(
    provider: Provider,
    source: Source<'_>,
    tag: Option<crate::cooldown::Tag>,
) -> Result<std::result::Result<Page, Response>> {
    let controller = AbortController::default();
    let signal = controller.signal();
    let fetch = Box::pin(upstream(provider, source, &signal, tag));
    let timer = Box::pin(Delay::from(Duration::from_secs(12)));
    let page = match select(fetch, timer).await {
        Either::Left((Ok(Some(page)), _)) => page,
        _ => {
            controller.abort();
            return Ok(Err(Response::error("provider unavailable", 502)?));
        }
    };
    Ok(Ok(page))
}

mod stream;

mod control;
mod lease;
mod realtime;

fn sweeping(env: &Env) -> bool {
    env.var("REVIEW_CLEANUP")
        .is_ok_and(|v| v.to_string() == "expired-only")
}

// Keep cleanup independent of new traffic, signing keys and the paid switch.
// D1 time, never an event or request timestamp, controls replay retention.
#[event(scheduled)]
async fn expire_reviews(event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    if event.cron() != "* * * * *" || !sweeping(&env) {
        return;
    }
    let sweep = async {
        let db = env.d1("REVIEW_SPENT")?;
        if matches!(control::live(&env), Ok(true)) {
            let result=db.prepare(
                "DELETE FROM review_blocks WHERE expires<=unixepoch() AND ticket IN
              (SELECT ticket FROM review_blocks WHERE expires<=unixepoch() ORDER BY expires LIMIT 500)"
            ).run().await?;
            if !result.success() {
                return Ok::<_, worker::Error>(result);
            }
        }
        db.prepare(
            "DELETE FROM review_spent WHERE expires<=unixepoch() AND ticket IN
          (SELECT ticket FROM review_spent WHERE expires<=unixepoch() ORDER BY expires LIMIT 500)",
        )
        .run()
        .await
    };
    if !sweep.await.is_ok_and(|result| result.success()) {
        worker::wasm_bindgen::throw_str("review cleanup failed")
    }
}
