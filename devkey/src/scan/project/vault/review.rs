//! Read-only checks against ShipKey 5f0f7d6 SecretRef and local dotenv.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Selection is explicit and creates a separate, private file of references.
use super::*;

const LIST: &str = "Expected a single-scope ShipKey SecretRef JSON array with names only. Check the selected project, vault, environment and item names.";
const FILE: &str = "Check the active configuration and a local file for the requested environment. Selection requires a template with at least one field and no values and private output. Existing files are never replaced.";

// Strictly accept only the grouped stdout from ShipKey 5f0f7d6 list -e ENV.
// It lacks a vault name. Keep the weaker source explicit in the report,
// never infer an authenticated vault from the local configuration.
fn grouped<'a>(buf: &'a [u8], project: &str, env: &str) -> Result<Vec<(&'a str, &'a str)>> {
    let text = std::str::from_utf8(buf).ok().context(LIST)?;
    let scope = format!("{project}.{env}");
    if text == format!("No keys found for {scope}.\n") {
        return Ok(vec![]);
    }
    ensure!(text.ends_with('\n') && !text.contains('\r'), LIST);
    let mut lines = text.lines();
    let header = lines.next().context(LIST)?;
    let count = header
        .strip_prefix("Found ")
        .and_then(|v| v.strip_suffix(" keys:"))
        .and_then(|v| v.parse::<usize>().ok())
        .context(LIST)?;
    ensure!(
        (1..=MAX_ROWS).contains(&count)
            && header == format!("Found {count} keys:")
            && lines.next() == Some(""),
        LIST
    );
    let suffix = format!(" ({scope})");
    let mut output = Vec::new();
    let mut items = BTreeSet::new();
    let mut title = None;
    let mut need_field = false;
    for line in lines {
        if let Some(name) = line.strip_prefix("    · ") {
            ensure!(output.len() < count, LIST);
            output.push((title.context(LIST)?, name));
            need_field = false;
        } else {
            let item = line
                .strip_prefix("  ")
                .and_then(|v| v.strip_suffix(&suffix))
                .context(LIST)?;
            ensure!(!need_field && items.insert(item), LIST);
            title = Some(item);
            need_field = true;
        }
    }
    ensure!(!need_field && output.len() == count, LIST);
    Ok(output)
}

fn compare_list(env: &str, from_cli: bool) -> Result<(Value, bool)> {
    let (config, backend) = active()?;
    let plan = plan(&config, backend, env)?;
    let stdin = std::io::stdin();
    ensure!(!stdin.is_terminal(), LIST);
    let mut buf = Zeroizing::new(Vec::new());
    stdin
        .lock()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() <= LIMIT, LIST);
    let input;
    let pairs = if from_cli {
        grouped(&buf, config["project"].as_str().context(LIST)?, env)?
    } else {
        input = draft::unique_json(&buf)?;
        json_pairs(&input, &config, env)?
    };
    let inventory = compare(pairs, backend, &plan, !from_cli)?;
    ensure!(active()?.0 == config, LIST);
    Ok((inventory.report, inventory.unmatched.is_empty()))
}

pub(super) fn json_pairs<'a>(
    input: &'a Value,
    config: &Value,
    env: &str,
) -> Result<Vec<(&'a str, &'a str)>> {
    let rows = input.as_array().context(LIST)?;
    ensure!(rows.len() <= MAX_ROWS, LIST);
    let mut pairs = Vec::new();
    for row in rows {
        ensure!(
            row.as_object().is_some_and(|m| m.len() == 5)
                && row["vault"] == config["vault"]
                && row["project"] == config["project"]
                && row["env"] == env,
            LIST
        );
        pairs.push((
            row["provider"].as_str().context(LIST)?,
            row["field"].as_str().context(LIST)?,
        ));
    }
    Ok(pairs)
}

pub(super) struct Inventory {
    pub report: Value,
    pub unmatched: BTreeSet<usize>,
}

pub(super) fn compare(
    pairs: Vec<(&str, &str)>,
    backend: Backend,
    plan: &Plan<'_>,
    vault_compared: bool,
) -> Result<Inventory> {
    let mut names = BTreeMap::<&str, BTreeSet<&str>>::new();
    let mut additional = 0;
    for (item, field) in pairs {
        // Use actual stored titles. In particular, do not merge two distinct
        // Bitwarden items by stripping brackets, or treat an alias as proof.
        ensure!(
            field_name(field)
                && item_title(item, backend)? == item
                && names.entry(field).or_default().insert(item),
            LIST
        );
        additional += usize::from(!plan.assignments.contains_key(field));
    }
    let mut matched = 0;
    let mut missing = Vec::new();
    let mut wrong = Vec::new();
    let mut ambiguous = Vec::new();
    for (i, (field, item)) in plan.assignments.iter().enumerate() {
        match names.get(field) {
            None => missing.push(i + 1),
            Some(items) if items.len() > 1 => ambiguous.push(i + 1),
            Some(items) if !items.contains(item.as_str()) => wrong.push(i + 1),
            _ => matched += 1,
        }
    }
    let unmatched = missing
        .iter()
        .chain(&wrong)
        .chain(&ambiguous)
        .copied()
        .collect();
    Ok(Inventory {
        unmatched,
        report: json!({"backend":backend.name(),"requiredFields":plan.assignments.len(),
        "matchedFields":matched,"missingPositions":missing,"wrongItemPositions":wrong,
        "ambiguousPositions":ambiguous,"additionalEntries":additional,
        "vaultNameCompared":vault_compared,"sourceVerified":false,"valuesVerified":false,"changed":false}),
    })
}

pub(super) fn inventory(env: &str, from_cli: bool) -> Result<()> {
    let (report, ok) = compare_list(env,from_cli).map_err(|_| if from_cli {
        anyhow::anyhow!("Expected only the complete ShipKey list output for the configured project and environment. Verify the vault and account independently.")
    }else{anyhow::anyhow!(LIST)})?;
    println!("{report}");
    ensure!(ok, "Check missing, misplaced or ambiguous vault entries.");
    Ok(())
}

fn current(file: &str, bytes: &[u8], config: &Value) -> Result<()> {
    let now = load(file)?;
    ensure!(
        now.mode & 0o022 == 0 && now.bytes.as_slice() == bytes && active()?.0 == *config,
        FILE
    );
    Ok(())
}

fn local(action: &str, env: &str, file: &str) -> Result<(Value, bool)> {
    let (config, backend) = active()?;
    let plan = plan(&config, backend, env)?;
    let vault = config["vault"].as_str().context(FILE)?;
    let project = config["project"].as_str().context(FILE)?;
    let selecting = action != "inspect";
    ensure!(allowed_name(file) && template(file) == selecting, FILE);
    let source = if selecting {
        file.strip_suffix(".example")
            .or_else(|| file.strip_suffix(".template"))
            .context(FILE)?
    } else {
        file
    };
    ensure!(
        !template(source) && push::scope(source, env)? != push::Scope::Other,
        FILE
    );
    let input = load(file)?;
    ensure!(input.mode & 0o022 == 0, FILE);
    let mut lines = Vec::new();
    let mut matched = 0;
    let (rows, keys) = parse_with(&input.bytes, |line, key, value| {
        if selecting {
            return;
        }
        let state = match plan.assignments.get(key) {
            None => "unconfigured",
            Some(_) if value.is_empty() => "empty",
            Some(item)
                if backend == Backend::Op
                    && value == format!("op://{vault}/{item}/{project}-{env}/{key}") =>
            {
                matched += 1;
                "reference"
            }
            Some(_) if value.starts_with("op://") => "wrongReference",
            Some(_) => "literal",
        };
        lines.push(json!({"line":line,"state":state}));
    })
    .ok()
    .context(FILE)?;
    ensure!(!rows.is_empty() && rows.len() == keys.len(), FILE);
    if !selecting {
        let missing: Vec<_> = plan
            .assignments
            .keys()
            .enumerate()
            .filter_map(|(i, k)| (!keys.contains_key(k)).then_some(i + 1))
            .collect();
        current(file, &input.bytes, &config)?;
        return Ok((
            json!({"backend":backend.name(),"lines":lines,"matchedReferences":matched,
            "absentPositions":missing,"vaultAccessed":false,"valuesVerified":false,"changed":false}),
            matched == rows.len() && missing.is_empty(),
        ));
    }
    ensure!(rows.iter().all(|r| r.kind == Kind::Empty), FILE);
    let fields = plan
        .assignments
        .iter()
        .filter(|(k, _)| keys.contains_key(*k))
        .map(|(&k, v)| (k, v.clone()))
        .collect::<BTreeMap<_, _>>();
    ensure!(fields.len() == rows.len(), FILE);
    let data = render(vault, project, env, backend, &fields)?;
    let dest = backend.path(&format!("{env}.selected"));
    let create = action == "select";
    if create {
        current(file, &input.bytes, &config)?;
        publish_private(&dest, &data)?;
    } else {
        let existing = load(&dest)?;
        ensure!(existing.mode == 0o600 && existing.bytes == data, FILE);
        current(file, &input.bytes, &config)?;
    }
    Ok((
        json!({"backend":backend.name(),"selected":fields.len(),"omitted":plan.assignments.len()-fields.len(),
        "items":fields.values().collect::<BTreeSet<_>>().len(),
        "created":create,"checked":!create,"vaultAccessed":false}),
        true,
    ))
}

pub(super) fn file(action: &str, env: &str, file: &str) -> Result<()> {
    let (report, ok) = local(action, env, file).map_err(|_| anyhow::anyhow!(FILE))?;
    println!("{report}");
    ensure!(
        ok,
        "Some local fields are missing, not configured or not matching 1Password references."
    );
    Ok(())
}
