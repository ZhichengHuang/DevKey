//! ShipKey 5f0f7d6 mergeConcealedFields, MIT, Copyright (c) 2026 chekusu, Inc.
//! One item, explicit add/update intents and a read-only recovery path.
use super::*;
pub(in crate::scan::project::vault) mod create;
pub(in crate::scan::project::vault) mod many;
use pending::Record;
use std::path::Path;

const MARKER: &str = ".devkey-op-push.pending";
const REFUSED: &str = "1Password batch stopped. Check the private environment file, selection, sections, item, account and confirmations.";
const PENDING: &str = "1Password batch not confirmed. Do not submit again. Inspect the vault and use the corresponding op-verify-push, op-verify-many, op-verify-mixed or op-verify-create with the same arguments.";

fn lock(home: &Path) -> Result<File> {
    ensure!(home.is_absolute() && home.canonicalize()? == home, REFUSED);
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(home)?;
    let m = dir.metadata()?;
    ensure!(m.uid() == crate::uid() && m.mode() & 0o022 == 0, REFUSED);
    dir.try_lock()?;
    Ok(dir)
}

pub(in crate::scan::project::vault::op) fn missing(home: &Path) -> bool {
    matches!(fs::symlink_metadata(home.join(MARKER)), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

// A second local edit could advance the version needed for recovery.
pub(in crate::scan::project::vault::op) fn guard_single(home: &Path) -> Result<Option<File>> {
    let dir = lock(home).map_err(|_| anyhow::anyhow!(REFUSED))?;
    ensure!(missing(home), PENDING);
    // The normal edit takes a project lock itself. Do not lock the same
    // directory twice when the project happens to be the home directory.
    let m = dir.metadata()?;
    let cwd = fs::metadata(".")?;
    Ok(((m.dev(), m.ino()) != (cwd.dev(), cwd.ino())).then_some(dir))
}

fn lock_project(dir: &File) -> Result<File> {
    let project = File::open(".")?;
    let metadata = project.metadata()?;
    let root = dir.metadata()?;
    if (metadata.dev(), metadata.ino()) != (root.dev(), root.ino()) {
        project.try_lock()?;
    }

    Ok(project)
}

struct Prepared {
    summary: String,
    original_len: usize,
    expected: Template,
    bytes: Zeroizing<Vec<u8>>,
}

struct Change<'a> {
    target: Target<'a>,
    scope: fields::Scope,
    add: bool,
}

pub(in crate::scan::project::vault::op) struct Batch<'a> {
    config: &'a Value,
    args: &'a [String],
    id: &'a str,
    specs: &'a [String],
    group_plan: Option<String>,
    changes: Vec<Change<'a>>,
    other: &'a [String],
}

impl<'a> Batch<'a> {
    pub(in crate::scan::project::vault::op) fn new(
        config: &'a Value,
        args: &'a [String],
    ) -> Result<Self> {
        let [_, _, _, _, id, rest @ ..] = args else {
            bail!(REFUSED)
        };
        Self::group(config, args, id, rest, 2)
    }

    fn group(
        config: &'a Value,
        args: &'a [String],
        id: &'a str,
        rest: &'a [String],
        minimum: usize,
    ) -> Result<Self> {
        let [env, file, account, vault, ..] = args else {
            bail!(REFUSED)
        };
        reference::scoped(env, file)?;
        ensure!(
            valid_id(id) && push::scope(file, env)? == push::Scope::Specific,
            REFUSED
        );
        let n = rest
            .iter()
            .position(|s| s == "--preserve")
            .unwrap_or(rest.len());
        ensure!((minimum..=8).contains(&n), REFUSED);
        let (specs, other) = rest.split_at(n);
        let backend = Backend::read(config)?;
        let mut changes: Vec<Change> = Vec::new();
        let mut seen = BTreeSet::new();
        for spec in specs {
            let (verb, field) = spec.split_once(':').context(REFUSED)?;
            let add = match verb {
                "add" => true,
                "update" => false,
                _ => bail!(REFUSED),
            };
            let target = Target::from_config(config, backend, env, field, account, vault)?;
            ensure!(
                seen.insert(field.to_ascii_lowercase())
                    && changes.first().is_none_or(|c| c.target.item == target.item),
                REFUSED
            );
            let scope = fields::Scope::new(config, &target, env, add, other)?;
            changes.push(Change { target, scope, add });
        }
        Ok(Self {
            config,
            args,
            id,
            specs,
            group_plan: None,
            changes,
            other,
        })
    }

    // Bind the reviewed operation, version, layout and generated IDs, never
    // the contents of the source file or the values of any vault fields.
    fn binding(&self, user: &str, previous: u64) -> Result<String> {
        let project = fs::metadata(".")?;
        let t = &self.changes[0].target;
        let base = crate::policy::digest(&serde_json::to_vec(&(
            "devkey.op.push.v1",
            project.dev(),
            project.ino(),
            self.args,
            user,
            previous,
            t.vault,
            &t.item,
            &t.section,
        ))?);
        match &self.group_plan {
            None => Ok(base),
            Some(plan) => Ok(crate::policy::digest(&serde_json::to_vec(&(
                "devkey.op.push.many.v1",
                base,
                plan,
                self.id,
            ))?)),
        }
    }

    fn receipt(&self, item: &Template, user: &str, previous: u64) -> Result<Record> {
        let layout = item
            .fields
            .iter()
            .map(|f| (&f.id, &f.label, &f.section))
            .collect::<Vec<_>>();
        let layout = crate::policy::digest(&serde_json::to_vec(&(
            &item.vault,
            &item.id,
            &item.title,
            &item.sections,
            layout,
        ))?);
        let binding = format!("{}.{}", self.binding(user, previous)?, layout);
        Ok(Record {
            binding,
            previous: previous.to_string(),
        })
    }

    fn merge(&self, item: &mut Template, source: &Input, version: u64) -> Result<String> {
        let entries = push::batch_entries(source)?;
        let mut summary = String::new();
        for Change { target, scope, add } in &self.changes {
            let &(line, value) = entries.get(target.field).context(REFUSED)?;
            push::check_literal(value)?;
            let secret = Secret(Zeroizing::new(value.to_owned()));
            let index = scope.validate(item, target, self.id, version)?;
            if let Some(i) = index {
                ensure!(
                    !add && item.fields[i].value.as_ref() != Some(&secret),
                    REFUSED
                );
                item.fields[i].value = Some(secret);
            } else {
                scope.append(item, target, secret)?;
            }
            summary.push_str(&format!("Line {line}: {} {}\n", scope.verb(), target.field));
        }
        Ok(summary)
    }

    fn verify_values(&self, item: &Template, source: &Input, version: u64) -> Result<()> {
        let entries = push::batch_entries(source)?;
        for change in &self.changes {
            let t = &change.target;
            let scope = fields::Scope::new(self.config, t, &self.args[0], false, self.other)?;
            let i = scope
                .validate(item, t, self.id, version)?
                .context(PENDING)?;
            let f = &item.fields[i];
            let &(_, v) = entries.get(t.field).context(PENDING)?;
            push::check_literal(v)?;
            ensure!(f.value.as_ref().is_some_and(|s| s.0.as_str() == v), PENDING);
            if change.add
                && let Some(reference) = &f.reference
            {
                ensure!(
                    reference == &format!("op://{}/{}/{}/{}", t.vault, t.item, t.section, t.field),
                    PENDING
                );
            }
        }
        Ok(())
    }

    fn prepare(&self, mut expected: Template, source: &Input, version: u64) -> Result<Prepared> {
        let original_len = expected.fields.len();
        let summary = self.merge(&mut expected, source, version)?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_ITEM * 2));
        serde_json::to_writer(&mut *bytes, &expected)?;
        ensure!(bytes.len() <= MAX_ITEM, REFUSED);

        Ok(Prepared {
            summary,
            original_len,
            expected,
            bytes,
        })
    }

    fn submit(
        &self,
        cli: &impl Editor,
        (dir, path): (&File, &Path),
        identity: &Identity,
        prepared: Prepared,
        source: &Input,
        unchanged: impl Fn() -> bool,
    ) -> Result<u64> {
        let Prepared {
            original_len,
            expected,
            bytes,
            ..
        } = prepared;
        let t = &self.changes[0].target;
        let id = self.id;
        let version = identity.version;
        let r = self.receipt(&expected, &identity.user, version)?;

        r.arm(dir, path)?;
        ensure!(unchanged(), PENDING);
        cli.edit(t.vault_id, id, &bytes)?;
        drop(bytes);
        let identity = Identity {
            user: identity.user.clone(),
            version: version + 1,
        };
        let mut actual = read_template(cli, t, id, &identity)?;
        self.verify_values(&actual, source, identity.version)?;
        // Only newly appended fields may receive generated references.
        for f in actual.fields.iter_mut().skip(original_len) {
            f.reference = None;
        }
        ensure!(
            expected.matches_result(actual) && locate(cli, t, id)? == identity && unchanged(),
            PENDING
        );
        r.finish(dir, path)?;
        Ok(identity.version)
    }

    pub(in crate::scan::project::vault::op) fn execute(
        &self,
        cli: &impl Editor,
        home: &Path,
        verify: bool,
        read: impl Fn() -> Result<Input>,
        stable: impl Fn() -> bool,
        mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<Value> {
        let mut pending = verify;
        let mut perform = || -> Result<_> {
            let t = &self.changes[0].target;
            let count = self.changes.len();
            let file = &self.args[1];
            let id = self.id;
            let path = home.join(MARKER);
            let dir = lock(home)?;
            pending = verify || !missing(home);
            ensure!(verify || !pending, PENDING);
            let record = verify.then(|| Record::read(&path)).transpose()?;
            let identity = locate(cli, t, id)?;
            let version = identity.version;
            if let Some(r) = &record {
                let binding = self.binding(&identity.user, version - 1)?;
                ensure!(
                    r.previous == (version - 1).to_string()
                        && r.binding.split_once('.').is_some_and(|(b, _)| b == binding),
                    PENDING
                );
            } else {
                ensure!(version < u64::MAX - 1, REFUSED);
            }
            ensure!(stable(), REFUSED);
            let suffix = &id[20..];
            let phrase = format!("READ {suffix} {version}");
            let purpose = if verify {
                "verify only"
            } else {
                "review one batch"
            };
            let selection = self.specs.join(", ");
            let answer = prompt(&format!(
                "1Password account {}\nVault {} ({})\nAPI Credential {} ({id}), version {version}\nSection {}, other permitted environments {:?}\nSelected fields: {selection}\nRead {file} and the WHOLE item including values to {purpose}. Type {phrase} (hidden): ",
                t.account,
                t.vault,
                t.vault_id,
                t.item,
                t.section,
                self.other.get(1..).unwrap_or_default()
            ))?;
            ensure!(answer.as_slice() == phrase.as_bytes() && stable(), REFUSED);
            let source = read()?;
            let entries = push::batch_entries(&source)?;
            for c in &self.changes {
                push::check_literal(entries.get(c.target.field).context(REFUSED)?.1)?;
            }
            let unchanged = || {
                stable() && read().is_ok_and(|s| s.mode == source.mode && s.bytes == source.bytes)
            };
            let _project = lock_project(&dir)?;
            ensure!(unchanged(), REFUSED);
            let before = read_template(cli, t, id, &identity)?;
            ensure!(unchanged(), REFUSED);
            if let Some(r) = record {
                self.verify_values(&before, &source, version)?;
                ensure!(
                    self.receipt(&before, &identity.user, version - 1)? == r
                        && read_template(cli, t, id, &identity)? == before
                        && locate(cli, t, id)? == identity
                        && unchanged(),
                    PENDING
                );
                r.finish(&dir, &path)?;
                return Ok(version);
            }
            // Check the full combined shape before asking permission to submit.
            let expected = read_template(cli, t, id, &identity)?;
            ensure!(expected == before && unchanged(), REFUSED);
            let prepared = self.prepare(expected, &source, version)?;
            let summary = &prepared.summary;
            let phrase = format!("PUSH {count} {suffix} {version}");
            let answer = prompt(&format!(
                "{summary}Submit the entire item once, preserving all other fields. Leave {file} unchanged. Stop other writers first. Type {phrase} (hidden): "
            ))?;
            ensure!(
                answer.as_slice() == phrase.as_bytes()
                    && unchanged()
                    && read_template(cli, t, id, &identity)? == before
                    && locate(cli, t, id)? == identity
                    && unchanged(),
                REFUSED
            );
            pending = true;
            self.submit(cli, (&dir, &path), &identity, prepared, &source, unchanged)
        };
        let version =
            perform().map_err(|_| anyhow::anyhow!(if pending { PENDING } else { REFUSED }))?;
        Ok(
            json!({"backend":"1password","version":version,"submitted":!verify,"recovered":verify,
            "selectedFieldsVerified":self.changes.len(),"otherContentsVerified":!verify,"sourceChanged":false}),
        )
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(verify: bool, args: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(REFUSED))?;
    let batch = Batch::new(&config, args).map_err(|_| anyhow::anyhow!(REFUSED))?;
    let cli = client::Op::local(&args[2]).map_err(|_| anyhow::anyhow!(REFUSED))?;
    let report = batch.execute(
        &cli,
        &cli.home,
        verify,
        || Ok(load(&args[1])?),
        || active().is_ok_and(|c| c.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests;
