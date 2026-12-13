//! Only one validated text turn per connection. Never give either peer the
//! other's socket, error body, close reason, protocols or arbitrary frames.
use super::{
    lease::{Lease, within},
    *,
};
use crate::realtime::{self as protocol, Turn};
use futures_channel::mpsc::{self, Receiver, Sender};
use std::{cell::Cell, rc::Rc};
use worker::wasm_bindgen::{JsCast, JsValue, closure::Closure};

struct Peers {
    client: WebSocket,
    provider: WebSocket,
    closed: Cell<bool>,
}
impl Peers {
    fn finish(&self, code: u16) {
        if self.closed.replace(true) {
            return;
        }
        let reason = match code {
            1000 => "complete",
            4003 => "authorization ended",
            4008 => "invalid event",
            _ => "connection ended",
        };
        for socket in [&self.client, &self.provider] {
            let _ = socket.close(Some(code), Some(reason));
        }
    }
}
impl Drop for Peers {
    fn drop(&mut self) {
        self.finish(4011)
    }
}

enum Frame {
    Client(String),
    Provider(String),
    End,
}
type Listener = Closure<dyn FnMut(JsValue)>;
struct Hooks(Vec<(WebSocket, &'static str, Listener)>);
impl Drop for Hooks {
    fn drop(&mut self) {
        for (socket, name, callback) in self.0.drain(..) {
            let _ = socket
                .as_ref()
                .remove_event_listener_with_callback(name, callback.as_ref().unchecked_ref());
        }
    }
}
impl Hooks {
    fn install(&mut self, peers: &Rc<Peers>, sender: &Sender<Frame>, client: bool) -> Result<()> {
        let socket = if client {
            &peers.client
        } else {
            &peers.provider
        };
        for name in ["message", "close", "error"] {
            let mut tx = sender.clone();
            let pair = peers.clone();
            let mut submitted = false;
            let listener: Listener =
                Closure::wrap_assert_unwind_safe(Box::new(move |event: JsValue| {
                    if pair.closed.get() {
                        return;
                    }
                    if name != "message" {
                        if client || name == "error" {
                            pair.finish(4011)
                        }
                        if tx.try_send(Frame::End).is_err() {
                            pair.finish(4011)
                        }
                        return;
                    }
                    let value = event.unchecked_into::<web_sys::MessageEvent>().data();
                    if !value.is_string()
                        || value.unchecked_ref::<js_sys::JsString>().length()
                            > protocol::MAX_FRAME as u32
                        || (client && submitted)
                    {
                        pair.finish(4008);
                        return;
                    }
                    let Some(text) = value.as_string().filter(|s| s.len() <= protocol::MAX_FRAME)
                    else {
                        pair.finish(4008);
                        return;
                    };
                    let frame = if client {
                        submitted = true;
                        Frame::Client(text)
                    } else {
                        Frame::Provider(text)
                    };
                    if tx.try_send(frame).is_err() {
                        pair.finish(4008)
                    }
                }) as Box<dyn FnMut(JsValue)>);
            socket
                .as_ref()
                .add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())?;
            self.0.push((socket.clone(), name, listener));
        }
        Ok(())
    }
}

async fn relay(
    pair: Rc<Peers>,
    mut rx: Receiver<Frame>,
    mut lease: Lease,
    model: String,
    key: Zeroizing<String>,
    hooks: Hooks,
) {
    let mut turn = Turn::default();
    let code = loop {
        if pair.closed.get() || lease.remaining() == 0 {
            break 4003;
        }
        // If neither peer speaks, still close expired or revoked grants.
        let frame = within(lease.remaining().min(2000), rx.next()).await;
        if pair.closed.get() {
            break 4011;
        }
        if !matches!(
            within(lease.remaining().min(2500), lease.check()).await,
            Some(Ok(()))
        ) || lease.remaining() == 0
            || pair.closed.get()
        {
            break 4003;
        }
        match frame {
            None => continue,
            Some(None | Some(Frame::End)) => break 4011,
            Some(Some(Frame::Client(text))) => {
                let Some(request) = turn.submit(&text) else {
                    break 4008;
                };
                if pair.provider.send_with_str(request).is_err() {
                    break 4011;
                }
            }
            Some(Some(Frame::Provider(text))) => {
                let Some(output) = turn.receive(&text, &model, &key) else {
                    break 4011;
                };
                if output
                    .iter()
                    .any(|frame| pair.client.send_with_str(frame).is_err())
                {
                    break 4011;
                }
                if turn.complete() {
                    break 1000;
                }
            }
        }
    };
    pair.finish(code);
    drop(hooks);
}

pub(super) async fn serve(req: Request, env: &Env, ctx: &Context) -> Result<Response> {
    let model = env.var("REALTIME_MODEL")?.to_string();
    let Some(route) = protocol::route(
        &env.var("GATEWAY_HOST")?.to_string(),
        &env.var("ENVIRONMENT")?.to_string(),
        &env.var("REALTIME_ISSUER_ED25519")?.to_string(),
        &model,
    ) else {
        return failure(503);
    };
    if req.method() != Method::Get || !route.matches(req.url()?.as_str()) {
        return Response::error("not found", 404);
    }
    let h = req.headers();
    if !h
        .get("upgrade")?
        .is_some_and(|s| s.eq_ignore_ascii_case("websocket"))
        || h.get("content-length")?.is_some_and(|n| n != "0")
    {
        return Response::error("invalid upgrade", 400);
    }
    for name in [
        "cookie",
        "origin",
        "sec-websocket-protocol",
        "proxy-authorization",
        "x-api-key",
        "x-goog-api-key",
        "x-browser-use-api-key",
        "xi-api-key",
        "api-key",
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
    let mut lease = match Lease::admit(env, route, token, 25000).await {
        Ok(l) => l,
        Err(code) => return failure(code),
    };
    if !env
        .rate_limiter("REALTIME_LIMIT")?
        .limit("realtime".into())
        .await?
        .success
    {
        return Response::error("too many requests", 429);
    }
    let key = Zeroizing::new(env.secret("REALTIME_OPENAI_API_KEY")?.to_string());
    if !valid_key(&key) || model.contains(key.as_str()) {
        return failure(503);
    }
    let headers = Headers::new();
    headers.set("Upgrade", "websocket")?;
    headers.set(
        "Authorization",
        &Zeroizing::new(format!("Bearer {}", key.as_str())),
    )?;
    let mut init = RequestInit::new();
    init.with_method(Method::Get)
        .with_headers(headers)
        .with_redirect(RequestRedirect::Manual);
    let Some(target) = protocol::origin(&model) else {
        return failure(503);
    };
    let upstream = Request::new_with_init(&target, &init)?;
    if let Err(code) = lease.check().await {
        return failure(code);
    }
    let controller = AbortController::default();
    let signal = controller.signal();
    let Some(Ok(response)) = within(
        lease.remaining().min(6000),
        Fetch::Request(upstream).send_with_signal(&signal),
    )
    .await
    else {
        controller.abort();
        return Response::error("provider unavailable", 502);
    };
    if response.status_code() != 101 || response.headers().has("sec-websocket-protocol")? {
        controller.abort();
        return Response::error("provider unavailable", 502);
    }
    let Some(provider) = response.websocket() else {
        controller.abort();
        return failure(503);
    };
    let socket = WebSocketPair::new()?;
    let pair = Rc::new(Peers {
        client: socket.server,
        provider,
        closed: Cell::new(false),
    });
    let (tx, rx) = mpsc::channel(96);
    let mut hooks = Hooks(Vec::new());
    hooks.install(&pair, &tx, false)?;
    hooks.install(&pair, &tx, true)?;
    pair.provider.accept()?;
    pair.client.accept()?;
    if !matches!(
        within(lease.remaining().min(2500), lease.check()).await,
        Some(Ok(()))
    ) || pair.closed.get()
    {
        pair.finish(4003);
        return failure(403);
    }
    let result = Response::from_websocket(socket.client)?;
    ctx.wait_until(relay(pair, rx, lease, model, key, hooks));
    Ok(result)
}
