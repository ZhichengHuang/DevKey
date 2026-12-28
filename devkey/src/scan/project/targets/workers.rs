//! Bind an explicitly selected Wrangler environment to one input file and
//! one reviewed Worker. Never merge fields across environments.
use super::*;
use vault::destination::worker_identity;

const LIMIT_WORKERS: usize = 8;

struct Worker {
    // An exact traversal prefix only. Never open an operator-supplied path.
    prefix: String,
    name: String,
    environment: Option<String>,
    // Only the digest goes into the draft. Keep the supplied account locally
    // until we have checked the selected Wrangler section.
    identity: Option<(String, String)>,
    fields: BTreeSet<String>,
    plain: BTreeSet<String>,
    required: Option<BTreeSet<String>>,
}

impl Worker {
    fn vault_env(&self) -> Option<&str> {
        self.environment.as_deref().map(|env| match env {
            "production" => "prod",
            "development" => "dev",
            other => other,
        })
    }

    // A root target without a vault scope can draw from every environment.
    fn overlaps(&self, other: &Self) -> bool {
        self.prefix != other.prefix
            && (self.environment.is_none()
                || other.environment.is_none()
                || self.vault_env() == other.vault_env())
    }

    fn check(&mut self, config: &Value, section: &Value) -> Result<()> {
        if let Some((account, _)) = &self.identity
            && let Some(configured) = section
                .get("account_id")
                .or_else(|| config.get("account_id"))
        {
            ensure!(configured.as_str() == Some(account.as_str()), INVALID);
        }
        ensure!(
            section.is_object() && section.get("pages_build_output_dir").is_none(),
            INVALID
        );
        if let Some(vars) = section.get("vars") {
            self.plain
                .extend(vars.as_object().context(INVALID)?.keys().cloned());
        }
        if self.environment.is_some()
            && let Some(secrets) = section.get("secrets")
        {
            let list = secrets["required"].as_array().context(INVALID)?;
            let mut required = BTreeSet::new();
            for field in list {
                ensure!(
                    required.insert(field.as_str().context(INVALID)?.to_owned()),
                    INVALID
                );
            }
            self.required = Some(required);
        }
        Ok(())
    }
}

#[derive(Default)]
pub(in crate::scan::project) struct Workers {
    selected: Vec<Worker>,
    matched: BTreeSet<String>,
}

impl Workers {
    pub(in crate::scan::project) fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub(in crate::scan::project) fn includes(&self, prefix: &str) -> bool {
        self.selected.iter().any(|w| w.prefix == prefix)
    }

    pub(super) fn parse(&mut self, mut args: &[String]) -> Result<()> {
        while !args.is_empty() {
            let (prefix, environment, name, tail) = match args {
                [flag, name, tail @ ..] if flag == "--worker" => (String::new(), None, name, tail),
                [flag, env, name, tail @ ..] if flag == "--worker-env" => {
                    (String::new(), Some(env.clone()), name, tail)
                }
                [flag, dir, env, name, tail @ ..] if flag == "--worker-env-at" => {
                    ensure!(
                        dir.len() <= 512
                            && dir.split('/').count() <= 16
                            && dir.split('/').all(|part| draft::valid_name(part)
                                && !part.starts_with(['.', '-'])
                                && !SKIP.contains(&part)),
                        USAGE
                    );
                    (format!("{dir}/"), Some(env.clone()), name, tail)
                }
                _ => bail!(USAGE),
            };
            if let Some(env) = &environment {
                ensure!(
                    vault::valid_env(env)
                        && !matches!(env.as_str(), "local" | "template" | "example"),
                    USAGE
                );
            }
            Target::select("cloudflare", name)?;
            let (identity, tail) = match tail {
                [flag, account, tag, rest @ ..] if flag == "--worker-pin" => (
                    Some((
                        account.clone(),
                        worker_identity::digest(name, account, tag)?,
                    )),
                    rest,
                ),
                _ => (None, tail),
            };
            let worker = Worker {
                identity,
                prefix,
                name: name.clone(),
                environment,
                fields: BTreeSet::new(),
                plain: BTreeSet::new(),
                required: None,
            };
            ensure!(
                self.selected.len() < LIMIT_WORKERS
                    && self.selected.iter().all(|other| other.name != worker.name
                        && (other.prefix != worker.prefix
                            || other.vault_env() != worker.vault_env())),
                USAGE
            );
            self.selected.push(worker);
            args = tail;
        }
        Ok(())
    }

    pub(in crate::scan::project) fn record(&mut self, prefix: &str, name: &str, keys: &Keys<'_>) {
        for worker in self.selected.iter_mut().filter(|w| w.prefix == prefix) {
            let matches = match &worker.environment {
                None => name == ".dev.vars",
                Some(env) => name.strip_prefix(".dev.vars.") == Some(env.as_str()),
            };
            if matches {
                worker.fields.extend(keys.keys().map(|k| k.to_string()));
            }
        }
    }

    pub(in crate::scan::project) fn check(&mut self, prefix: &str, config: &Value) -> Result<()> {
        ensure!(
            self.matched.insert(prefix.to_owned())
                && config.get("pages_build_output_dir").is_none(),
            INVALID
        );
        let root = config["name"].as_str().context(INVALID)?;
        if self.selected.iter().any(|w| w.environment.is_some()) {
            Target::select("cloudflare", root)?;
            ensure!(config.get("legacy_env").is_none(), INVALID);
            // Include unselected siblings in the ambiguity check. An
            // explicit name can collide with a derived name or the root.
            let mut names = BTreeSet::from([root.to_owned()]);
            if let Some(environments) = config.get("env") {
                for (env, section) in environments.as_object().context(INVALID)? {
                    let name = resolve(root, env, section)?;
                    ensure!(names.insert(name), INVALID);
                }
            }
            // A selected deployment must not also be declared in another
            // selected directory, even in an unselected sibling environment.
            ensure!(
                self.selected
                    .iter()
                    .all(|w| w.prefix == prefix || !names.contains(&w.name)),
                INVALID
            );
        }
        for worker in self.selected.iter_mut().filter(|w| w.prefix == prefix) {
            if let Some(env) = &worker.environment {
                let section = config["env"].get(env).context(INVALID)?;
                ensure!(resolve(root, env, section)? == worker.name, INVALID);
                worker.check(config, section)?;
            } else {
                ensure!(worker.name == root, INVALID);
                worker.check(config, config)?;
            }
        }
        Ok(())
    }

    pub(super) fn merge(&self, config: &mut Value, report: &mut Value) -> Result<()> {
        let mut named = Vec::new();
        let mut sources: Vec<(&Worker, BTreeSet<String>)> = Vec::new();
        for worker in &self.selected {
            ensure!(
                self.matched.contains(&worker.prefix)
                    && worker.plain.is_disjoint(&worker.fields)
                    && worker
                        .required
                        .as_ref()
                        .is_none_or(|required| required == &worker.fields),
                INVALID
            );
            let name = worker.name.as_str();
            let pin = vault::destination::WORKER_ENVS;
            if let Some(previous) = config[pin].get(name) {
                ensure!(previous.as_str() == worker.vault_env(), INVALID);
            }
            // Never adopt extra destination names from a previous environment.
            // Reject instead of dropping a manual mapping or exposing a field.
            if worker.environment.is_some()
                && let Some(older) = config["targets"]["cloudflare"].get(name)
            {
                require_coverage(older, &worker.fields)?;
            }
            let mut review = merge_one(config, "cloudflare", name, &worker.fields)?;
            let pins = worker_identity::KEY;
            if let Some(old) = config[pins].get(name) {
                ensure!(
                    worker
                        .identity
                        .as_ref()
                        .is_some_and(|(_, digest)| old.as_str() == Some(digest.as_str())),
                    INVALID
                );
            }
            if let Some((_, digest)) = &worker.identity {
                config[pins][name] = json!(digest);
                review["workerIdentityBound"] = json!(true);
            }
            // A project has one vault namespace per environment. Do not infer
            // shared credentials just because two directories use the same
            // binding name. Handwritten aliases can select distinct sources.
            if self.matched.len() > 1 {
                let fields = mapped_sources(&config["targets"]["cloudflare"][name])?;
                for (other, used) in &sources {
                    if worker.overlaps(other) {
                        ensure!(fields.is_disjoint(used), INVALID);
                    }
                }
                sources.push((worker, fields));
            }
            if let Some(env) = worker.vault_env() {
                config[pin][name] = json!(env);
                named.push(review);
            } else {
                report["targetReview"]["cloudflare"] = review;
            }
        }
        if !named.is_empty() {
            report["targetReview"]["workerEnvironments"] = Value::Array(named);
        }
        Ok(())
    }
}

// Compare source field identities, not local binding names. Full op://
// references are independently validated by vault target before use.
fn mapped_sources(mapping: &Value) -> Result<BTreeSet<String>> {
    let Some(aliases) = mapping.as_object() else {
        return Ok(mapping_names(mapping)?
            .into_iter()
            .map(str::to_ascii_uppercase)
            .collect());
    };
    aliases
        .values()
        .map(|v| {
            let source = v.as_str().context(INVALID)?;
            let field = if source.starts_with("op://") {
                source.rsplit('/').next().context(INVALID)?
            } else {
                source
            };
            Ok(Target::Worker.normalize(field)?.to_ascii_uppercase())
        })
        .collect()
}

// Wrangler 4 uses the explicit override, otherwise <root>-<environment>.
fn resolve(root: &str, env: &str, section: &Value) -> Result<String> {
    ensure!(section.is_object(), INVALID);
    match section.get("name") {
        Some(name) => Ok(name.as_str().context(INVALID)?.to_owned()),
        None => Ok(format!("{root}-{env}")),
    }
}
