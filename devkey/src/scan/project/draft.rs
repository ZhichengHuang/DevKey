//! Non-destructive subset of ShipKey src/config.ts mergeConfigs.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
use super::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const CONFIG: &str = "shipkey.json";
const OUTPUT: &str = "shipkey.draft.json";
const ERROR: &str = "Cannot prepare draft. Check the project name, existing shipkey.json, unresolved references and duplicate fields. Keep the original and inspect any previous draft.";

fn valid_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

// JSON has one unquoted colon for every object member. A smaller number
// after parsing indicates that a duplicate key would silently lose data.
fn members(v: &Value) -> usize {
    match v {
        Value::Object(m) => m.len() + m.values().map(members).sum::<usize>(),
        Value::Array(a) => a.iter().map(members).sum(),
        _ => 0,
    }
}
fn existing(bytes: &[u8]) -> Result<Value> {
    let mut quoted = false;
    let mut escape = false;
    let mut count = 0;
    for &c in bytes {
        if escape {
            escape = false;
            continue;
        }
        match c {
            b'\\' if quoted => escape = true,
            b'"' => quoted = !quoted,
            b':' if !quoted => count += 1,
            _ => (),
        }
    }
    let v: Value = serde_json::from_slice(bytes).ok().context(ERROR)?;
    ensure!(
        count == members(&v)
            && v["vault"].as_str().is_some_and(|s| !s.is_empty())
            && v.get("backend").is_none_or(Value::is_string)
            && v.get("rotation").is_none_or(Value::is_object),
        ERROR
    );
    if let Some(targets) = v.get("targets") {
        for target in targets.as_object().context(ERROR)?.values() {
            for refs in target.as_object().context(ERROR)?.values() {
                ensure!(
                    match refs {
                        Value::Object(m) => m.values().all(Value::is_string),
                        Value::Array(a) => a.iter().all(Value::is_string),
                        _ => false,
                    },
                    ERROR
                );
            }
        }
    }
    Ok(v)
}

fn merge(p: &Project, name: &str, mut v: Value) -> Result<Value> {
    ensure!(v["project"] == name, ERROR);
    let mut placed = BTreeSet::new();
    if let Some(providers) = v.get("providers") {
        for provider in providers.as_object().context(ERROR)?.values() {
            for field in provider["fields"].as_array().context(ERROR)? {
                placed.insert(field.as_str().context(ERROR)?.to_owned());
            }
        }
    }
    let fields = p.draft_fields.as_ref().context(ERROR)?;
    ensure!(
        !fields.is_empty()
            && fields.len() <= 8192
            && p.unresolved_workflow_references == 0
            && p.duplicate_count == 0,
        ERROR
    );
    for field in fields {
        if placed.contains(field) {
            continue;
        }
        let label = providers::guess(field);
        if v["providers"].get(label).is_none() {
            v["providers"][label] = json!({"fields":[]});
        }
        v["providers"][label]["fields"]
            .as_array_mut()
            .context(ERROR)?
            .push(json!(field));
    }
    for label in &p.providers {
        let Some(provider) = v["providers"].get_mut(label) else {
            continue;
        };
        if provider.get("permissions").is_some() {
            continue;
        }
        let hints: Vec<_> = p
            .hints
            .iter()
            .filter(|h| h.provider == *label)
            .map(|h| json!({"permission":h.permission,"source":h.source}))
            .collect();
        if !hints.is_empty() {
            provider["permissions"] = json!(hints);
        }
    }
    Ok(v)
}

fn prepare(p: &Project, name: &str) -> Result<()> {
    ensure!(
        valid_name(name) && fs::metadata(".")?.mode() & 0o022 == 0,
        ERROR
    );
    let config = match fs::symlink_metadata(CONFIG) {
        Ok(_) => existing(&load(CONFIG)?.bytes)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            json!({"project":name,"vault":"shipkey"})
        }
        Err(_) => bail!(ERROR),
    };
    let v = merge(p, name, config)?;
    let mut buf = Zeroizing::new(serde_json::to_vec_pretty(&v)?);
    buf.push(b'\n');
    ensure!(buf.len() <= LIMIT, ERROR);
    let tmp = format!(".devkey-{}.tmp", devkey::random());
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(&buf)?;
        file.sync_all()?;
        fs::hard_link(&tmp, OUTPUT)?;
        Ok(())
    })();
    fs::remove_file(tmp)?;
    result?;
    File::open(".")?.sync_all()?;
    Ok(())
}

pub(super) fn publish(p: &Project, name: &str) -> Result<()> {
    prepare(p, name).map_err(|_| anyhow::anyhow!(ERROR))?;
    println!(
        "{}",
        json!({"draftCreated":true,"activeConfigChanged":false})
    );
    Ok(())
}
