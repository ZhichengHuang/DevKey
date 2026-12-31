//! Read-only checks against one D1 snapshot. Keep row data, schema text,
//! session commitments and account identifiers out of the CLI response.
use crate::{FAILED, Result, USAGE};
use serde_json::Value;
use std::ffi::OsString;

#[derive(Debug, PartialEq)]
pub enum Inspection {
    Site,
    Restore {
        accounts: u64,
        disabled: u64,
        sessions: u64,
    },
}

fn count(value: &OsString) -> Result<u64> {
    let text = value.to_str().ok_or(USAGE)?;
    let n = text.parse::<u64>().map_err(|_| USAGE)?;
    if n.to_string() != text || n >= (1 << 53) {
        return Err(USAGE);
    }
    Ok(n)
}

impl Inspection {
    pub fn parse<'a>(name: &str, args: &'a [OsString]) -> Result<(Self, &'a [OsString])> {
        match (name, args) {
            ("check-site", _) => Ok((Self::Site, args)),
            ("check-restore", [a, n, b, d, c, s, rest @ ..])
                if a == "--expect-accounts"
                    && b == "--expect-disabled"
                    && c == "--expect-sessions" =>
            {
                let accounts = count(n)?;
                let disabled = count(d)?;
                if disabled > accounts {
                    return Err(USAGE);
                }
                Ok((
                    Self::Restore {
                        accounts,
                        disabled,
                        sessions: count(s)?,
                    },
                    rest,
                ))
            }
            _ => Err(USAGE),
        }
    }

    pub fn plan(&self, approved: bool) -> Result<()> {
        if approved && matches!(self, Self::Restore { .. }) {
            return Err(
                "Restore checks require a verified closed-registration plan. Keep traffic isolated.",
            );
        }
        Ok(())
    }

    pub fn verify(&self, row: &Value) -> Result<String> {
        if row["migrations"] != 1 || row["definitions"] != 10 || row["triggers"] != 3 {
            return Err(
                "Schema mismatch. Check migration history and exact table, index and trigger definitions against the packaged migrations.",
            );
        }
        if row["inconsistent"] != 0 {
            return Err(
                "Inconsistent account, device, session or approval records. Keep the database isolated and inspect locally.",
            );
        }
        let number = |key: &str| row[key].as_u64().filter(|n| *n < (1 << 53)).ok_or(FAILED);
        let accounts = number("accounts")?;
        let disabled = number("disabled")?;
        let sessions = number("sessions")?;
        let unrevoked = number("unrevoked")?;
        let approvals = number("approvals")?;
        let grants = number("grant_access")?;
        if (accounts == 0 && sessions > 0)
            || unrevoked > sessions
            || disabled > accounts
            || (accounts == disabled && unrevoked != 0)
        {
            return Err(FAILED);
        }
        let label = match self {
            Self::Site => "check-site",
            Self::Restore {
                accounts: expected,
                disabled: blocked,
                sessions: retained,
            } => {
                if *expected != accounts || *blocked != disabled || *retained != sessions {
                    return Err(
                        "Restored account, disabled or session totals do not match. Reconcile records while isolated.",
                    );
                }
                if grants != 0 || unrevoked != 0 || approvals != 0 {
                    return Err(
                        "Restore incomplete. Verify all sessions are revoked and all registration approvals removed, including expired entries. Clear grants, remove optional invitation, window, team and history tables and revoke client devices.",
                    );
                }
                "check-restore"
            }
        };
        Ok(format!(
            "{label} verified. accounts={accounts} disabled={disabled} sessions={sessions} unrevoked_sessions={unrevoked} approvals={approvals}"
        ))
    }
}

// Fixed, trusted migration inputs only. These migrations put each CREATE
// at the start of a line. Preserve trigger bodies, including internal ';'.
// Never interpolate CLI arguments, database values or plan files into SQL.
const SCHEMA: [&str; 4] = [
    include_str!("../../../cloud/migrations/0001_accounts.sql"),
    include_str!("../../../cloud/migrations/0002_sessions.sql"),
    include_str!("../../../cloud/migrations/0003_registration_approvals.sql"),
    include_str!("../../../cloud/migrations/0004_catalog_grants.sql"),
];
fn definitions(files: &[&str]) -> Vec<String> {
    files
        .iter()
        .flat_map(|migration| {
            let source = migration
                .lines()
                .filter(|line| !line.starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n");
            source
                .split("\nCREATE ")
                .enumerate()
                .map(|(index, part)| {
                    let statement = part
                        .trim_end()
                        .strip_suffix(';')
                        .expect("terminated migration");
                    if index == 0 {
                        statement.to_string()
                    } else {
                        format!("CREATE {statement}")
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn schema_list(files: &[&str], triggers_only: bool) -> String {
    definitions(files)
        .into_iter()
        .filter(|sql| !triggers_only || sql.starts_with("CREATE TRIGGER "))
        .map(|sql| {
            format!(
                "'{}'",
                sql.replace('\'', "''").replace(';', "'||char(59)||'")
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

const TRIGGER_FILTER: &str = "type='trigger' AND lower(tbl_name) IN ('accounts','devices','sessions','registration_approvals','catalog_grants')";

#[path = "../../../cloud/history/schema.rs"]
mod history_schema;
pub(super) use history_schema::HistoryTable;

impl HistoryTable {
    pub(super) fn backlog(self) -> String {
        let installed = self.guard(false);
        let expired = self.expired(devkey_cloud::grants::history::MAX_AGE, true);
        format!("SELECT {installed} AS installed, (SELECT count(*) FROM ({expired})) AS expired")
    }

    pub(super) fn report(self, row: &Value) -> Result<String> {
        if row["installed"] != 1 {
            return Err("Check the optional history schema and its triggers.");
        }
        if row.as_object().is_none_or(|fields| fields.len() != 2) {
            return Err(FAILED);
        }
        let n = row["expired"]
            .as_u64()
            .filter(|n| *n <= history_schema::BATCH + 1)
            .ok_or(FAILED)?;
        let queue = match self {
            Self::Catalog => "catalog",
            Self::Paid => "paid",
        };
        let suffix = if n > history_schema::BATCH { "+" } else { "" };
        Ok(format!("check-history queue={queue} expired={n}{suffix}"))
    }
}

// Return the number of trusted core triggers only, or zero on any drift.
// Recheck in the conditional write itself, including both optional sets.
pub fn trigger_count() -> String {
    let schema = schema_list(&SCHEMA, true);
    let catalog = HistoryTable::Catalog.guard(true);
    let paid = HistoryTable::Paid.guard(true);
    format!(
        "(SELECT CASE WHEN COUNT(*)=3 AND {catalog} AND {paid} THEN SUM(replace(sql,char(13)||char(10),char(10)) IN ({schema})) ELSE 0 END FROM sqlite_master WHERE {TRIGGER_FILTER}
            AND lower(name) NOT IN ('record_decision_catalog','clear_decision_catalog','clear_decision_paid'))"
    )
}

pub fn query() -> String {
    let schema = schema_list(&SCHEMA, false);
    let trusted = trigger_count();
    format!(
        "SELECT
      (SELECT CASE WHEN COUNT(*)=4 THEN group_concat(name,'|') END FROM (SELECT name FROM d1_migrations ORDER BY id)) =
       '0001_accounts.sql|0002_sessions.sql|0003_registration_approvals.sql|0004_catalog_grants.sql' AS migrations,
      (SELECT COUNT(*) FROM sqlite_master WHERE type IN ('table','index','trigger')
       AND replace(sql,char(13)||char(10),char(10)) IN ({schema})) AS definitions,
      {trusted} AS triggers,
      (SELECT COUNT(*) FROM accounts) AS accounts,
      (SELECT COUNT(*) FROM accounts WHERE disabled=1) AS disabled,
      (SELECT COUNT(*) FROM sessions) AS sessions,
      (SELECT COUNT(*) FROM sessions WHERE revoked=0) AS unrevoked,
      (SELECT COUNT(*) FROM registration_approvals) AS approvals,
      ((SELECT COUNT(*) FROM catalog_grants)+(SELECT COUNT(*) FROM devices WHERE revoked=0)
        +EXISTS(SELECT 1 FROM sqlite_master WHERE lower(name) IN ('catalog_invites','catalog_windows','catalog_team','catalog_cosigns','devkey_cosign_session','decision_catalog','decision_paid'))) AS grant_access,
      (EXISTS(SELECT 1 FROM catalog_grants g LEFT JOIN devices d ON g.owner=d.owner AND g.device=d.device
          WHERE d.owner IS NULL OR g.expires<>g.issued+180)
       OR EXISTS(SELECT 1 FROM sessions s LEFT JOIN accounts a ON s.owner=a.id
          WHERE a.id IS NULL OR (a.disabled=1 AND s.revoked=0) OR s.revoked NOT IN (0,1)
          OR typeof(s.issued)!='integer' OR typeof(s.expires)!='integer'
          OR s.expires<=s.issued OR s.expires>s.issued+900)
       OR EXISTS(SELECT 1 FROM devices d LEFT JOIN accounts a ON d.owner=a.id
          WHERE a.id IS NULL OR d.revoked NOT IN (0,1))
       OR EXISTS(SELECT 1 FROM registration_approvals p JOIN accounts a ON a.id=p.account_id)
       OR EXISTS(SELECT 1 FROM accounts WHERE disabled NOT IN (0,1))) AS inconsistent"
    )
}
