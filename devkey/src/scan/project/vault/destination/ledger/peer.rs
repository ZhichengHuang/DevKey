//! Offline comparison only. Each ledger uses its own salt. Neither its
//! timestamps nor its fingerprints authenticate a writer or a remote value.
use super::*;

pub(super) struct Snapshot<'a> {
    path: &'a str,
    identity: (u64, u64),
    data: Input,
    pub(super) ledger: Value,
}

fn identity(path: &str) -> Result<(u64, u64)> {
    let m = fs::symlink_metadata(path)?;
    Ok((m.dev(), m.ino()))
}

impl<'a> Snapshot<'a> {
    pub(super) fn open(path: &'a str) -> Result<Self> {
        let data = read_ledger(path)?;
        let ledger = draft::unique_json(&data.bytes)?;
        validate(&ledger)?;
        Ok(Self {
            path,
            identity: identity(path)?,
            data,
            ledger,
        })
    }

    pub(super) fn distinct(&self, other: &Self) -> bool {
        self.identity != other.identity
    }

    pub(super) fn unchanged(&self) -> Result<()> {
        let next = read_ledger(self.path)?;
        ensure!(
            self.identity == identity(self.path)?
                && self.data.mode == next.mode
                && self.data.bytes == next.bytes,
            INVALID
        );
        Ok(())
    }
}

pub(super) struct Comparison<'a> {
    salt: &'a str,
    entries: &'a serde_json::Map<String, Value>,
    same_salt: bool,
    both: usize,
    primary_only: usize,
    peer_only: usize,
    neither: usize,
    attention: usize,
}

impl<'a> Comparison<'a> {
    pub(super) fn new(primary_salt: &str, ledger: &'a Value) -> Result<Self> {
        let (salt, entries) = validate(ledger)?;
        Ok(Self {
            salt,
            entries,
            same_salt: salt == primary_salt,
            both: 0,
            primary_only: 0,
            peer_only: 0,
            neither: 0,
            attention: 0,
        })
    }

    pub(super) fn add(
        &mut self,
        row: &mut Value,
        env: &str,
        key: &str,
        primary: Option<&Value>,
        source: &str,
        local: Option<&BTreeMap<&str, &str>>,
    ) -> Result<()> {
        let entry = self.entries.get(key);
        let (mut peer, right) = record(entry, env);
        if let (Some(values), Some(r)) = (local, right) {
            let v = values.get(source).copied();
            peer["localComparison"] =
                json!(comparison(v, self.salt, r["fp"].as_str().context(INVALID)?));
        }
        let coverage = match (primary, right) {
            (Some(_), Some(_)) => {
                self.both += 1;
                "both"
            }
            (Some(_), None) => {
                self.primary_only += 1;
                "primary-only"
            }
            (None, Some(_)) => {
                self.peer_only += 1;
                "peer-only"
            }
            (None, None) => {
                self.neither += 1;
                "neither"
            }
        };
        let pair = if let (Some(a), Some(b)) = (primary, right) {
            // validate() permits only fixed-width UTC timestamps.
            let left = a["at"].as_str().context(INVALID)?;
            let right = b["at"].as_str().context(INVALID)?;
            row["timestampOrder"] = json!(match left.cmp(right) {
                std::cmp::Ordering::Equal => "equal",
                std::cmp::Ordering::Greater => "primary-later",
                std::cmp::Ordering::Less => "peer-later",
            });
            if !self.same_salt {
                "independent-salts"
            } else if a["fp"] == b["fp"] {
                "same-short-fingerprint"
            } else {
                "different-short-fingerprint"
            }
        } else {
            "incomplete"
        };
        let ok = if local.is_some() {
            row["localComparison"] == "same-short-fingerprint"
                && peer["localComparison"] == "same-short-fingerprint"
        } else {
            pair == "same-short-fingerprint"
        };
        self.attention += usize::from(!ok);
        row["peer"] = peer;
        row["coverage"] = json!(coverage);
        row["fingerprintComparison"] = json!(pair);
        row["attentionRequired"] = json!(!ok);
        Ok(())
    }

    pub(super) fn finish(self, report: &mut Value) -> bool {
        report["coverage"] = json!({"both":self.both,"primaryOnly":self.primary_only,
            "peerOnly":self.peer_only,"neither":self.neither});
        report["attentionCount"] = json!(self.attention);
        report["attentionRequired"] = json!(self.attention != 0);
        report["allRecordsFound"] = json!(self.primary_only + self.peer_only + self.neither == 0);
        self.attention == 0
    }
}

#[test]
fn ledger_peer_snapshot_rechecks_contents_permissions_and_file_identity() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let dir = std::env::temp_dir().join(devkey::random());
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let path = dir.join("synced.json");
    let create = |name: &Path| {
        fs::write(
            name,
            json!({"salt":"1".repeat(32), "entries":{}}).to_string(),
        )
        .unwrap();
        fs::set_permissions(name, fs::Permissions::from_mode(0o600)).unwrap();
    };
    create(&path);
    let saved = Snapshot::open(path.to_str().unwrap()).unwrap();
    saved.unchanged().unwrap();
    fs::write(
        &path,
        json!({"salt":"2".repeat(32), "entries":{}}).to_string(),
    )
    .unwrap();
    assert!(saved.unchanged().is_err());
    create(&path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
    assert!(saved.unchanged().is_err());
    let next = dir.join("replacement");
    create(&next);
    fs::rename(next, &path).unwrap();
    assert!(saved.unchanged().is_err());
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}
