//! Review registration windows using one D1 snapshot. The independent list
//! stays on the operator's machine. Never print IDs or accept SQL fragments.
use crate::{Accounts, FAILED, Id, Result, inspection};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

const MAX: usize = 4096;
const INVALID: &str = "Invalid approvals list. Check origin, database UUID, count and unique account IDs (up to 4096).";
const LIMIT: usize = 512 + MAX * 45;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub start: u64,
    pub expires: u64,
}
impl Window {
    pub fn new(start: u64, expires: u64, now: u64) -> Result<Self> {
        if start == 0
            || start >= expires
            || expires - start > 86400
            || expires >= 1 << 53
            || expires > now.saturating_add(86400)
        {
            return Err(FAILED);
        }
        Ok(Self { start, expires })
    }
    pub fn state(self, now: u64) -> &'static str {
        if self.expires <= now {
            "expired"
        } else if self.start > now {
            "scheduled"
        } else {
            "pending"
        }
    }
    // A stale review cannot select a different account, database, mode or
    // time window. This digest does not authorize a write.
    pub fn pin(self, site: &Accounts, remote: bool, id: &str) -> String {
        let bytes = json!([
            "devkey.registration.review.v1",
            site.host,
            site.uuid,
            site.approved,
            remote,
            id,
            self.start,
            self.expires
        ])
        .to_string();
        format!("{:x}", Sha256::digest(bytes.as_bytes()))
    }
}

pub struct List(Vec<String>);

impl List {
    pub fn into_ids(self) -> Vec<String> {
        self.0
    }

    pub fn read(site: &Accounts, input: impl Read) -> Result<Self> {
        let mut data = String::new();
        input
            .take(LIMIT as u64 + 1)
            .read_to_string(&mut data)
            .map_err(|_| INVALID)?;
        if !data.is_ascii() || data.len() > LIMIT {
            return Err(INVALID);
        }
        let mut lines = data.lines();
        let prefix = format!("devkey-approvals-v1 https://{} {} ", site.host, site.uuid);
        let header = lines.next().ok_or(INVALID)?;
        let count: usize = header
            .strip_prefix(&prefix)
            .ok_or(INVALID)?
            .parse()
            .map_err(|_| INVALID)?;
        if count > MAX || header != format!("{prefix}{count}") {
            return Err(INVALID);
        }
        let mut seen = BTreeSet::new();
        let mut ids = Vec::with_capacity(count);
        for line in lines {
            if line.len() != 43 || ids.len() >= count || !seen.insert(line) {
                return Err(INVALID);
            }
            ids.push(
                Id::read(line.as_bytes(), false)
                    .map_err(|_| INVALID)?
                    .as_str()
                    .to_owned(),
            );
        }
        if ids.len() != count {
            return Err(INVALID);
        }
        Ok(Self(ids))
    }

    pub fn query() -> String {
        // Keep the raw rows bounded, and verify the result length against
        // the unfiltered count. Missing or malformed rows invalidate it all.
        format!(
            "SELECT checked.*, unixepoch() AS sampled_at,
          CASE WHEN checked.approvals <= {MAX} THEN (
            SELECT json_group_array(json_array(account_id,approved_at,expires))
            FROM registration_approvals
            WHERE typeof(account_id)='text' AND length(CAST(account_id AS BLOB))=43
            AND account_id NOT GLOB '*[^A-Za-z0-9_-]*'
            AND typeof(approved_at)='integer' AND typeof(expires)='integer'
          ) ELSE NULL END AS windows FROM ({}) checked",
            inspection::query()
        )
    }

    pub fn review(self, site: &Accounts, remote: bool, row: &Value) -> Result<(Value, bool)> {
        inspection::Inspection::Site.verify(row)?;
        let now = row["sampled_at"]
            .as_u64()
            .filter(|n| (1..1 << 53).contains(n))
            .ok_or(FAILED)?;
        let raw = row["windows"]
            .as_str()
            .filter(|s| s.len() <= MAX * 84 + 2)
            .ok_or(FAILED)?;
        let windows: Vec<(String, u64, u64)> = serde_json::from_str(raw).map_err(|_| FAILED)?;
        if windows.len() > MAX || row["approvals"] != windows.len() {
            return Err(FAILED);
        }
        let mut by_id = BTreeMap::new();
        for (id, start, expires) in windows {
            if id.len() != 43
                || Id::read(id.as_bytes(), false).is_err()
                || by_id
                    .insert(id, Window::new(start, expires, now)?)
                    .is_some()
            {
                return Err(FAILED);
            }
        }
        let mut entries = Vec::new();
        for (index, id) in self.0.iter().enumerate() {
            let item = match by_id.remove(id) {
                None => json!({"position":index+1,"state":"absent"}),
                Some(w) => json!({"position":index+1,"state":w.state(now),"approvedAt":w.start,
                    "expires":w.expires,"reviewSha256":w.pin(site,remote,id)}),
            };
            entries.push(item);
        }
        let count = |state: &str| by_id.values().filter(|w| w.state(now) == state).count();
        Ok((
            json!({"checkedAt":now,"registrationPlan":if site.approved {"approved"} else {"closed"},
            "records":row["approvals"],"entries":entries,"unlisted":{
            "pending":count("pending"),"expired":count("expired"),"scheduled":count("scheduled")}}),
            by_id.is_empty(),
        ))
    }
}
