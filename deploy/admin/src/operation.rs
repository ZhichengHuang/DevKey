use crate::{Accounts, FAILED, Result, UNCERTAIN, USAGE, approvals::Window};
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
        let triggers = crate::inspection::trigger_count();
        format!("SELECT
        COALESCE((SELECT disabled FROM accounts WHERE id='{id}'),-1) AS disabled,
        COALESCE((SELECT approved_at FROM registration_approvals WHERE account_id='{id}'),0) AS approval_start,
        COALESCE((SELECT expires FROM registration_approvals WHERE account_id='{id}'),0) AS approval,
        (SELECT COUNT(*) FROM sessions WHERE owner='{id}' AND revoked=0 AND expires>unixepoch()) AS active,
        {triggers} AS triggers,
        unixepoch() AS checked")
    }
}

#[derive(Debug, PartialEq)]
pub struct Status {
    pub(super) enrollment: Option<crate::account::Enrollment>,
    disabled: i64,
    approval: Option<Window>,
    active: u64,
    checked: u64,
}

impl Status {
    pub fn parse(row: &Value) -> Result<Self> {
        let checked = row["checked"]
            .as_u64()
            .filter(|n| (1..1 << 53).contains(n))
            .ok_or(FAILED)?;
        let start = row["approval_start"].as_u64().ok_or(FAILED)?;
        let expires = row["approval"].as_u64().ok_or(FAILED)?;
        let s = Self {
            enrollment: None,
            disabled: row["disabled"].as_i64().ok_or(FAILED)?,
            approval: if start == 0 && expires == 0 {
                None
            } else {
                Some(Window::new(start, expires, checked)?)
            },
            active: row["active"].as_u64().ok_or(FAILED)?,
            checked,
        };
        if row["triggers"] != 3
            || !(-1..=1).contains(&s.disabled)
            || (s.disabled != 0 && s.active > 0)
            || (s.disabled != -1 && s.approval.is_some())
        {
            return Err(FAILED);
        }
        Ok(s)
    }

    pub fn verify_review(&self, site: &Accounts, remote: bool, id: &Id, pin: &str) -> Result<()> {
        if !self
            .approval
            .is_some_and(|window| window.pin(site, remote, id.as_str()) == pin)
        {
            return Err(
                "Review no longer matches this approval. Review the site and account again.",
            );
        }
        Ok(())
    }

    pub fn active(&self) -> u64 {
        self.active
    }

    pub fn describe(&self) -> String {
        let state = match self.disabled {
            -1 => "unregistered",
            0 => "enabled",
            _ => "disabled",
        };
        let pending = match self.approval {
            None => "none".to_string(),
            Some(w) if w.start > self.checked => {
                format!("scheduled ({}s until start)", w.start - self.checked)
            }
            Some(w) if w.expires <= self.checked => "expired".into(),
            Some(w) => format!("pending ({}s remaining)", w.expires - self.checked),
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
    LogoutAll,
    Disable,
}
impl Action {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "status" => Ok(Self::Status),
            "approve" => Ok(Self::Approve),
            "cancel" => Ok(Self::Cancel),
            "logout-all" => Ok(Self::LogoutAll),
            "disable" => Ok(Self::Disable),
            _ => Err(USAGE),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Approve => "approve",
            Self::Cancel => "cancel",
            Self::LogoutAll => "logout-all",
            Self::Disable => "disable",
        }
    }
    pub fn effect(self) -> &'static str {
        match self {
            Self::Status => "Read status.",
            Self::Approve => "Allow one first registration for 15 minutes.",
            Self::Cancel => "Remove the selected unused registration approval.",
            Self::LogoutAll => {
                "Revoke ALL active sessions at execution. This account can sign in again. Mac pairings are unchanged."
            }
            Self::Disable => {
                "Disable this account and revoke its sessions. Mac pairings are unchanged."
            }
        }
    }
    pub fn sql(self, id: &Id, before: &Status) -> Result<String> {
        // For existing users bind the conditional write to exactly the
        // site-verified base64 public key. Never interpolate an unchecked row.
        let key = match self {
            Self::LogoutAll | Self::Disable => before.checked_key(id)?,
            _ => "",
        };
        let id = id.as_str();
        let (start, old) = before.approval.map_or((0, 0), |w| (w.start, w.expires));
        // Use the server clock at both ends. A stale interactive prompt
        // cannot authorize an unbounded future change.
        let time = format!(
            "unixepoch() BETWEEN {} AND {} AND {}=3",
            before.checked,
            before.checked.saturating_add(120),
            crate::inspection::trigger_count()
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
                 WHERE account_id='{id}' AND approved_at={start} AND expires={old} AND {time}
                 AND NOT EXISTS(SELECT 1 FROM accounts WHERE id='{id}')
                 RETURNING expires AS result"
            ),
            Self::Cancel if old != 0 && before.disabled == -1 => format!(
                "DELETE FROM registration_approvals
                 WHERE account_id='{id}' AND approved_at={start} AND expires={old} AND {time}
                 RETURNING expires AS result"
            ),
            // Account-wide logout, not a selection of session IDs. Recheck
            // the count in the same statement, before changing any rows.
            // Keep the commitments so signed login proofs cannot be replayed.
            Self::LogoutAll if before.disabled == 0 && before.active > 0 => format!(
                "UPDATE sessions SET revoked=1
                 WHERE owner='{id}' AND revoked=0 AND expires>unixepoch() AND {time}
                 AND EXISTS(SELECT 1 FROM accounts WHERE id='{id}' AND disabled=0 AND public_key='{key}')
                 AND (SELECT COUNT(*) FROM sessions AS live
                      WHERE live.owner='{id}' AND live.revoked=0 AND live.expires>unixepoch())={}
                 RETURNING revoked AS result",
                before.active
            ),
            Self::LogoutAll => {
                return Err(
                    "Logout requires an enabled account with active sessions. Check status.",
                );
            }
            Self::Disable if before.disabled == 0 => format!(
                "UPDATE accounts SET disabled=1
                 WHERE id='{id}' AND disabled=0 AND public_key='{key}' AND {time}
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
                    && after.approval.is_some_and(|w| {
                        w.expires == result
                            && w.expires - w.start == 900
                            && w.start <= after.checked
                    })
                    && result > after.checked
                    && result - after.checked <= 900
                    && (900..=1020).contains(&(result - before.checked))
            }
            Self::Cancel => {
                before.approval.is_some_and(|w| w.expires == result)
                    && after.disabled == -1
                    && after.approval.is_none()
            }
            Self::LogoutAll => {
                before.disabled == 0
                    && before.same_account(after)
                    && before.active > 0
                    && result == before.active
                    && after.disabled == 0
                    && after.active == 0
            }
            Self::Disable => {
                before.disabled == 0
                    && before.same_account(after)
                    && receipt == &serde_json::json!({"result":1})
                    && after.disabled == 1
                    && after.active == 0
            }
            Self::Status => false,
        };
        if matches { Ok(()) } else { Err(UNCERTAIN) }
    }
}
