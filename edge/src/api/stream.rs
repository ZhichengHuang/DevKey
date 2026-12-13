//! Explicit, separate paid route. The stream owns the upstream abort handle.
//! Pull only as the client reads and re-check the grant before each release.
use super::*;
use crate::chat;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::future::Future;

fn clock() -> u64 {
    Date::now().as_millis()
}
async fn within<T>(ms: u64, task: impl Future<Output = T>) -> Option<T> {
    if ms == 0 {
        return None;
    }
    match select(
        Box::pin(task),
        Box::pin(Delay::from(Duration::from_millis(ms))),
    )
    .await
    {
        Either::Left((value, _)) => Some(value),
        Either::Right(_) => None,
    }
}
// Only use this to shorten waits, and only after authorize() verified sk1.
fn expiry(token: &str) -> Option<u64> {
    #[derive(serde::Deserialize)]
    struct Exp {
        exp: u64,
    }
    let body = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    serde_json::from_slice::<Exp>(&body)
        .ok()?
        .exp
        .checked_mul(1000)
}

struct Lease {
    store: KvStore,
    route: Route,
    token: Zeroizing<String>,
    last_time: u64,
    last_snapshot: u64,
    end: u64,
}
impl Lease {
    fn remaining(&self) -> u64 {
        let t = clock();
        if t < self.last_time {
            0
        } else {
            self.end.saturating_sub(t)
        }
    }
    async fn check(&mut self) -> std::result::Result<(), u16> {
        if self.remaining() == 0 {
            return Err(403);
        }
        let (snapshot, _, time) = authorize(&self.store, &self.route, &self.token).await?;
        if snapshot < self.last_snapshot || time < self.last_time {
            return Err(503);
        }
        if time >= self.end {
            return Err(403);
        }
        self.last_time = time;
        self.last_snapshot = snapshot;
        Ok(())
    }
}
struct Cancel(Option<AbortController>);
impl Drop for Cancel {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.abort()
        }
    }
}
struct Stream {
    lease: Lease,
    upstream: ByteStream,
    _cancel: Cancel,
    decoder: chat::Decoder,
    model: String,
    key: Zeroizing<String>,
    batches: u16,
}
impl Stream {
    async fn next(&mut self) -> Option<Vec<u8>> {
        loop {
            let chunk = self.upstream.next().await?.ok()?;
            let output = self.decoder.feed(&chunk, &self.key, &self.model)?;
            if !output.is_empty() {
                self.batches += 1;
                if self.batches > 90 {
                    return None;
                }
                self.lease.check().await.ok()?;
                return Some(output);
            }
        }
    }
}
async fn input(req: &mut Request, n: usize, model: &str) -> Option<Zeroizing<String>> {
    let mut bytes = Zeroizing::new(Vec::new());
    let mut reader = req.stream().ok()?;
    while let Some(chunk) = reader.next().await {
        let chunk = chunk.ok()?;
        if chunk.len() > n - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk)
    }
    if bytes.len() != n {
        return None;
    }
    chat::request(&bytes, model).map(Zeroizing::new)
}

pub(super) async fn serve(mut req: Request, env: &Env) -> Result<Response> {
    let model = env.var("CHAT_MODEL")?.to_string();
    if !chat::valid_model(&model) {
        return failure(503);
    }
    let Some(route) = chat::route(
        &env.var("GATEWAY_HOST")?.to_string(),
        &env.var("ENVIRONMENT")?.to_string(),
        &env.var("STREAM_ISSUER_ED25519")?.to_string(),
    ) else {
        return failure(503);
    };
    if req.method() != Method::Post || !route.matches(req.url()?.as_str()) {
        return Response::error("not found", 404);
    }
    let h = req.headers();
    for name in [
        "cookie",
        "origin",
        "upgrade",
        "x-api-key",
        "api-key",
        "proxy-authorization",
        "x-goog-api-key",
        "x-browser-use-api-key",
        "xi-api-key",
        "content-encoding",
        "transfer-encoding",
        "x-http-method",
        "x-http-method-override",
        "x-method-override",
    ] {
        if h.has(name)? {
            return Response::error("invalid request", 400);
        }
    }
    let n = h
        .get("content-length")?
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    if !(1..=chat::MAX_INPUT).contains(&n)
        || h.get("content-type")?.as_deref() != Some("application/json")
    {
        return Response::error("invalid request", 400);
    }
    let auth = Zeroizing::new(h.get("authorization")?);
    let Some(token) = route.provider.credential(auth.as_deref(), None) else {
        return failure(403);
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
    let store = env.kv("REVOCATIONS")?;
    let (first, _, admitted) = match authorize(&store, &route, token).await {
        Ok(value) => value,
        Err(code) => return failure(code),
    };
    let Some(end) = expiry(token) else {
        return failure(403);
    };
    let mut lease = Lease {
        store,
        route,
        token: Zeroizing::new(token.to_owned()),
        last_time: admitted,
        last_snapshot: first,
        end: end.min(admitted + 30000),
    };
    let Some(Some(body)) = within(lease.remaining().min(4000), input(&mut req, n, &model)).await
    else {
        return Response::error("invalid request", 400);
    };
    if !env
        .rate_limiter("CHAT_LIMIT")?
        .limit("stream".into())
        .await?
        .success
    {
        return Response::error("too many requests", 429);
    }
    let key = Zeroizing::new(env.secret("STREAM_OPENAI_API_KEY")?.to_string());
    if !valid_key(&key) || model.contains(key.as_str()) {
        return failure(503);
    }
    let headers = Headers::new();
    headers.set("accept", "text/event-stream")?;
    headers.set("content-type", "application/json")?;
    headers.set("accept-encoding", "identity")?;
    headers.set(
        "authorization",
        &Zeroizing::new(format!("Bearer {}", key.as_str())),
    )?;
    let mut init = RequestInit::new();
    init.with_method(Method::Post)
        .with_headers(headers)
        .with_redirect(RequestRedirect::Manual)
        .with_cache(CacheMode::NoStore)
        .with_body(Some(body.as_str().into()));
    let outgoing = Request::new_with_init(chat::ORIGIN, &init)?;
    if let Err(code) = lease.check().await {
        return failure(code);
    }
    let controller = AbortController::default();
    let signal = controller.signal();
    let cancel = Cancel(Some(controller));
    let Some(Ok(mut response)) = within(
        lease.remaining().min(10000),
        Fetch::Request(outgoing).send_with_signal(&signal),
    )
    .await
    else {
        return Response::error("provider unavailable", 502);
    };
    let headers = response.headers();
    if response.status_code() != 200
        || headers.has("content-encoding")?
        || !headers.get("content-type")?.is_some_and(|s| {
            !s.contains(',')
                && s.split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("text/event-stream"))
        })
        || headers
            .get("content-length")?
            .is_some_and(|s| s.parse::<usize>().map_or(true, |n| n > chat::MAX_STREAM))
    {
        return Response::error("provider unavailable", 502);
    }
    if let Err(code) = lease.check().await {
        return failure(code);
    }
    let state = Stream {
        lease,
        upstream: response.stream()?,
        _cancel: cancel,
        decoder: chat::Decoder::default(),
        key,
        model,
        batches: 0,
    };
    const INTERRUPTED: &[u8] =
        b"data: {\"error\":{\"message\":\"stream interrupted\",\"type\":\"gateway_error\"}}\n\n";
    let stream = futures_util::stream::unfold(Some(state), |state| async move {
        let mut state = state?;
        let (output, next) = match within(state.lease.remaining().min(6000), state.next()).await {
            Some(Some(bytes)) if state.lease.remaining() > 0 => {
                let more = !state.decoder.done();
                (bytes, more.then_some(state))
            }
            _ => (INTERRUPTED.to_vec(), None),
        };
        Some((Ok::<Vec<u8>, worker::Error>(output), next))
    });
    let mut result = Response::from_stream(stream)?;
    result
        .headers_mut()
        .set("Content-Type", "text/event-stream; charset=utf-8")?;
    Ok(result)
}
