//! Opt-in draft targets based on ShipKey 5d4e805 buildTargets and mergeConfigs.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! No remote lookups, writes to the active config or changes to alias maps.
use super::{vault::destination::Target, *};
use serde_json::json;
use std::io::IsTerminal;
mod workers;

const USAGE: &str = "Expected [--github OWNER/REPO | --github-origin] [--worker NAME] [--worker-env ENV NAME].... Check the repository and a single matching root Wrangler configuration.";

// Accept a single credential-free URL from a trusted operator. Do not run
// git or load config, includes, helpers or URL rewrites from a scanned tree.
fn origin() -> Result<String> {
    let stdin = std::io::stdin();
    ensure!(!stdin.is_terminal(), USAGE);
    let mut raw = Zeroizing::new(Vec::new());
    stdin.lock().take(513).read_to_end(&mut raw)?;
    ensure!(raw.len() <= 512, USAGE);
    let url = std::str::from_utf8(&raw).ok().context(USAGE)?;
    let url = url
        .strip_suffix("\r\n")
        .or_else(|| url.strip_suffix('\n'))
        .unwrap_or(url);
    let path = [
        "https://github.com/",
        "git@github.com:",
        "ssh://git@github.com/",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))
    .context(USAGE)?;
    let path = path.strip_suffix('/').unwrap_or(path);
    Ok(path.strip_suffix(".git").unwrap_or(path).to_owned())
}

#[derive(Default)]
pub(super) struct Targets {
    pub(super) github: Option<String>,
    pub(super) workers: workers::Workers,
    pub(super) secrets: BTreeSet<String>,
}

impl Targets {
    pub(super) fn parse(args: &[String]) -> Result<Self> {
        let mut targets = Self::default();
        let rest = match args {
            [flag, repo, rest @ ..] if flag == "--github" => {
                targets.github = Some(repo.clone());
                rest
            }
            [flag, rest @ ..] if flag == "--github-origin" => {
                targets.github = Some(origin().map_err(|_| anyhow::anyhow!(USAGE))?);
                rest
            }
            _ => args,
        };
        if let Some(repo) = &targets.github {
            Target::select("github", repo)?;
            ensure!(!repo.to_ascii_lowercase().ends_with(".git"), USAGE);
        }
        targets.workers.parse(rest)?;
        Ok(targets)
    }

    pub(super) fn merge(&self, config: &mut Value, report: &mut Value) -> Result<()> {
        if self.github.is_none() && self.workers.is_empty() {
            return Ok(());
        }
        // A draft with conflicting placements cannot be used by vault target.
        // Compare across all sources, including manually assigned fields.
        let mut seen = BTreeSet::new();
        for provider in config["providers"].as_object().context(INVALID)?.values() {
            for field in provider["fields"].as_array().context(INVALID)? {
                let field = field.as_str().context(INVALID)?;
                ensure!(
                    seen.len() < MAX_ROWS && seen.insert(field.to_ascii_uppercase()),
                    INVALID
                );
            }
        }
        if let Some(repo) = &self.github {
            report["targetReview"]["github"] = merge_one(config, "github", repo, &self.secrets)?;
        }
        self.workers.merge(config, report)
    }
}

fn merge_one(
    config: &mut Value,
    kind: &str,
    dest: &str,
    fields: &BTreeSet<String>,
) -> Result<Value> {
    ensure!((1..=MAX_ROWS).contains(&fields.len()), INVALID);
    let target = Target::select(kind, dest)?;
    let targets = &mut config["targets"][kind];
    if target == Target::GitHub
        && let Some(map) = targets.as_object()
    {
        ensure!(
            !map.keys()
                .any(|k| k != dest && k.eq_ignore_ascii_case(dest)),
            INVALID
        );
    }
    let mapping = &mut targets[dest];
    if mapping.is_null() {
        *mapping = json!([]);
    }
    let mut existing = BTreeMap::new();
    let mut remember = |name: &str| -> Result<()> {
        ensure!(
            existing
                .insert(target.normalize(name)?, name.to_owned())
                .is_none(),
            INVALID
        );
        Ok(())
    };
    match &*mapping {
        Value::Object(aliases) => {
            for name in aliases.keys() {
                remember(name)?;
            }
        }
        Value::Array(names) => {
            for name in names {
                remember(name.as_str().context(INVALID)?)?;
            }
        }
        _ => bail!(INVALID),
    }
    let mut added = 0;
    let mut unmapped = 0;
    for field in fields {
        let normalized = target.normalize(field)?;
        if let Some(previous) = existing.get(&normalized) {
            ensure!(mapping.is_object() || previous == field, INVALID);
        } else if let Some(names) = mapping.as_array_mut() {
            names.push(json!(field));
            added += 1;
        } else {
            // A handwritten object owns the complete mapping. Preserve it
            // even when a newly detected name would be safe to append.
            unmapped += 1;
        }
    }
    ensure!(existing.len() + added <= MAX_ROWS, INVALID);
    Ok(json!({
        "detected": fields.len(),
        "added": added,
        "unmapped": unmapped,
        "aliasMapPreserved": mapping.is_object()
    }))
}
