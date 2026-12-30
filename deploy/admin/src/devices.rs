//! Review a single owner's catalog clients, including manual enrollments.
//! A review pin selects one immutable registration, never authorizes a write.
mod text;

use crate::{Accounts, FAILED, Id, Result, USAGE, account, inspection};
use devkey_cloud::{enrollment_id, grants};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    io::{self, IsTerminal, Read},
};

const MAX: usize = 1024;
const INVALID: &str = "Expected devkey-devices-v1, verified site, D1 UUID, public account ID, count and unique public device IDs (up to 1024).";
const STALE: &str = "Device review does not match an unrevoked registration. Review devices again.";
const UNCERTAIN: &str =
    "Device change unconfirmed. Run review-devices on the same database before further action.";

struct List {
    owner: Id,
    devices: Vec<String>,
}

impl List {
    fn read(site: &Accounts, input: impl Read) -> Result<Self> {
        const LIMIT: usize = 512 + MAX * 45;
        let mut data = String::new();
        input
            .take(LIMIT as u64 + 1)
            .read_to_string(&mut data)
            .map_err(|_| INVALID)?;
        if data.len() > LIMIT || !data.is_ascii() {
            return Err(INVALID);
        }
        let mut lines = data.lines();
        let prefix = format!("devkey-devices-v1 https://{} {} ", site.host, site.uuid);
        let (owner, count) = lines
            .next()
            .and_then(|h| h.strip_prefix(&prefix))
            .and_then(|h| h.split_once(' '))
            .ok_or(INVALID)?;
        let owner = Id::read(owner.as_bytes(), false).map_err(|_| INVALID)?;
        let size = count.parse::<usize>().map_err(|_| INVALID)?;
        if size > MAX || count != size.to_string() {
            return Err(INVALID);
        }
        let mut seen = BTreeSet::new();
        let mut devices = Vec::with_capacity(size);
        for id in lines {
            if devices.len() >= size || !grants::id(id) || !seen.insert(id) {
                return Err(INVALID);
            }
            devices.push(id.to_owned());
        }
        if devices.len() != size {
            return Err(INVALID);
        }
        Ok(Self { owner, devices })
    }
}

struct Registration {
    key: String,
    revoked: bool,
}

struct Snapshot {
    checked: u64,
    disabled: bool,
    owner_key: String,
    clients: BTreeMap<String, Registration>,
}

impl Snapshot {
    fn sql(owner: &Id) -> String {
        let id = owner.as_str();
        let state = account::query(owner);
        // One consistent D1 statement. Check the unfiltered total independently
        // so a malformed row or a size limit cannot hide an extra device.
        format!(
            "SELECT a.*, totals.n, CASE WHEN totals.n <= {MAX} THEN (
            SELECT json_group_array(json_array(device,public_key,revoked)) FROM devices
            WHERE owner='{id}' AND typeof(device)='text' AND length(CAST(device AS BLOB))=43
            AND typeof(public_key)='text' AND length(CAST(public_key AS BLOB))=88
            AND typeof(revoked)='integer' AND revoked IN (0,1)
        ) END AS clients FROM ({state}) a CROSS JOIN
            (SELECT COUNT(*) AS n FROM devices WHERE owner='{id}') totals"
        )
    }

    fn parse(site: &Accounts, owner: &Id, row: &Value) -> Result<Self> {
        let disabled = row["disabled"] == 1;
        let expected = if disabled {
            account::Expected::Disabled
        } else {
            account::Expected::Enabled
        };
        expected.verify(&site.host, owner, row)?;
        let owner_key = row["public_key"].as_str().ok_or(FAILED)?.to_owned();
        let origin = format!("https://{}", site.host);
        let raw = row["clients"].as_str().filter(|s| s.len() <= MAX * 144 + 2)
            .ok_or("Cannot verify device inventory. Check database and limit of 1024 devices per account.")?;
        let entries: Vec<(String, String, u8)> = serde_json::from_str(raw).map_err(|_| FAILED)?;
        if entries.len() > MAX || row["n"] != entries.len() {
            return Err(FAILED);
        }
        let mut clients = BTreeMap::new();
        for (id, key, revoked) in entries {
            if revoked > 1
                || grants::device(&origin, &key).as_deref() != Some(&id)
                || enrollment_id(&origin, &key).as_deref() == Some(owner.as_str())
                || clients
                    .insert(
                        id,
                        Registration {
                            key,
                            revoked: revoked == 1,
                        },
                    )
                    .is_some()
            {
                return Err("Device key or registration inconsistent with this site and owner.");
            }
        }
        if row["devices"] != clients.values().filter(|d| !d.revoked).count() {
            return Err(FAILED);
        }
        Ok(Self {
            checked: row["checked"].as_u64().ok_or(FAILED)?,
            disabled,
            owner_key,
            clients,
        })
    }

    fn pin(&self, site: &Accounts, remote: bool, owner: &Id, device: &str) -> Result<String> {
        let client = self
            .clients
            .get(device)
            .filter(|d| !d.revoked)
            .ok_or(STALE)?;
        let reviewed = json!([
            "devkey.device.review.v1",
            site.host,
            site.database,
            site.uuid,
            site.approved,
            remote,
            owner.as_str(),
            self.owner_key,
            self.disabled,
            device,
            client.key
        ]);
        Ok(format!(
            "{:x}",
            Sha256::digest(reviewed.to_string().as_bytes())
        ))
    }

    fn report(&self, site: &Accounts, remote: bool, list: &List) -> Result<(Value, bool)> {
        let mut known = 0;
        let mut known_revoked = 0;
        let mut entries = Vec::new();
        for (i, id) in list.devices.iter().enumerate() {
            let position = i + 1;
            entries.push(match self.clients.get(id) {
                None => json!({"position":position,"state":"absent"}),
                Some(d) if d.revoked => {
                    known_revoked += 1;
                    json!({"position":position,"state":"revoked"})
                }
                Some(_) => {
                    known += 1;
                    json!({"position":position,"state":"unrevoked","reviewSha256":self.pin(site,remote,&list.owner,id)?})
                }
            });
        }
        let revoked = self.clients.values().filter(|d| d.revoked).count();
        let extra = self.clients.len() - revoked - known;
        let complete = extra == 0 && known + known_revoked == list.devices.len();
        Ok((
            json!({"account":if self.disabled {"disabled"} else {"enabled"},
            "records":self.clients.len(),"entries":entries,
            "unlisted":{"unrevoked":extra,"revoked":revoked-known_revoked},
            "matched":complete}),
            complete,
        ))
    }

    fn revoke(&self, owner: &Id, device: &str) -> Result<String> {
        let key = &self
            .clients
            .get(device)
            .filter(|v| !v.revoked)
            .ok_or(STALE)?
            .key;
        let id = owner.as_str();
        let disabled = u8::from(self.disabled);
        let account_key = &self.owner_key;
        let triggers = inspection::trigger_count();
        let checked = self.checked;
        let until = checked + 120;
        // Both keys and identifiers have been recomputed from canonical
        // base64 P-256 points. No user-supplied SQL or selection by position.
        Ok(format!(
            "UPDATE devices SET revoked=1 WHERE owner='{id}' AND device='{device}'
            AND public_key='{key}' AND revoked=0 AND {triggers}=3
            AND unixepoch() BETWEEN {checked} AND {until}
            AND EXISTS(SELECT 1 FROM accounts WHERE id='{id}' AND disabled={disabled}
                       AND public_key='{account_key}') RETURNING device, revoked"
        ))
    }
}

pub fn run(remote: bool, action: &str, args: &[OsString]) -> Result<()> {
    let write = matches!(action, "revoke-device" | "disable-text-access");
    let paid = matches!(action, "review-text-access" | "disable-text-access");
    let (pin, plan) = if write {
        let [flag, pin, plan @ ..] = args else {
            return Err(USAGE);
        };
        if flag != "--reviewed" {
            return Err(USAGE);
        }
        (Some(crate::review_pin(pin)?), plan)
    } else {
        (None, args)
    };
    let interactive = io::stdin().is_terminal();
    if remote && write && !(interactive && io::stderr().is_terminal()) {
        return Err("Remote changes require an interactive terminal for confirmation.");
    }
    let site = crate::verify_accounts(plan)?;
    crate::show_target(remote, &site);
    let check = || {
        if crate::verify_accounts(plan)? != site {
            return Err("Deployment plan changed.");
        }
        Ok(())
    };
    let query = |sql: &str| -> Result<Value> {
        check()?;
        let row = crate::execute(&site, remote, sql)?;
        check()?;
        Ok(row)
    };
    let read = |owner: &Id| Snapshot::parse(&site, owner, &query(&Snapshot::sql(owner))?);
    let Some(pin) = pin else {
        if interactive {
            return Err("Redirect the private device list on stdin.");
        }
        let list = List::read(&site, io::stdin().lock())?;
        crate::check_version()?;
        let (output, complete) = if paid {
            text::Access::read(&site, &list.owner, &query)?.report(&site, remote, &list)?
        } else {
            read(&list.owner)?.report(&site, remote, &list)?
        };
        println!("{output}");
        if !complete && paid {
            return Err(
                "Missing devices or unlisted enabled text permissions. Reconcile the device list.",
            );
        }
        if !complete {
            return Err(
                "Missing devices or unlisted unrevoked registrations. Reconcile the device list.",
            );
        }
        return Ok(());
    };
    if interactive {
        eprint!("Public account ID > ");
    }
    let mut input = io::stdin().lock();
    let owner = Id::read(&mut input, true)?;
    if interactive {
        eprint!("Public device ID > ");
    }
    let device = Id::read(&mut input, interactive)
        .map_err(|_| "Expected one canonical public device ID.")?;
    drop(input);
    let device = device.as_str();
    crate::check_version()?;
    if paid {
        return text::disable(&site, remote, &owner, device, pin, &query);
    }
    let before = read(&owner)?;
    if before.pin(&site, remote, &owner, device)? != pin {
        return Err(STALE);
    }
    let sql = before.revoke(&owner, device)?;
    if remote {
        eprintln!(
            "REMOTE · {} · {} · {}\nAccount {}\nDevice {}\nPermanently revoke this cloud client for this account across all routes. Mac pairing and login sessions are unchanged.",
            site.host,
            site.database,
            site.uuid,
            owner.as_str(),
            device
        );
        crate::challenge("revoke-device")?;
    }
    check()?;
    let receipt = crate::execute(&site, remote, &sql).map_err(|_| UNCERTAIN)?;
    if receipt != json!({"device":device,"revoked":1}) {
        return Err(UNCERTAIN);
    }
    let after = read(&owner).map_err(|_| UNCERTAIN)?;
    if after.checked < before.checked
        || after.disabled != before.disabled
        || !after.clients.get(device).is_some_and(|d| d.revoked)
    {
        return Err(UNCERTAIN);
    }
    println!("revoke-device verified. device=revoked");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWNER_KEY: &str =
        "BGsX0fLhLEJH+Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT+NC4v4af5uO5+tKfA+eFivOM1drMV7Oy7ZAaDe/UfU=";
    const CLIENT_KEY: &str =
        "BHzyexiNA09+ilI4AwS1GsPAiWnid/IbNaYLSPxHZpl4B3dVENuO0EApPZrGn3Qw27p9reY86YIpngS3nSJ4c9E=";
    const SITE: &str = "https://devkey-accounts.example.org";
    fn site() -> Accounts {
        Accounts {
            host: "devkey-accounts.example.org".into(),
            database: "alpha".into(),
            uuid: "5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2".into(),
            config: "unused".into(),
            approved: true,
        }
    }

    #[test]
    fn device_list_requires_exact_target_count_and_unique_public_ids() {
        let site = site();
        let owner = enrollment_id(SITE, OWNER_KEY).unwrap();
        let id = grants::device(SITE, CLIENT_KEY).unwrap();
        let prefix = format!("devkey-devices-v1 {SITE} {} {owner} ", site.uuid);
        let text = format!("{prefix}1\r\n{id}\r\n");
        assert_eq!(
            List::read(&site, text.as_bytes()).unwrap().devices,
            std::slice::from_ref(&id)
        );
        assert!(List::read(&site, format!("{prefix}0\n").as_bytes()).is_ok());
        for other in [
            text.replace(SITE, "https://other.test"),
            text.replace(&site.uuid, "other"),
            text.replace(&owner, "invalid"),
            text.replace(&id, "not a device"),
            format!("{prefix}01\n{id}"),
            format!("{prefix}1"),
            format!("{prefix}1025"),
            format!("{prefix}2\n{id}\n{id}"),
            format!("{text}\n"),
            format!("{text}{owner}"),
        ] {
            assert!(List::read(&site, other.as_bytes()).is_err());
        }
    }

    #[test]
    fn paid_text_review_requires_complete_registered_flags_and_separate_pin() {
        let site = site();
        let owner = Id::read(enrollment_id(SITE, OWNER_KEY).unwrap().as_bytes(), false).unwrap();
        let id = grants::device(SITE, CLIENT_KEY).unwrap();
        let mut row = json!({"public_key":OWNER_KEY,"disabled":0,"approval":0,"approval_start":0,"active":0,
            "checked":1000,"triggers":3,"unrevoked":0,"devices":1,"inconsistent":0,
            "n":1,"clients":json!([[id,CLIENT_KEY,0]]).to_string(),
            "access_count":1,"access_valid":1,"access_rows":json!([[id,1]]).to_string()});
        let pin = |data: &Value, remote| {
            text::Access::parse(&site, &owner, data)?.pin(&site, remote, &owner, &id)
        };
        let paid = pin(&row, false).unwrap();
        assert_ne!(paid, pin(&row, true).unwrap());
        assert_ne!(
            paid,
            Snapshot::parse(&site, &owner, &row)
                .unwrap()
                .pin(&site, false, &owner, &id)
                .unwrap()
        );
        for (count, flags) in [
            (1, json!([])),
            (1, json!([[id, 2]])),
            (1, json!([[owner.as_str(), 1]])),
            (2, json!([[id, 1], [id, 0]])),
            (1, json!([[id, true]])),
        ] {
            let mut invalid = row.clone();
            invalid["access_rows"] = json!(flags.to_string());
            invalid["access_count"] = json!(count);
            assert!(text::Access::parse(&site, &owner, &invalid).is_err());
        }
        row["disabled"] = json!(1);
        let suspended = pin(&row, false).unwrap();
        assert_ne!(paid, suspended);
        row["devices"] = json!(0);
        row["clients"] = json!(json!([[id, CLIENT_KEY, 1]]).to_string());
        assert_ne!(suspended, pin(&row, false).unwrap());
        row["access_rows"] = json!(json!([[id, 0]]).to_string());
        assert!(pin(&row, false).is_err());
    }

    #[test]
    fn reviewed_device_binds_owner_database_mode_and_site_keys() {
        let site = site();
        let owner = Id::read(enrollment_id(SITE, OWNER_KEY).unwrap().as_bytes(), false).unwrap();
        let id = grants::device(SITE, CLIENT_KEY).unwrap();
        let row = json!({"public_key":OWNER_KEY,"disabled":0,"approval":0,"approval_start":0,"active":0,
            "checked":1000,"triggers":3,"unrevoked":0,"devices":1,"inconsistent":0,
            "n":1,"clients":json!([[id,CLIENT_KEY,0]]).to_string()});
        let snapshot = Snapshot::parse(&site, &owner, &row).unwrap();
        let pin = snapshot.pin(&site, false, &owner, &id).unwrap();
        assert_ne!(pin, snapshot.pin(&site, true, &owner, &id).unwrap());
        for index in 0..3 {
            let mut other = self::site();
            match index {
                0 => other.database.push('x'),
                1 => other.uuid.push('0'),
                _ => other.approved = false,
            }
            assert_ne!(pin, snapshot.pin(&other, false, &owner, &id).unwrap());
        }
        let mut changed = row.clone();
        changed["disabled"] = json!(1);
        assert_ne!(
            pin,
            Snapshot::parse(&site, &owner, &changed)
                .unwrap()
                .pin(&site, false, &owner, &id)
                .unwrap()
        );
        let mut revoked = row.clone();
        revoked["devices"] = json!(0);
        revoked["clients"] = json!(json!([[id, CLIENT_KEY, 1]]).to_string());
        let retired = Snapshot::parse(&site, &owner, &revoked).unwrap();
        assert!(retired.pin(&site, false, &owner, &id).is_err());
        assert!(retired.revoke(&owner, &id).is_err());
        for (field, value) in [
            ("public_key", json!(CLIENT_KEY)),
            ("devices", json!(0)),
            ("triggers", json!(2)),
            ("n", json!(0)),
            ("clients", json!("[]")),
            ("clients", json!(null)),
            ("clients", json!(json!([[id, OWNER_KEY, 0]]).to_string())),
            (
                "clients",
                json!(json!([[grants::device(SITE, OWNER_KEY), OWNER_KEY, 0]]).to_string()),
            ),
        ] {
            let mut altered = row.clone();
            altered[field] = value;
            assert!(Snapshot::parse(&site, &owner, &altered).is_err());
        }
    }
}
