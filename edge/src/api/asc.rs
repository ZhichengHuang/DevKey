//! App Store Connect app identity check. Rebuild the entire outbound request.
//! Never put an Apple credential in the grant, URL, cache, response or logs.
use super::{checked_snapshot, failure, json_body, lease, status};
use crate::asc::App;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_protocol::catalog::Asc;
use p256::{
    ecdsa::{Signature, SigningKey, signature::Signer},
    pkcs8::DecodePrivateKey,
};
use serde::Deserialize;
use serde_json::json;
use worker::*;
use zeroize::{Zeroize, Zeroizing};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    kid: String,
    key: String,
    iss: Option<String>,
    sub: Option<String>,
}

impl Drop for Credential {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

fn team_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn jwt(raw: &str, id: &str, now: u64) -> Option<Zeroizing<String>> {
    if raw.len() > 4096 || !raw.trim_start().starts_with('{') {
        return None;
    }
    let c: Credential = serde_json::from_str(raw).ok()?;
    if c.kid.len() != 10
        || !c
            .kid
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        || !c.key.starts_with("-----BEGIN PRIVATE KEY-----")
        || !c.key.trim_end().ends_with("-----END PRIVATE KEY-----")
    {
        return None;
    }
    let mut claims = json!({"aud":"appstoreconnect-v1","iat":now,"exp":now+60,
        "scope":[format!("GET /v1/apps/{id}")]});
    match (&c.iss, &c.sub) {
        (Some(issuer), None) if team_id(issuer) => claims["iss"] = json!(issuer),
        (None, Some(subject)) if subject == "user" => claims["sub"] = json!("user"),
        _ => return None,
    }
    let key = SigningKey::from_pkcs8_pem(&c.key).ok()?;
    let header = json!({"alg":"ES256","kid":c.kid,"typ":"JWT"});
    let input = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(claims.to_string())
    );
    let sig: Signature = key.try_sign(input.as_bytes()).ok()?;
    Some(Zeroizing::new(format!(
        "Bearer {input}.{}",
        B64.encode(sig.to_bytes())
    )))
}

async fn lookup(app: &Asc, bearer: &str, signal: &AbortSignal) -> Result<bool> {
    let headers = Headers::new();
    headers.set("accept", "application/json")?;
    headers.set("accept-encoding", "identity")?;
    headers.set("authorization", bearer)?;
    let mut init = RequestInit::new();
    init.with_method(Method::Get)
        .with_headers(headers)
        .with_redirect(RequestRedirect::Manual)
        .with_cache(CacheMode::NoStore);
    let upstream = Request::new_with_init(&app.endpoint(), &init)?;
    let mut response = Fetch::Request(upstream).send_with_signal(signal).await?;
    if response.status_code() != 200 {
        return Ok(false);
    }
    Ok(json_body(&mut response, 64 * 1024)
        .await?
        .is_some_and(|body| crate::asc::matches(app, &body)))
}

pub(super) async fn serve(req: Request, env: &Env) -> Result<Response> {
    let id = env.var("ASC_APP_ID")?.to_string();
    let Some(app) = App::new(
        &env.var("GATEWAY_HOST")?.to_string(),
        &env.var("ENVIRONMENT")?.to_string(),
        &id,
        &env.var("ASC_BUNDLE_ID")?.to_string(),
        &env.var("ASC_ISSUER_ED25519")?.to_string(),
    ) else {
        return failure(503);
    };
    if req.method() != Method::Get || req.url()?.as_str() != app.audience() {
        return Response::error("not found", 404);
    }
    let h = req.headers();
    for name in [
        "cookie",
        "origin",
        "upgrade",
        "transfer-encoding",
        "content-encoding",
        "proxy-authorization",
        "x-api-key",
        "api-key",
        "xi-api-key",
        "x-goog-api-key",
        "x-browser-use-api-key",
        "x-http-method-override",
        "x-method-override",
        "x-http-method",
    ] {
        if h.has(name)? {
            return failure(400);
        }
    }
    if h.get("content-length")?.is_some_and(|v| v != "0") {
        return failure(400);
    }
    let auth = Zeroizing::new(h.get("authorization")?);
    let Some(token) = auth
        .as_deref()
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|s| {
            s.starts_with("sk1.") && s.len() <= devkey_gateway::MAX_TOKEN && !s.contains(',')
        })
    else {
        return failure(403);
    };
    let Some(peer) = h
        .get("cf-connecting-ip")?
        .and_then(|v| crate::ingress_key(app.audience(), &v))
    else {
        return failure(503);
    };
    if !env
        .rate_limiter("INGRESS_LIMIT")?
        .limit(peer)
        .await?
        .success
    {
        return failure(429);
    }
    let store = env.kv("REVOCATIONS")?;
    let verify = |bytes: &[u8], now| app.check(token, bytes, now);
    let (first, snapshot, admitted) = match checked_snapshot(&store, verify).await {
        Ok(v) => v,
        Err(code) => return failure(code),
    };
    if !env
        .rate_limiter("ASC_LIMIT")?
        .limit("app".into())
        .await?
        .success
    {
        return failure(429);
    }
    let now = lease::clock();
    if now < admitted {
        return failure(503);
    }
    if let Err(error) = verify(&snapshot, now) {
        return failure(status(error));
    }
    if let Err(error) = apple(env, app.target(), now / 1000).await? {
        return Ok(error);
    }
    match checked_snapshot(&store, verify).await {
        Ok((at, _, end)) if at >= first && end >= now => Response::from_json(&app.report()),
        Ok(_) => failure(503),
        Err(code) => failure(code),
    }
}

pub(super) async fn apple(
    env: &Env,
    app: &Asc,
    now: u64,
) -> Result<std::result::Result<(), Response>> {
    let Some(bearer) = jwt(
        &Zeroizing::new(env.secret("ASC_PRIVATE_KEY")?.to_string()),
        &app.app_id,
        now,
    ) else {
        return Ok(Err(failure(503)?));
    };
    let controller = AbortController::default();
    let signal = controller.signal();
    if !matches!(
        lease::within(10_000, lookup(app, &bearer, &signal)).await,
        Some(Ok(true))
    ) {
        controller.abort();
        return Ok(Err(failure(502)?));
    }
    drop(bearer);
    Ok(Ok(()))
}
