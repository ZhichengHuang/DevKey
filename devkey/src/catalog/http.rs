use super::*;
use ureq::{Agent, http::HeaderValue};

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    request_id: Option<String>,
    data: Vec<Model>,
}
#[derive(Deserialize)]
struct Model {
    id: String,
}

pub(super) fn fetch(
    provider: Provider,
    secret: Zeroizing<Vec<u8>>,
    #[cfg(test)] local: Option<std::net::SocketAddr>,
) -> Option<Vec<String>> {
    let key = std::str::from_utf8(&secret).ok()?;
    if !valid_secret(&secret) {
        return None;
    }
    let endpoint = provider.endpoint().to_owned();
    #[cfg(test)]
    let endpoint = match local {
        Some(a) if a.ip().is_loopback() => format!("http://{a}/v1/models"),
        Some(_) => return None,
        None => endpoint,
    };
    let config = Agent::config_builder()
        .proxy(None)
        .https_only(true)
        .max_redirects(0)
        .max_response_header_size(16384)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(12)));
    #[cfg(test)]
    let config = config.https_only(local.is_none());
    let agent = Agent::new_with_config(config.build());
    let request = agent
        .get(&endpoint)
        .header("accept", "application/json")
        .header("accept-encoding", "identity");
    let (header, value) = match provider {
        Provider::Openai => ("authorization", Zeroizing::new(format!("Bearer {key}"))),
        Provider::Anthropic => ("x-api-key", Zeroizing::new(key.to_owned())),
    };
    let mut value = HeaderValue::from_str(&value).ok()?;
    value.set_sensitive(true);
    let request = request.header(header, value);
    let request = match provider {
        Provider::Openai => request,
        Provider::Anthropic => request.header("anthropic-version", "2023-06-01"),
    };
    parse_reply(request.call().ok()?, Some(key), None)
}

pub(super) fn cloud(
    host: &str,
    id: &str,
    proof: Zeroizing<Vec<u8>>,
    #[cfg(test)] local: Option<std::net::SocketAddr>,
) -> Option<Vec<String>> {
    let reply = post(
        host,
        wire::CLOUD_PATH,
        proof,
        #[cfg(test)]
        local,
    )?;
    parse_reply(reply, None, Some(id))
}

pub(super) fn asc(
    app: &wire::Asc,
    host: &str,
    id: &str,
    proof: Zeroizing<Vec<u8>>,
    #[cfg(test)] local: Option<std::net::SocketAddr>,
) -> Option<()> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reply {
        request_id: String,
        #[serde(rename = "appId")]
        app_id: String,
        #[serde(rename = "bundleId")]
        bundle_id: String,
    }
    let reply = post(
        host,
        wire::ASC_PATH,
        proof,
        #[cfg(test)]
        local,
    )?;
    let bytes = read_json(reply, 1024)?;
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return None;
    }
    let r: Reply = serde_json::from_slice(&bytes).ok()?;
    (r.request_id == id && r.app_id == app.app_id && r.bundle_id == app.bundle_id).then_some(())
}

fn post(
    host: &str,
    suffix: &str,
    proof: Zeroizing<Vec<u8>>,
    #[cfg(test)] local: Option<std::net::SocketAddr>,
) -> Option<ureq::http::Response<ureq::Body>> {
    if !devkey_protocol::grant::valid_host(host) {
        return None;
    }
    let endpoint = format!("https://{host}{}", suffix);
    let config = Agent::config_builder()
        .proxy(None)
        .https_only(true)
        .max_redirects(0)
        .max_response_header_size(16384)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(18)));
    #[cfg(test)]
    let (endpoint, config) = match local {
        Some(a) if a.ip().is_loopback() => {
            (format!("http://{a}{}", suffix), config.https_only(false))
        }
        Some(_) => return None,
        None => (endpoint, config),
    };
    Agent::new_with_config(config.build())
        .post(&endpoint)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("accept-encoding", "identity")
        .header("cache-control", "no-store")
        .send(proof.as_slice())
        .ok()
}

fn read_json(
    mut reply: ureq::http::Response<ureq::Body>,
    limit: u64,
) -> Option<Zeroizing<Vec<u8>>> {
    if reply.status() != 200
        || reply.headers().contains_key("content-encoding")
        || !reply
            .headers()
            .get("content-type")?
            .to_str()
            .ok()?
            .split(';')
            .next()?
            .trim()
            .eq_ignore_ascii_case("application/json")
    {
        return None;
    }
    let body = Zeroizing::new(
        reply
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .ok()?,
    );
    Some(body)
}

fn parse_reply(
    reply: ureq::http::Response<ureq::Body>,
    key: Option<&str>,
    expected: Option<&str>,
) -> Option<Vec<String>> {
    let body = read_json(reply, 512 * 1024)?;
    let page: Page = serde_json::from_slice(&body).ok()?;
    if page.data.len() > 512 || (expected.is_some() && page.request_id.as_deref() != expected) {
        return None;
    }
    let mut models = Vec::with_capacity(page.data.len());
    for Model { id } in page.data {
        if id.is_empty()
            || id.len() > 128
            || !id.as_bytes()[0].is_ascii_alphanumeric()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".:_-".contains(&b))
            || key.is_some_and(|k| id.contains(k))
            || id.starts_with("sk-")
            || id.starts_with("sk1.")
        {
            return None;
        }
        models.push(id);
    }
    Some(models)
}
