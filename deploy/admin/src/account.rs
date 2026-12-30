//! Check a single account for inspection and before/after administrative changes.
use crate::{FAILED, Id, Result, Status, USAGE};
use serde_json::Value;
use std::ffi::OsString;

// Constructed only after matching a validated P-256 key to the verified
// HTTPS origin and the independently supplied account ID.
#[derive(Debug, PartialEq)]
pub(super) struct Enrollment {
    owner: String,
    public_key: String,
    sessions: u64,
    devices: u64,
}

impl Status {
    pub(super) fn account_summary(&self) -> Result<String> {
        let account = self.enrollment.as_ref().ok_or(FAILED)?;
        Ok(format!(
            "{} site_key=matched unrevoked_sessions={} unrevoked_devices={}",
            self.describe(),
            account.sessions,
            account.devices
        ))
    }

    pub(super) fn checked_key(&self, id: &Id) -> Result<&str> {
        self.enrollment
            .as_ref()
            .filter(|e| e.owner == id.as_str())
            .map(|e| e.public_key.as_str())
            .ok_or(FAILED)
    }

    pub(super) fn same_account(&self, other: &Self) -> bool {
        matches!((&self.enrollment, &other.enrollment), (Some(a),Some(b))
            if a.owner == b.owner && a.public_key == b.public_key)
    }
}

#[derive(Clone, Copy)]
pub enum Expected {
    Enabled,
    Disabled,
}

impl Expected {
    pub fn parse(args: &[OsString]) -> Result<(Self, &[OsString])> {
        match args {
            [flag, rest @ ..] if flag == "--expect-enabled" => Ok((Self::Enabled, rest)),
            [flag, rest @ ..] if flag == "--expect-disabled" => Ok((Self::Disabled, rest)),
            _ => Err(USAGE),
        }
    }

    pub fn verify(self, host: &str, id: &Id, row: &Value) -> Result<String> {
        Ok(format!(
            "check-account verified. {}",
            self.checked(host, id, row)?.account_summary()?
        ))
    }

    pub fn checked(self, host: &str, id: &Id, row: &Value) -> Result<Status> {
        let mut status = Status::parse(row)?;
        let disabled = matches!(self, Self::Disabled);
        if row["disabled"] != i64::from(disabled) {
            return Err("Account missing or state differs from expectation. Check status.");
        }
        let key = row["public_key"]
            .as_str()
            .filter(|key| key.len() == 88)
            .ok_or(FAILED)?;
        if devkey_cloud::enrollment_id(&format!("https://{host}"), key).as_deref()
            != Some(id.as_str())
        {
            return Err("Account key does not match this site and account ID.");
        }
        let count = |name: &str| row[name].as_u64().filter(|n| *n < 1 << 53).ok_or(FAILED);
        let sessions = count("unrevoked")?;
        let devices = count("devices")?;
        if row["inconsistent"] != 0 || status.active() > sessions || (disabled && sessions != 0) {
            return Err(FAILED);
        }
        status.enrollment = Some(Enrollment {
            owner: id.as_str().to_owned(),
            public_key: key.to_owned(),
            sessions,
            devices,
        });
        Ok(status)
    }
}

// Use one consistent D1 statement for the state, key and counts. Only
// interpolate a canonical Id. Never select login proofs or session hashes.
pub fn query(account: &Id) -> String {
    let id = account.as_str();
    let status = account.status_sql();
    format!(
        "SELECT state.*,
      (SELECT public_key FROM accounts WHERE id='{id}' AND typeof(public_key)='text'
        AND length(CAST(public_key AS BLOB))=88) AS public_key,
      (SELECT COUNT(*) FROM sessions WHERE owner='{id}' AND revoked=0) AS unrevoked,
      (SELECT COUNT(*) FROM devices WHERE owner='{id}' AND revoked=0) AS devices,
      (EXISTS(SELECT 1 FROM registration_approvals WHERE account_id='{id}')
       OR EXISTS(SELECT 1 FROM sessions WHERE owner='{id}' AND
         (typeof(revoked)!='integer' OR revoked NOT IN (0,1)
          OR typeof(issued)!='integer' OR typeof(expires)!='integer'
          OR expires<=issued OR expires>issued+900))
       OR EXISTS(SELECT 1 FROM devices WHERE owner='{id}' AND
         (typeof(revoked)!='integer' OR revoked NOT IN (0,1)))) AS inconsistent
      FROM ({status}) AS state"
    )
}
