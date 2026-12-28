//! Read-only target checks based on ShipKey 5f0f7d6 commands/sync and status.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Never read a value from a vault, spawn a CLI or treat a name match as sync.
use super::*;

pub(super) mod ledger;
pub(super) use ledger::run as ledger_status;
mod status;
pub(in crate::scan::project) mod worker_identity;
pub(super) use status::run as project_status;
pub(super) mod rotation;
const LIMIT_TARGETS: usize = 128;
pub(super) use rotation::run as rotation;

const MAPPING: &str = "Check the selected target in shipkey.json. Use an exact destination, distinct names and configured fields from this environment.";
const INPUT: &str = "Expected a bounded JSON name list from gh secret list --json name or wrangler secret list --format json. Do not supply values.";

#[derive(Clone, Copy, PartialEq)]
pub(in crate::scan::project) enum Target {
    GitHub,
    Worker,
}

impl Target {
    pub(in crate::scan::project) fn select(kind: &str, dest: &str) -> Result<Self> {
        match kind {
            "github" => {
                let (owner, repo) = dest.split_once('/').context(MAPPING)?;
                ensure!(
                    (1..=39).contains(&owner.len())
                        && owner
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        && !owner.starts_with('-')
                        && !owner.ends_with('-')
                        && !owner.contains("--")
                        && draft::valid_name(repo)
                        && repo.len() <= 100,
                    MAPPING
                );
                Ok(Self::GitHub)
            }
            "cloudflare" => {
                ensure!(
                    (1..=63).contains(&dest.len())
                        && !dest.starts_with('-')
                        && !dest.ends_with('-')
                        && dest.bytes().all(|b| b.is_ascii_lowercase()
                            || b.is_ascii_digit()
                            || b == b'-'
                            || b == b'_'),
                    MAPPING
                );
                Ok(Self::Worker)
            }
            _ => bail!(MAPPING),
        }
    }
    pub(in crate::scan::project) fn normalize(self, name: &str) -> Result<String> {
        ensure!(field_name(name), MAPPING);
        if self == Self::GitHub {
            let key = name.to_ascii_uppercase();
            ensure!(!key.starts_with("GITHUB_"), MAPPING);
            Ok(key)
        } else {
            Ok(name.to_owned())
        }
    }

    fn inventory(self) -> Result<BTreeSet<String>> {
        let stdin = std::io::stdin();
        ensure!(!stdin.is_terminal(), INPUT);
        let mut buf = Zeroizing::new(Vec::new());
        stdin
            .lock()
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut buf)?;
        ensure!(buf.len() <= LIMIT, INPUT);
        let json = draft::unique_json(&buf)?;
        self.parse_inventory(&json)
    }

    fn parse_inventory(self, json: &Value) -> Result<BTreeSet<String>> {
        let rows = json.as_array().context(INPUT)?;
        ensure!(rows.len() <= MAX_ROWS, INPUT);
        let mut seen = BTreeSet::new();
        for entry in rows {
            let obj = entry.as_object().context(INPUT)?;
            let name = obj.get("name").and_then(Value::as_str).context(INPUT)?;
            // Never accept an item that could contain a secret value or an
            // unrelated binding type. Reject duplicates instead of guessing.
            match self {
                Self::GitHub => ensure!(obj.len() == 1, INPUT),
                Self::Worker => ensure!(
                    obj.len() == 2
                        && obj.get("type").and_then(Value::as_str) == Some("secret_text"),
                    INPUT
                ),
            }
            ensure!(seen.insert(self.normalize(name)?), INPUT);
        }
        Ok(seen)
    }
}

// ShipKey's target arrays identify field names, not the vault environment.
// Keep optional DevKey restrictions separate so arrays and aliases round-trip.
pub(in crate::scan::project) const WORKER_ENVS: &str = "devkeyWorkerEnvironments";

pub(in crate::scan::project) const GITHUB_SOURCES: &str = "devkeyGitHubSources";

impl Target {
    fn scope_key(self) -> &'static str {
        match self {
            Self::GitHub => GITHUB_SOURCES,
            Self::Worker => WORKER_ENVS,
        }
    }
}

pub(in crate::scan::project) fn valid_source(env: &str) -> bool {
    valid_env(env)
        && !matches!(
            env,
            "development" | "production" | "local" | "template" | "example"
        )
}

pub(in crate::scan::project) fn validate_sources(config: &Value) -> Result<()> {
    worker_identity::validate(config)?;
    for (kind, key) in [("github", GITHUB_SOURCES), ("cloudflare", WORKER_ENVS)] {
        let Some(scopes) = config.get(key) else {
            continue;
        };
        let scopes = scopes.as_object().context(MAPPING)?;
        let targets = config["targets"][kind].as_object().context(MAPPING)?;
        ensure!(
            (1..=LIMIT_TARGETS).contains(&scopes.len()) && targets.len() <= LIMIT_TARGETS,
            MAPPING
        );
        for (dest, scope) in scopes {
            let target = Target::select(kind, dest)?;
            ensure!(
                targets.contains_key(dest) && scope.as_str().is_some_and(valid_source),
                MAPPING
            );
            if target == Target::GitHub {
                ensure!(
                    !dest.to_ascii_lowercase().ends_with(".git")
                        && !targets
                            .keys()
                            .any(|k| k != dest && k.eq_ignore_ascii_case(dest)),
                    MAPPING
                );
            }
        }
    }
    Ok(())
}

fn applies(config: &Value, target: Target, dest: &str, env: &str) -> bool {
    config[target.scope_key()]
        .get(dest)
        .is_none_or(|scope| scope == env)
}

struct Selection {
    // ShipKey stores the configured spelling even when a provider
    // normalizes the name in its own inventory.
    original_names: Vec<String>,
    names: Vec<String>,
    sources: Vec<String>,
    aliases: usize,
    direct: usize,
    fields: usize,
}

fn select(
    config: &Value,
    backend: Backend,
    env: &str,
    plan: &Plan<'_>,
    kind: &str,
    dest: &str,
    target: Target,
) -> Result<Selection> {
    ensure!(applies(config, target, dest, env), MAPPING);
    let targets = config["targets"][kind].as_object().context(MAPPING)?;
    if target == Target::GitHub {
        ensure!(
            targets
                .keys()
                .filter(|k| k.eq_ignore_ascii_case(dest))
                .count()
                == 1,
            MAPPING
        );
    }
    let mapping = targets.get(dest).context(MAPPING)?;
    let mut pairs = Vec::new();
    match mapping {
        Value::Array(items) => {
            for value in items {
                let name = value.as_str().context(MAPPING)?;
                pairs.push((name, name));
            }
        }
        Value::Object(items) => {
            for (name, value) in items {
                pairs.push((name.as_str(), value.as_str().context(MAPPING)?));
            }
            // Positions in a JSON object must not depend on parser features.
            pairs.sort_unstable_by_key(|(name, _)| *name);
        }
        _ => bail!(MAPPING),
    }
    ensure!((1..=MAX_ROWS).contains(&pairs.len()), MAPPING);
    let vault = config["vault"].as_str().context(MAPPING)?;
    let project = config["project"].as_str().context(MAPPING)?;
    let mut seen = BTreeSet::new();
    let mut used = BTreeSet::new();
    let mut names = Vec::new();
    let mut original_names = Vec::new();
    let mut sources = Vec::new();
    let mut aliases = 0;
    let mut direct = 0;
    for (name, source) in pairs {
        let canonical = target.normalize(name)?;
        ensure!(seen.insert(canonical.clone()), MAPPING);
        let field = if source.starts_with("op://") {
            ensure!(backend == Backend::Op && mapping.is_object(), MAPPING);
            let field = source.rsplit('/').next().context(MAPPING)?;
            let item = plan.assignments.get(field).context(MAPPING)?;
            ensure!(
                source == format!("op://{vault}/{item}/{project}-{env}/{field}"),
                MAPPING
            );
            direct += 1;
            field
        } else {
            // A misspelled source must not silently select a same-named key.
            ensure!(plan.assignments.contains_key(source), MAPPING);
            source
        };
        aliases += usize::from(name != field);
        used.insert(field);
        sources.push(field.to_owned());
        names.push(canonical);
        original_names.push(name.to_owned());
    }
    Ok(Selection {
        original_names,
        names,
        sources,
        aliases,
        direct,
        fields: used.len(),
    })
}

// A named sync cannot choose a source independently of the reviewed alias.
#[cfg(any(test, target_os = "macos"))]
pub(super) fn sync_mapping(
    kind: &str,
    config: &Value,
    env: &str,
    dest: &str,
    name: &str,
    field: &str,
) -> Result<()> {
    let target = Target::select(kind, dest)?;
    ensure!(
        name == target.normalize(name)?
            && (target != Target::GitHub || !dest.to_ascii_lowercase().ends_with(".git")),
        MAPPING
    );
    ensure!(Backend::read(config)? == Backend::Op, MAPPING);
    let plan = plan(config, Backend::Op, env)?;
    let selected = select(config, Backend::Op, env, &plan, kind, dest, target)?;
    let index = selected
        .names
        .iter()
        .position(|n| n == name)
        .context(MAPPING)?;
    ensure!(selected.sources[index] == field, MAPPING);
    Ok(())
}

struct Configured<'a> {
    kind: &'static str,
    target: Target,
    dest: &'a str,
    index: usize,
    selection: Selection,
}

fn configured<'a>(
    config: &'a Value,
    backend: Backend,
    env: &str,
    plan: &Plan<'_>,
) -> Result<Vec<Configured<'a>>> {
    let mut result = Vec::new();
    if let Some(groups) = config.get("targets") {
        ensure!(
            groups.as_object().is_some_and(|m| m
                .keys()
                .all(|k| matches!(k.as_str(), "github" | "cloudflare"))),
            MAPPING
        );
        let mut total = 0;
        for kind in ["github", "cloudflare"] {
            let Some(group) = groups.get(kind) else {
                continue;
            };
            let mut destinations = group
                .as_object()
                .context(MAPPING)?
                .keys()
                .collect::<Vec<_>>();
            total += destinations.len();
            ensure!(total <= LIMIT_TARGETS, MAPPING);
            destinations.sort_unstable();
            for (i, dest) in destinations.into_iter().enumerate() {
                let target = Target::select(kind, dest)?;
                // Keep positions relative to the full sorted configuration.
                if !applies(config, target, dest, env) {
                    continue;
                }
                let selection = select(config, backend, env, plan, kind, dest, target)?;
                result.push(Configured {
                    kind,
                    target,
                    dest,
                    index: i + 1,
                    selection,
                });
            }
        }
    }
    Ok(result)
}

pub(super) fn run(
    audit: bool,
    env: &str,
    kind: &str,
    dest: &str,
    pin: Option<(&str, &str)>,
) -> Result<()> {
    let target = Target::select(kind, dest)?;
    let (config, backend) = active().map_err(|_| anyhow::anyhow!(MAPPING))?;
    let plan = plan(&config, backend, env).map_err(|_| anyhow::anyhow!(MAPPING))?;
    let selected = select(&config, backend, env, &plan, kind, dest, target)
        .map_err(|_| anyhow::anyhow!(MAPPING))?;
    let mut result = json!({"backend":backend.name(),"target":kind,"requiredNames":selected.names.len(),
        "sourceFields":selected.fields,"renamed":selected.aliases,"directReferences":selected.direct,
        "checkedNames":audit,"sourceIdentityVerified":false,"valuesVerified":false,"changed":false});
    if let Some(scopes) = config.get(target.scope_key()) {
        result["environmentBound"] = json!(scopes.get(dest).is_some());
    }
    if target == Target::Worker && config.get(worker_identity::KEY).is_some() {
        result["workerIdentityBound"] = json!(config[worker_identity::KEY].get(dest).is_some());
    }
    if let Some((account, tag)) = pin {
        ensure!(
            target == Target::Worker && worker_identity::matches(&config, dest, account, tag)?,
            MAPPING
        );
        result["workerPinMatched"] = json!(true);
    }
    if !audit {
        println!("{result}");
        return Ok(());
    }
    let inventory = target.inventory().map_err(|_| anyhow::anyhow!(INPUT))?;
    ensure!(
        active().map_err(|_| anyhow::anyhow!(MAPPING))?.0 == config,
        "Project configuration changed while reading input."
    );
    let missing: Vec<_> = selected
        .names
        .iter()
        .enumerate()
        .filter_map(|(i, n)| (!inventory.contains(n)).then_some(i + 1))
        .collect();
    let matched = selected.names.len() - missing.len();
    result["matchedNames"] = json!(matched);
    result["additionalNames"] = json!(inventory.len() - matched);
    result["missingPositions"] = json!(missing);
    println!("{result}");
    ensure!(
        missing.is_empty(),
        "Required names absent from the supplied list. Check destination and list completeness."
    );
    Ok(())
}
