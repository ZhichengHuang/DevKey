//! Project-wide, metadata-only subset of ShipKey 5f0f7d6 commands/status.ts.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
use super::*;

const INVALID: &str = "Check shipkey.json, environment and the scoped project-status name inventories. Do not supply values.";

fn report(env: &str) -> Result<(Value, bool)> {
    let (config, backend) = active()?;
    let plan = plan(&config, backend, env)?;
    let destinations = configured(&config, backend, env, &plan)?;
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
            ensure!(config["targets"][kind].get(dest).is_some(), INVALID);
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
    ensure!(active()?.0 == config, INVALID);
    let ok = complete && !gaps;
    Ok((
        json!({
            "backend":backend.name(), "requiredFields":positions.len(),
            "inventory":inventory.map(|v|v.report), "destinations":results,
            "allListsSupplied":complete, "knownGaps":gaps, "allRequiredNamesMatched":ok,
            "sourceIdentityVerified":false, "valuesVerified":false, "changed":false
        }),
        ok,
    ))
}

pub(in crate::scan::project::vault) fn run(env: &str) -> Result<()> {
    let (report, ok) = report(env).map_err(|_| anyhow::anyhow!(INVALID))?;
    println!("{report}");
    ensure!(
        ok,
        "Missing or uncertain entries. Check each source, target and inventory."
    );
    Ok(())
}
