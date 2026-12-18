//! Offline directory inventory. Journals have no trusted timestamp, so
//! never imply chronological order or select an authoritative last writer.
use super::*;
use std::collections::BTreeMap;

const MAX_ARCHIVES: usize = 128;

fn inventory() -> Result<(Option<Journal>, BTreeMap<String, Journal>)> {
    let active = read()?;
    let mut archives = BTreeMap::new();
    for item in fs::read_dir(".")? {
        let name = item?.file_name();
        let bytes = name.as_encoded_bytes();
        if bytes.eq_ignore_ascii_case(FILE.as_bytes()) {
            ensure!(bytes == FILE.as_bytes() && active.is_some(), STOP);
            continue;
        }
        let lower = bytes.to_ascii_lowercase();
        if !lower.starts_with(b".devkey-sync-") || !lower.ends_with(b".json") {
            continue;
        }
        ensure!(archives.len() < MAX_ARCHIVES, STOP);
        let name = name.to_str().context(STOP)?;
        let id = name
            .strip_prefix(".devkey-sync-")
            .and_then(|v| v.strip_suffix(".json"))
            .context(STOP)?;
        ensure!(
            uuid::Uuid::parse_str(id)?.to_string() == id
                && active.as_ref().is_none_or(|j| j.run != id),
            STOP
        );
        let j = read_file(name)?.context(STOP)?;
        ensure!(
            j.run == id && archives.insert(id.to_owned(), j).is_none(),
            STOP
        );
    }
    Ok((active, archives))
}

pub(super) fn report(args: &[String]) -> Result<Value> {
    let _guard = lock()?;
    let selected = match args {
        [] => None,
        [flag, params @ ..] if flag == "--scope" => Some((active()?.0, params)),
        _ => bail!(STOP),
    };
    let scope = selected
        .as_ref()
        .map(|(config, params)| Scope::new(config, params))
        .transpose()?;
    let snapshot = inventory()?;
    let (current, archives) = &snapshot;
    let mut runs = Vec::new();
    let mut matching = 0;
    let mut completed = 0;
    let mut abandoned = 0;
    let mut uncertain = 0;
    for (j, archived) in current
        .iter()
        .map(|j| (j, false))
        .chain(archives.values().map(|j| (j, true)))
    {
        let mut row = j.report();
        // Even active rows are historical observations. Require fresh
        // status and a deliberate choice before any further action.
        row["next"] = Value::Null;
        row["archived"] = json!(archived);
        row["abandoned"] = json!(archived && !j.done());
        row["recordedReceipts"] = json!(j.targets.iter().filter(|e| e.receipt.is_some()).count());
        if let Some(scope) = &scope {
            let matches = scope.binding == j.binding;
            if matches {
                ensure!(
                    scope.entries.len() == j.targets.len()
                        && scope
                            .entries
                            .iter()
                            .zip(&j.targets)
                            .all(|(e, t)| e.kind == t.kind && e.args[0] == t.action),
                    STOP
                );
                matching += 1;
            }
            // Never omit an uncertain run, even for another scope.
            row["matchesScope"] = json!(matches);
        }
        if j.done() {
            completed += 1;
        }
        if archived && !j.done() {
            abandoned += 1;
        }
        if j.pending {
            uncertain += 1;
        }
        runs.push(row);
    }
    ensure!(
        snapshot == inventory()? && scope.as_ref().is_none_or(Scope::unchanged),
        STOP
    );
    Ok(
        json!({"runs":runs,"total":runs.len(),"activeRun":current.as_ref().map(|j|&j.run),
        "scopeMatches":scope.as_ref().map(|_|matching),"archived":archives.len(),"completed":completed,
        "abandoned":abandoned,"uncertain":uncertain,"valuesRead":false,"valuesVerified":false,
        "remoteChecked":false,"submitted":false,"order":"active-then-uuid",
        "attentionRequired":current.is_some() || abandoned>0 || runs.is_empty() || (scope.is_some() && matching==0)}),
    )
}
