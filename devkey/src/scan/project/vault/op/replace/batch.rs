//! One source item, an explicit ordered selection, one foreground submission
//! per command. Never write tokens, values, or digests of secret values.
use super::*;
use crate::policy::digest;
use destination::rotation::Link;
use std::path::Path;

mod direct;
pub(super) use direct::Tracking;
mod history;
mod review;
#[cfg(test)]
mod tests;

pub(super) const STOP: &str = "Check vault sync-run status, private journal, original arguments and project. Do not resubmit a pending or uncertain operation.";
const UNCERTAIN: &str = "Sync run has an uncertain submission. Inspect destination history. Do not replay. No rollback attempted.";
const FILE: &str = ".devkey-sync.json";
const LIMIT_TARGETS: usize = 8;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Entry {
    kind: String,
    action: String,
    state: String,
    // v1 journals only captured the preflight. Omit absent receipts when
    // hashing so a historical v1 checksum remains verifiable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt: Option<String>,
    // Worker writes each create a deployment. Keep the original metadata
    // and all receipts intact, linking to the previous step on this script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_worker: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    run: String,
    binding: String,
    source: String,
    targets: Vec<Entry>,
    completed: usize,
    pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rotation: Option<Link>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    checksum: String,
    journal: Journal,
}

fn hash(value: &impl Serialize) -> Result<String> {
    Ok(digest(&serde_json::to_vec(value)?))
}

fn source(id: &Identity) -> Result<String> {
    hash(&(&id.user, id.version))
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn lock() -> Result<File> {
    let dir = File::open(".")?;
    let meta = dir.metadata()?;
    ensure!(meta.uid() == crate::uid() && meta.mode() & 0o022 == 0, STOP);
    dir.try_lock()?;
    Ok(dir)
}

fn read() -> Result<Option<Journal>> {
    read_file(FILE)
}

fn read_file(name: &str) -> Result<Option<Journal>> {
    match fs::symlink_metadata(name) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() => (),
        _ => bail!(STOP),
    }
    let data = load(name)?;
    ensure!(data.mode == 0o600, STOP);
    let record: Record = serde_json::from_slice(&data.bytes)?;
    let j = record.journal;
    ensure!(
        record.version == j.format_version()
            && j.valid_chain()
            && j.rotation.as_ref().is_none_or(Link::valid)
            && j.targets.iter().enumerate().all(|(i, e)| e
                .receipt
                .as_ref()
                .is_none_or(|v| i < j.completed && valid_hash(v)))
            && record.checksum == hash(&j)?
            && uuid::Uuid::parse_str(&j.run)?.to_string() == j.run
            && valid_hash(&j.binding)
            && valid_hash(&j.source)
            && j.valid_layout()
            && j.completed <= j.targets.len()
            && (!j.pending || j.completed < j.targets.len())
            && j.targets.iter().all(|entry| valid_hash(&entry.state)
                && matches!(entry.action.as_str(), "create" | "replace")
                && matches!(entry.kind.as_str(), "github" | "cloudflare")),
        STOP
    );
    Ok(Some(j))
}

pub(super) fn available(expected: Option<&Journal>) -> Result<()> {
    ensure!(
        read().map_err(|_| anyhow::anyhow!(STOP))?.as_ref() == expected,
        STOP
    );
    Ok(())
}

impl Journal {
    fn valid_chain(&self) -> bool {
        let mut followed = BTreeSet::new();
        self.targets.iter().enumerate().all(|(i, entry)| {
            entry.previous_worker.is_none_or(|prev| {
                prev < i
                    && followed.insert(prev)
                    && entry.kind == "cloudflare"
                    && self.targets[prev].kind == "cloudflare"
                    && self.targets[prev].state == entry.state
                    && (prev >= self.completed || self.targets[prev].receipt.is_some())
                    && (i >= self.completed || entry.receipt.is_some())
            })
        })
    }
    // Single-target runs always use v5, including preflight and linked runs.
    // A completed v5 submission must have a post-write metadata receipt.
    fn valid_layout(&self) -> bool {
        match self.targets.as_slice() {
            [only] => only.receipt.is_some() == (self.completed == 1),
            entries => (2..=LIMIT_TARGETS).contains(&entries.len()),
        }
    }
    fn format_version(&self) -> u8 {
        if self.targets.len() == 1 {
            5
        } else if self.targets.iter().any(|e| e.previous_worker.is_some()) {
            4
        } else if self.rotation.is_some() {
            3
        } else if self.targets.iter().any(|e| e.receipt.is_some()) {
            2
        } else {
            1
        }
    }
    fn save(&self, expected: Option<&Journal>) -> Result<()> {
        ensure!(self.valid_layout() && self.valid_chain(), STOP);
        available(expected)?;
        let data = serde_json::to_vec(&Record {
            version: self.format_version(),
            checksum: hash(self)?,
            journal: self.clone(),
        })?;
        if expected.is_none() {
            publish_private(FILE, &data)?;
        } else {
            crate::storage::write(Path::new("."), FILE, &data)?;
        }
        available(Some(self))
    }
    fn done(&self) -> bool {
        self.completed == self.targets.len()
    }
    fn current(&self) -> Result<&Entry> {
        ensure!(!self.pending, UNCERTAIN);
        self.targets.get(self.completed).context(STOP)
    }
    pub(super) fn position(&self) -> String {
        format!(
            " (run {}, position {} of {})",
            self.run,
            self.completed + 1,
            self.targets.len()
        )
    }
    pub(super) fn verify(&self, id: &Identity, fingerprint: &str) -> Result<()> {
        let entry = self.current()?;
        let expected = match entry.previous_worker {
            Some(i) => self.targets[i].receipt.as_ref().context(STOP)?,
            None => &entry.state,
        };
        ensure!(self.source == source(id)? && expected == fingerprint, STOP);
        Ok(())
    }
    fn report(&self) -> Value {
        let next = if self.done() || self.pending {
            None
        } else {
            Some(self.completed + 1)
        };
        let entries = self
            .targets
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let state = if i < self.completed {
                    "metadata-confirmed"
                } else if self.pending && i == self.completed {
                    "uncertain"
                } else {
                    "waiting"
                };
                let mut item =
                    json!({"position":i+1,"target":e.kind,"action":e.action,"state":state});
                if let Some(prev) = e.previous_worker {
                    item["previousWorkerPosition"] = json!(prev + 1);
                }
                item
            })
            .collect::<Vec<_>>();
        let mut report = json!({"run":self.run,"targets":entries,"completed":self.completed,"next":next,
            "uncertain":self.pending,"complete":self.done(),"valuesVerified":false});
        if let Some(link) = &self.rotation {
            report["linkedRotation"] = json!(link.run);
        }
        report
    }
    // Called while holding the same lock as the pre-submit write.
    pub(super) fn complete(&self, receipt: String) -> Result<Value> {
        ensure!(self.pending && !self.done(), STOP);
        let mut next = self.clone();
        ensure!(valid_hash(&receipt), STOP);
        next.targets[self.completed].receipt = Some(receipt);
        next.pending = false;
        next.completed += 1;
        next.save(Some(self))?;
        Ok(next.report())
    }
}

// Called only after fresh consent and revalidation under the project lock.
// A crash between this durable transition and the first byte of the request
// intentionally blocks replay just like a lost response.
pub(super) fn arm(journal: Option<&Journal>) -> Result<Option<Journal>> {
    let Some(j) = journal else {
        available(None)?;
        return Ok(None);
    };
    j.current()?;
    if let Some(link) = &j.rotation {
        link.unchanged()?;
    }
    let mut pending = j.clone();
    pending.pending = true;
    pending.save(Some(j))?;
    Ok(Some(pending))
}

struct Selection {
    kind: &'static str,
    args: [String; 10],
    previous_worker: Option<usize>,
}

struct Scope<'a> {
    config: &'a Value,
    env: &'a str,
    target: Target<'a>,
    item_id: &'a str,
    binding: String,
    entries: Vec<Selection>,
}

impl<'a> Scope<'a> {
    fn new(config: &'a Value, args: &'a [String]) -> Result<Self> {
        // Keep --single in the binding. A truncated multi-target command
        // must never silently turn into a valid one-target preflight.
        let single = args.first().is_some_and(|s| s == "--single");
        let [env, field, account, vault, item, targets @ ..] = &args[usize::from(single)..] else {
            bail!(STOP)
        };
        ensure!(
            valid_id(item)
                && targets.len().is_multiple_of(6)
                && if single {
                    targets.len() == 6
                } else {
                    (2..=LIMIT_TARGETS).contains(&(targets.len() / 6))
                },
            STOP
        );
        let target =
            Target::from_config(config, Backend::read(config)?, env, field, account, vault)?;
        let mut entries = Vec::new();
        let mut repos = BTreeMap::new();
        let mut repo_ids = BTreeMap::new();
        let mut workers = BTreeMap::new();
        let mut bindings = BTreeSet::new();
        let mut last_step = BTreeMap::new();
        let mut gh_pin = None;
        let mut aliases = BTreeSet::new();
        let mut scripts = BTreeMap::new();
        for [flag, action, dest, first, second, last] in targets.as_chunks::<6>().0 {
            ensure!(matches!(action.as_str(), "create" | "replace"), STOP);
            // Give each target exactly the same arguments as its single-target CLI.
            let mut previous_worker = None;
            let (kind, values) = match flag.as_str() {
                "--github" => {
                    ensure!(
                        // One repository ID per exact configured path and vice versa.
                        // The single-target parser enforces canonical uppercase names.
                        repos.insert(dest, first).is_none_or(|id| id == first)
                            && repo_ids.insert(first, dest).is_none_or(|repo| repo == dest)
                            && aliases.insert((first, second))
                            && gh_pin.replace(last).is_none_or(|pin| pin == last),
                        STOP
                    );
                    let a = [
                        action, env, dest, first, second, field, account, vault, item, last,
                    ]
                    .map(Clone::clone);
                    github::Request::new(config, &a)?;
                    ("github", a)
                }
                "--worker" => {
                    // Every script name has a single account and immutable tag.
                    // Allow distinct names only, including case-folded comparisons.
                    ensure!(
                        workers
                            .insert(second, (dest, first))
                            .is_none_or(|v| v == (dest, first))
                            && scripts
                                .insert(dest, (first, second))
                                .is_none_or(|v| v == (first, second))
                            && bindings.insert((second, last.to_ascii_uppercase())),
                        STOP
                    );
                    previous_worker = last_step.insert(second, entries.len());
                    let a = [
                        action, env, dest, first, second, last, field, account, vault, item,
                    ]
                    .map(Clone::clone);
                    worker::Request::new(config, &a)?;
                    ("cloudflare", a)
                }
                _ => bail!(STOP),
            };
            entries.push(Selection {
                kind,
                args: values,
                previous_worker,
            });
        }
        let dir = fs::metadata(".")?;
        let binding = hash(&("devkey.sync.v1", dir.dev(), dir.ino(), config, args))?;
        Ok(Self {
            config,
            env,
            target,
            item_id: item,
            binding,
            entries,
        })
    }
    fn matches_scope(&self, j: &Journal) -> bool {
        self.entries.len() == j.targets.len()
            && self.entries.iter().zip(&j.targets).all(|(e, t)| {
                e.kind == t.kind && e.args[0] == t.action && e.previous_worker == t.previous_worker
            })
    }
    fn unchanged(&self) -> bool {
        active().is_ok_and(|v| v.0 == *self.config)
    }

    #[cfg(any(test, target_os = "macos"))]
    fn pending_creates(&self, repo: &str, completed: usize) -> usize {
        self.entries
            .iter()
            .skip(completed)
            .filter(|e| e.kind == "github" && e.args[2] == repo && e.args[0] == "create")
            .count()
    }

    fn mappings(&self) -> BTreeSet<(&str, &str, &str)> {
        self.entries
            .iter()
            .map(|e| {
                let slot = if e.kind == "github" { 4 } else { 5 };
                (e.kind, e.args[2].as_str(), e.args[slot].as_str())
            })
            .collect()
    }
    fn start(
        &self,
        op: &impl Editor,
        rotation: Option<(&str, bool)>,
        mut inspect: impl FnMut(&Selection) -> Result<Value>,
    ) -> Result<Value> {
        available(None)?;
        let rotation = if let Some((run, manual)) = rotation {
            let _guard = lock()?;
            ensure!(self.unchanged(), STOP);
            Some(Link::prepare(
                self.config,
                self.env,
                self.target.field,
                run,
                manual,
                &self.mappings(),
            )?)
        } else {
            None
        };
        let identity = locate(op, &self.target, self.item_id)?;
        let mut targets = Vec::new();
        for entry in &self.entries {
            let signature = inspect(entry)?;
            targets.push(Entry {
                kind: entry.kind.into(),
                action: entry.args[0].clone(),
                receipt: None,
                previous_worker: entry.previous_worker,
                state: signature
                    .as_str()
                    .filter(|s| valid_hash(s))
                    .context(STOP)?
                    .into(),
            });
        }
        ensure!(identity == locate(op, &self.target, self.item_id)?, STOP);
        let _guard = lock()?;
        ensure!(self.unchanged(), STOP);
        if let Some(link) = &rotation {
            link.unchanged()?;
        }
        let j = Journal {
            rotation,
            run: devkey::random(),
            binding: self.binding.clone(),
            source: source(&identity)?,
            targets,
            completed: 0,
            pending: false,
        };
        j.save(None)?;
        Ok(j.report())
    }
    fn send(
        &self,
        run: &str,
        position: &str,
        submit: impl FnOnce(&Selection, &Journal) -> Result<Value>,
    ) -> Result<Value> {
        let j = read()?.context(STOP)?;
        let current = j.current()?;
        ensure!(
            j.run == run
                && j.binding == self.binding
                && position == (j.completed + 1).to_string()
                && self.matches_scope(&j)
                && self.unchanged(),
            STOP
        );
        if let Some(link) = &j.rotation {
            link.unchanged()?;
        }
        let entry = self.entries.get(j.completed).context(STOP)?;
        ensure!(
            current.kind == entry.kind && current.action == entry.args[0],
            STOP
        );
        submit(entry, &j)
    }
}

// A preflight returns only a fingerprint of destination metadata to start().
// Sending reuses the single-destination read/write prompts and comparisons.
pub(super) fn visit<D: sync::Destination>(
    dest: &D,
    action: &str,
    source_item: (&Target, &str),
    config: &Value,
    op: &impl Editor,
    journal: Option<&Journal>,
    prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    if let Some(j) = journal {
        return sync::execute(
            dest,
            action,
            source_item,
            op,
            Tracking::Step(j),
            || active().is_ok_and(|v| v.0 == *config),
            prompt,
        );
    }
    let state = dest.observe()?;
    ensure!(dest.has_capacity(&state), STOP);
    ensure!(
        action
            == if dest.exists(&state) {
                "replace"
            } else {
                "create"
            },
        STOP
    );
    Ok(Value::String(dest.fingerprint(&state)?))
}

fn close(
    run: &str,
    abandon: bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let j = read()?.context(STOP)?;
    ensure!(j.run == run && j.done() != abandon, STOP);
    if abandon {
        let answer = prompt(&format!(
            "Run {} has {} confirmed and {} uncertain. Inspect actual remote state first. No rollback or retry. Type ABANDON {} (hidden): ",
            run,
            j.completed,
            usize::from(j.pending),
            run
        ))?;
        ensure!(
            answer.as_slice() == format!("ABANDON {run}").as_bytes(),
            STOP
        );
    }
    let dir = lock()?;
    available(Some(&j))?;
    let name = format!(".devkey-sync-{}.json", j.run);
    rustix::fs::renameat_with(&dir, FILE, &dir, &name, rustix::fs::RenameFlags::NOREPLACE)?;
    dir.sync_all()?;
    let mut report = j.report();
    report["archived"] = json!(true);
    report["abandoned"] = json!(abandon);
    report["next"] = Value::Null;
    Ok(report)
}

#[cfg(target_os = "macos")]
fn dispatch(args: &[String]) -> Result<Value> {
    let (step, rotation, params) = match args {
        [verb, rest @ ..] if verb == "history" => return history::report(rest),
        [verb] if verb == "status" => {
            return Ok(read()?.map_or_else(|| json!({"run":null}), |j| j.report()));
        }
        [verb, id] if verb == "status" => return review::status(id),
        [verb, id, params @ ..] if verb == "review" => return review::dispatch(id, None, params),
        [verb, rotation, id, params @ ..] if verb == "record-rotation" => {
            return review::dispatch(id, Some(rotation), params);
        }
        [verb, id] if matches!(verb.as_str(), "archive" | "abandon") => {
            return close(id, verb == "abandon", crate::model_key::hidden_prompt);
        }
        [verb, rest @ ..] if verb == "start" => (None, None, rest),
        [verb, run, rest @ ..] if verb == "start-rotation" => {
            let manual = rest.first().is_some_and(|s| s == "--manual");
            (
                None,
                Some((run.as_str(), manual)),
                &rest[usize::from(manual)..],
            )
        }
        [verb, id, index, rest @ ..] if verb == "send" => (Some((id, index)), None, rest),
        _ => bail!(STOP),
    };
    let (config, _) = active()?;
    let scope = Scope::new(&config, params)?;
    let op = client::Op::local(scope.target.account)?;
    let handle = |e: &Selection, j: Option<&Journal>| match e.kind {
        "github" => github::visit(
            &config,
            &e.args,
            &op,
            j,
            scope.pending_creates(&e.args[2], j.map_or(0, |run| run.completed)),
        ),
        "cloudflare" => worker::visit(&config, &e.args, &op, j),
        _ => bail!(STOP),
    };
    match step {
        None => scope.start(&op, rotation, |e| handle(e, None)),
        Some((id, index)) => scope.send(id, index, |e, j| handle(e, Some(j))),
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(args: &[String]) -> Result<()> {
    let report = dispatch(args).map_err(|_| {
        if matches!(read(), Ok(Some(j)) if j.pending) {
            anyhow::anyhow!(UNCERTAIN)
        } else if args.first().is_some_and(|v| matches!(v.as_str(),"record-rotation" | "start-rotation")) {
            anyhow::anyhow!("Check vault rotation progress and vault sync-run status before retrying. Use the same saved manual rotation and all configured destinations. No automatic rollback.")
        } else {
            anyhow::anyhow!(STOP)
        }
    })?;
    println!("{report}");
    ensure!(
        report["attentionRequired"] != true,
        "Review found missing, changed, unconfirmed or unavailable evidence. Do not infer a successful sync."
    );
    Ok(())
}

// The review path exposes no submit operation and never returns a raw response.
#[derive(PartialEq)]
pub(super) struct Observation {
    exists: bool,
    fingerprint: String,
}

pub(super) fn observe<D: sync::Destination>(dest: &D) -> Option<Observation> {
    let state = dest.observe().ok()?;
    let fingerprint = dest.fingerprint(&state).ok()?;
    valid_hash(&fingerprint).then(|| Observation {
        exists: dest.exists(&state),
        fingerprint,
    })
}
