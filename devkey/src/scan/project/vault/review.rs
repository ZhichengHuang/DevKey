//! Read-only checks against ShipKey 5f0f7d6 SecretRef and local dotenv.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Selection is explicit and creates a separate, private file of references.
use super::*;

const LIST: &str = "Expected a single-scope ShipKey SecretRef JSON array with names only. Check the selected project, vault, environment and item names.";
const FILE: &str = "Check the active configuration and a local file for the requested environment. Selection requires a template with at least one field and no values and private output. Existing files are never replaced.";

// The CLI groups by provider *and* project/environment. Preserve the
// complete tuple until the caller explicitly selects the permitted scopes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Entry<'a> {
    project: &'a str,
    env: &'a str,
    item: &'a str,
    field: &'a str,
}

fn grouped<'a>(buf: &'a [u8], empty_scope: &str) -> Result<Vec<Entry<'a>>> {
    let text = std::str::from_utf8(buf).ok().context(LIST)?;
    if text == format!("No keys found for {empty_scope}.\n") {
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
    let mut output = Vec::new();
    let mut items = BTreeSet::new();
    let mut title = None;
    let mut need_field = false;
    for line in lines {
        if let Some(name) = line.strip_prefix("    · ") {
            ensure!(output.len() < count, LIST);
            let (item, project, env) = title.context(LIST)?;
            output.push(Entry {
                item,
                project,
                env,
                field: name,
            });
            need_field = false;
        } else {
            let (item, scope) = line
                .strip_prefix("  ")
                .and_then(|v| v.strip_suffix(')'))
                .and_then(|v| v.rsplit_once(" ("))
                .context(LIST)?;
            // The text format does not escape separators. "a.b.dev" might
            // also mean project "a", environment "b.dev". Require JSON.
            let (project, env) = scope.split_once('.').context(LIST)?;
            ensure!(valid_env(env), LIST);
            let key = (item, project, env);
            ensure!(!need_field && items.insert(key), LIST);
            title = Some(key);
            need_field = true;
        }
    }
    ensure!(!need_field && output.len() == count, LIST);
    Ok(output)
}

fn read_input() -> Result<Zeroizing<Vec<u8>>> {
    let stdin = std::io::stdin();
    ensure!(!stdin.is_terminal(), LIST);
    let mut buf = Zeroizing::new(Vec::new());
    stdin
        .lock()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() <= LIMIT, LIST);
    Ok(buf)
}

fn json_entries<'a>(input: &'a Value, config: &Value) -> Result<Vec<Entry<'a>>> {
    let rows = input.as_array().context(LIST)?;
    ensure!(rows.len() <= MAX_ROWS, LIST);
    rows.iter()
        .map(|row| {
            ensure!(
                row.as_object().is_some_and(|m| m.len() == 5) && row["vault"] == config["vault"],
                LIST
            );
            Ok(Entry {
                project: row["project"].as_str().context(LIST)?,
                env: row["env"].as_str().context(LIST)?,
                item: row["provider"].as_str().context(LIST)?,
                field: row["field"].as_str().context(LIST)?,
            })
        })
        .collect()
}

fn scoped<'a>(
    entries: Vec<Entry<'a>>,
    config: &Value,
    env: &str,
) -> Result<Vec<(&'a str, &'a str)>> {
    entries
        .into_iter()
        .map(|row| {
            ensure!(config["project"] == row.project && env == row.env, LIST);
            Ok((row.item, row.field))
        })
        .collect()
}

pub(super) fn json_pairs<'a>(
    input: &'a Value,
    config: &Value,
    env: &str,
) -> Result<Vec<(&'a str, &'a str)>> {
    scoped(json_entries(input, config)?, config, env)
}

pub(super) fn read_inventory(
    config: &Value,
    backend: Backend,
    env: &str,
    plan: &Plan<'_>,
    from_cli: bool,
) -> Result<Inventory> {
    let buf = read_input()?;
    let input;
    let pairs = if from_cli {
        let scope = format!("{}.{env}", config["project"].as_str().context(LIST)?);
        scoped(grouped(&buf, &scope)?, config, env)?
    } else {
        input = draft::unique_json(&buf)?;
        json_pairs(&input, config, env)?
    };
    compare(pairs, backend, plan, !from_cli)
}

fn compare_list(env: &str, from_cli: bool) -> Result<(Value, bool)> {
    let (config, backend) = active()?;
    let plan = plan(&config, backend, env)?;
    let inventory = read_inventory(&config, backend, env, &plan, from_cli)?;
    ensure!(active()?.0 == config, LIST);
    Ok((inventory.report, inventory.unmatched.is_empty()))
}

// Keep a batch separate from ordinary inventory and project-status. A
// different project or a missing environment never supplies a local field.
fn batch(args: &[String]) -> Result<(Value, bool)> {
    let (envs, from_cli) = match args {
        [envs @ .., flag] if flag == "--shipkey-list" => (envs, true),
        _ => (args, false),
    };
    ensure!((1..=16).contains(&envs.len()), LIST);
    let (config, backend) = active()?;
    let project = config["project"].as_str().context(LIST)?;
    let mut selected = BTreeMap::new();
    for env in envs {
        ensure!(
            valid_env(env) && selected.insert(env.as_str(), Vec::new()).is_none(),
            LIST
        );
    }
    // Assignments are project-wide. Valid environment names are ASCII
    // without escapes, so the longest one bounds both rendered formats.
    let longest = envs.iter().max_by_key(|env| env.len()).context(LIST)?;
    let expected = plan(&config, backend, longest)?;
    let buf = read_input()?;
    let input;
    let rows = if from_cli {
        grouped(&buf, "any project")?
    } else {
        input = draft::unique_json(&buf)?;
        json_entries(&input, &config)?
    };
    let mut seen = BTreeSet::new();
    let mut ignored = 0;
    for row in rows {
        // An unrelated entry must still be a well-formed, names-only row.
        ensure!(
            draft::valid_name(row.project)
                && (backend != Backend::Bw || !row.project.contains('.'))
                && valid_env(row.env)
                && field_name(row.field)
                && item_title(row.item, backend)? == row.item
                && seen.insert(row),
            LIST
        );
        if row.project == project
            && let Some(bucket) = selected.get_mut(row.env)
        {
            bucket.push((row.item, row.field));
        } else {
            ignored += 1;
        }
    }
    let mut reports = Vec::new();
    let mut complete = 0;
    for (index, env) in envs.iter().enumerate() {
        let pairs = selected.remove(env.as_str()).context(LIST)?;
        let observed = pairs.len();
        let mut result = compare(pairs, backend, &expected, !from_cli)?;
        result.report["position"] = json!(index + 1);
        result.report["observedEntries"] = json!(observed);
        complete += usize::from(result.unmatched.is_empty());
        reports.push(result.report);
    }
    ensure!(active()?.0 == config, LIST);
    Ok((
        json!({"environments":reports,"completeEnvironments":complete,
        "ignoredEntries":ignored,"sourceVerified":false,"valuesVerified":false,
        "vaultNameCompared":!from_cli,"changed":false}),
        complete == envs.len(),
    ))
}

pub(super) fn inventory_all(args: &[String]) -> Result<()> {
    let (report, ok) = batch(args).map_err(|_| {
        anyhow::anyhow!(
            "Expected 1 to 16 distinct environments and a names-only SecretRef array or complete ShipKey list --all output with --shipkey-list. For dotted 1Password projects use JSON."
        )
    })?;
    println!("{report}");
    ensure!(
        ok,
        "Check missing, misplaced or ambiguous entries in each requested environment."
    );
    Ok(())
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
        anyhow::anyhow!("Expected only the complete ShipKey list output for the configured project and environment. Use JSON for dotted 1Password projects. Verify the vault and account independently.")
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

fn local_input(env: &str, file: &str, selecting: bool) -> Result<Input> {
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
    Ok(input)
}

// Only carry the canonical field selection across the inventory read.
// The pull renderer enforces the configuration and shell-specific allowlist.
pub(super) fn template_fields(env: &str, file: &str) -> Result<Vec<String>> {
    let input = local_input(env, file, true)?;
    let (rows, keys) = parse(&input.bytes).ok().context(FILE)?;
    ensure!(
        !rows.is_empty()
            && rows.len() == keys.len()
            && rows.iter().all(|row| row.kind == Kind::Empty),
        FILE
    );
    let mut fields: Vec<_> = keys.into_keys().map(str::to_owned).collect();
    fields.sort_unstable();
    Ok(fields)
}

fn local(action: &str, env: &str, file: &str) -> Result<(Value, bool)> {
    let (config, backend) = active()?;
    let plan = plan(&config, backend, env)?;
    let vault = config["vault"].as_str().context(FILE)?;
    let project = config["project"].as_str().context(FILE)?;
    let selecting = action != "inspect";
    let input = local_input(env, file, selecting)?;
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
