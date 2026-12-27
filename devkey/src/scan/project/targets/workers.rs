//! Bind an explicitly selected Wrangler environment to one input file and
//! one reviewed Worker. Never merge fields across environments.
use super::*;

const LIMIT_WORKERS: usize = 8;

struct Worker {
    name: String,
    environment: Option<String>,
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

    fn check(&mut self, section: &Value) -> Result<()> {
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
    matched: bool,
}

impl Workers {
    pub(in crate::scan::project) fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub(super) fn parse(&mut self, mut args: &[String]) -> Result<()> {
        while !args.is_empty() {
            let (environment, name, tail) = match args {
                [flag, name, tail @ ..] if flag == "--worker" => (None, name, tail),
                [flag, env, name, tail @ ..] if flag == "--worker-env" => {
                    ensure!(
                        vault::valid_env(env)
                            && !matches!(env.as_str(), "local" | "template" | "example"),
                        USAGE
                    );
                    (Some(env.clone()), name, tail)
                }
                _ => bail!(USAGE),
            };
            Target::select("cloudflare", name)?;
            let worker = Worker {
                name: name.clone(),
                environment,
                fields: BTreeSet::new(),
                plain: BTreeSet::new(),
                required: None,
            };
            ensure!(
                self.selected.len() < LIMIT_WORKERS
                    && self.selected.iter().all(|other| other.name != worker.name
                        && other.vault_env() != worker.vault_env()),
                USAGE
            );
            self.selected.push(worker);
            args = tail;
        }
        Ok(())
    }

    pub(in crate::scan::project) fn record(&mut self, name: &str, keys: &Keys<'_>) {
        for worker in &mut self.selected {
            let matches = match &worker.environment {
                None => name == ".dev.vars",
                Some(env) => name.strip_prefix(".dev.vars.") == Some(env.as_str()),
            };
            if matches {
                worker.fields.extend(keys.keys().map(|k| k.to_string()));
            }
        }
    }

    pub(in crate::scan::project) fn check(&mut self, config: &Value) -> Result<()> {
        ensure!(
            !self.matched && config.get("pages_build_output_dir").is_none(),
            INVALID
        );
        let root = config["name"].as_str().context(INVALID)?;
        if self.selected.iter().any(|w| w.environment.is_some()) {
            Target::select("cloudflare", root)?;
            ensure!(config.get("legacy_env").is_none(), INVALID);
            // Include unselected siblings in the ambiguity check. An
            // explicit name can collide with a derived name or the root.
            let mut names = BTreeSet::from([root.to_owned()]);
            for (env, section) in config["env"].as_object().context(INVALID)? {
                let name = resolve(root, env, section)?;
                ensure!(names.insert(name), INVALID);
            }
        }
        for worker in &mut self.selected {
            if let Some(env) = &worker.environment {
                let section = config["env"].get(env).context(INVALID)?;
                ensure!(resolve(root, env, section)? == worker.name, INVALID);
                worker.check(section)?;
            } else {
                ensure!(worker.name == root, INVALID);
                worker.check(config)?;
            }
        }
        self.matched = true;
        Ok(())
    }

    pub(super) fn merge(&self, config: &mut Value, report: &mut Value) -> Result<()> {
        let mut named = Vec::new();
        for worker in &self.selected {
            ensure!(
                self.matched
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
                let covered = match older {
                    Value::Array(names) => names
                        .iter()
                        .all(|key| key.as_str().is_some_and(|k| worker.fields.contains(k))),
                    Value::Object(aliases) => aliases.keys().all(|k| worker.fields.contains(k)),
                    _ => false,
                };
                ensure!(covered, INVALID);
            }
            let review = merge_one(config, "cloudflare", name, &worker.fields)?;
            if let Some(env) = worker.vault_env() {
                config[pin][name] = json!(env);
                named.push(review);
            } else {
                report["targetReview"]["cloudflare"] = review;
            }
        }
        if !named.is_empty() {
            report["targetReview"]["workerEnvironments"] = Value::Array(named);
            vault::destination::validate_worker_envs(config)?;
        }
        Ok(())
    }
}

// Wrangler 4 uses the explicit override, otherwise <root>-<environment>.
fn resolve(root: &str, env: &str, section: &Value) -> Result<String> {
    ensure!(section.is_object(), INVALID);
    match section.get("name") {
        Some(name) => Ok(name.as_str().context(INVALID)?.to_owned()),
        None => Ok(format!("{root}-{env}")),
    }
}
