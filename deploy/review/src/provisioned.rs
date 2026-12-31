//! Offline reader for ShipKey b4feafb deployEntries / signDeployRules and
//! provisionedRule. A signed list is NOT evidence of live issuer policy.
//! The report is never consumed by a DevKey release gate.
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_protocol::deployment::digest;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::Write, path::Path, process::ExitCode};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    doc: String,
    sig: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    v: u8,
    at: u64,
    rules: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    name: String,
    request: String,
    product: String,
    repository: String,
    git_server: String,
    #[serde(rename = "ref")]
    branch: String,
    check: String,
    worker: String,
    worker_id: String,
    zones: Vec<String>,
    d1: bool,
    #[serde(default)]
    containers: bool,
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn label(s: &str, limit: usize) -> bool {
    (1..=limit).contains(&s.len())
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn path_part(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

impl Entry {
    fn account_groups(&self) -> impl Iterator<Item = &'static [&'static str]> {
        const D1: &[&str] = &["D1 Write"];
        const CONTAINERS: &[&str] = &["Containers Write", "Cloudchamber Write"];
        [self.d1.then_some(D1), self.containers.then_some(CONTAINERS)]
            .into_iter()
            .flatten()
    }
    fn validate(&mut self) -> Result<()> {
        ensure!(self.request.strip_prefix("pr-").is_some_and(|s| hex(s, 20)));
        ensure!(
            label(&self.product, 63)
                && label(&self.worker, 61)
                && self.name == format!("p-{}", self.worker)
        );
        let path = match self.git_server.as_str() {
            "https://github.com" => self.repository.as_str(),
            "https://git.chekusu.com" => self.repository.strip_prefix("forgejo:").unwrap_or(""),
            _ => bail!("unsupported source"),
        };
        ensure!(
            path.split_once('/')
                .is_some_and(|(owner, repo)| path_part(owner) && path_part(repo))
        );
        ensure!(matches!(
            (self.branch.as_str(), self.check.as_str()),
            ("refs/heads/main", "deploy") | ("refs/heads/stage", "deploy-stage")
        ));
        ensure!(
            hex(&self.worker_id, 32)
                && self.zones.len() <= 5
                && self.zones.iter().all(|s| hex(s, 32))
        );
        self.zones.sort_unstable();
        ensure!(self.zones.windows(2).all(|w| w[0] != w[1]));
        Ok(())
    }

    fn view(&self) -> Value {
        let mut policies = vec![
            json!({"scope":"worker","permissions":["Individual Workers Editor"],"workers":[self.worker_id]}),
        ];
        if !self.zones.is_empty() {
            let resources: BTreeMap<_, _> = self
                .zones
                .iter()
                .map(|z| (format!("com.cloudflare.api.account.zone.{z}"), "*"))
                .collect();
            policies.push(json!({"scope":"custom","permissions":["Workers Routes Write","Zone Read"],"resources":resources}));
        }
        for group in self.account_groups() {
            policies.push(json!({"scope":"account","permissions":group}));
        }
        json!({"request":self.request,"product":self.product,"worker":self.worker,
        "repository":self.repository,"gitServer":self.git_server,"ref":self.branch,
        "check":self.check,"cloudflare":policies})
    }
}

struct Snapshot {
    at: u64,
    hash: String,
    rules: BTreeMap<String, Value>,
    account_wide: BTreeMap<String, Vec<&'static str>>,
}

impl Snapshot {
    fn load(file: &str, key: &[u8], now: u64) -> Result<Self> {
        let bytes = super::read(Path::new(file), false)?;
        ensure!(bytes.len() <= 512 * 1024);
        // Serde also accepts positional arrays for structs. The issuer
        // expects named fields on each of these three object types.
        ensure!(bytes.trim_ascii_start().starts_with(b"{"));
        let envelope: Envelope = serde_json::from_slice(&bytes)?;
        ensure!(envelope.sig.len() == 86);
        // Verify the original ASCII field, never re-serialize the JSON.
        let message = format!("shipkey-deploy-rules:v1.{}", envelope.doc);
        ensure!(
            UnparsedPublicKey::new(&ED25519, key)
                .verify(message.as_bytes(), &B64.decode(envelope.sig)?)
                .is_ok()
        );
        let raw = B64.decode(envelope.doc)?;
        let shape: Value = serde_json::from_slice(&raw)?;
        ensure!(shape["rules"].as_array().is_some_and(|entries|
            entries.len() <= 256 && entries.iter().all(Value::is_object)));
        // Decode the original bytes again: a Value collapses duplicate keys.
        let doc: Document = serde_json::from_slice(&raw)?;
        ensure!(doc.v == 1 && (1..=now).contains(&doc.at));
        let mut rules = BTreeMap::new();
        let mut account_wide = BTreeMap::new();
        for mut entry in doc.rules {
            entry.validate()?;
            let permissions: Vec<_> = entry.account_groups().flatten().copied().collect();
            if !permissions.is_empty() {
                account_wide.insert(entry.name.clone(), permissions);
            }
            let view = entry.view();
            ensure!(rules.insert(entry.name, view).is_none());
        }
        Ok(Self {
            at: doc.at,
            hash: digest(&raw),
            rules,
            account_wide,
        })
    }

    fn view(&self) -> Value {
        json!({"atMs":self.at,"documentSha256":self.hash,"rules":self.rules,
              "accountWideWrites":self.account_wide.keys().collect::<Vec<_>>()})
    }

    fn extra_writes(&self, other: &Self) -> BTreeMap<&str, Vec<&'static str>> {
        let mut changes = BTreeMap::new();
        for (name, permissions) in &self.account_wide {
            let prior = other.account_wide.get(name);
            let extra: Vec<_> = permissions
                .iter()
                .copied()
                .filter(|p| !prior.is_some_and(|previous| previous.contains(p)))
                .collect();
            if !extra.is_empty() {
                changes.insert(name.as_str(), extra);
            }
        }
        changes
    }

    fn changes(&self, old: &Self) -> Result<Value> {
        ensure!(self.at > old.at || self.hash == old.hash);
        let mut added = Vec::new();
        let mut changed = Vec::new();
        for (name, rule) in &self.rules {
            match old.rules.get(name) {
                None => added.push(name),
                Some(prior) if prior != rule => changed.push(name),
                _ => {}
            }
        }
        let removed: Vec<_> = old
            .rules
            .keys()
            .filter(|n| !self.rules.contains_key(*n))
            .collect();
        Ok(json!({"added":added,"changed":changed,"removed":removed,
          "accountWritesAdded":self.extra_writes(old),"accountWritesRemoved":old.extra_writes(self)}))
    }
}

pub(super) fn run(args: &[String]) -> Result<ExitCode> {
    let (pin, previous, current) = match args {
        [pin, current] => (pin, None, current),
        [pin, old, current] => (pin, Some(old), current),
        _ => bail!("usage"),
    };
    let bytes = super::read(Path::new(pin), false)?;
    let encoded = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    ensure!(encoded.len() == 43);
    let key = B64.decode(encoded)?;
    ensure!(key.len() == 32);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .try_into()?;
    let current = Snapshot::load(current, &key, now)?;
    let old = previous
        .map(|path| Snapshot::load(path, &key, now))
        .transpose()?;
    let changes = old.as_ref().map(|s| current.changes(s)).transpose()?;
    let report = json!({
        "format":"devkey.shipkey.rules.v1","keySha256":digest(&key),
        "current":current.view(),"previous":old.as_ref().map(Snapshot::view),"changes":changes,
        "provisionedDefaults":{"source":"hayabuild","events":["push"],"approval":"passkey","minutes":30,
          "isolation":["vm","slot-user","none"]},
        "livePolicyChecked":false,"deploymentAuthorized":false
    });
    writeln!(std::io::stdout().lock(), "{report}")?;
    Ok(if current.account_wide.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    })
}
