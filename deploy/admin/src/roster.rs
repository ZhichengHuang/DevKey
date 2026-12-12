//! Optional exact comparison with an administrator's independent account log.
//! D1 returns only public registration data in addition to the usual counts.
//! Never include a roster member or a key in SQL, stdout or an error message.
use crate::{FAILED, Result, inspection, operation::Id};
use serde_json::Value;
use std::{collections::BTreeMap, io::Read};

const MAX: usize = 4096;
const BYTES: usize = 512 + MAX * 55;
const INVALID: &str = "Invalid roster. Check its site, count and unique enabled/disabled IDs (at most 4096 accounts).";
const MISMATCH: &str = "Roster mismatch. Verify the independent account list, disabled users, site origin and public keys before proceeding.";

pub struct Roster {
    origin: String,
    expected: BTreeMap<String, bool>,
}

impl Roster {
    pub fn read(host: &str, input: impl Read) -> Result<Self> {
        let mut text = String::new();
        input
            .take(BYTES as u64 + 1)
            .read_to_string(&mut text)
            .map_err(|_| INVALID)?;
        if text.len() > BYTES || !text.is_ascii() {
            return Err(INVALID);
        }
        let origin = format!("https://{host}");
        let mut lines = text.lines();
        let header = lines.next().ok_or(INVALID)?;
        let count: usize = header
            .strip_prefix(&format!("devkey-roster-v1 {origin} "))
            .ok_or(INVALID)?
            .parse()
            .map_err(|_| INVALID)?;
        if count > MAX || header != format!("devkey-roster-v1 {origin} {count}") {
            return Err(INVALID);
        }
        let mut expected = BTreeMap::new();
        for line in lines {
            let (state, id) = line.split_once(' ').ok_or(INVALID)?;
            let blocked = match state {
                "enabled" => false,
                "disabled" => true,
                _ => return Err(INVALID),
            };
            if id.len() != 43 || expected.len() >= count {
                return Err(INVALID);
            }
            let id = Id::read(id.as_bytes(), false).map_err(|_| INVALID)?;
            if expected.insert(id.as_str().to_owned(), blocked).is_some() {
                return Err(INVALID);
            }
        }
        if expected.len() != count {
            return Err(INVALID);
        }
        Ok(Self { origin, expected })
    }

    // A single statement binds the schema, totals, session cut-off and roster
    // to one SQLite snapshot. Omitted malformed rows must fail the count check.
    pub fn query(&self) -> String {
        format!(
            "SELECT checked.*,
         CASE WHEN checked.accounts <= {MAX} THEN (
           SELECT json_group_array(json_array(id, public_key, disabled))
           FROM accounts
           WHERE typeof(id)='text' AND length(CAST(id AS BLOB))=43
             AND id NOT GLOB '*[^A-Za-z0-9_-]*'
             AND typeof(public_key)='text' AND length(CAST(public_key AS BLOB))=88
             AND public_key NOT GLOB '*[^A-Za-z0-9+/=]*'
             AND typeof(disabled)='integer' AND disabled IN (0,1)
         ) ELSE NULL END AS roster FROM ({}) checked",
            inspection::query()
        )
    }

    pub fn verify(self, row: &Value) -> Result<()> {
        let count = self.expected.len();
        if row["accounts"] != count
            || row["disabled"] != self.expected.values().filter(|v| **v).count()
        {
            return Err(MISMATCH);
        }
        let raw = row["roster"]
            .as_str()
            .filter(|s| s.len() <= 2 + MAX * 150)
            .ok_or(FAILED)?;
        let members: Vec<(String, String, u8)> = serde_json::from_str(raw).map_err(|_| FAILED)?;
        if members.len() != count {
            return Err(MISMATCH);
        }
        let mut unmatched = self.expected;
        for (id, public_key, disabled) in members {
            if disabled > 1
                || unmatched.remove(&id) != Some(disabled == 1)
                || public_key.len() != 88
                || devkey_cloud::enrollment_id(&self.origin, &public_key).as_ref() != Some(&id)
            {
                return Err(MISMATCH);
            }
        }
        Ok(())
    }
}
