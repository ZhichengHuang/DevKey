//! Read-only ShipKey src/ledger.ts and commands/status.ts compatibility.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! A historical 32-bit comparison is never remote or vault verification.
use super::*;
mod peer;
use sha2::{Digest, Sha256};
use std::path::Path;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const INVALID: &str = "Check the private ShipKey synced.json, project mappings, environment and optional environment-specific local file.";

fn read_ledger(path: &str) -> Result<Input> {
    let p = Path::new(path);
    ensure!(
        p.is_absolute()
            && p.file_name().is_some_and(|n| n == "synced.json")
            && !p.components().any(|c| c == std::path::Component::ParentDir),
        INVALID
    );
    let dir = fs::symlink_metadata(p.parent().context(INVALID)?)?;
    ensure!(
        dir.is_dir() && dir.uid() == crate::uid() && dir.mode() & 0o022 == 0,
        INVALID
    );
    let input = load(path)?;
    ensure!(matches!(input.mode, 0o400 | 0o600), INVALID);
    Ok(input)
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn validate(v: &Value) -> Result<(&str, &serde_json::Map<String, Value>)> {
    let salt = v["salt"].as_str().context(INVALID)?;
    let entries = v["entries"].as_object().context(INVALID)?;
    ensure!(
        v.as_object().is_some_and(|obj| obj.len() == 2)
            && hex(salt, 32)
            && entries.len() <= MAX_ROWS,
        INVALID
    );
    let now = OffsetDateTime::now_utc();
    for (key, entry) in entries {
        // Validate the framing even for unrelated projects. Never emit an
        // untrusted name, environment or arbitrary timestamp from the file.
        let mut fields = key.split('\0');
        ensure!(
            (0..4).all(|_| fields
                .next()
                .is_some_and(|x| !x.is_empty() && !x.chars().any(char::is_control)))
                && fields.next().is_none(),
            INVALID
        );
        ensure!(
            entry.as_object().is_some_and(|o| o.len() == 3)
                && entry["fp"].as_str().is_some_and(|s| hex(s, 8))
                && entry["env"]
                    .as_str()
                    .is_some_and(|e| !e.is_empty() && !e.chars().any(char::is_control)),
            INVALID
        );
        let at = entry["at"].as_str().context(INVALID)?;
        ensure!(
            at.len() == 24
                && at.as_bytes()[10] == b'T'
                && at.as_bytes()[19] == b'.'
                && at.ends_with('Z')
                && OffsetDateTime::parse(at, &Rfc3339)? <= now,
            INVALID
        );
    }
    Ok((salt, entries))
}

fn local(env: &str, file: &str) -> Result<Input> {
    reference::scoped(env, file)?;
    ensure!(push::scope(file, env)? == push::Scope::Specific, INVALID);
    let input = load(file)?;
    ensure!(matches!(input.mode, 0o400 | 0o600), INVALID);
    Ok(input)
}

fn literals(bytes: &[u8]) -> Result<BTreeMap<&str, &str>> {
    let mut values = BTreeMap::new();
    let mut names = BTreeSet::new();
    let (rows, _) = parse_with(bytes, |_, name, value| {
        names.insert(name.to_ascii_lowercase());
        values.insert(name, value);
    })
    .ok()
    .context(INVALID)?;
    ensure!(rows.len() == names.len(), INVALID);
    Ok(values)
}

fn comparison(v: Option<&str>, salt: &str, fp: &str) -> &'static str {
    let Some(value) = v else {
        return "absent";
    };
    if value.is_empty() {
        return "empty";
    }
    if value
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("op://"))
    {
        return "reference";
    }
    if value.len() > 512
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./:+~=-".contains(&b))
    {
        return "unsupported";
    }
    compare_raw(value, salt, fp)
}

fn compare_raw(value: &str, salt: &str, fp: &str) -> &'static str {
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update([0]);
    h.update(value.as_bytes());
    let mut hash = h.finalize();
    let short = Zeroizing::new(format!(
        "{:02x}{:02x}{:02x}{:02x}",
        hash[0], hash[1], hash[2], hash[3]
    ));
    hash.fill(0);
    if short.as_str() == fp {
        "same-short-fingerprint"
    } else {
        "different-short-fingerprint"
    }
}

fn report(env: &str, path: &str, args: &[String]) -> Result<(Value, bool)> {
    let (config, backend) = active()?;
    let result = local_report(&config, backend, env, path, args)?;
    ensure!(active()?.0 == config, INVALID);
    Ok(result)
}

// Both callers must use the configuration that selected the names and
// recheck it after the final read. Never silently switch projects mid-report.
pub(super) fn local_report(
    config: &Value,
    backend: Backend,
    env: &str,
    path: &str,
    args: &[String],
) -> Result<(Value, bool)> {
    let (other, rest) = match args {
        [flag, path, rest @ ..] if flag == "--peer" => (Some(path.as_str()), rest),
        _ => (None, args),
    };
    let file = match rest {
        [] => None,
        [flag, file] if flag == "--compare" => Some(file.as_str()),
        _ => bail!(INVALID),
    };
    let first = peer::Snapshot::open(path)?;
    let second = other.map(peer::Snapshot::open).transpose()?;
    ensure!(second.as_ref().is_none_or(|s| first.distinct(s)), INVALID);
    let input = file.map(|name| local(env, name)).transpose()?;
    let values = input.as_ref().map(|i| literals(&i.bytes)).transpose()?;
    let mode = Mode::Local(second.as_ref().map(|s| &s.ledger));
    let result = summarize(config, backend, env, &first.ledger, values.as_ref(), mode)?;
    if let (Some(name), Some(snapshot)) = (file, &input) {
        ensure!(local(env, name)?.bytes == snapshot.bytes, INVALID);
    }
    if let Some(peer) = second {
        peer.unchanged()?;
    }
    first.unchanged()?;
    Ok(result)
}

// The adapter owns any CLI activity. Keep the original ledger snapshot across
// CLI reads and comparison. Only position numbers and outcomes leave here.
pub(in crate::scan::project::vault) fn vault_records(
    config: &Value,
    items: Option<&[&str]>,
    env: &str,
    path: &str,
    collect: impl FnOnce() -> Result<BTreeMap<String, Zeroizing<String>>>,
) -> Result<(Value, bool)> {
    let backend = Backend::read(config)?;
    ensure!(items.is_some() == (backend == Backend::Op), INVALID);
    let data = read_ledger(path)?;
    let ledger = draft::unique_json(&data.bytes)?;
    let (_, entries) = validate(&ledger)?;
    let project = config["project"].as_str().context(INVALID)?;
    let scope = plan(config, backend, env)?;
    let mappings = configured(config, backend, env, &scope)?;
    // Require evidence for every selected item before asking for access
    // to any credentials. Bitwarden compares the whole dedicated folder.
    let mut comparable = BTreeSet::new();
    for target in &mappings {
        for (name, source) in target
            .selection
            .original_names
            .iter()
            .zip(&target.selection.sources)
        {
            let key = format!("{project}\0{}\0{}\0{name}", target.kind, target.dest);
            if entries.get(&key).is_some_and(|r| r["env"] == env) {
                comparable.insert(
                    scope
                        .assignments
                        .get(source.as_str())
                        .context(INVALID)?
                        .as_str(),
                );
            }
        }
    }
    ensure!(
        !comparable.is_empty()
            && items.is_none_or(|selected| !selected.is_empty()
                && selected.iter().all(|title| comparable.contains(title))),
        INVALID
    );
    let fields = collect()?;
    let values = fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let result = summarize(
        config,
        backend,
        env,
        &ledger,
        Some(&values),
        Mode::Vault(items),
    )?;
    ensure!(read_ledger(path)?.bytes == data.bytes, INVALID);
    Ok(result)
}

fn included(scope: &Plan<'_>, items: Option<&[&str]>, source: &str) -> bool {
    items.is_none_or(|titles| {
        scope
            .assignments
            .get(source)
            .is_some_and(|v| titles.contains(&v.as_str()))
    })
}

enum Mode<'a> {
    Local(Option<&'a Value>),
    Vault(Option<&'a [&'a str]>),
}

fn record<'a>(entry: Option<&'a Value>, env: &str) -> (Value, Option<&'a Value>) {
    match entry {
        None => (json!({"record":"no-record"}), None),
        Some(r) if r["env"] != env => (json!({"record":"other-environment"}), None),
        Some(r) => (json!({"record":"recorded","syncedAt":r["at"]}), Some(r)),
    }
}

fn summarize(
    config: &Value,
    backend: Backend,
    env: &str,
    ledger: &Value,
    values: Option<&BTreeMap<&str, &str>>,
    mode: Mode<'_>,
) -> Result<(Value, bool)> {
    let (salt, entries) = validate(ledger)?;
    let (vault, items, mut peer) = match mode {
        Mode::Vault(items) => (true, items, None),
        Mode::Local(other) => (
            false,
            None,
            other.map(|v| peer::Comparison::new(salt, v)).transpose()?,
        ),
    };
    let project = config["project"].as_str().context(INVALID)?;
    let plan = plan(config, backend, env)?;
    let targets = configured(config, backend, env, &plan)?;
    ensure!(!targets.is_empty(), INVALID);
    let positions: BTreeMap<_, _> = plan
        .assignments
        .keys()
        .enumerate()
        .map(|(i, f)| (*f, i + 1))
        .collect();
    let mut destinations = Vec::new();
    let mut complete = true;
    let mut differences = 0;
    let mut unknown = 0;
    let mut excluded = 0;
    for target in targets {
        let mut rows = Vec::new();
        for (i, (name, source)) in target
            .selection
            .original_names
            .iter()
            .zip(&target.selection.sources)
            .enumerate()
        {
            if !included(&plan, items, source) {
                excluded += 1;
                continue;
            }
            let key = format!("{project}\0{}\0{}\0{name}", target.kind, target.dest);
            let (mut row, entry) = record(entries.get(&key), env);
            row["position"] = json!(i + 1);
            row["sourceFieldPosition"] = json!(positions[source.as_str()]);
            if let Some(r) = entry {
                if let Some(values) = values {
                    let value = values.get(source.as_str()).copied();
                    let fp = r["fp"].as_str().context(INVALID)?;
                    let result = if vault {
                        value.map_or("absent", |v| compare_raw(v, salt, fp))
                    } else {
                        comparison(value, salt, fp)
                    };
                    row[if vault {
                        "vaultComparison"
                    } else {
                        "localComparison"
                    }] = json!(result);
                    match result {
                        "same-short-fingerprint" => {}
                        "different-short-fingerprint" => differences += 1,
                        _ => unknown += 1,
                    }
                }
            } else {
                complete = false;
                if values.is_some() {
                    unknown += 1;
                }
            }
            if let Some(other) = &mut peer {
                other.add(&mut row, env, &key, entry, source, values)?;
            }
            rows.push(row);
        }
        if rows.is_empty() {
            continue;
        }
        destinations
            .push(json!({"target":target.kind,"destinationPosition":target.index,"entries":rows}));
    }
    let ok = complete && differences == 0 && unknown == 0;
    ensure!(!destinations.is_empty(), INVALID);
    let mut report = json!({"destinations":destinations,"allRecordsFound":complete,"localFileCompared":values.is_some() && !vault,
        "vaultAccessed":vault,"remoteChecked":false,"valuesVerified":false,"changed":false,"attentionRequired":!ok});
    if let Some(selected) = items {
        report["singleItem"] = json!(selected.len() == 1);
        if selected.len() > 1 {
            report["itemCount"] = json!(selected.len());
        }
        report["excludedPositionCount"] = json!(excluded);
    }
    // Single-ledger counts would describe only the primary, not the pair.
    let ok = if let Some(other) = peer {
        other.finish(&mut report)
    } else {
        report["differentCount"] = json!(values.map(|_| differences));
        report["uncomparedCount"] = json!(values.map(|_| unknown));
        ok
    };
    Ok((report, ok))
}

pub(in crate::scan::project::vault) fn run(env: &str, path: &str, args: &[String]) -> Result<()> {
    let (summary, ok) = report(env, path, args).map_err(|_| anyhow::anyhow!(INVALID))?;
    println!("{summary}");
    ensure!(
        ok,
        "Review missing or mismatched local sync evidence. Do not resubmit automatically."
    );
    Ok(())
}
