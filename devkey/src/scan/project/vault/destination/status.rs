//! Project-wide offline subset of ShipKey 5f0f7d6 commands/status.ts.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
use super::*;

const INVALID: &str = "Check shipkey.json, environment, name inventories and any selected private history or local file. Never pipe secret values.";

fn report(env: &str, args: &[String]) -> Result<(Value, bool)> {
    let history = match args {
        [] => None,
        [flag, path, rest @ ..]
            if flag == "--ledger"
                && (rest.is_empty() || matches!(rest, [opt, _] if opt == "--compare")) =>
        {
            Some((path, rest))
        }
        _ => bail!(INVALID),
    };
    let (config, backend) = active()?;
    let plan = plan(&config, backend, env)?;
    let destinations = configured(&config, backend, env, &plan)?;
    ensure!(history.is_none() || !destinations.is_empty(), INVALID);
    let stdin = std::io::stdin();
    ensure!(!stdin.is_terminal(), INVALID);
    let mut buf = Zeroizing::new(Vec::new());
    stdin
        .lock()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() <= LIMIT, INVALID);
    let input = draft::unique_json(&buf)?;
    ensure!(
        input.as_object().is_some_and(|o| o.len() == 6)
            && input["project"] == config["project"]
            && input["vault"] == config["vault"]
            && input["backend"] == backend.name()
            && input["env"] == env,
        INVALID
    );
    // null means unavailable. An empty list explicitly reports no names.
    let fields = input.get("fields").context(INVALID)?;
    let inventory = if fields.is_null() {
        None
    } else {
        let pairs = review::json_pairs(fields, &config, env)?;
        Some(review::compare(pairs, backend, &plan, true)?)
    };
    let positions: BTreeMap<_, _> = plan
        .assignments
        .keys()
        .enumerate()
        .map(|(i, f)| (*f, i + 1))
        .collect();
    let supplied = input["targets"].as_object().context(INVALID)?;
    for (kind, group) in supplied {
        ensure!(matches!(kind.as_str(), "github" | "cloudflare"), INVALID);
        for dest in group.as_object().context(INVALID)?.keys() {
            ensure!(
                destinations
                    .iter()
                    .any(|entry| entry.kind == kind && entry.dest == dest),
                INVALID
            );
        }
    }
    let mut results = Vec::new();
    let mut complete = inventory.is_some();
    let mut gaps = inventory.as_ref().is_some_and(|v| !v.unmatched.is_empty());
    for entry in destinations {
        let selected = entry.selection;
        let sources: Vec<_> = selected
            .sources
            .iter()
            .map(|s| positions[s.as_str()])
            .collect();
        let blocked = inventory.as_ref().map(|v| {
            sources
                .iter()
                .enumerate()
                .filter_map(|(i, source)| v.unmatched.contains(source).then_some(i + 1))
                .collect::<Vec<_>>()
        });
        let list = &input["targets"][entry.kind][entry.dest];
        let (missing, extra) = if list.is_null() {
            complete = false;
            (None, None)
        } else {
            let present = entry.target.parse_inventory(list)?;
            let missing: Vec<_> = selected
                .names
                .iter()
                .enumerate()
                .filter_map(|(i, name)| (!present.contains(name)).then_some(i + 1))
                .collect();
            gaps |= !missing.is_empty();
            let matched = selected.names.len() - missing.len();
            (Some(missing), Some(present.len() - matched))
        };
        results.push(json!({
            "target":entry.kind,"destinationPosition":entry.index,
            "sourceFieldPositions":sources, "unmatchedSourcePositions":blocked,
            "missingPositions":missing, "additionalNames":extra
        }));
    }
    let names_ok = complete && !gaps;
    let mut report = json!({
        "backend":backend.name(), "requiredFields":positions.len(),
        "inventory":inventory.map(|v|v.report), "destinations":results,
        "allListsSupplied":complete, "knownGaps":gaps, "allRequiredNamesMatched":names_ok,
        "sourceIdentityVerified":false, "valuesVerified":false, "changed":false
    });
    for (kind, key, label) in [
        ("github", GITHUB_SOURCES, "githubSources"),
        ("cloudflare", WORKER_ENVS, "workerEnvironments"),
    ] {
        let Some(scopes) = config.get(key) else {
            continue;
        };
        let scopes = scopes.as_object().context(INVALID)?;
        let count = config["targets"][kind].as_object().context(INVALID)?.len();
        let local = scopes.values().filter(|v| *v == env).count();
        report[label] = json!({
            "boundHere":local, "excluded":scopes.len()-local, "unbound":count.checked_sub(scopes.len()).context(INVALID)?
        });
    }
    let mut ok = names_ok;
    if let Some((path, rest)) = history {
        // Only open the explicitly selected files after validating every
        // inventory, even names for other destinations.
        let (summary, history_ok) = ledger::local_report(&config, backend, env, path, rest)?;
        ok &= history_ok;
        attach(&mut report, summary)?;
        report["attentionRequired"] = json!(!ok);
    }
    ensure!(active()?.0 == config, INVALID);
    Ok((report, ok))
}

pub(in crate::scan::project::vault) fn run(env: &str, args: &[String]) -> Result<()> {
    let (report, ok) = report(env, args).map_err(|_| anyhow::anyhow!(INVALID))?;
    println!("{report}");
    ensure!(
        ok,
        "Missing or uncertain entries. Review the supplied inventories and any selected history. Do not resubmit automatically."
    );
    Ok(())
}

// Join only internally produced, redacted reports for the same configuration.
// A matching history must never hide missing or uncertain name inventories.
fn attach(report: &mut Value, mut history: Value) -> Result<()> {
    let destinations = report["destinations"].as_array_mut().context(INVALID)?;
    let records = history["destinations"].as_array_mut().context(INVALID)?;
    ensure!(destinations.len() == records.len(), INVALID);
    let mut affected = 0;
    for (target, sync) in destinations.iter_mut().zip(records) {
        ensure!(
            target["target"] == sync["target"]
                && target["destinationPosition"] == sync["destinationPosition"],
            INVALID
        );
        let positions = target["sourceFieldPositions"].as_array().context(INVALID)?;
        let entries = sync["entries"].as_array_mut().context(INVALID)?;
        ensure!(positions.len() == entries.len(), INVALID);
        for (i, (source, row)) in positions.iter().zip(entries).enumerate() {
            ensure!(
                row["position"] == i + 1 && row["sourceFieldPosition"] == *source,
                INVALID
            );
            let mut issues = Vec::new();
            for (key, unknown, problem) in [
                (
                    "unmatchedSourcePositions",
                    "source-unknown",
                    "source-unmatched",
                ),
                ("missingPositions", "target-unknown", "target-missing"),
            ] {
                let list = &target[key];
                if list.is_null() {
                    issues.push(unknown);
                } else {
                    // Both lists above are generated in destination order.
                    let list = list.as_array().context(INVALID)?;
                    if list
                        .binary_search_by_key(&Some((i + 1) as u64), Value::as_u64)
                        .is_ok()
                    {
                        issues.push(problem);
                    }
                }
            }
            match row["record"].as_str().context(INVALID)? {
                "recorded" => match row.get("localComparison").and_then(Value::as_str) {
                    None | Some("same-short-fingerprint") => {}
                    Some("different-short-fingerprint") => issues.push("local-different"),
                    Some(_) => issues.push("local-uncompared"),
                },
                "no-record" => issues.push("no-record"),
                "other-environment" => issues.push("other-environment"),
                _ => bail!(INVALID),
            }
            affected += usize::from(!issues.is_empty());
            row["issues"] = json!(issues);
        }
        target["entries"] = sync["entries"].take();
    }
    report["attentionEntryCount"] = json!(affected);
    for key in [
        "allRecordsFound",
        "localFileCompared",
        "vaultAccessed",
        "remoteChecked",
        "differentCount",
        "uncomparedCount",
    ] {
        report[key] = history.get_mut(key).context(INVALID)?.take();
    }
    Ok(())
}
