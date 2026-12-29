//! New API Credentials only. Group explicit fields like ShipKey writeMany
//! (5f0f7d6, MIT, Copyright (c) 2026 chekusu, Inc.). Never edit a matching
//! title. Recover an uncertain create only by its original random tag.
use super::*;

const STOP_CREATE: &str = "1Password batch creation stopped. Check signed CLI, project, private file, confirmations and absence of all titles including archived items.";
const UNCERTAIN: &str = "1Password creation unconfirmed. Do not resubmit. Inspect the vault and run op-verify-create with exactly the original arguments for an interrupted creation.";

pub(super) struct NewItem<'a> {
    pub(super) target: Target<'a>,
    pub(super) names: Vec<&'a str>,
    pub(super) scope: fields::Scope,
}

pub(in crate::scan::project::vault::op) struct Plan<'a> {
    args: &'a [String],
    groups: Vec<NewItem<'a>>,
}

pub(super) struct Submission {
    record: Record,
    bytes: Zeroizing<Vec<u8>>,
}

pub(super) fn with_tag(binding: &str, tag: &str) -> String {
    crate::policy::digest(format!("{binding}.{tag}").as_bytes())
}

fn layout(section: &str, ids: &[&str]) -> Result<String> {
    Ok(crate::policy::digest(&serde_json::to_vec(&(section, ids))?))
}

impl NewItem<'_> {
    pub(super) fn prepare(&self, source: &Input, binding: &str) -> Result<Submission> {
        let entries = push::batch_entries(source)?;
        let sid = &new_id()[..13];
        let section = Section {
            id: sid,
            label: &self.target.section,
        };
        let ids = self
            .names
            .iter()
            .map(|_| new_id()[..13].to_owned())
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::from([sid]);
        let mut fields = Vec::new();
        for (&label, id) in self.names.iter().zip(&ids) {
            ensure!(seen.insert(id.as_str()), STOP_CREATE);
            let &(_, value) = entries.get(label).context(STOP_CREATE)?;
            push::check_literal(value)?;
            fields.push(Field {
                id,
                label,
                kind: "CONCEALED",
                section,
                value,
            });
        }
        let tag = format!("devkey-{}", new_id());
        let item = Item {
            title: &self.target.item,
            category: "API_CREDENTIAL",
            tags: [&tag],
            sections: [section],
            fields,
        };
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_ITEM * 2));
        serde_json::to_writer(&mut *bytes, &item)?;
        ensure!(bytes.len() <= MAX_ITEM, STOP_CREATE);
        let shape = layout(sid, &ids.iter().map(String::as_str).collect::<Vec<_>>())?;
        Ok(Submission {
            record: Record {
                binding: format!("{}.{shape}", with_tag(binding, &tag)),
                previous: tag,
            },
            bytes,
        })
    }

    pub(super) fn submit(
        &self,
        cli: &impl Editor,
        (dir, path): (&File, &Path),
        user: &str,
        submission: Submission,
        source: &Input,
        unchanged: impl Fn() -> bool,
    ) -> Result<()> {
        let Submission { record, bytes } = submission;
        record.arm(dir, path)?;
        ensure!(unchanged(), UNCERTAIN);
        cli.create(self.target.vault_id, &bytes)?;
        drop(bytes);
        ensure!(unchanged(), UNCERTAIN);
        self.verify(cli, user, source, &record, None)?;
        ensure!(unchanged(), UNCERTAIN);
        record.finish(dir, path)
    }

    pub(super) fn tagged(&self, cli: &impl Editor, user: &str, tag: &str) -> Result<String> {
        let t = &self.target;
        let query = |archive| -> Result<String> {
            let (owner, rows) = inventory(cli, t, archive)?;
            let [row] = rows.as_slice() else {
                bail!(UNCERTAIN)
            };
            ensure!(
                owner == user
                    && row["title"] == t.item
                    && row["category"] == "API_CREDENTIAL"
                    && row["version"] == 1
                    && row["tags"] == json!([tag]),
                UNCERTAIN
            );
            Ok(row["id"].as_str().context(UNCERTAIN)?.into())
        };
        let id = query(false)?;
        ensure!(query(true)? == id, UNCERTAIN);
        Ok(id)
    }

    pub(super) fn verify(
        &self,
        cli: &impl Editor,
        user: &str,
        source: &Input,
        r: &Record,
        reviewed: Option<&str>,
    ) -> Result<()> {
        let t = &self.target;
        let id = self.tagged(cli, user, &r.previous)?;
        ensure!(reviewed.is_none_or(|expected| expected == id), UNCERTAIN);
        let identity = Identity {
            user: user.to_owned(),
            version: 1,
        };
        let first = read_template(cli, t, &id, &identity)?;
        self.scope.validate(&first, t, &id, 1)?.context(UNCERTAIN)?;
        let [section] = first.sections.as_slice() else {
            bail!(UNCERTAIN)
        };
        ensure!(
            first
                .tags
                .as_ref()
                .is_some_and(|tags| tags.len() == 1 && tags[0] == r.previous),
            UNCERTAIN
        );
        let entries = push::batch_entries(source)?;
        let mut ids = Vec::new();
        for f in first.fields.iter().filter(|f| f.kind == "CONCEALED") {
            let &name = self.names.get(ids.len()).context(UNCERTAIN)?;
            let &(_, value) = entries.get(name).context(UNCERTAIN)?;
            push::check_literal(value)?;
            ensure!(
                f.label == name
                    && f.value.as_ref().is_some_and(|v| v.0.as_str() == value)
                    && f.reference.as_ref().is_none_or(
                        |v| v == &format!("op://{}/{}/{}/{}", t.vault, t.item, t.section, name)
                    ),
                UNCERTAIN
            );
            ids.push(f.id.as_str());
        }
        let shape = layout(&section.id, &ids)?;
        ensure!(
            ids.len() == self.names.len()
                && r.binding.split_once('.').is_some_and(|(_, s)| s == shape)
                && read_template(cli, t, &id, &identity)? == first
                && self.tagged(cli, user, &r.previous)? == id,
            UNCERTAIN
        );
        Ok(())
    }
}

impl<'a> Plan<'a> {
    pub(in crate::scan::project::vault::op) fn new(
        config: &'a Value,
        args: &'a [String],
    ) -> Result<Self> {
        let [env, file, account, vault, names @ ..] = args else {
            bail!(STOP_CREATE)
        };
        reference::scoped(env, file)?;
        ensure!(
            push::scope(file, env)? == push::Scope::Specific && (1..=16).contains(&names.len()),
            STOP_CREATE
        );
        let mut groups: Vec<NewItem> = Vec::new();
        let mut seen = BTreeSet::new();
        for name in names {
            ensure!(seen.insert(name.to_ascii_lowercase()), STOP_CREATE);
            let target =
                Target::from_config(config, Backend::read(config)?, env, name, account, vault)?;
            if let Some(g) = groups
                .iter_mut()
                .find(|g| g.target.item.eq_ignore_ascii_case(&target.item))
            {
                ensure!(
                    g.target.item == target.item && g.names.len() < 8,
                    STOP_CREATE
                );
                g.names.push(name);
            } else {
                ensure!(groups.len() < 8, STOP_CREATE);
                let scope = fields::Scope::new(config, &target, env, false, &[])?;
                groups.push(NewItem {
                    target,
                    names: vec![name],
                    scope,
                });
            }
        }
        Ok(Self { args, groups })
    }

    // No value or value-derived digest. The recovery scope includes all
    // selected titles and fields, the original project and the exact order.
    fn binding(&self, user: &str, position: usize) -> Result<String> {
        let m = fs::metadata(".")?;
        let t = &self.groups[0].target;
        let groups = self
            .groups
            .iter()
            .map(|g| (&g.target.item, &g.names))
            .collect::<Vec<_>>();
        Ok(crate::policy::digest(&serde_json::to_vec(&(
            "devkey.op.create.many.v1",
            m.dev(),
            m.ino(),
            user,
            self.args,
            t.vault,
            &t.section,
            groups,
            position,
        ))?))
    }

    fn absent(&self, cli: &impl Editor, start: usize, user: &str) -> Result<()> {
        let t = &self.groups[0].target;
        for archived in [false, true] {
            ensure!(
                identity(cli, t.account, t.vault_id, t.vault)? == user,
                STOP_CREATE
            );
            visit_items(cli, t.vault_id, archived, |_, _, title| {
                ensure!(
                    !self.groups[start..]
                        .iter()
                        .any(|g| g.target.item.eq_ignore_ascii_case(title)),
                    STOP_CREATE
                );
                Ok(())
            })?;
        }
        Ok(())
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
        let mut perform = || -> Result<_> {
            let dir = lock(home)?;
            let path = home.join(MARKER);
            ensure!(recover != missing(home) && stable(), STOP_CREATE);
            let t = &self.groups[0].target;
            let user = identity(cli, t.account, t.vault_id, t.vault)?;
            let n = self.groups.len();
            let file = &self.args[1];
            let suffix = &t.vault_id[20..];
            let mut review = format!(
                "1Password account {}\nVault {} ({})\nSection {}\n",
                t.account, t.vault, t.vault_id, t.section
            );
            for (i, g) in self.groups.iter().enumerate() {
                review.push_str(&format!(
                    "{}. {}: {}\n",
                    i + 1,
                    g.target.item,
                    g.names.join(", ")
                ));
            }
            let _project = lock_project(&dir)?;
            if recover {
                let r = Record::read(&path)?;
                ensure!(
                    r.previous.strip_prefix("devkey-").is_some_and(valid_id),
                    UNCERTAIN
                );
                let (binding, _) = r.binding.split_once('.').context(UNCERTAIN)?;
                let pos = (0..n)
                    .find(|&i| {
                        self.binding(&user, i)
                            .is_ok_and(|v| with_tag(&v, &r.previous) == binding)
                    })
                    .context(UNCERTAIN)?;
                let group = &self.groups[pos];
                let id = group.tagged(cli, &user, &r.previous)?;
                let phrase = format!("VERIFY CREATE {} {suffix}", pos + 1);
                ensure!(stable(), UNCERTAIN);
                let answer = prompt(&format!(
                    "{review}Verify only position {} ({}), version 1. Read {file} and the WHOLE tagged item twice. No submission. Type {phrase} (hidden): ",
                    pos + 1,
                    id
                ))?;
                ensure!(
                    answer.as_slice() == phrase.as_bytes() && stable(),
                    UNCERTAIN
                );
                let source = read()?;
                group.verify(cli, &user, &source, &r, Some(&id))?;
                let after = read()?;
                ensure!(
                    stable()
                        && after.mode == source.mode
                        && after.bytes == source.bytes
                        && group.tagged(cli, &user, &r.previous)? == id,
                    UNCERTAIN
                );
                r.finish(&dir, &path)?;
                return Ok(
                    json!({"backend":"1password","verifyOnly":true,"recoveredPosition":pos+1,"fieldCount":group.names.len(),"submitted":false}),
                );
            }
            self.absent(cli, 0, &user)?;
            let phrase = format!("READ FILE {n} {suffix}");
            ensure!(stable(), STOP_CREATE);
            let answer = prompt(&format!(
                "{review}Read {file} to prepare {n} NEW items only. Type {phrase} (hidden): "
            ))?;
            ensure!(
                answer.as_slice() == phrase.as_bytes() && stable(),
                STOP_CREATE
            );
            let source = read()?;
            let unchanged = || {
                stable() && read().is_ok_and(|v| v.mode == source.mode && v.bytes == source.bytes)
            };
            let mut plans = Vec::new();
            let entries = push::batch_entries(&source)?;
            let mut summary = String::new();
            for (i, g) in self.groups.iter().enumerate() {
                plans.push(g.prepare(&source, &self.binding(&user, i)?)?);
                for &name in &g.names {
                    summary.push_str(&format!(
                        "Item {}, line {}: {}\n",
                        i + 1,
                        entries.get(name).context(STOP_CREATE)?.0,
                        name
                    ));
                }
            }
            let phrase = format!("CREATE ITEMS {n} {suffix}");
            ensure!(unchanged(), STOP_CREATE);
            let answer = prompt(&format!(
                "{summary}Stop other writers. Create {n} API Credentials with unique tags. Read back each WHOLE new item twice. NOT atomic. Earlier creations remain on failure. Type {phrase} (hidden): "
            ))?;
            ensure!(
                answer.as_slice() == phrase.as_bytes() && unchanged(),
                STOP_CREATE
            );
            self.absent(cli, 0, &user)?;
            let mut states = vec!["not-submitted"; n];
            for (i, submission) in plans.into_iter().enumerate() {
                if (i > 0 && self.absent(cli, i, &user).is_err()) || !unchanged() {
                    break;
                }
                states[i] = "unconfirmed";
                if self.groups[i]
                    .submit(cli, (&dir, &path), &user, submission, &source, unchanged)
                    .is_err()
                {
                    break;
                }
                states[i] = "verified";
            }
            let rows = self
                .groups
                .iter()
                .enumerate()
                .map(|(i, g)| json!({"position":i+1,"fieldCount":g.names.len(),"state":states[i]}))
                .collect::<Vec<_>>();
            let verified = states.iter().filter(|s| **s == "verified").count();
            Ok(
                json!({"backend":"1password","verifyOnly":false,"complete":verified==n,"items":rows,"verifiedCreations":verified}),
            )
        };
        perform().map_err(|_| {
            anyhow::anyhow!(if !missing(home) {
                UNCERTAIN
            } else {
                STOP_CREATE
            })
        })
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(recover: bool, args: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(STOP_CREATE))?;
    let plan = Plan::new(&config, args).map_err(|_| anyhow::anyhow!(STOP_CREATE))?;
    let cli = client::Op::local(&args[2]).map_err(|_| anyhow::anyhow!(STOP_CREATE))?;
    let report = plan.execute(
        &cli,
        &cli.home,
        recover,
        || Ok(load(&args[1])?),
        || active().is_ok_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    ensure!(
        recover || report["complete"] == true,
        "Creation incomplete. Check each position. If unconfirmed, use op-verify-create. Never retry automatically."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
