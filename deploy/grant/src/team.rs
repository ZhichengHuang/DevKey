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

fn expected_rows(
    resource: &str,
    pin: &str,
    raw: &[u8],
    departing: Option<&str>,
) -> Result<(String, BTreeSet<String>)> {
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
    let affected: BTreeSet<String> = rows
        .iter()
        .filter(|(id, _)| Some(id.as_str()) == departing)
        .map(|(_, scope)| scope.to_string())
        .collect();
    if departing.is_some() && affected.is_empty() {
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
    Ok((expected, affected))
}

/// Use one private read-only statement so a concurrent change cannot
/// cause a torn read. Compare sets in both directions, not just totals.
pub fn audit(resource: &str, pin: &str, raw: &[u8]) -> Result<String> {
    let (expected, _) = expected_rows(resource, pin, raw, None)?;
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

/// Remove one account's assignments on the dedicated team deployment.
/// No account, device or session is deleted. The existing D1 triggers
/// invalidate claims, including the reviewer's endorsements in dual mode.
pub fn departure(
    mode: &str,
    resource: &str,
    pin: &str,
    account: &str,
    policy: &str,
    raw: &[u8],
) -> Result<String> {
    let (expected, scopes) = expected_rows(resource, pin, raw, Some(account))?;
    let affected = scopes.len();
    let (policy_schema, endorsements) = match policy {
        "single" => (cosign::ABSENT.to_owned(), "0"),
        "dual" => (
            cosign::schema_guard(),
            "EXISTS(
            SELECT 1 FROM catalog_cosigns c WHERE c.reviewer=departing.account
                AND c.resource=g.resource AND c.member=g.owner AND c.device=g.device
                AND c.ticket=g.ticket AND c.issued=g.issued AND c.endorsed=1
                AND EXISTS(SELECT 1 FROM expected WHERE owner=c.reviewer AND scope='owner'))",
        ),
        _ => return Err(INVALID),
    };
    let schema = team::schema_guard();
    // Match the entire pinned roster, including other accounts, at the time
    // of the statement. No dependency on a client-side read followed by a write.
    let guard = format!(
        "WITH expected(owner,scope) AS ({expected}),
        departing(account) AS MATERIALIZED (
            SELECT '{account}' WHERE {schema} AND {policy_schema}
            AND (SELECT foreign_keys FROM pragma_foreign_keys)=1
            AND NOT EXISTS(SELECT owner,scope FROM expected EXCEPT
                SELECT owner,scope FROM catalog_team WHERE resource='{resource}')
            AND NOT EXISTS(SELECT owner,scope FROM catalog_team EXCEPT
                SELECT owner,scope FROM expected)
            AND NOT EXISTS(SELECT 1 FROM catalog_team WHERE resource<>'{resource}'))"
    );
    match mode {
        "team-impact" => Ok(format!(
            "{guard},
            affected(kind,state) AS (
                SELECT CASE WHEN g.owner=departing.account THEN 'own' ELSE 'endorsed' END,g.state
                FROM catalog_grants g CROSS JOIN departing
                WHERE g.resource='{resource}' AND g.expires>unixepoch()
                    AND (g.state='pending' OR (g.state IN ('approved','collected') AND g.approved_until>unixepoch()))
                    AND ((g.owner=departing.account AND EXISTS(
                        SELECT 1 FROM expected WHERE owner=g.owner AND scope IN ('owner',g.device)))
                        OR {endorsements}))
            SELECT '{resource}' AS resource,'{pin}' AS roster_sha256,account,'{policy}' AS policy,
                unixepoch() AS observed,{affected} AS removing,
                (SELECT COUNT(*) FROM expected WHERE owner<>departing.account AND scope='owner') AS other_owners,
                (SELECT COUNT(*) FROM affected WHERE kind='own' AND state='pending') AS own_pending,
                (SELECT COUNT(*) FROM affected WHERE kind='own' AND state='approved') AS own_approved,
                (SELECT COUNT(*) FROM affected WHERE kind='own' AND state='collected') AS own_collected,
                (SELECT COUNT(*) FROM affected WHERE kind='endorsed' AND state='pending') AS endorsed_pending,
                (SELECT COUNT(*) FROM affected WHERE kind='endorsed' AND state='approved') AS endorsed_approved,
                (SELECT COUNT(*) FROM affected WHERE kind='endorsed' AND state='collected') AS endorsed_collected
            FROM departing;"
        )),
        "team-offboard" => {
            let now = super::read::now()?;
            let start = now.saturating_sub(5);
            let end = now.checked_add(120).ok_or(INVALID)?;
            // The uncorrelated list is fixed before the first row changes.
            Ok(format!(
                "DELETE FROM catalog_team WHERE resource='{resource}' AND owner IN (
                {guard} SELECT account FROM departing WHERE unixepoch() BETWEEN {start} AND {end})
                RETURNING resource,owner,scope,'{pin}' AS roster_sha256,{affected} AS expected_rows,
                    '{policy}' AS policy,unixepoch() AS observed;"
            ))
        }
        _ => Err(INVALID),
    }
}

#[derive(Deserialize)]
struct RemovalReply {
    success: bool,
    results: Vec<Removed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Removed {
    resource: String,
    owner: String,
    scope: String,
    roster_sha256: String,
    expected_rows: usize,
    policy: String,
    observed: u64,
}

/// Check a fresh, local Wrangler receipt against the independent BEFORE
/// roster. A matching response is not a signed proof or a post-change audit.
pub fn verify_departure(
    resource: &str,
    pin: &str,
    account: &str,
    policy: &str,
    raw: &[u8],
    receipt: &[u8],
) -> Result<String> {
    let (_, mut scopes) = expected_rows(resource, pin, raw, Some(account))?;
    let count = scopes.len();
    let shape: serde_json::Value = serde_json::from_slice(receipt).map_err(|_| MISMATCH)?;
    if !matches!(policy, "single" | "dual")
        || !shape[0]["results"].as_array().is_some_and(|rows| {
            rows.len() == count && rows.iter().all(serde_json::Value::is_object)
        })
    {
        return Err(MISMATCH);
    }
    let [reply]: [RemovalReply; 1] = serde_json::from_slice(receipt).map_err(|_| MISMATCH)?;
    let now = super::read::now().map_err(|_| MISMATCH)?;
    let observed = reply.results.first().ok_or(MISMATCH)?.observed;
    if !reply.success || observed > now.saturating_add(5) || now.saturating_sub(observed) > 120 {
        return Err(MISMATCH);
    }
    for row in reply.results {
        if row.resource != resource
            || row.owner != account
            || row.policy != policy
            || row.roster_sha256 != pin
            || row.expected_rows != count
            || row.observed != observed
            || !scopes.remove(&row.scope)
        {
            return Err(MISMATCH);
        }
    }
    if !scopes.is_empty() {
        return Err(MISMATCH);
    }
    Ok(format!(
        "Matched team removal receipt. assignments={count}. Audit the remaining roster."
    ))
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
