//! Operator-only, short-lived approval plans for small registration cohorts.
//! No bearer tokens or new public endpoints. Never accept a subset on drift.
use crate::{
    Accounts, FAILED, Result, UNCERTAIN, USAGE,
    approvals::{List, Window},
    inspection, verify_accounts,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::OpenOptions,
    io::{self, IsTerminal},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const INVALID: &str =
    "Use a private 0600 approvals list at an absolute path, with 1 to 32 verified public IDs.";
const STALE: &str =
    "Registration review changed, expired or ineligible. Check the list and plan again.";
const MAX: usize = 32;
const TTL: u64 = 120;

#[derive(Clone, Copy, PartialEq)]
enum Intent {
    Approve,
    Cancel,
}

impl Intent {
    fn name(self) -> &'static str {
        match self {
            Self::Approve => "approve-list",
            Self::Cancel => "cancel-list",
        }
    }
}

fn load(site: &Accounts, path: &Path) -> Result<Vec<String>> {
    if !path.is_absolute() {
        return Err(INVALID);
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| INVALID)?;
    let m = file.metadata().map_err(|_| INVALID)?;
    // SAFETY: geteuid takes no arguments and has no failure mode.
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.nlink() != 1
        || m.mode() & 0o7777 != 0o600
        || m.len() > 2048
    {
        return Err(INVALID);
    }
    let ids = List::read(site, file)?.into_ids();
    if !(1..=MAX).contains(&ids.len()) {
        return Err(INVALID);
    }
    Ok(ids)
}

struct Entry {
    id: String,
    disabled: Option<u8>,
    window: Option<Window>,
}

impl Entry {
    fn times(&self) -> (u64, u64) {
        self.window.map_or((0, 0), |w| (w.start, w.expires))
    }
    fn state(&self, at: u64) -> &'static str {
        match self.disabled {
            Some(0) => "enabled",
            Some(_) => "disabled",
            None => self.window.map_or("absent", |w| w.state(at)),
        }
    }
    fn eligible(&self, action: Intent, at: u64) -> bool {
        self.disabled.is_none()
            && match action {
                Intent::Approve => self.window.is_none_or(|w| w.expires <= at),
                Intent::Cancel => self.window.is_some(),
            }
    }
}

struct Snapshot {
    at: u64,
    entries: Vec<Entry>,
}
type Raw = (String, Option<u8>, Option<u64>, Option<u64>);

impl Snapshot {
    fn sql(ids: &[String]) -> String {
        // IDs come only from the canonical, duplicate-free List parser.
        let wanted = ids
            .iter()
            .enumerate()
            .map(|(i, id)| format!("({i},'{id}')"))
            .collect::<Vec<_>>()
            .join(",");
        let triggers = inspection::trigger_count();
        format!(
            "SELECT unixepoch() AS sampled, {triggers} AS triggers,
        (SELECT json_group_array(json_array(id,disabled,approved_at,expires)) FROM (
          WITH wanted(pos,id) AS (VALUES {wanted})
          SELECT w.id,a.disabled,r.approved_at,r.expires FROM wanted w
          LEFT JOIN accounts a ON a.id=w.id
          LEFT JOIN registration_approvals r ON r.account_id=w.id ORDER BY w.pos
        )) AS cohort"
        )
    }

    fn parse(ids: &[String], row: &Value) -> Result<Self> {
        let at = row["sampled"]
            .as_u64()
            .filter(|n| (1..1 << 53).contains(n))
            .ok_or(FAILED)?;
        let raw = row["cohort"]
            .as_str()
            .filter(|s| s.len() <= MAX * 100 + 2)
            .ok_or(FAILED)?;
        let rows: Vec<Raw> = serde_json::from_str(raw).map_err(|_| FAILED)?;
        if row["triggers"] != 3 || rows.len() != ids.len() || !(1..=MAX).contains(&rows.len()) {
            return Err(FAILED);
        }
        let mut entries = Vec::new();
        for (expected, (id, disabled, start, expires)) in ids.iter().zip(rows) {
            if expected != &id || disabled.is_some_and(|n| n > 1) {
                return Err(FAILED);
            }
            let window = match (start, expires) {
                (None, None) => None,
                (Some(a), Some(b)) if disabled.is_none() => Some(Window::new(a, b, at)?),
                _ => return Err(FAILED),
            };
            entries.push(Entry {
                id,
                disabled,
                window,
            });
        }
        Ok(Self { at, entries })
    }

    fn review(&self, site: &Accounts, remote: bool, action: Intent, at: u64) -> Option<String> {
        if at == 0
            || at > self.at
            || self.at - at > TTL
            || (action == Intent::Approve && !site.approved)
            || !self.entries.iter().all(|e| e.eligible(action, at))
        {
            return None;
        }
        let ordered = self
            .entries
            .iter()
            .map(|e| (&e.id, e.times()))
            .collect::<Vec<_>>();
        let scope = json!([
            "devkey.registration.batch.v1",
            site.host,
            site.database,
            site.uuid,
            site.approved,
            remote,
            action.name(),
            at,
            ordered
        ])
        .to_string();
        Some(format!("{at}.{:x}", Sha256::digest(scope.as_bytes())))
    }

    fn report(&self, site: &Accounts, remote: bool, action: Intent) -> Value {
        let review = self.review(site, remote, action, self.at);
        let entries = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                json!({
                    "position":i+1,"state":e.state(self.at),"eligible":e.eligible(action,self.at),
                    "approvedAt":e.window.map(|w|w.start),"expires":e.window.map(|w|w.expires)
                })
            })
            .collect::<Vec<_>>();
        json!({"action":action.name(),"remote":remote,"checkedAt":self.at,"reviewUntil":self.at+TTL,
            "ready":review.is_some(),"review":review,"entries":entries})
    }

    fn write(&self, action: Intent, at: u64) -> String {
        let wanted = self
            .entries
            .iter()
            .map(|e| {
                let (start, end) = e.times();
                format!("('{}',{start},{end})", e.id)
            })
            .collect::<Vec<_>>()
            .join(",");
        // Materialize the all-members predicate before altering any window.
        // A single SQLite statement covers both new and expired registrations.
        let until = at + TTL;
        let now = self.at;
        let triggers = inspection::trigger_count();
        let guard = format!(
            "WITH wanted(id,b,e) AS (VALUES {wanted}),
          eligible(ok) AS MATERIALIZED (SELECT unixepoch() BETWEEN {now} AND {until}
          AND {triggers}=3 AND NOT EXISTS (
              SELECT 1 FROM wanted w LEFT JOIN accounts a ON w.id=a.id
              LEFT JOIN registration_approvals r ON w.id=r.account_id
              WHERE a.id IS NOT NULL OR COALESCE(r.approved_at,0)<>w.b OR COALESCE(r.expires,0)<>w.e
          ))"
        );
        let sql=match action {
            Intent::Approve=>"INSERT INTO registration_approvals(account_id,approved_at,expires)
              SELECT id,unixepoch(),unixepoch()+900 FROM wanted WHERE (SELECT ok FROM eligible)
              ON CONFLICT(account_id) DO UPDATE SET approved_at=excluded.approved_at,expires=excluded.expires",
            Intent::Cancel=>"DELETE FROM registration_approvals
              WHERE (SELECT ok FROM eligible) AND account_id IN (SELECT id FROM wanted)",
        };
        format!("{guard} {sql} RETURNING account_id,approved_at,expires")
    }

    fn verify(&self, action: Intent, at: u64, receipts: Vec<Value>, after: &Self) -> Result<()> {
        if after.at < self.at
            || receipts.len() != self.entries.len()
            || after.entries.len() != self.entries.len()
        {
            return Err(UNCERTAIN);
        }
        let mut by_id = BTreeMap::new();
        for row in &receipts {
            let id = row["account_id"].as_str().ok_or(UNCERTAIN)?;
            let start = row["approved_at"].as_u64().ok_or(UNCERTAIN)?;
            let end = row["expires"].as_u64().ok_or(UNCERTAIN)?;
            if by_id.insert(id, (start, end)).is_some() {
                return Err(UNCERTAIN);
            }
        }
        let mut issued = None;
        for (old, new) in self.entries.iter().zip(&after.entries) {
            if old.id != new.id || new.disabled.is_some() {
                return Err(UNCERTAIN);
            }
            let (start, end) = by_id.remove(old.id.as_str()).ok_or(UNCERTAIN)?;
            let ok = match action {
                Intent::Cancel => old.times() == (start, end) && new.window.is_none(),
                Intent::Approve => {
                    new.times() == (start, end)
                        && start >= self.at
                        && start <= at + TTL
                        && start <= after.at
                        && after.at < end
                        && end - start == 900
                        && *issued.get_or_insert(start) == start
                }
            };
            if !ok {
                return Err(UNCERTAIN);
            }
        }
        Ok(())
    }
}

pub fn run(name: &str, remote: bool, args: &[OsString]) -> Result<()> {
    let (preview, action) = match name {
        "plan-approve-list" => (true, Intent::Approve),
        "plan-cancel-list" => (true, Intent::Cancel),
        "approve-list" => (false, Intent::Approve),
        "cancel-list" => (false, Intent::Cancel),
        _ => return Err(USAGE),
    };
    let (review, args) = match args {
        [flag, pin, rest @ ..] if !preview && flag == "--reviewed" => {
            (Some(pin.to_str().ok_or(STALE)?), rest)
        }
        _ if preview => (None, args),
        _ => return Err(USAGE),
    };
    let [flag, path, plan @ ..] = args else {
        return Err(USAGE);
    };
    if flag != "--list" {
        return Err(USAGE);
    }
    if remote && !preview && !(io::stdin().is_terminal() && io::stderr().is_terminal()) {
        return Err("Remote changes require an interactive terminal for confirmation.");
    }
    let path = Path::new(path);
    let site = verify_accounts(plan)?;
    if action == Intent::Approve && !site.approved {
        return Err("Approval requires a verified --registration approved plan.");
    }
    let ids = load(&site, path)?;
    let check = || {
        if verify_accounts(plan)? != site || load(&site, path)? != ids {
            return Err(STALE);
        }
        Ok(())
    };
    crate::show_target(remote, &site);
    crate::check_version()?;
    let snapshot = || {
        check()?;
        let row = crate::execute(&site, remote, &Snapshot::sql(&ids))?;
        check()?;
        Snapshot::parse(&ids, &row)
    };
    let before = snapshot()?;
    let Some(pin) = review else {
        let report = before.report(&site, remote, action);
        println!("{report}");
        return if report["ready"] == true {
            Ok(())
        } else {
            Err("List contains ineligible entries. No changes made.")
        };
    };
    let at = pin
        .split_once('.')
        .and_then(|(v, _)| v.parse().ok())
        .ok_or(STALE)?;
    if before.review(&site, remote, action, at).as_deref() != Some(pin) {
        return Err(STALE);
    }
    if remote {
        eprintln!("{} public account IDs in list order:", ids.len());
        for (i, id) in ids.iter().enumerate() {
            eprintln!("{}  {id}", i + 1);
        }
        eprintln!(
            "{} Review expires at D1 Unix time {}.",
            match action {
                Intent::Approve => "Allow first registration for ALL listed IDs for 900 seconds.",
                Intent::Cancel => "Cancel ALL listed unused registration approvals.",
            },
            at + TTL
        );
        crate::challenge(action.name())?;
    }
    check()?;
    let raw = crate::query(&site, remote, &before.write(action, at)).map_err(|_| UNCERTAIN)?;
    let receipts = crate::results(&raw).map_err(|_| UNCERTAIN)?;
    let after = snapshot().map_err(|_| UNCERTAIN)?;
    before.verify(action, at, receipts, &after)?;
    println!(
        "{}",
        json!({"action":action.name(),"verified":true,"count":ids.len(),"checkedAt":after.at,
        "expires":after.entries[0].window.map(|w|w.expires)})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(at: u64, times: (Value, Value)) -> Snapshot {
        let (a, b) = times;
        Snapshot::parse(
            &["a".into(), "b".into()],
            &json!({"sampled":at,"triggers":3,
               "cohort":json!([["a",null,a,b],["b",null,a,b]]).to_string()}),
        )
        .unwrap()
    }

    #[test]
    fn plan_binds_the_reviewed_target_order_and_window() {
        let mut site = Accounts {
            host: "devkey-accounts.example.org".into(),
            database: "test".into(),
            uuid: "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2".into(),
            config: "unused".into(),
            approved: true,
        };
        let mut s = pair(1120, (json!(500), json!(1000)));
        let pin = s.review(&site, true, Intent::Approve, 1000);
        assert!(pin.is_some());
        assert_eq!(s.review(&site, true, Intent::Approve, 999), None);
        assert_eq!(s.review(&site, true, Intent::Approve, 1121), None);
        assert_ne!(s.review(&site, false, Intent::Approve, 1000), pin);
        assert_ne!(s.review(&site, true, Intent::Cancel, 1000), pin);
        s.entries.reverse();
        assert_ne!(s.review(&site, true, Intent::Approve, 1000), pin);
        s.entries.reverse();
        s.at = 1121;
        assert_eq!(s.review(&site, true, Intent::Approve, 1000), None);
        s.at = 1100;
        assert_eq!(s.review(&site, true, Intent::Approve, 999), None);
        assert_eq!(s.review(&site, true, Intent::Approve, 1000), pin);
        site.database.push('x');
        assert_ne!(s.review(&site, true, Intent::Approve, 1000), pin);
        site.approved = false;
        assert_eq!(s.review(&site, true, Intent::Approve, 1000), None);
        assert!(s.review(&site, true, Intent::Cancel, 1000).is_some());
    }

    #[test]
    fn require_consistent_ids_windows_and_receipts() {
        for data in [
            json!([["b", null, null, null], ["a", null, null, null]]),
            json!([["a", null, null, null], ["a", null, null, null]]),
            json!([["a", 1, 1, 900], ["b", null, null, null]]),
            json!([["a", null, 1, null], ["b", null, null, null]]),
        ] {
            assert!(
                Snapshot::parse(
                    &["a".into(), "b".into()],
                    &json!({"sampled":100,"triggers":3,"cohort":data.to_string()})
                )
                .is_err()
            );
        }
        let old = pair(1000, (Value::Null, Value::Null));
        let new = pair(1001, (json!(1000), json!(1900)));
        let rows = |ids: [&str; 2]| {
            ids.map(|id| json!({"account_id":id,"approved_at":1000,"expires":1900}))
                .to_vec()
        };
        old.verify(Intent::Approve, 950, rows(["b", "a"]), &new)
            .unwrap();
        for ids in [["a", "a"], ["b", "c"]] {
            assert!(old.verify(Intent::Approve, 950, rows(ids), &new).is_err());
        }
        let mut different = pair(1002, (json!(1000), json!(1900)));
        different.entries[1].window = Some(Window {
            start: 1001,
            expires: 1901,
        });
        let mut split = rows(["a", "b"]);
        split[1] = json!({"account_id":"b","approved_at":1001,"expires":1901});
        assert!(old.verify(Intent::Approve, 950, split, &different).is_err());
        let empty = pair(1003, (Value::Null, Value::Null));
        new.verify(Intent::Cancel, 1001, rows(["a", "b"]), &empty)
            .unwrap();
        assert!(
            different
                .verify(Intent::Cancel, 1002, rows(["a", "b"]), &empty)
                .is_err()
        );
        assert!(
            new.verify(Intent::Cancel, 1001, rows(["a", "b"]), &different)
                .is_err()
        );
    }
}
