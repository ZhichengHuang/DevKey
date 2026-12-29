//! One explicitly ordered ShipKey-style selection. Never infer create vs.
//! edit from a title. Each independent submission has a durable receipt.
use super::*;
use create::{NewItem, Submission, with_tag};

const STOP_MIXED: &str = "1Password mixed operation stopped. Check signed CLI, account, private source, new titles, existing IDs, selections and confirmations.";

enum Group<'a> {
    New(NewItem<'a>),
    Existing(Batch<'a>),
}

impl<'a> Group<'a> {
    fn target(&self) -> &Target<'a> {
        match self {
            Self::New(g) => &g.target,
            Self::Existing(g) => &g.changes[0].target,
        }
    }

    fn fields(&self) -> Vec<&'a str> {
        match self {
            Self::New(g) => g.names.clone(),
            Self::Existing(g) => g.changes.iter().map(|c| c.target.field).collect(),
        }
    }

    fn absent(&self, cli: &impl Editor, user: &str) -> Result<()> {
        for archived in [false, true] {
            let (owner, rows) = inventory(cli, self.target(), archived)?;
            ensure!(owner == user && rows.is_empty(), STOP_MIXED);
        }
        Ok(())
    }
}

pub(in crate::scan::project::vault::op) struct Mixed<'a> {
    file: &'a str,
    groups: Vec<Group<'a>>,
    plan: String,
}

enum Staged {
    Create(Submission),
    Edit(Box<Snapshot>),
}

impl<'a> Mixed<'a> {
    pub(in crate::scan::project::vault::op) fn new(
        config: &'a Value,
        args: &'a [String],
    ) -> Result<Self> {
        let [env, file, account, vault, selection @ ..] = args else {
            bail!(STOP_MIXED)
        };
        let mut rest = selection;
        ensure!(rest.len() <= 96, STOP_MIXED);
        reference::scoped(env, file)?;
        ensure!(push::scope(file, env)? == push::Scope::Specific, STOP_MIXED);
        let mut ids = BTreeSet::new();
        let mut titles = BTreeSet::new();
        let mut fields = BTreeSet::new();
        let mut groups = Vec::new();
        while let [flag, tail @ ..] = rest {
            ensure!(groups.len() < 8, STOP_MIXED);
            let n = tail
                .iter()
                .position(|s| matches!(s.as_str(), "--item" | "--create"))
                .unwrap_or(tail.len());
            let (chunk, next) = tail.split_at(n);
            rest = next;
            let group = match (flag.as_str(), chunk) {
                ("--item", [id, changes @ ..]) => {
                    ensure!(ids.insert(id.to_ascii_lowercase()), STOP_MIXED);
                    Group::Existing(Batch::group(config, args, id, changes, 1)?)
                }
                ("--create", [first, others @ ..]) if others.len() < 8 => {
                    let backend = Backend::read(config)?;
                    let resolve =
                        |field| Target::from_config(config, backend, env, field, account, vault);
                    let target = resolve(first)?;
                    for name in others {
                        ensure!(resolve(name)?.item == target.item, STOP_MIXED);
                    }
                    let scope = fields::Scope::new(config, &target, env, false, &[])?;
                    Group::New(NewItem {
                        target,
                        scope,
                        names: chunk.iter().map(String::as_str).collect(),
                    })
                }
                _ => bail!(STOP_MIXED),
            };
            ensure!(
                titles.insert(group.target().item.to_ascii_lowercase())
                    && group
                        .fields()
                        .iter()
                        .all(|field| fields.insert(field.to_ascii_lowercase()))
                    && fields.len() <= 16,
                STOP_MIXED
            );
            groups.push(group);
        }
        ensure!(!ids.is_empty() && ids.len() < groups.len(), STOP_MIXED);
        let mapping = groups
            .iter()
            .map(|g| {
                let t = g.target();
                (t.vault, &t.item, &t.section)
            })
            .collect::<Vec<_>>();
        let plan =
            crate::policy::digest(&serde_json::to_vec(&("devkey.op.mixed.v1", args, mapping))?);
        for group in &mut groups {
            if let Group::Existing(batch) = group {
                batch.group_plan = Some(plan.clone());
            }
        }
        Ok(Self { file, groups, plan })
    }

    fn create_binding(&self, user: &str, i: usize) -> Result<String> {
        let m = fs::metadata(".")?;
        Ok(crate::policy::digest(&serde_json::to_vec(&(
            "devkey.op.mixed.create.v1",
            m.dev(),
            m.ino(),
            user,
            &self.plan,
            i,
        ))?))
    }

    // A prior successful create now exists, so fresh-create preconditions
    // cannot be used for recovery. Only read the exact uncertain position.
    fn pending(&self, user: &str, record: &Record) -> Result<usize> {
        let (binding, _) = record.binding.split_once('.').context(PENDING)?;
        let mut found = None;
        for (i, g) in self.groups.iter().enumerate() {
            let expected = match g {
                Group::New(_)
                    if record
                        .previous
                        .strip_prefix("devkey-")
                        .is_some_and(valid_id) =>
                {
                    with_tag(&self.create_binding(user, i)?, &record.previous)
                }
                Group::Existing(batch) if !record.previous.starts_with("devkey-") => {
                    batch.binding(user, record.previous.parse()?)?
                }
                _ => continue,
            };
            if binding == expected {
                ensure!(found.replace(i).is_none(), PENDING);
            }
        }
        found.context(PENDING)
    }

    fn recover(
        &self,
        cli: &impl Editor,
        (dir, path): (&File, &Path),
        user: String,
        read: impl Fn() -> Result<Input>,
        stable: impl Fn() -> bool,
        mut confirm: impl FnMut(&str, String) -> Result<()>,
    ) -> Result<Value> {
        let r = Record::read(path)?;
        let i = self.pending(&user, &r)?;
        let group = &self.groups[i];
        let target = group.target();
        let (action, id, version) = match group {
            Group::New(g) => ("CREATE", g.tagged(cli, &user, &r.previous)?, 1),
            Group::Existing(g) => {
                let identity = locate(cli, target, g.id)?;
                ensure!(
                    identity.user == user && (identity.version - 1).to_string() == r.previous,
                    PENDING
                );
                ("EDIT", g.id.to_owned(), identity.version)
            }
        };
        let suffix = &target.vault_id[20..];
        let preserve = match group {
            Group::New(_) => &[][..],
            Group::Existing(g) => g.other.get(1..).unwrap_or_default(),
        };
        let review = format!(
            "1Password account {}\nVault {} ({})\nSection {}\nSource {}\n\
    Verify only {action} position {}: {} ({id}), version {version}, fields {:?}, preserve {preserve:?}. \
    Read source and WHOLE item twice. No vault write.",
            target.account,
            target.vault,
            target.vault_id,
            target.section,
            self.file,
            i + 1,
            target.item,
            group.fields()
        );
        confirm(&review, format!("VERIFY MIXED {} {suffix}", i + 1))?;
        let source = read()?;
        match group {
            Group::New(g) => g.verify(cli, &user, &source, &r, Some(&id))?,
            Group::Existing(g) => {
                let identity = Identity { user, version };
                let item = read_template(cli, target, &id, &identity)?;
                g.verify_values(&item, &source, version)?;
                ensure!(g.receipt(&item, &identity.user, version - 1)? == r, PENDING);
                g.recheck(
                    cli,
                    &Snapshot {
                        identity,
                        item,
                        prepared: None,
                        state: "matches",
                    },
                )?;
            }
        }
        let after = read()?;
        ensure!(
            stable() && source.mode == after.mode && source.bytes == after.bytes,
            PENDING
        );
        r.finish(dir, path)?;
        Ok(
            json!({"backend":"1password","verifyOnly":true,"recoveredPosition":i+1,"submitted":false}),
        )
    }

    fn report(&self, states: &[&str]) -> Value {
        let rows = self
            .groups
            .iter()
            .zip(states)
            .enumerate()
            .map(|(i, (g, state))| {
                let operation = match g {
                    Group::New(_) => "create",
                    Group::Existing(_) => "edit",
                };
                json!({
                    "position": i+1,
                    "operation": operation,
                    "fieldCount": g.fields().len(),
                    "state": state
                })
            })
            .collect::<Vec<_>>();
        let complete = states.iter().all(|v| matches!(*v, "verified" | "matches"));
        json!({"backend":"1password", "verifyOnly":false, "complete":complete, "items":rows})
    }

    pub(in crate::scan::project::vault::op) fn execute(
        &self,
        cli: &impl Editor,
        home: &Path,
        recover: bool,
        read: impl Fn() -> Result<Input>,
        stable: impl Fn() -> bool,
        mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<Value> {
        let perform = || -> Result<Value> {
            let dir = lock(home)?;
            let _project = lock_project(&dir)?;
            let path = home.join(MARKER);
            ensure!(recover != missing(home) && stable(), STOP_MIXED);
            let t = self.groups[0].target();
            let suffix = &t.vault_id[20..];
            let user = identity(cli, t.account, t.vault_id, t.vault)?;
            let n = self.groups.len();
            let mut confirm = |message: &str, phrase: String| -> Result<()> {
                ensure!(stable(), STOP_MIXED);
                let response = prompt(&format!("{message} Type {phrase} (hidden): "))?;
                ensure!(
                    response.as_slice() == phrase.as_bytes() && stable(),
                    STOP_MIXED
                );
                Ok(())
            };
            if recover {
                return self.recover(cli, (&dir, &path), user, read, &stable, confirm);
            }
            let mut review = format!(
                "1Password account {}\nVault {} ({})\nSection {}\nSource {}\n",
                t.account, t.vault, t.vault_id, t.section, self.file
            );
            let mut metadata = Vec::new();
            for (i, group) in self.groups.iter().enumerate() {
                let target = group.target();
                let pos = i + 1;
                let entry = match group {
                    Group::New(g) => {
                        group.absent(cli, &user)?;
                        review.push_str(&format!(
                            "{pos}. CREATE {}: {}\n",
                            target.item,
                            g.names.join(", ")
                        ));
                        None
                    }
                    Group::Existing(g) => {
                        let identity = locate(cli, target, g.id)?;
                        ensure!(identity.user == user, STOP_MIXED);
                        review.push_str(&format!(
                            "{pos}. EDIT {} ({}), version {}, preserve {:?}: {}\n",
                            target.item,
                            g.id,
                            identity.version,
                            g.other.get(1..).unwrap_or_default(),
                            g.specs.join(", ")
                        ));
                        Some(identity)
                    }
                };
                metadata.push(entry);
            }
            review.push_str("Read the source and ALL existing items including all fields to prepare a mixed batch.");
            confirm(&review, format!("READ MIXED {n} {suffix}"))?;
            let source = read()?;
            let unchanged = || {
                stable() && read().is_ok_and(|v| v.mode == source.mode && v.bytes == source.bytes)
            };
            let entries = push::batch_entries(&source)?;
            for name in self.groups.iter().flat_map(Group::fields) {
                push::check_literal(entries.get(name).context(STOP_MIXED)?.1)?;
            }
            let mut summary = String::new();
            let mut staged = Vec::new();
            let mut states = vec!["not-submitted"; n];
            let (mut creates, mut edits) = (0, 0);
            for (i, (group, meta)) in self.groups.iter().zip(metadata).enumerate() {
                ensure!(unchanged(), STOP_MIXED);
                let target = group.target();
                summary.push_str(&format!("{}. {}: ", i + 1, target.item));
                staged.push(match group {
                    Group::New(g) => {
                        creates += 1;
                        summary.push_str("CREATE new API Credential\n");
                        for &name in &g.names {
                            summary.push_str(&format!(
                                "Line {}: {name}\n",
                                entries.get(name).context(STOP_MIXED)?.0
                            ));
                        }
                        Staged::Create(g.prepare(&source, &self.create_binding(&user, i)?)?)
                    }
                    Group::Existing(g) => {
                        let identity = meta.context(STOP_MIXED)?;
                        let version = identity.version;
                        let item = read_template(cli, target, g.id, &identity)?;
                        let prepared = if g.matches(&item, &source, version)? {
                            states[i] = "matches";
                            summary.push_str("all selected fields match, skip\n");
                            None
                        } else {
                            ensure!(version < u64::MAX - 1 && unchanged(), STOP_MIXED);
                            let copy = read_template(cli, target, g.id, &identity)?;
                            ensure!(copy == item, STOP_MIXED);
                            let plan = g.prepare(copy, &source, version)?;
                            edits += 1;
                            summary.push_str(&format!(
                                "EDIT whole item ({}), version {version}\n{}",
                                g.id, plan.summary
                            ));
                            Some(plan)
                        };
                        Staged::Edit(Box::new(Snapshot {
                            identity,
                            item,
                            prepared,
                            state: states[i],
                        }))
                    }
                });
            }
            ensure!(unchanged(), STOP_MIXED);
            summary.push_str(&format!("Stop other writers. Create {creates} tagged items and edit {edits} whole items in order. Read back every submission. NOT atomic. Prior writes remain on failure."));
            confirm(&summary, format!("PUSH MIXED {creates} {edits} {suffix}"))?;
            let recheck = |g: &Group, s: &Staged| -> Result<()> {
                ensure!(unchanged(), STOP_MIXED);
                match (g, s) {
                    (Group::Existing(g), Staged::Edit(snapshot)) => g.recheck(cli, snapshot)?,
                    (Group::New(_), Staged::Create(_)) => g.absent(cli, &user)?,
                    _ => bail!(STOP_MIXED),
                }
                ensure!(unchanged(), STOP_MIXED);
                Ok(())
            };
            for (g, s) in self.groups.iter().zip(&staged) {
                recheck(g, s)?;
            }
            for (i, (group, s)) in self.groups.iter().zip(staged).enumerate() {
                if recheck(group, &s).is_err() {
                    states[i] = "changed";
                    break;
                }
                let result = match (group, s) {
                    (Group::New(g), Staged::Create(submission)) => {
                        g.submit(cli, (&dir, &path), &user, submission, &source, unchanged)
                    }
                    (Group::Existing(g), Staged::Edit(mut snapshot)) => {
                        let Some(plan) = snapshot.prepared.take() else {
                            continue;
                        };
                        g.submit(
                            cli,
                            (&dir, &path),
                            &snapshot.identity,
                            plan,
                            &source,
                            unchanged,
                        )
                        .map(|_| ())
                    }
                    _ => unreachable!(),
                };
                if result.is_err() {
                    states[i] = "unconfirmed";
                    break;
                }
                states[i] = "verified";
            }
            Ok(self.report(&states))
        };
        perform().map_err(|_| anyhow::anyhow!(if missing(home) { STOP_MIXED } else { PENDING }))
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(recover: bool, args: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(STOP_MIXED))?;
    let plan = Mixed::new(&config, args).map_err(|_| anyhow::anyhow!(STOP_MIXED))?;
    let cli = client::Op::local(&args[2]).map_err(|_| anyhow::anyhow!(STOP_MIXED))?;
    let report = plan.execute(
        &cli,
        &cli.home,
        recover,
        || Ok(load(&args[1])?),
        || active().is_ok_and(|c| c.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    ensure!(
        recover || report["complete"] == true,
        "Mixed submission incomplete. Check each position. Use op-verify-mixed for a pending receipt. Do not replay the batch."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
