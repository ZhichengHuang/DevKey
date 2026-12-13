use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_pool_rules::registry::{Policy, hex_digest};

fn profile(input: &[u8]) -> Option<Policy> {
    if input.len() > 4096
        || !serde_json::from_slice::<serde_json::Value>(input)
            .ok()?
            .is_object()
    {
        return None;
    }
    serde_json::from_slice(input).ok()
}

// Emit a single reviewable statement, never contact D1. All dynamic SQL
// values are bounded decimal integers, fixed lowercase hex or Base64URL.
pub fn statement(args: &[String], input: &[u8], now: u64) -> Option<String> {
    match args {
        [mode] if mode == "scope" => profile(input)?.scope(),
        [mode, expected, prior, digest] if mode == "activate" => {
            let (line, raw) = std::str::from_utf8(input).ok()?.split_once('\n')?;
            let policy = profile(line.as_bytes())?;
            let scope = policy.scope()?;
            if &scope != expected
                || !(prior == "initial" || hex_digest(prior))
                || prior == digest
                || !hex_digest(digest)
            {
                return None;
            }
            let stamp = policy.verify(raw.as_bytes(), digest, now)?.timestamp();
            let payload = B64.encode(raw.as_bytes());
            Some(format!(
                "INSERT INTO pool_history(stamp,scope,digest,prior,payload) VALUES ({stamp},'{scope}','{digest}','{prior}','{payload}');"
            ))
        }
        [mode, expected, prior] if mode == "retire" => {
            let scope = profile(input)?.scope()?;
            if &scope != expected || !hex_digest(prior) {
                return None;
            }
            Some(format!(
                "INSERT INTO pool_history(stamp,scope,digest,prior,payload) VALUES ((SELECT MAX(stamp)+1 FROM pool_history),'{scope}','','{prior}','');"
            ))
        }
        _ => None,
    }
}
