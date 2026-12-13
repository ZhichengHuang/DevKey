//! Fixed read-only D1 queries for the two separate databases. Operators run
//! Wrangler explicitly. Do not expose ticket IDs, ciphertext or raw diagnostics.
use super::{Deserialize, Result};
const FAILED: &str =
    "Unverified cleanup report. Check the selected database, schema and Wrangler JSON output.";
const ACCOUNT:&str="SELECT 'account' AS role, COUNT(*) AS total,
 COUNT(CASE WHEN expires<=unixepoch() THEN 1 END) AS expired,
 COUNT(CASE WHEN expires<=unixepoch()-120 THEN 1 END) AS overdue,
 COUNT(CASE WHEN typeof(issued)<>'integer' OR typeof(expires)<>'integer'
 OR expires<>issued+180 OR length(ticket)<>43 OR length(resource)<>43
 OR (state='pending' AND (typeof(details)<>'text' OR length(details)<>1423
 OR substr(details,1,4)<>'dk1.' OR substr(details,5) GLOB '*[^A-Za-z0-9_-]*'))
 OR (state<>'pending' AND details IS NOT NULL) THEN 1 END) AS malformed,
 (SELECT COUNT(*) FROM review_access WHERE enabled=1) AS enabled,
 (SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND tbl_name='review_requests'
 AND name='review_requests_expiry' AND replace(lower(sql),' ','') LIKE '%onreview_requests(expires,ticket)') AS indexed_ok
 FROM review_requests;";
const GATEWAY:&str="SELECT 'gateway' AS role, COUNT(*) AS total,
 COUNT(CASE WHEN expires<=unixepoch() THEN 1 END) AS expired,
 COUNT(CASE WHEN expires<=unixepoch()-120 THEN 1 END) AS overdue,
 COUNT(CASE WHEN typeof(expires)<>'integer' OR length(ticket)<>43 THEN 1 END) AS malformed,
 0 AS enabled,
 (SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND tbl_name='review_spent'
 AND name='review_spent_expiry' AND replace(lower(sql),' ','') LIKE '%onreview_spent(expires,ticket)') AS indexed_ok
 FROM review_spent;";

pub(super) fn query(role: &str) -> Result<&'static str> {
    match role {
        "account" => Ok(ACCOUNT),
        "gateway" => Ok(GATEWAY),
        _ => Err(super::USAGE),
    }
}

#[derive(Deserialize)]
struct Response {
    success: bool,
    results: [Report; 1],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    role: String,
    total: u64,
    expired: u64,
    overdue: u64,
    malformed: u64,
    enabled: u64,
    indexed_ok: u64,
}

pub(super) fn check(role: &str, data: &[u8], restore: bool) -> Result<String> {
    query(role)?;
    let shape: serde_json::Value = serde_json::from_slice(data).map_err(|_| FAILED)?;
    if !shape[0]["results"][0].is_object() {
        return Err(FAILED);
    }
    let [response]: [Response; 1] = serde_json::from_slice(data).map_err(|_| FAILED)?;
    let [r] = response.results;
    if !response.success
        || r.role != role
        || r.total >= (1 << 53)
        || r.enabled >= (1 << 53)
        || (role == "gateway" && r.enabled != 0)
        || r.expired > r.total
        || r.overdue > r.expired
        || r.malformed > r.total
    {
        return Err(FAILED);
    }
    if r.indexed_ok != 1 {
        return Err("Missing expected expiry index. Check the optional review migration.");
    }
    if r.malformed != 0 {
        return Err(
            "Unexpected review data or legacy plaintext. Isolate the deployment and check migration.",
        );
    }
    if r.overdue != 0 {
        return Err("Expired review data is overdue. Check Cron triggers and cleanup capacity.");
    }
    if restore && (r.total != 0 || r.enabled != 0) {
        return Err(
            "Recovery check failed. Isolate traffic, expire old tickets and disable paid access before reopening.",
        );
    }
    Ok(format!(
        "{role} review snapshot: rows={} expired={} overdue=0 enabled={} recovery_check={restore}",
        r.total, r.expired, r.enabled
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_rejects_mismatched_and_inconsistent_reports() {
        let row = serde_json::json!({"role":"account","total":1,"expired":1,"overdue":0,"enabled":2,"malformed":0,"indexed_ok":1});
        let raw =
            serde_json::json!([{"success":true,"results":[row],"meta":{"duration":1}}]).to_string();
        assert!(check("account", raw.as_bytes(), false).is_ok());
        assert!(check("account", raw.as_bytes(), true).is_err());
        assert!(check("gateway", raw.as_bytes(), false).is_err());
        for s in [
            raw.replace("true", "false"),
            raw.replace(r#""total":1"#, r#""total":0"#),
            raw.replace(r#""total":1"#, r#""total":1,"total":1"#),
            raw.replace(r#""overdue":0"#, r#""overdue":1"#),
            raw.replace(r#""malformed":0"#, r#""malformed":1"#),
            raw.replace(r#""indexed_ok":1"#, r#""indexed_ok":0"#),
            raw.replace(r#""enabled":2"#, r#""details":"canary""#),
            "[]".into(),
        ] {
            assert!(
                !check("account", s.as_bytes(), false)
                    .unwrap_err()
                    .contains("canary")
            )
        }
        assert!(query("arbitrary").is_err());
    }
}
