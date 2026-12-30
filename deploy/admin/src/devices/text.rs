//! Optional paid text permission. Never migrate, enable or remove a row here.
use super::*;

const STALE: &str =
    "Text access review does not match an enabled permission. Review text access again.";
const UNCERTAIN: &str = "Text access change unconfirmed. Run review-text-access on the same database before further action.";

type Query<'a> = dyn Fn(&str) -> Result<Value> + 'a;

fn schema_guard() -> String {
    let schema = include_str!("../../../../cloud/review-schema.sql")
        .lines()
        .filter(|line| !line.starts_with("--"))
        .collect::<Vec<_>>()
        .join("\n");
    let table = schema
        .split_once(';')
        .expect("terminated review_access table")
        .0
        .trim()
        .replace('\'', "''");
    format!("EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='review_access'
        AND replace(sql,char(13)||char(10),char(10))='{table}')
        AND NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND lower(tbl_name)='review_access')")
}

pub(super) struct Access {
    snapshot: Snapshot,
    flags: BTreeMap<String, bool>,
}

impl Access {
    pub(super) fn read(site: &Accounts, owner: &Id, query: &Query<'_>) -> Result<Self> {
        let base = Snapshot::sql(owner);
        let id = owner.as_str();
        let valid = schema_guard();
        let row = query(&format!(
            "SELECT s.*, ({valid}) AS access_valid, totals.access_count,
            CASE WHEN totals.access_count<={MAX} THEN (
                SELECT json_group_array(json_array(device,enabled)) FROM review_access
                WHERE owner='{id}' AND typeof(device)='text' AND length(CAST(device AS BLOB))=43
                AND typeof(enabled)='integer' AND enabled IN (0,1)
            ) END AS access_rows FROM ({base}) s CROSS JOIN
              (SELECT COUNT(*) AS access_count FROM review_access WHERE owner='{id}') totals"
        ))?;
        Self::parse(site, owner, &row)
    }

    pub(super) fn parse(site: &Accounts, owner: &Id, row: &Value) -> Result<Self> {
        let snapshot = Snapshot::parse(site, owner, row)?;
        if row["access_valid"] != 1 {
            return Err("Check the optional review_access schema and triggers.");
        }
        let raw = row["access_rows"]
            .as_str()
            .filter(|s| s.len() <= MAX * 52 + 2)
            .ok_or(FAILED)?;
        let entries: Vec<(String, u8)> = serde_json::from_str(raw).map_err(|_| FAILED)?;
        if entries.len() > MAX || row["access_count"] != entries.len() {
            return Err(FAILED);
        }
        let mut flags = BTreeMap::new();
        for (id, enabled) in entries {
            if enabled > 1
                || !snapshot.clients.contains_key(&id)
                || flags.insert(id, enabled == 1).is_some()
            {
                return Err(FAILED);
            }
        }
        Ok(Self { snapshot, flags })
    }

    pub(super) fn pin(
        &self,
        site: &Accounts,
        remote: bool,
        owner: &Id,
        device: &str,
    ) -> Result<String> {
        let client = self.snapshot.clients.get(device).ok_or(STALE)?;
        if self.flags.get(device) != Some(&true) {
            return Err(STALE);
        }
        let reviewed = json!([
            "devkey.text-access.disable.v1",
            site.host,
            site.database,
            site.uuid,
            site.approved,
            remote,
            owner.as_str(),
            self.snapshot.owner_key,
            self.snapshot.disabled,
            device,
            client.key,
            client.revoked,
            true
        ]);
        Ok(format!(
            "{:x}",
            Sha256::digest(reviewed.to_string().as_bytes())
        ))
    }

    pub(super) fn report(
        &self,
        site: &Accounts,
        remote: bool,
        list: &List,
    ) -> Result<(Value, bool)> {
        let enabled = self.flags.values().filter(|&&v| v).count();
        let known = list
            .devices
            .iter()
            .filter(|id| self.flags.get(*id) == Some(&true))
            .count();
        let complete = enabled == known
            && list
                .devices
                .iter()
                .all(|id| self.snapshot.clients.contains_key(id));
        let mut entries = Vec::new();
        for (i, id) in list.devices.iter().enumerate() {
            let registration = match self.snapshot.clients.get(id) {
                None => "absent",
                Some(d) if d.revoked => "revoked",
                Some(_) => "unrevoked",
            };
            let access = match self.flags.get(id) {
                Some(true) => Some("enabled"),
                Some(false) => Some("disabled"),
                None if registration == "absent" => None,
                None => Some("notGranted"),
            };
            let mut entry = json!({"position":i+1,"registration":registration,"textAccess":access});
            if complete && self.flags.get(id) == Some(&true) {
                entry["disableSha256"] = json!(self.pin(site, remote, &list.owner, id)?);
            }
            entries.push(entry);
        }
        Ok((
            json!({"account":if self.snapshot.disabled {"disabled"} else {"enabled"},
            "entries":entries,"enabled":enabled,"unlistedEnabled":enabled-known,"matched":complete}),
            complete,
        ))
    }
}

pub(super) fn disable(
    site: &Accounts,
    remote: bool,
    owner: &Id,
    device: &str,
    pin: &str,
    query: &Query<'_>,
) -> Result<()> {
    let before = Access::read(site, owner, query)?;
    if before.pin(site, remote, owner, device)? != pin {
        return Err(STALE);
    }
    let id = owner.as_str();
    let snapshot = &before.snapshot;
    let account_key = &snapshot.owner_key;
    let disabled = u8::from(snapshot.disabled);
    let client = &snapshot.clients[device];
    let key = &client.key;
    let revoked = u8::from(client.revoked);
    let valid = schema_guard();
    let triggers = inspection::trigger_count();
    let checked = snapshot.checked;
    let until = checked.checked_add(120).ok_or(FAILED)?;
    // Both keys and IDs were validated against this site in Snapshot::parse.
    let sql = format!(
        "UPDATE review_access SET enabled=0 WHERE owner='{id}' AND device='{device}'
        AND enabled=1 AND {valid} AND {triggers}=3 AND unixepoch() BETWEEN {checked} AND {until}
        AND EXISTS(SELECT 1 FROM devices d JOIN accounts a ON a.id=d.owner
          WHERE d.owner='{id}' AND d.device='{device}' AND d.public_key='{key}'
          AND d.revoked={revoked} AND a.public_key='{account_key}' AND a.disabled={disabled})
        RETURNING device,enabled"
    );
    if remote {
        eprintln!(
            "REMOTE · {} · {} · {}\nAccount {id}\nDevice {device}\nPermanently disable paid text on this device for this account. Registration and sessions are unchanged. In-flight work may still incur charges.",
            site.host, site.database, site.uuid
        );
        crate::challenge("disable-text-access")?;
    }
    let receipt = query(&sql).map_err(|_| UNCERTAIN)?;
    if receipt != json!({"device":device,"enabled":0}) {
        return Err(UNCERTAIN);
    }
    let after = Access::read(site, owner, query).map_err(|_| UNCERTAIN)?;
    if after.snapshot.checked < checked
        || after.snapshot.disabled != snapshot.disabled
        || after.snapshot.owner_key != snapshot.owner_key
        || !after
            .snapshot
            .clients
            .get(device)
            .is_some_and(|d| d.key == client.key && d.revoked == client.revoked)
        || after.flags.get(device) != Some(&false)
    {
        return Err(UNCERTAIN);
    }
    println!("disable-text-access verified. textAccess=disabled");
    Ok(())
}
