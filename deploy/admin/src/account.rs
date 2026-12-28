//! A read-only check for one enrolled account. No site roster needed.
use crate::{FAILED, Id, Result, Status, USAGE};
use serde_json::Value;
use std::ffi::OsString;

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
        let status = Status::parse(row)?;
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
        Ok(format!(
            "check-account verified. {} site_key=matched unrevoked_sessions={sessions} unrevoked_devices={devices}",
            status.describe()
        ))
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
