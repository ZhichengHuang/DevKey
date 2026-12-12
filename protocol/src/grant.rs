//! Canonical approval scope shared by the phone and the local test issuer.
pub const OPERATION: &str = "gateway.grant";
pub const TTL: u64 = 300;
pub const WINDOW: u64 = 1800;
pub fn name(value: &str) -> bool {
    (1..=63).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !value.ends_with('-')
}
pub fn valid_host(host: &str) -> bool {
    host.len() <= 128 && host.contains('.') && host.split('.').all(name)
}
pub fn resource(env: &str, provider: &str, host: &str) -> Option<String> {
    (name(env) && name(provider) && valid_host(host))
        .then(|| format!("test|{env}|{provider}|{host}|{TTL}s|{WINDOW}s"))
}
pub fn parse(value: &str) -> Option<(&str, &str, &str)> {
    let mut parts = value.split('|').skip(1);
    let (env, provider, host) = (parts.next()?, parts.next()?, parts.next()?);
    (resource(env, provider, host)? == value).then_some((env, provider, host))
}

// This resource and its decision cannot be reused for private-pipe token
// delivery. Older clients reject the unknown scope instead of offering issue.
pub const VERIFY: &str = "verify-grant";
pub fn verification(env: &str, provider: &str, host: &str) -> Option<String> {
    resource(env, provider, host)?;
    Some(format!("verify|{env}|{provider}|{host}|once"))
}
pub fn parse_verification(value: &str) -> Option<(&str, &str, &str)> {
    let mut parts = value.split('|').skip(1);
    let (env, provider, host) = (parts.next()?, parts.next()?, parts.next()?);
    (verification(env, provider, host)? == value).then_some((env, provider, host))
}
