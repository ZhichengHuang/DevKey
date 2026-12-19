//! Local source selection based on ShipKey 5f0f7d6 collectPushEntries and
//! envOfFile (MIT, Copyright (c) 2026 chekusu, Inc.). Never upload a value.
use super::*;

const INPUT: &str = "Check the project, environment, unique local file names, private permissions, syntax and field assignments. No vault was contacted.";
const OUTPUT: &str =
    "Check the staged file, its permissions and mapping. Existing files are never overwritten.";

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Scope {
    Shared,
    Specific,
    Other,
}

// Classify before opening. Do not even stat another environment's file.
pub(super) fn scope(file: &str, env: &str) -> Result<Scope> {
    ensure!(allowed_name(file), INPUT);
    let suffix = file
        .strip_prefix(".env")
        .or_else(|| file.strip_prefix(".dev.vars"))
        .context(INPUT)?;
    if matches!(suffix, "" | ".local") {
        return Ok(Scope::Shared);
    }
    let tag = suffix.strip_prefix('.').context(INPUT)?;
    let tag = tag.strip_suffix(".local").unwrap_or(tag);
    let canonical = match tag {
        "production" => "prod",
        "development" => "dev",
        other => other,
    };
    ensure!(
        !tag.is_empty() && tag != "local" && !tag.contains('.'),
        INPUT
    );
    Ok(if canonical == env || tag == env {
        Scope::Specific
    } else {
        Scope::Other
    })
}

// Both vault writers reject case collisions anywhere in the source
// and borrow only explicit, environment-specific literal values.
#[cfg(any(test, target_os = "macos"))]
pub(super) fn batch_entries(source: &Input) -> Result<BTreeMap<&str, (usize, &str)>> {
    ensure!(matches!(source.mode, 0o400 | 0o600), INPUT);
    let mut entries = BTreeMap::new();
    let mut unique = BTreeSet::new();
    let (rows, _) = parse_with(&source.bytes, |line, name, value| {
        unique.insert(name.to_ascii_lowercase());
        entries.insert(name, (line, value));
    })
    .map_err(|_| anyhow::anyhow!(INPUT))?;
    ensure!(rows.len() == unique.len(), INPUT);
    Ok(entries)
}

#[cfg(any(test, target_os = "macos"))]
pub(super) fn check_literal(value: &str) -> Result<()> {
    ensure!(
        (1..=512).contains(&value.len())
            && !value
                .get(..5)
                .is_some_and(|p| p.eq_ignore_ascii_case("op://"))
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./:+~=-".contains(&b)),
        INPUT
    );
    Ok(())
}

struct Source<'a> {
    file: &'a str,
    index: usize,
    scope: Scope,
    input: Input,
}

#[derive(Clone, Copy, Serialize)]
struct Location {
    file: usize,
    line: usize,
}

// The borrowed value is used only for local equality checks, never serialized.
struct Candidate<'a> {
    at: Location,
    specific: bool,
    value: &'a str,
}

fn review(action: &str, env: &str, files: &[String]) -> Result<(Value, bool)> {
    ensure!(
        (1..=16).contains(&files.len())
            && files
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect::<BTreeSet<_>>()
                .len()
                == files.len()
            && !matches!(
                env,
                "development" | "production" | "local" | "example" | "template"
            ),
        INPUT
    );
    let (config, backend) = active()?;
    let plan = plan(&config, backend, env)?;
    let project = config["project"].as_str().context(INPUT)?;
    let vault = config["vault"].as_str().context(INPUT)?;
    let mut sources = Vec::new();
    let mut templates = Vec::new();
    let mut other = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let index = i + 1;
        ensure!(allowed_name(file), INPUT);
        if template(file) {
            templates.push(index);
            continue;
        }
        let scope = scope(file, env)?;
        if scope == Scope::Other {
            other.push(index);
            continue;
        }
        let input = load(file)?;
        ensure!(matches!(input.mode, 0o400 | 0o600), INPUT);
        sources.push(Source {
            file,
            index,
            scope,
            input,
        });
    }
    let mut candidates: BTreeMap<&str, Vec<Candidate<'_>>> = BTreeMap::new();
    let mut invalid = Vec::new();
    let mut unknown = Vec::new();
    let mut empty = Vec::new();
    let mut count = 0;
    for source in &sources {
        let (rows, keys) = parse_with(&source.input.bytes, |line, key, value| {
            let at = Location {
                file: source.index,
                line,
            };
            if value.is_empty() {
                empty.push(at);
                return;
            }
            let Some(item) = plan.assignments.get(key) else {
                unknown.push(at);
                return;
            };
            if value.starts_with("op://")
                && (backend != Backend::Op
                    || value != format!("op://{vault}/{item}/{project}-{env}/{key}"))
            {
                invalid.push(at);
                return;
            }
            candidates.entry(key).or_default().push(Candidate {
                at,
                specific: source.scope == Scope::Specific,
                value,
            });
        })
        .ok()
        .context(INPUT)?;
        count += rows.len();
        ensure!(count <= MAX_ROWS && rows.len() == keys.len(), INPUT);
    }
    let mut selected = BTreeMap::new();
    let mut literals = Vec::new();
    let mut references = Vec::new();
    let mut conflicts = Vec::new();
    let mut shadowed = Vec::new();
    let mut duplicates = Vec::new();
    for (key, rows) in candidates {
        let specific = rows.iter().any(|v| v.specific);
        let mut top = Vec::new();
        for row in rows {
            if row.specific == specific {
                top.push(row)
            } else {
                shadowed.push(row.at)
            }
        }
        // A difference at the winning rank (including reference vs literal)
        // is not safe to resolve by directory traversal or argument order.
        let last = top.last().context(INPUT)?;
        if top.iter().any(|v| v.value != last.value) {
            conflicts.push(top.iter().map(|v| v.at).collect::<Vec<_>>());
            continue;
        }
        duplicates.extend(top[..top.len() - 1].iter().map(|v| v.at));
        if last.value.starts_with("op://") {
            references.push(last.at)
        } else {
            literals.push(last.at)
        }
        selected.insert(key, plan.assignments.get(key).context(INPUT)?.clone());
    }
    let ready =
        !selected.is_empty() && invalid.is_empty() && unknown.is_empty() && conflicts.is_empty();
    let mut created = false;
    let mut checked = false;
    let current = || -> Result<()> {
        for source in &sources {
            let fresh = load(source.file)?;
            ensure!(
                fresh.mode == source.input.mode && fresh.bytes == source.input.bytes,
                INPUT
            );
        }
        ensure!(active()?.0 == config, INPUT);
        Ok(())
    };
    if ready && action != "push-plan" {
        let path = backend.path(&format!("{env}.push"));
        let data = render(vault, project, env, backend, &selected)?;
        if action == "push-stage" {
            current()?;
            publish_private(&path, &data).map_err(|_| anyhow::anyhow!(OUTPUT))?;
            created = true;
        } else {
            let existing = load(&path).map_err(|_| anyhow::anyhow!(OUTPUT))?;
            ensure!(existing.mode == 0o600 && existing.bytes == data, OUTPUT);
            current()?;
            checked = true;
        }
    } else {
        current()?;
    }
    Ok((
        json!({"backend":backend.name(),"ready":ready,"selected":selected.len(),
        "omitted":plan.assignments.len()-selected.len(),"literalSources":literals,
        "referenceSources":references,"shadowed":shadowed,"sameValues":duplicates,
        "conflicts":conflicts,"invalidReferences":invalid,"unconfigured":unknown,
        "empty":empty,"otherEnvironmentFiles":other,"templateFiles":templates,
        "created":created,"checked":checked,"vaultAccessed":false,"valuesVerified":false,
        "sourceFilesWritten":false}),
        ready,
    ))
}

pub(super) fn run(action: &str, env: &str, files: &[String]) -> Result<()> {
    let (report, ok) = review(action, env, files).map_err(|err| {
        if err.downcast_ref::<&str>() == Some(&OUTPUT) {
            anyhow::anyhow!(OUTPUT)
        } else {
            anyhow::anyhow!(INPUT)
        }
    })?;
    println!("{report}");
    ensure!(
        ok,
        "No staging. Check source conflicts, invalid references, unknown fields or empty selection."
    );
    Ok(())
}
