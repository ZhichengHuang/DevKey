//! Generate a single operator-reviewed statement, never connect to D1.
//! Device enrollment and user access remain separate in the account DB.
use super::{Deserialize, Profile, Result, USAGE, grants};

fn valid_version(version: &str) -> bool {
    version.len() == 32 && version.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
}

/// Only the new schema suffix. Require an existing replay table before any
/// DDL and never replace existing control rows or clear spent tickets.
pub(super) fn upgrade() -> Result<String> {
    const SCHEMA: &str = include_str!("../../../edge/review-spent.sql");
    let start = SCHEMA
        .find("CREATE TABLE review_control (")
        .ok_or("Missing control schema.")?;
    Ok(format!(
        "SELECT ticket,expires FROM review_spent WHERE 0;\n{}",
        SCHEMA[start..].trim_end()
    ))
}

pub(super) fn statement(profile: &Profile, model: &str, args: &[String]) -> Result<String> {
    // text_plan restricts every interpolated field to a closed ASCII
    // alphabet. The account identity is never copied to the private DB.
    let plan = profile.text_plan(model, "1")?;
    let audience = plan.audience();
    let issuer = plan.target.issuer;
    let environment = plan.target.environment;
    let scope = format!(
        "id=1 AND audience='{audience}' AND environment='{environment}' AND issuer='{issuer}' AND model='{model}'"
    );
    let review = grants::REVIEW;
    let fields = "version,enabled,since,resume_after,unixepoch() AS now";
    match args {
        [op] if op == "init" => Ok(format!(
            "INSERT INTO review_control(id,audience,environment,issuer,model,version,enabled,since,resume_after) VALUES(1,'{audience}','{environment}','{issuer}','{model}',lower(hex(randomblob(16))),0,0,0) RETURNING {fields};"
        )),
        [op] if op == "status" => Ok(format!(
            "SELECT {fields},(SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND tbl_name='review_blocks' AND name='review_blocks_expiry' AND replace(lower(sql),' ','') LIKE '%onreview_blocks(expires,ticket)') AS indexed_ok,(SELECT COUNT(*) FROM review_blocks) AS blocks,(SELECT COUNT(*) FROM review_blocks WHERE expires<=unixepoch()-120) AS overdue FROM review_control WHERE {scope};"
        )),
        [op] if op == "pause" => Ok(format!(
            "UPDATE review_control SET version=lower(hex(randomblob(16))),enabled=0,resume_after=MAX(resume_after,unixepoch()+{review}) WHERE {scope} RETURNING {fields};"
        )),
        [op, version] if op == "resume" && valid_version(version) => Ok(format!(
            "UPDATE review_control SET version=lower(hex(randomblob(16))),enabled=1,since=unixepoch(),resume_after=0 WHERE {scope} AND version='{version}' AND enabled=0 AND resume_after<=unixepoch() AND since<=unixepoch() RETURNING {fields};"
        )),
        [op, ticket] if op == "block" && grants::id(ticket) => Ok(format!(
            "INSERT INTO review_blocks(ticket,expires) SELECT '{ticket}',unixepoch()+{review} FROM review_control WHERE {scope} ON CONFLICT(ticket) DO UPDATE SET expires=MAX(review_blocks.expires,excluded.expires) RETURNING ticket,expires;"
        )),
        _ => Err(USAGE),
    }
}

#[derive(Deserialize)]
struct Response {
    success: bool,
    results: [Status; 1],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Status {
    version: String,
    enabled: u8,
    since: u64,
    resume_after: u64,
    now: u64,
    indexed_ok: u8,
    blocks: u64,
    overdue: u64,
}

/// Check the single row returned by the scoped status statement. This
/// doesn't establish database identity, change the policy or enable traffic.
pub(super) fn check(data: &[u8], restored: bool) -> Result<String> {
    const FAILED: &str = "Unverified gateway status. Check scope, index, clock and Wrangler JSON.";
    let shape: serde_json::Value = serde_json::from_slice(data).map_err(|_| FAILED)?;
    if !shape[0]["results"][0].is_object() {
        return Err(FAILED);
    }
    let [response]: [Response; 1] = serde_json::from_slice(data).map_err(|_| FAILED)?;
    let [s] = response.results;
    if !response.success
        || !valid_version(&s.version)
        || s.indexed_ok != 1
        || s.now == 0
        || s.now >= (1 << 53)
        || s.blocks >= (1 << 53)
        || s.since > s.now
        || s.enabled > 1
        || s.enabled == 1 && (s.since == 0 || s.resume_after != 0)
        || s.enabled == 0 && s.since != 0 && s.resume_after < s.since + grants::REVIEW
        || s.resume_after > s.now + grants::REVIEW
        || s.overdue > s.blocks
    {
        return Err(FAILED);
    }
    if s.overdue != 0 {
        return Err("Expired ticket blocks are overdue. Check the private gateway Cron.");
    }
    if restored && (s.enabled != 0 || s.resume_after > s.now || s.blocks != 0) {
        return Err(
            "Recovery check failed. Confirm the gateway is paused, isolation elapsed and blocks expired.",
        );
    }
    Ok(format!(
        "gateway controls: enabled={} version={} blocks={} overdue=0 wait_seconds={} recovery_check={restored}",
        s.enabled,
        s.version,
        s.blocks,
        s.resume_after.saturating_sub(s.now)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_requires_an_inactive_drained_gateway() {
        let row = serde_json::json!({"version":"b".repeat(32),"enabled":0,"since":500,"resume_after":680,"now":700,"blocks":0,"overdue":0,"indexed_ok":1});
        let raw = serde_json::json!([{"success":true,"results":[row]}]).to_string();
        assert!(check(raw.as_bytes(), true).is_ok());
        for v in [
            raw.replace(":680", ":790"),
            raw.replace("\"blocks\":0", "\"blocks\":1"),
            raw.replace(":680", ":0")
                .replace("\"enabled\":0", "\"enabled\":1"),
        ] {
            assert!(check(v.as_bytes(), false).is_ok());
            assert!(check(v.as_bytes(), true).is_err());
        }
        for v in [
            raw.replace(":700", ":499"),
            raw.replace("true", "false"),
            raw.replace("\"indexed_ok\":1", "\"indexed_ok\":0"),
            raw.replace("\"blocks\":0", "\"blocks\":0,\"blocks\":0"),
            raw.replace(&"b".repeat(32), "canary"),
            "[]".into(),
        ] {
            assert!(!check(v.as_bytes(), false).unwrap_err().contains("canary"));
        }
    }
}
