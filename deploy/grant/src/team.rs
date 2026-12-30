//! Offline roster operations for one dedicated catalog deployment. Only
//! validated identifiers reach SQL. No account session can change membership.
use super::{INVALID, Profile, Result, grants};
use grants::team::{self, cosign};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn schema_guard() -> String {
    format!(
        "{} AND ({} OR {})",
        team::schema_guard(),
        cosign::ABSENT,
        cosign::schema_guard()
    )
}

pub fn operation(
    profile: &Profile,
    mode: &str,
    resource: &str,
    account: &str,
    role: &[String],
) -> Result<String> {
    if !profile.valid()
        || profile.owner != account
        || profile.target.resource(&profile.site) != resource
    {
        return Err(INVALID);
    }
    let scope = match role {
        [name] if name == "owner" => "owner",
        [name, device] if name == "member" && grants::id(device) => device.as_str(),
        _ => return Err(INVALID),
    };
    let filter = format!("resource='{resource}' AND owner='{account}' AND scope='{scope}'");
    let guard = schema_guard();
    match mode {
        "team-add" => Ok(format!(
            "INSERT INTO catalog_team(resource,owner,scope) SELECT '{resource}','{account}','{scope}' WHERE {guard} RETURNING resource,owner,scope;"
        )),
        "team-remove" => Ok(format!(
            "DELETE FROM catalog_team WHERE {filter} AND {guard} RETURNING resource,owner,scope;"
        )),
        "team-check" => Ok(format!(
            "SELECT EXISTS(SELECT 1 FROM catalog_team WHERE {filter}) AS assigned WHERE {guard};"
        )),
        _ => Err(INVALID),
    }
}

const MAX_ASSIGNMENTS: usize = 128;
const MISMATCH: &str = "Team audit failed. Keep access closed and check the database, schema, roster and active grants.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Roster {
    version: u8,
    site: String,
    target: grants::Target,
    assignments: Vec<Assignment>,
}

#[derive(Deserialize)]
#[serde(tag = "role", rename_all = "lowercase", deny_unknown_fields)]
enum Assignment {
    Owner { account: String },
    Member { account: String, device: String },
}

/// Use one private read-only statement so a concurrent change cannot
/// cause a torn read. Compare sets in both directions, not just totals.
pub fn audit(resource: &str, pin: &str, raw: &[u8]) -> Result<String> {
    let roster: Roster = super::decode(raw)?;
    if roster.version != 1
        || !roster.target.valid(&roster.site)
        || roster.target.resource(&roster.site) != resource
        || roster.assignments.len() > MAX_ASSIGNMENTS
        || format!("{:x}", Sha256::digest(raw)) != pin
    {
        return Err(INVALID);
    }
    let mut rows = BTreeSet::new();
    for a in &roster.assignments {
        let (account, scope) = match a {
            Assignment::Owner { account } => (account, "owner"),
            Assignment::Member { account, device } if grants::id(device) => {
                (account, device.as_str())
            }
            _ => return Err(INVALID),
        };
        if !grants::id(account) || !rows.insert((account, scope)) {
            return Err(INVALID);
        }
    }
    if rows
        .iter()
        .any(|(account, scope)| *scope != "owner" && rows.contains(&(account, "owner")))
    {
        return Err(INVALID);
    }
    let expected = if rows.is_empty() {
        "SELECT NULL,NULL WHERE 0".into()
    } else {
        let values = rows
            .iter()
            .map(|(account, scope)| format!("('{account}','{scope}')"))
            .collect::<Vec<_>>()
            .join(",");
        format!("VALUES {values}")
    };
    let schema = schema_guard();
    Ok(format!("WITH expected(owner,scope) AS ({expected})
SELECT '{resource}' AS resource,'{pin}' AS roster_sha256,unixepoch() AS observed,{schema} AS schema_ok,
    (SELECT COUNT(*) FROM expected) AS assignments,
    (SELECT COUNT(*) FROM expected e WHERE NOT EXISTS(
        SELECT 1 FROM catalog_team t WHERE t.resource='{resource}' AND t.owner=e.owner AND t.scope=e.scope)) AS missing,
    (SELECT COUNT(*) FROM catalog_team t WHERE t.resource<>'{resource}' OR NOT EXISTS(
        SELECT 1 FROM expected e WHERE t.owner=e.owner AND t.scope=e.scope)) AS unexpected,
    (SELECT COUNT(*) FROM expected e WHERE NOT EXISTS(
        SELECT 1 FROM accounts a WHERE a.id=e.owner AND a.disabled=0 AND
        (e.scope='owner' OR EXISTS(SELECT 1 FROM devices d WHERE d.owner=e.owner
            AND d.device=e.scope AND d.revoked=0 AND d.public_key<>a.public_key)))) AS inactive,
    (SELECT COUNT(*) FROM catalog_grants g WHERE g.expires>unixepoch()
        AND (g.state='pending' OR (g.state IN ('approved','collected') AND g.approved_until>unixepoch()))
        AND (g.resource<>'{resource}' OR NOT EXISTS(
            SELECT 1 FROM expected e WHERE g.owner=e.owner AND e.scope IN ('owner',g.device)))) AS outside_roster;"))
}

#[derive(Deserialize)]
struct Reply {
    success: bool,
    results: [Report; 1],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    resource: String,
    roster_sha256: String,
    observed: u64,
    schema_ok: u8,
    assignments: usize,
    missing: u64,
    unexpected: u64,
    inactive: u64,
    outside_roster: u64,
}

pub fn verify(resource: &str, pin: &str, raw: &[u8]) -> Result<String> {
    let shape: serde_json::Value = serde_json::from_slice(raw).map_err(|_| MISMATCH)?;
    if !shape[0]["results"][0].is_object() {
        return Err(MISMATCH);
    }
    let [reply]: [Reply; 1] = serde_json::from_slice(raw).map_err(|_| MISMATCH)?;
    let [r] = reply.results;
    let now = super::read::now().map_err(|_| MISMATCH)?;
    if !reply.success
        || !grants::id(resource)
        || pin.len() != 64
        || !pin.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        || r.resource != resource
        || r.roster_sha256 != pin
        || r.observed > now.saturating_add(5)
        || now.saturating_sub(r.observed) > 120
        || r.assignments > MAX_ASSIGNMENTS
        || r.schema_ok != 1
        || r.missing != 0
        || r.unexpected != 0
        || r.inactive != 0
        || r.outside_roster != 0
    {
        return Err(MISMATCH);
    }
    Ok(format!(
        "Verified team snapshot. assignments={}",
        r.assignments
    ))
}
