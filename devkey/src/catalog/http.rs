use super::*;
use ureq::{Agent, http::HeaderValue};

#[derive(Deserialize)]
struct Page {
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
    if !(16..=512).contains(&key.len())
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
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
    let mut reply = request.call().ok()?;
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
            .limit(512 * 1024)
            .read_to_vec()
            .ok()?,
    );
    let page: Page = serde_json::from_slice(&body).ok()?;
    if page.data.len() > 512 {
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
            || id.contains(key)
            || id.starts_with("sk-")
            || id.starts_with("sk1.")
        {
            return None;
        }
        models.push(id);
    }
    Some(models)
}
