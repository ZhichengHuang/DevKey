use super::*;
pub(super) mod catalog;
pub(super) mod enroll;
mod locator;
use devkey_cloud::grants::{Claim, LIFETIME, Pickup, Provider, REVIEW, Receipt, Request};
use ed25519_dalek::{Signature as EdSignature, VerifyingKey};
use p256::ecdsa::{Signature, signature::Signer};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use ureq::{Agent, http::HeaderValue};
const DENIED: &str = "Request unavailable, expired or rejected. Check enrollment and current approval. No automatic retry.";
const LOST: &str = "Response unavailable. The operation may have reached the server. Check status before a new request.";
pub(super) fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DENIED)?
        .as_secs())
}

#[derive(Clone, Copy, Default)]
pub(super) struct Transport {
    #[cfg(test)]
    pub loopback: Option<std::net::SocketAddr>,
}
impl Transport {
    fn call(
        &self,
        url: &str,
        body: Option<&[u8]>,
        token: Option<&str>,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let exchange = url.ends_with(grants::workload::TOKEN_PATH);
        let reviewing = url.ends_with("/v1/streams/collect");
        let cfg = Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .max_response_header_size(16384)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(if reviewing {
                45
            } else if url.ends_with("/v1/grants/watch") || url.ends_with("/v1/grants/window-status")
            {
                4
            } else {
                18
            })));
        #[cfg(test)]
        let (url, cfg) = match self.loopback {
            Some(a) if a.ip().is_loopback() => (
                format!("http://{a}/{}", url.strip_prefix("https://").ok_or(DENIED)?),
                cfg.https_only(false),
            ),
            Some(_) => return Err(DENIED),
            None => (url.to_string(), cfg),
        };
        let agent = Agent::new_with_config(cfg.build());
        let mut res = match (body, token) {
            (Some(bytes), Some(token))
                if url.ends_with("/v1/grants/request")
                    && grants::workload::access_id(token).is_some() =>
            {
                let mut value = HeaderValue::from_str(&Zeroizing::new(format!("Bearer {token}")))
                    .map_err(|_| DENIED)?;
                value.set_sensitive(true);
                agent
                    .post(url)
                    .header("authorization", value)
                    .header("content-type", "application/json")
                    .header("accept-encoding", "identity")
                    .header("cache-control", "no-store")
                    .send(bytes)
            }
            (Some(bytes), None) => agent
                .post(url)
                .header(
                    "content-type",
                    if exchange {
                        "application/x-www-form-urlencoded"
                    } else {
                        "application/json"
                    },
                )
                .header("accept-encoding", "identity")
                .header("cache-control", "no-store")
                .send(bytes),
            (None, None) if url.ends_with("/healthz") => agent
                .get(url)
                .header("accept-encoding", "identity")
                .header("cache-control", "no-store")
                .call(),
            (None, Some(token)) => {
                let mut value = HeaderValue::from_str(&Zeroizing::new(format!("Bearer {token}")))
                    .map_err(|_| DENIED)?;
                value.set_sensitive(true);
                agent
                    .get(url)
                    .header("authorization", value)
                    .header("accept-encoding", "identity")
                    .header("cache-control", "no-store")
                    .call()
            }
            _ => return Err(DENIED),
        }
        .map_err(|_| LOST)?;
        if res.status() != 200
            || res.headers().contains_key("content-encoding")
            || res
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                != Some("application/json")
        {
            return Err(LOST);
        }
        let limit = if token.is_some() && body.is_none() {
            512 * 1024
        } else if reviewing {
            256 * 1024
        } else {
            4096
        };
        Ok(Zeroizing::new(
            res.body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .map_err(|_| LOST)?,
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claims {
    v: u8,
    gid: String,
    p: Vec<String>,
    env: String,
    aud: String,
    iat: u64,
    exp: u64,
}
fn verify(token: &str, c: &Claim, at: u64) -> Result<()> {
    let (input, sig) = token.rsplit_once('.').ok_or(DENIED)?;
    let raw: [u8; 32] = B64
        .decode(&c.target.issuer)
        .map_err(|_| DENIED)?
        .try_into()
        .map_err(|_| DENIED)?;
    let key = VerifyingKey::from_bytes(&raw).map_err(|_| DENIED)?;
    let signature =
        EdSignature::from_slice(&B64.decode(sig).map_err(|_| DENIED)?).map_err(|_| DENIED)?;
    key.verify_strict(input.as_bytes(), &signature)
        .map_err(|_| DENIED)?;
    let body = B64
        .decode(input.strip_prefix("sk1.").ok_or(DENIED)?)
        .map_err(|_| DENIED)?;
    let a: Claims = decode(&body)?;
    if a.v != 1
        || a.gid != format!("cg-{}", c.ticket)
        || a.p != [c.target.provider.as_str()]
        || a.env != c.target.environment
        || a.aud != c.target.audience()
        || a.iat < c.issued
        || a.iat > at
        || a.exp <= at
        || a.exp - a.iat > LIFETIME
        || a.exp > c.issued + REVIEW
    {
        return Err(DENIED);
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    data: Vec<Model>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    id: String,
}
fn models(provider: Provider, body: &[u8]) -> Result<String> {
    // The response is bounded by Transport. Require objects, then let the
    // typed decoder reject duplicate keys as well as unknown fields.
    let shape: serde_json::Value = serde_json::from_slice(body).map_err(|_| LOST)?;
    let items = shape.get("data").and_then(|v| v.as_array()).ok_or(LOST)?;
    if items.len() > provider.model_limit() || !items.iter().all(|v| v.is_object()) {
        return Err(LOST);
    }
    drop(shape);
    let p: Page = serde_json::from_slice(body).map_err(|_| LOST)?;
    if p.data.len() > provider.model_limit() {
        return Err(LOST);
    }
    let mut ids = Vec::new();
    for m in p.data {
        let s = m.id;
        if !provider.valid_model(&s) {
            return Err(LOST);
        }
        ids.push(s);
    }
    serde_json::to_string(&ids).map_err(|_| LOST)
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Answer {
    model: String,
    text: String,
    finish_reason: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delivery {
    ticket: String,
    answer: Answer,
}
fn answer(c: &Claim, bytes: &[u8]) -> Result<String> {
    let shape: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| LOST)?;
    if !shape["answer"].is_object() {
        return Err(LOST);
    }
    let d: Delivery = decode(bytes).map_err(|_| LOST)?;
    let a = d.answer;
    if d.ticket != c.ticket
        || a.model != c.generation.as_ref().ok_or(LOST)?.model
        || !matches!(a.finish_reason.as_str(), "stop" | "length")
        || a.text.contains("sk1.")
        || a.text.contains("sk-")
    {
        return Err(LOST);
    }
    serde_json::to_string(&a).map_err(|_| LOST)
}
const UNAVAILABLE: &str = "Gateway health not confirmed. Check the test gateway version, hostname and deployment. No credentials sent.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Health {
    service: String,
    version: u8,
}

fn check_marker(bytes: &[u8]) -> Result<()> {
    let marker: Health = decode(bytes).map_err(|_| UNAVAILABLE)?;
    if marker.service != "devkey-gateway" || marker.version != 1 {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

pub(super) fn configured(p: &Profile) -> Result<serde_json::Value> {
    if !p.valid() {
        return Err(INVALID);
    }
    Ok(serde_json::json!({
        "schema":1, "gateway":format!("https://{}", p.target.gateway),
        "configuredRoute":{"method":"GET","provider":p.target.provider,"url":p.target.audience()},
        "environment":p.target.environment,"origin":"test","health":null,
        "routes":[],"token":null,"credentialsReturned":false
    }))
}

// Liveness is separate from the authenticated read. Even a genuine response
// is not evidence of a matching provider, an accessible pool or a valid grant.
pub(super) fn gateway(p: &Profile, check: bool, http: Transport) -> Result<String> {
    let value = if check {
        checked_gateway(p, http)?
    } else {
        configured(p)?
    };
    Ok(value.to_string())
}

pub(super) fn checked_gateway(p: &Profile, http: Transport) -> Result<serde_json::Value> {
    let mut value = configured(p)?;
    let url = format!("https://{}/healthz", p.target.gateway);
    let body = http.call(&url, None, None).map_err(|_| UNAVAILABLE)?;
    check_marker(&body)?;
    value["health"] = "up".into();
    Ok(value)
}

fn format_models(p: &Profile, ids: String, report: bool) -> Result<String> {
    if !report {
        return Ok(ids);
    }
    // Only the completed model read can reach here. The bearer has already
    // been dropped. This receipt grants no rights to subsequent requests.
    let mut value = configured(p)?;
    value["routes"] = serde_json::json!([value["configuredRoute"]]);
    value["token"] = "acceptedForRead".into();
    value["models"] = serde_json::from_str(&ids).map_err(|_| LOST)?;
    Ok(value.to_string())
}
pub(super) fn paid(
    p: &Profile,
    key: &SigningKey,
    http: Transport,
    generation: grants::Generation,
    display: Option<&str>,
) -> Result<String> {
    if !p.valid() {
        return Err(INVALID);
    }
    let client = Enrollment::new(p, key)?;
    let secret = random()?;
    let started = Instant::now();
    let c = Claim {
        owner: p.owner.clone(),
        device: client.device,
        ticket: grants::stream_ticket(&p.site, &secret).ok_or(INVALID)?,
        issued: now()?.saturating_sub(1),
        generation: Some(generation),
        target: p.target.clone(),
    };
    let notice = locator::prepare(display, &p.site, &c)?;
    submit(p, key, client.public_key, &http, &c, false, None)?;
    show(p, &c);
    #[cfg(test)]
    if http.loopback.is_some() {
        locator::fixture(&p.site, &c);
    }
    if let Some(notice) = notice {
        // Failure to display never repeats or cancels an accepted request.
        notice.show(&p.site, &c);
    }
    poll(p, &http, &c, &secret, started, Poll::UntilDecision, |_| {
        Err(INVALID)
    })
}

fn kind(c: &Claim) -> &'static str {
    if c.generation.is_some() {
        "streams"
    } else {
        "grants"
    }
}

enum Workload<'a> {
    Direct(&'a str),
    Exchange(&'a str),
}

fn exchange_token(p: &Profile, raw: &str, http: &Transport) -> Result<Zeroizing<String>> {
    use grants::workload;
    if !workload::exchange_destination(&p.site, raw, now()?) {
        return Err(INVALID);
    }
    // JWT compact encoding uses only form-safe characters. Profile sites are
    // HTTPS hostnames without paths, queries or fragments.
    let host = p.site.strip_prefix("https://").ok_or(INVALID)?;
    let form = Zeroizing::new(format!(
        "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&resource=https%3A%2F%2F{host}%2Fv1%2Fgrants%2Frequest&assertion={raw}"
    ));
    let reply = http.call(
        &format!("{}{}", p.site, workload::TOKEN_PATH),
        Some(form.as_bytes()),
        None,
    )?;
    access_reply(&reply)
}

fn access_reply(bytes: &[u8]) -> Result<Zeroizing<String>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Access<'a> {
        access_token: &'a str,
        token_type: &'a str,
        issued_token_type: &'a str,
        expires_in: u64,
    }
    if bytes.first() != Some(&b'{') {
        return Err(LOST);
    }
    let reply: Access<'_> = serde_json::from_slice(bytes).map_err(|_| LOST)?;
    if reply.token_type != "Bearer"
        || reply.issued_token_type != grants::workload::ACCESS_TYPE
        || !(1..=300).contains(&reply.expires_in)
        || grants::workload::access_id(reply.access_token).is_none()
    {
        return Err(LOST);
    }
    Ok(Zeroizing::new(reply.access_token.to_string()))
}

fn submit(
    p: &Profile,
    key: &SigningKey,
    public_key: String,
    http: &Transport,
    c: &Claim,
    window: bool,
    auth: Option<Workload<'_>>,
) -> Result<()> {
    let kind = kind(c);
    if !c.valid(&p.site, now()?) {
        return Err(INVALID);
    }
    if window && c.generation.is_some() {
        return Err(INVALID);
    }
    let mut access = None;
    let mut assertion = None;
    let message = if let Some(Workload::Exchange(raw)) = auth {
        if window || c.generation.is_some() {
            return Err(INVALID);
        }
        let token = exchange_token(p, raw, http)?;
        if now()?.saturating_sub(c.issued) > 30 {
            return Err(LOST);
        }
        let hash = grants::workload::access_id(&token).ok_or(LOST)?;
        access = Some(token);
        grants::workload::access_message(&p.site, c, &hash)
    } else if let Some(Workload::Direct(raw)) = auth {
        assertion = Some(raw);
        if window || c.generation.is_some() || !grants::workload::addressed_to(&p.site, raw, now()?)
        {
            return Err(INVALID);
        }
        grants::workload::message(&p.site, c, raw)
    } else if window {
        grants::windows::message(&p.site, c)
    } else {
        c.message(&p.site)
    };
    let operation = if window { "window-request" } else { "request" };
    let sig: Signature = key.sign(message.as_bytes());
    let signature = STANDARD.encode(sig.to_der());
    let encoded = Zeroizing::new(
        if let Some(assertion) = assertion {
            serde_json::to_vec(&grants::workload::Proof {
                claim: c.clone(),
                public_key,
                signature,
                assertion,
            })
        } else {
            serde_json::to_vec(&Request {
                claim: c.clone(),
                public_key,
                signature,
            })
        }
        .map_err(|_| INVALID)?,
    );
    let reply = http.call(
        &format!("{}/v1/{kind}/{operation}", p.site),
        Some(&encoded),
        access.as_ref().map(|v| v.as_str()),
    )?;
    let receipt: Receipt = decode(&reply)?;
    if receipt.ticket != c.ticket || receipt.state != if window { "approved" } else { "pending" } {
        return Err(DENIED);
    }
    Ok(())
}
fn show(p: &Profile, c: &Claim) {
    if let Some(g) = &c.generation {
        eprintln!(
            "{}\n{} · {}\n模型 {} · 最多 {} tokens\n核对码 {}\n客户端 {}\n申请 {}\n请在 iPhone 查看计费生成申请。即使未收到结果也可能计费，请勿自动重试。",
            p.site,
            c.audience(),
            c.target.environment,
            g.model,
            g.max_tokens,
            c.code(&p.site),
            c.device,
            c.ticket
        );
    } else {
        eprintln!(
            "{}\n{} · {}\n核对码 {}\n客户端 {}\n授权编号 cg-{}\n请在 iPhone 查看云端模型申请。",
            p.site,
            c.target.audience(),
            c.target.environment,
            c.code(&p.site),
            c.device,
            c.ticket
        );
    }
}

enum Poll {
    UntilDecision,
    Once,
}

fn poll(
    p: &Profile,
    http: &Transport,
    c: &Claim,
    secret: &str,
    started: Instant,
    policy: Poll,
    mut save: impl FnMut(catalog::Stage) -> Result<()>,
) -> Result<String> {
    let paid = c.generation.is_some();
    let kind = kind(c);
    let pickup = Pickup {
        claim: c.clone(),
        secret: secret.to_string(),
    };
    let data = Zeroizing::new(serde_json::to_vec(&pickup).map_err(|_| INVALID)?);
    let url = format!("{}/v1/{kind}/collect", p.site);
    while started.elapsed().as_secs() < REVIEW && c.valid(&p.site, now()?) {
        let result = http.call(&url, Some(&data), None)?;
        if started.elapsed().as_secs() >= REVIEW || !c.valid(&p.site, now()?) {
            return Err(LOST);
        }
        if !paid && result.first() == Some(&b'"') {
            let token =
                Zeroizing::new(serde_json::from_slice::<String>(&result).map_err(|_| DENIED)?);
            verify(&token, c, now()?)?;
            // Persist an uncertain outcome before the one allowed gateway GET.
            save(catalog::Stage::Reading)?;
            verify(&token, c, now()?)?;
            let page = http.call(&c.target.audience(), None, Some(&token))?;
            verify(&token, c, now()?)?;
            let ids = models(Provider::parse(&c.target.provider).ok_or(DENIED)?, &page)?;
            save(catalog::Stage::Read)?;
            return Ok(ids);
        }
        match decode::<Receipt>(&result) {
            Ok(receipt) if receipt.ticket == c.ticket && receipt.state == "pending" => {}
            Ok(receipt) if !paid && receipt.ticket == c.ticket && receipt.state == "denied" => {
                save(catalog::Stage::Denied)?;
                return Err(DENIED);
            }
            Err(_) if paid => return answer(c, &result),
            _ => return Err(DENIED),
        }
        if matches!(policy, Poll::Once) {
            return Err(DENIED);
        }
        std::thread::sleep(if cfg!(test) {
            Duration::from_millis(50)
        } else {
            Duration::from_secs(5)
        });
    }
    Err(DENIED)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exchange_response_requires_exact_one_shot_access_shape() {
        use serde_json::json;
        let access = format!("dkw1.{}", B64.encode([7; 32]));
        let response = json!({"access_token":access,"expires_in":300,"token_type":"Bearer",
            "issued_token_type":grants::workload::ACCESS_TYPE});
        let text = response.to_string();
        assert!(access_reply(text.as_bytes()).is_ok_and(|v| v.as_str() == access));
        for (k, v) in [
            ("expires_in", json!(0)),
            ("expires_in", json!(301)),
            ("refresh_token", json!("extra")),
            ("access_token", json!("sk1.example")),
            ("access_token", json!("dkw1.bad")),
            ("token_type", json!("other")),
            ("issued_token_type", json!("other")),
        ] {
            let mut invalid = response.clone();
            invalid[k] = v;
            assert_eq!(
                access_reply(invalid.to_string().as_bytes()).err(),
                Some(LOST)
            );
        }
        assert!(access_reply(text.replace('{', r#"{"expires_in":42,"#).as_bytes()).is_err());
    }

    fn target() -> (Target, ed25519_dalek::SigningKey) {
        let key = grants::key(&B64.encode([1; 32])).unwrap();
        (
            Target {
                gateway: "health.example.com".into(),
                environment: "demo".into(),
                provider: "openai".into(),
                issuer: B64.encode(key.verifying_key().as_bytes()),
            },
            key,
        )
    }
    #[test]
    fn gateway_marker_is_exact_and_never_echoes_untrusted_data() {
        check_marker(br#"{"service":"devkey-gateway","version":1}"#).unwrap();
        for bad in [
            r#"{"service":"shipkey-gateway","version":1}"#,
            r#"{"service":"devkey-gateway","version":2}"#,
            r#"{"service":"devkey-gateway","version":1,"owner":"canary"}"#,
            r#"{"service":"other","service":"devkey-gateway","version":1}"#,
            r#"{"service":"devkey-gateway","version":1,"version":1}"#,
            r#"["devkey-gateway",1]"#,
            "<html>canary</html>",
        ] {
            assert_eq!(check_marker(bad.as_bytes()), Err(UNAVAILABLE));
        }
    }

    #[test]
    fn gateway_check_only_gets_the_marker_without_a_key_or_redirect() {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let (target, _) = target();
        let p = Profile {
            site: "https://account.example.com".into(),
            owner: B64.encode([3; 32]),
            target,
        };
        let good = r#"{"service":"devkey-gateway","version":1}"#;
        let large = format!("{good}{}", " ".repeat(4097));
        for (status, extra, body, ok) in [
            ("200 OK", "", good, true),
            ("200 OK", "", large.as_str(), false),
            ("200 OK", "Content-Encoding: gzip\r\n", good, false),
            ("302 Found", "Location: /canary\r\n", good, false),
            ("200 OK", "", "canary", false),
            ("403 Forbidden", "", good, false),
        ] {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = server.local_addr().unwrap();
            std::thread::scope(|scope| {
                let peer=scope.spawn(|| {
                    let (mut socket,_) = server.accept().unwrap();
                    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut lines=BufReader::new(&socket).lines();
                    assert_eq!(lines.next().unwrap().unwrap(), "GET /health.example.com/healthz HTTP/1.1");
                    for header in lines {
                        let s=header.unwrap().to_ascii_lowercase();
                        if s.is_empty(){break}
                        for forbidden in ["authorization", "api-key", "cookie", "sk1.", "canary"] {
                            assert!(!s.contains(forbidden));
                        }
                    }
                    write!(socket,"HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
                });
                let result = gateway(
                    &p,
                    true,
                    Transport {
                        loopback: Some(addr),
                    },
                );
                if ok {
                    let info: serde_json::Value = decode(result.unwrap().as_bytes()).unwrap();
                    assert_eq!(info["health"], "up");
                    assert!(info["token"].is_null());
                    assert_eq!(info["routes"], serde_json::json!([]));
                } else {
                    assert_eq!(result, Err(UNAVAILABLE));
                }
                peer.join().unwrap();
            });
            server.set_nonblocking(true).unwrap();
            assert_eq!(
                server.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }

    #[test]
    fn grant_client_rejects_mismatched_identity_audience_and_expiry() {
        let (target, k) = target();
        let mut c = Claim {
            owner: B64.encode([3; 32]),
            device: B64.encode([4; 32]),
            ticket: B64.encode([5; 32]),
            target,
            generation: None,
            issued: 100,
        };
        let t = grants::token("https://account.example.com", &c, &k, 110, 150).unwrap();
        verify(&t, &c, 110).unwrap();
        assert!(verify(&t, &c, 109).is_err());
        assert!(verify(&t, &c, 150).is_err());
        assert!(verify(&format!("{}A", t.as_str()), &c, 120).is_err());
        c.target.gateway = "other.example.com".into();
        assert!(verify(&t, &c, 120).is_err());
        c.target.gateway = "health.example.com".into();
        c.ticket = B64.encode([7; 32]);
        assert!(verify(&t, &c, 120).is_err());
    }
    #[test]
    fn declared_text_requires_explicit_mode_and_fits_the_encrypted_inbox() {
        let check = |bytes: &[u8], declared| text_input(bytes, declared, "demo", "32", "openai");
        let simple = br#"{"text":"hi","details":{"title":"approval"}}"#;
        assert!(check(simple, true).is_ok());
        assert!(check(simple, false).is_err());
        assert!(check(b"hello", true).is_err());
        for bad in [
            r#"{"text":"hi","details":null}"#,
            r#"{"text":"hi","details":["task",null]}"#,
            r#"{"text":"hi","details":{"spend":[1,0,[]]}}"#,
            r#"{"text":"hi","details":{"title":"task","spend":null}}"#,
            r#"{"text":"hi","details":{"title":"first","title":"second"}}"#,
            r#"{"text":"hi","details":{"title":"sk-token"}}"#,
            r#"{"text":"hi","details":{"title":"masked\u202etext"}}"#,
            r#"{"text":"hi","details":{"spend":{"limitUsd":0.01,"estimateUsd":0.02}}}"#,
            r#"{"text":"hi","details":{"spend":{"limitUsd":0.001}}}"#,
        ] {
            assert!(check(bad.as_bytes(), true).is_err());
        }
        let mut v = serde_json::json!({"text":"x","details":{"title":"验".repeat(80),
            "spend":{"limitUsd":2,"services":(0..14).map(|i|format!("service-{i:030}")).collect::<Vec<_>>()}}});
        let g = check(&serde_json::to_vec(&v).unwrap(), true).unwrap();
        let remaining = 1022 - serde_json::to_vec(&g).unwrap().len();
        v["text"] = "x".repeat(1 + remaining).into();
        assert!(check(&serde_json::to_vec(&v).unwrap(), true).is_ok());
        v["text"] = "x".repeat(2 + remaining).into();
        assert!(check(&serde_json::to_vec(&v).unwrap(), true).is_err());
    }

    #[test]
    fn paid_client_rejects_tokens_swaps_and_extra_fields() {
        let c = Claim {
            owner: B64.encode([1; 32]),
            device: B64.encode([2; 32]),
            issued: 20,
            ticket: B64.encode([3; 32]),
            target: target().0,
            generation: Some(grants::Generation {
                details: None,
                model: "sample".into(),
                max_tokens: 16,
                text: "hello".into(),
            }),
        };
        let ok = serde_json::json!({"ticket":c.ticket,"answer":{"model":"sample","finishReason":"length","text":"OK"}});
        let input = ok.to_string();
        assert!(answer(&c, input.as_bytes()).is_ok());
        for bad in [
            input.replace("sample", "other"),
            input.replace("length", "error"),
            input.replace("OK", "sk1.secret"),
            input.replace("OK", "sk-secret"),
            input.replace(&c.ticket, &c.device),
            input.replace(r#""text":"OK""#, r#""text":"OK","extra":1"#),
            input.replace(r#""text":"OK""#, r#""text":"OK","text":"OK""#),
            serde_json::json!({"ticket":c.ticket,"answer":["sample","OK","stop"]}).to_string(),
            r#""sk1.secret""#.into(),
        ] {
            assert!(answer(&c, bad.as_bytes()).is_err())
        }
    }

    #[test]
    fn grant_client_never_echoes_provider_fields() {
        assert_eq!(
            models(Provider::Openai, br#"{"data":[{"id":"safe.v2"}]}"#).unwrap(),
            r#"["safe.v2"]"#
        );
        for value in [
            r#"{"data":[{"id":"sk-secret"}]}"#,
            r#"{"data":[{"id":"sk1.secret"}]}"#,
            r#"{"data":[{"id":"x","extra":"private"}]}"#,
            r#"{"data":[{"id":"x y"}]}"#,
            r#"[[{"id":"x"}]]"#,
            r#"{"data":[["x"]]}"#,
            r#"{"data":[{"id":"x","id":"y"}]}"#,
            r#"{"data":[],"data":[]}"#,
        ] {
            assert!(models(Provider::Openai, value.as_bytes()).is_err());
        }
    }
    #[test]
    fn grant_client_limits_qualified_models_to_reviewed_provider() {
        let page = br#"{"data":[{"id":"org/test:free"}]}"#;
        assert_eq!(
            models(Provider::Openrouter, page).unwrap(),
            r#"["org/test:free"]"#
        );
        for provider in [
            Provider::Openai,
            Provider::Anthropic,
            Provider::Xai,
            Provider::Deepseek,
            Provider::Gemini,
            Provider::Elevenlabs,
            Provider::Ark,
            Provider::Fish,
        ] {
            assert!(models(provider, page).is_err());
        }
        assert!(models(Provider::Gemini, br#"{"data":[{"id":"models/test"}]}"#).is_ok());
        for id in [
            "org/../test",
            "org/sk-secret",
            "plain",
            "org/",
            "/test",
            "a/b/c",
            "models/..",
        ] {
            let page = serde_json::to_vec(&serde_json::json!({"data":[{"id":id}]})).unwrap();
            assert!(models(Provider::Openrouter, &page).is_err());
            assert!(models(Provider::Gemini, &page).is_err());
        }
    }
    #[test]
    fn enrollment_requires_independently_pinned_owning_site_and_key() {
        let p = Profile {
            site: "https://account.example.com".into(),
            owner: B64.encode([2; 32]),
            target: target().0,
        };
        let key = SigningKey::random(&mut OsRng);
        let mut e = Enrollment::new(&p, &key).unwrap();
        let device = e.device.clone();
        assert!(
            e.statement(&p.site, &p.owner, &device, true)
                .unwrap()
                .starts_with("INSERT INTO devices")
        );
        assert!(
            e.statement(&p.site, &p.owner, &device, false)
                .unwrap()
                .starts_with("UPDATE devices")
        );
        assert!(
            e.statement(&p.site, &p.owner, &B64.encode([1; 32]), true)
                .is_err()
        );
        assert!(
            e.statement("https://other.example.com", &p.owner, &device, true)
                .is_err()
        );
        assert!(
            e.statement(&p.site, &B64.encode([0; 32]), &device, true)
                .is_err()
        );
        e.public_key = "' invalid".into();
        assert!(e.statement(&p.site, &p.owner, &device, true).is_err());
    }

    #[test]
    fn retirement_pins_the_full_catalog_ticket_and_enrollment() {
        let p = Profile {
            site: "https://accounts.example.org".into(),
            owner: B64.encode([2; 32]),
            target: target().0,
        };
        let e = Enrollment::new(&p, &SigningKey::random(&mut OsRng)).unwrap();
        let ticket = B64.encode([1; 32]);
        let gid = format!("cg-{ticket}");
        let retire = |id: &str| e.retire(&p.site, &p.owner, &e.device, id);
        let sql = retire(&gid).unwrap();
        assert!(sql.starts_with("UPDATE catalog_grants SET state='denied'"));
        assert!(sql.contains(&format!("ticket='{ticket}'")));
        assert!(!sql.contains("UPDATE sessions") && !sql.contains("UPDATE devices"));
        for bad in [
            "cg-",
            ticket.as_str(),
            &format!("pg-{ticket}"),
            &format!("{gid}="),
            &format!("{gid}'"),
        ] {
            assert!(retire(bad).is_err());
        }
        assert!(e.retire(&p.site, &e.device, &e.device, &gid).is_err());
        assert!(e.retire(&p.site, &p.owner, &ticket, &gid).is_err());
        assert!(
            e.retire("https://other.example.org", &p.owner, &e.device, &gid)
                .is_err()
        );
    }

    #[test]
    #[ignore = "requires two unpacked Workers and the isolated test bridge"]
    fn grant_client_with_packaged_workers() {
        let endpoint = std::env::var("DEVKEY_GRANT_TEST_ENDPOINT").unwrap();
        let addr: std::net::SocketAddr = endpoint.parse().unwrap();
        assert!(addr.ip().is_loopback());
        let profile: Profile = decode(
            std::env::var("DEVKEY_GRANT_TEST_PROFILE")
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
        let case = std::env::var("DEVKEY_GRANT_TEST_CASE").unwrap();
        let key = if case == "window" {
            SigningKey::from_slice(&[9; 32]).unwrap()
        } else {
            SigningKey::random(&mut OsRng)
        };
        let http = Transport {
            loopback: Some(addr),
        };
        let mut checked_pin = None;
        if case == "invite" || case == "window" {
            assert_eq!(profile.site, "https://accounts.example.org");
            let result = enroll::run(&profile, &key, http, true).unwrap();
            let report: serde_json::Value = decode(result.as_bytes()).unwrap();
            let e = Enrollment::new(&profile, &key).unwrap();
            assert_eq!(report["state"], "joined");
            assert_eq!(report["device"], e.device);
            let route = serde_json::json!({"site":profile.site,"target":profile.target});
            let pin =
                cloud_setup::pin(route.to_string().as_bytes(), &profile.owner, &e.device).unwrap();
            let view: serde_json::Value = if case == "window" {
                crate::mcp::tests::fixture_probe(&profile, &pin, http)
            } else {
                let probe = cloud_setup::probe(&profile, &key, &pin, http).unwrap();
                decode(probe.as_bytes()).unwrap()
            };
            assert_eq!(
                view,
                serde_json::json!({
                    "localOnly":false,"identityMatched":true,"enrollmentChecked":true,
                    "enrollment":"active","gatewayHealth":"up","permissionChecked":false,
                    "grantRequested":false
                })
            );
            checked_pin = Some(pin);
        }
        if let Some(scenario) = case.strip_prefix("paid-") {
            let budget = scenario.strip_prefix("budget-");
            let scenario = budget.unwrap_or(scenario);
            let model = if profile.target.provider == "openrouter" {
                "org/example-text"
            } else {
                "example-text"
            };
            let result = paid(
                &profile,
                &key,
                Transport {
                    loopback: Some(addr),
                },
                if matches!(scenario, "xai" | "deny") || budget.is_some() {
                    let input = serde_json::json!({"text":"只回复 OK","details":{"title":"生成测试","spend":{"limitUsd":1.50,"estimateUsd":0.11,"services":[profile.target.provider]}}});
                    text_input(
                        &serde_json::to_vec(&input).unwrap(),
                        true,
                        model,
                        "32",
                        &profile.target.provider,
                    )
                    .unwrap()
                } else {
                    text_input(
                        "只回复 OK".as_bytes(),
                        false,
                        model,
                        "32",
                        &profile.target.provider,
                    )
                    .unwrap()
                },
                None,
            );
            match scenario.strip_prefix("live-").unwrap_or(scenario) {
                "withdraw-race" if result.is_err() => {
                    assert!(matches!(result.unwrap_err(), DENIED | LOST));
                    println!("Withdrawal won.");
                }
                "openai" | "xai" | "openrouter" | "deepseek" | "ark" | "race" | "withdraw-race" => {
                    let got: serde_json::Value = decode(result.unwrap().as_bytes()).unwrap();
                    assert_eq!(
                        got,
                        serde_json::json!({"model":model,"text":"OK","finishReason":"stop"})
                    );
                }
                "deny" | "retire" | "withdraw" => assert_eq!(result.unwrap_err(), DENIED),
                "downgrade" | "no-store" | "reused-key" | "no-cleanup" | "off" | "account"
                | "device" | "wrong-key" | "no-access" | "disable" | "logout" | "in-flight"
                | "truncated" | "expired" | "revoked" | "empty" | "missing" | "paused"
                | "block" | "pause-flight" | "block-flight" | "version-flight" | "wrong-model"
                | "dual" | "typo" | "future" | "midstream" | "legacy-issuer" | "legacy-edge" => {
                    assert_eq!(result.unwrap_err(), LOST)
                }
                _ => panic!("unknown case"),
            }
            println!("Verified reviewed client.");
            return;
        }
        if case.starts_with("recover-") {
            // Test-only signer. Never load private credentials into the loopback adapter.
            let key = SigningKey::from_slice(&[9; 32]).unwrap();
            let d = std::path::PathBuf::from(env::var("DEVKEY_GRANT_TEST_DIR").unwrap());
            assert!(
                d.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("devkey-grant-test-")
            );
            directory(&d, false).unwrap();
            assert_eq!(profile.site, "https://accounts.example.org");
            let pin = env::var("DEVKEY_GRANT_TEST_PIN").unwrap();
            crate::cloud_setup::verify(&profile, &key, &pin).unwrap();
            let step = env::var("DEVKEY_GRANT_TEST_STEP").unwrap();
            if step == "watch" {
                crate::mcp::tests::fixture_watch(
                    &d,
                    &pin,
                    http,
                    env::var("DEVKEY_GRANT_TEST_ID").unwrap(),
                    case == "recover-deny",
                );
                println!("Verified remote receipt without pickup.");
                println!("Verified recovery step.");
                return;
            }
            if case == "recover-normal" && step == "request" {
                crate::mcp::tests::fixture_gateway(&d, &pin, http);
            } else if step != "wait" {
                gateway(
                    &profile,
                    true,
                    Transport {
                        loopback: Some(addr),
                    },
                )
                .unwrap();
            }
            if step == "mcp" {
                crate::mcp::tests::fixture_stdio(&d, &pin, http);
                return;
            }
            let args = if step == "wait" {
                vec![
                    env::var("DEVKEY_GRANT_TEST_ID").unwrap(),
                    "--gateway-report".into(),
                ]
            } else {
                vec![]
            };
            if step == "request"
                && matches!(
                    case.as_str(),
                    "recover-normal" | "recover-ack" | "recover-deny"
                )
            {
                crate::mcp::tests::fixture_request(&d, &pin, http, case == "recover-ack");
                println!("Verified MCP submission and replay refusal.");
                println!("Verified recovery step.");
                return;
            }
            let result = catalog::run(
                &d,
                &profile,
                &key,
                Transport {
                    loopback: Some(addr),
                },
                &step,
                &args,
            );
            match (case.as_str(), step.as_str()) {
                ("recover-pending", "read") | ("recover-token" | "recover-read", "wait") => {
                    assert_eq!(result, Err(LOST))
                }
                (_, "request") => {
                    let info: serde_json::Value = decode(result.unwrap().as_bytes()).unwrap();
                    assert_eq!(info["state"], "submitted");
                }
                ("recover-deny", "wait") => assert_eq!(result, Err(DENIED)),
                (_, "wait") => {
                    let report: serde_json::Value = decode(result.unwrap().as_bytes()).unwrap();
                    assert_eq!(report["models"], serde_json::json!(["sample-v1"]));
                    assert_eq!(report["token"], "acceptedForRead");
                }
                _ => panic!("unknown recovery case"),
            }
            println!("Verified recovery step.");
            return;
        }
        let check = gateway(&profile, checked_pin.is_none(), http).unwrap();
        let view: serde_json::Value = decode(check.as_bytes()).unwrap();
        if checked_pin.is_none() {
            assert_eq!(view["health"], "up");
        }
        assert!(view["token"].is_null() && view["routes"] == serde_json::json!([]));
        assert_eq!(view["configuredRoute"]["url"], profile.target.audience());
        let report = case != "snapshot";
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("devkey-grant-test-{}", random().unwrap().as_str()));
        directory(&dir, true).unwrap();
        let args = if report {
            vec!["--gateway-report".to_string()]
        } else {
            vec![]
        };
        if case == "window" {
            save(
                &dir.join("client.json"),
                &serde_json::to_vec(&profile).unwrap(),
            )
            .unwrap();
            save(&dir.join("client.key"), &[9; 32]).unwrap();
            if std::env::var("DEVKEY_WINDOW_MCP").as_deref() == Ok("yes") {
                let pin = checked_pin.as_ref().unwrap();
                crate::mcp::tests::fixture_window_read(&dir, pin, http);
                crate::mcp::tests::fixture_window(&dir, pin, http, "inactive", 0);
                for file in ["client.json", "client.key", "catalog-request.json"] {
                    fs::remove_file(dir.join(file)).unwrap();
                }
                fs::remove_dir(&dir).unwrap();
                return;
            }
            crate::mcp::tests::fixture_window(
                &dir,
                checked_pin.as_ref().unwrap(),
                http,
                "available",
                2,
            );
        }
        if case == "window" && std::env::var("DEVKEY_WINDOW_REPEAT").as_deref() == Ok("yes") {
            let first = catalog::run(
                &dir,
                &profile,
                &key,
                Transport {
                    loopback: Some(addr),
                },
                "read-window",
                &[],
            )
            .unwrap();
            assert_eq!(first, r#"["sample-v1"]"#);
            crate::mcp::tests::fixture_window(
                &dir,
                checked_pin.as_ref().unwrap(),
                http,
                "cooldown",
                1,
            );
            // Integration-only wall-clock check of the normal cooldown.
            std::thread::sleep(Duration::from_secs(REVIEW + 1));
            crate::mcp::tests::fixture_window(
                &dir,
                checked_pin.as_ref().unwrap(),
                http,
                "available",
                1,
            );
        }
        let result = catalog::run(
            &dir,
            &profile,
            &key,
            Transport {
                loopback: Some(addr),
            },
            if case == "window" {
                "read-window"
            } else {
                "read"
            },
            &args,
        );
        if case == "window" {
            crate::mcp::tests::fixture_window(
                &dir,
                checked_pin.as_ref().unwrap(),
                http,
                "inactive",
                0,
            );
            fs::remove_file(dir.join("client.json")).unwrap();
            fs::remove_file(dir.join("client.key")).unwrap();
        }
        fs::remove_file(dir.join("catalog-request.json")).unwrap();
        fs::remove_dir(&dir).unwrap();
        let ids = result.map(|raw| {
            if !report {
                return raw;
            }
            let value: serde_json::Value = decode(raw.as_bytes()).unwrap();
            let mut expected = view.clone();
            expected["health"] = serde_json::Value::Null;
            expected["token"] = "acceptedForRead".into();
            expected["routes"] = serde_json::json!([view["configuredRoute"]]);
            expected["models"] = value["models"].clone();
            assert_eq!(value, expected);
            value["models"].to_string()
        });
        match std::env::var("DEVKEY_GRANT_TEST_CASE").as_deref() {
            Ok("deny" | "withdraw") => assert_eq!(ids.unwrap_err(), DENIED),
            Ok("in-flight") => assert_eq!(ids.unwrap_err(), LOST),
            Ok("provider-gemini") => assert_eq!(ids.unwrap(), r#"["models/sample-v1"]"#),
            Ok("provider-openrouter") => assert_eq!(ids.unwrap(), r#"["org/sample-v1:free"]"#),
            Ok(
                "provider-elevenlabs"
                | "provider-ark"
                | "provider-fish"
                | "provider-xai"
                | "provider-deepseek"
                | "provider-anthropic"
                | "logout"
                | "account"
                | "device"
                | "snapshot"
                | "sessions"
                | "ticket"
                | "invite"
                | "window",
            ) => {
                assert_eq!(ids.unwrap(), r#"["sample-v1"]"#)
            }
            _ => panic!("unknown test case"),
        }
        if case == "invite" {
            let pin = checked_pin.unwrap();
            assert!(cloud_setup::verify(&profile, &key, &pin).is_ok());
            assert_eq!(
                cloud_setup::probe(&profile, &key, &pin, http),
                Err(cloud_setup::UNCONFIRMED)
            );
            println!("Verified pinned probe before and after device revocation.");
        }
        println!("Verified Rust client through both packaged Workers.");
    }
}
