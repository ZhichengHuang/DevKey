use crate::{FAILED, Result, UNCERTAIN, USAGE};
use serde_json::Value;
use std::io::{BufRead, Read};

const INVALID: &str = "Expected one canonical 43-character public account ID, without spaces.";
pub struct Id(String);

impl Id {
    // SHA-256 encoded as unpadded base64url. Two low bits of the last
    // character are padding. An ID never grants access or proves identity.
    pub fn read(mut input: impl BufRead, interactive: bool) -> Result<Self> {
        let mut line = String::new();
        let mut bounded = (&mut input).take(46);
        if interactive {
            bounded.read_line(&mut line)
        } else {
            bounded.read_to_string(&mut line)
        }
        .map_err(|_| INVALID)?;
        let text = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(&line);
        if text.len() != 43
            || !text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            || !b"AEIMQUYcgkosw048".contains(&text.as_bytes()[42])
        {
            return Err(INVALID);
        }
        Ok(Self(text.into()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn status_sql(&self) -> String {
        // Only aggregate values leave D1. Verify the triggers expected by
        // the account service are present before planning a write.
        let id = self.as_str();
        format!("SELECT
        COALESCE((SELECT disabled FROM accounts WHERE id='{id}'),-1) AS disabled,
        COALESCE((SELECT expires FROM registration_approvals WHERE account_id='{id}'),0) AS approval,
        (SELECT COUNT(*) FROM sessions WHERE owner='{id}' AND revoked=0 AND expires>unixepoch()) AS active,
        (SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name IN
        ('consume_registration_approval','disable_sessions','prune_expired_sessions')) AS triggers,
        unixepoch() AS checked")
    }
}

#[derive(Debug, PartialEq)]
pub struct Status {
    disabled: i64,
    approval: u64,
    active: u64,
    checked: u64,
}

impl Status {
    pub fn parse(row: &Value) -> Result<Self> {
        let s = Self {
            disabled: row["disabled"].as_i64().ok_or(FAILED)?,
            approval: row["approval"].as_u64().ok_or(FAILED)?,
            active: row["active"].as_u64().ok_or(FAILED)?,
            checked: row["checked"].as_u64().ok_or(FAILED)?,
        };
        if row["triggers"] != 3
            || !(-1..=1).contains(&s.disabled)
            || s.checked == 0
            || s.approval > s.checked.saturating_add(86400)
            || (s.disabled != 0 && s.active > 0)
            || (s.disabled != -1 && s.approval != 0)
        {
            return Err(FAILED);
        }
        Ok(s)
    }

    pub fn describe(&self) -> String {
        let state = match self.disabled {
            -1 => "unregistered",
            0 => "enabled",
            _ => "disabled",
        };
        let pending = match self.approval {
            0 => "none".to_string(),
            t if t <= self.checked => "expired".into(),
            t => format!("pending ({}s remaining)", t - self.checked),
        };
        format!(
            "account={state} approval={pending} active_sessions={}",
            self.active
        )
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Status,
    Approve,
    Cancel,
    Disable,
}
impl Action {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "status" => Ok(Self::Status),
            "approve" => Ok(Self::Approve),
            "cancel" => Ok(Self::Cancel),
            "disable" => Ok(Self::Disable),
            _ => Err(USAGE),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Approve => "approve",
            Self::Cancel => "cancel",
            Self::Disable => "disable",
        }
    }
    pub fn effect(self) -> &'static str {
        match self {
            Self::Status => "Read status.",
            Self::Approve => "Allow one first registration for 15 minutes.",
            Self::Cancel => "Remove the selected unused registration approval.",
            Self::Disable => {
                "Disable this account and revoke its sessions. Mac pairings are unchanged."
            }
        }
    }
    pub fn sql(self, id: &Id, before: &Status) -> Result<String> {
        let id = id.as_str();
        let old = before.approval;
        // Use the server clock at both ends. A stale interactive prompt
        // cannot authorize an unbounded future change.
        let time = format!(
            "unixepoch() BETWEEN {} AND {}",
            before.checked,
            before.checked.saturating_add(120)
        );
        let statement = match self {
            Self::Approve if before.disabled == -1 && old == 0 => format!(
                "INSERT INTO registration_approvals(account_id,expires)
                 SELECT '{id}',unixepoch()+900 WHERE {time}
                 AND NOT EXISTS(SELECT 1 FROM accounts WHERE id='{id}')
                 ON CONFLICT(account_id) DO NOTHING RETURNING expires AS result"
            ),
            Self::Approve if before.disabled == -1 && old <= before.checked => format!(
                "UPDATE registration_approvals SET approved_at=unixepoch(),expires=unixepoch()+900
                 WHERE account_id='{id}' AND expires={old} AND {time}
                 AND NOT EXISTS(SELECT 1 FROM accounts WHERE id='{id}')
                 RETURNING expires AS result"
            ),
            Self::Cancel if old != 0 && before.disabled == -1 => format!(
                "DELETE FROM registration_approvals
                 WHERE account_id='{id}' AND expires={old} AND {time}
                 RETURNING expires AS result"
            ),
            Self::Disable if before.disabled == 0 => format!(
                "UPDATE accounts SET disabled=1
                 WHERE id='{id}' AND disabled=0 AND {time}
                 RETURNING disabled AS result"
            ),
            _ => {
                return Err(
                    "No eligible change. Check status. Active approvals cannot be extended.",
                );
            }
        };
        Ok(statement)
    }
    pub fn verify(self, before: &Status, receipt: &Value, after: &Status) -> Result<()> {
        let result = receipt["result"].as_u64().ok_or(UNCERTAIN)?;
        if after.checked < before.checked {
            return Err(UNCERTAIN);
        }
        let matches = match self {
            Self::Approve => {
                after.disabled == -1
                    && result == after.approval
                    && result > after.checked
                    && result - after.checked <= 900
                    && (900..=1020).contains(&(result - before.checked))
            }
            Self::Cancel => {
                result == before.approval && after.disabled == -1 && after.approval == 0
            }
            Self::Disable => result == 1 && after.disabled == 1 && after.active == 0,
            Self::Status => false,
        };
        if matches { Ok(()) } else { Err(UNCERTAIN) }
    }
}
