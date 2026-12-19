//! Constrained mergeConcealedFields (ShipKey 5f0f7d6, MIT, Copyright
//! (c) 2026 chekusu, Inc.). The caller must distinguish add from update.
//! Additional sections need an exact opt-in and are never edited.
use super::*;
pub(super) const REFUSED: &str = "Field change stopped before submission. Check the signed CLI, item version, configured fields, declared sections, add/update choice and confirmations.";
const LIMIT_FIELDS: usize = 32;
const LIMIT_SECTIONS: usize = 8;

pub(in crate::scan::project::vault::op) struct Scope {
    add: bool,
    preserved: BTreeSet<String>,
    names: BTreeSet<String>,
}

impl Scope {
    pub(in crate::scan::project::vault::op) fn new(
        config: &Value,
        t: &Target,
        env: &str,
        add: bool,
        extra: &[String],
    ) -> Result<Self> {
        Self::declared(config, t, env, add, extra, "--preserve")
    }

    pub(super) fn comparison(
        config: &Value,
        t: &Target,
        env: &str,
        extra: &[String],
    ) -> Result<Self> {
        Self::declared(config, t, env, false, extra, "--include")
    }

    fn declared(
        config: &Value,
        t: &Target,
        env: &str,
        add: bool,
        extra: &[String],
        option: &str,
    ) -> Result<Self> {
        let others = match extra {
            [] => &[][..],
            [flag, rest @ ..] if flag == option && (1..LIMIT_SECTIONS).contains(&rest.len()) => {
                rest
            }
            _ => bail!(REFUSED),
        };
        let project = config["project"].as_str().context(REFUSED)?;
        ensure!(
            Backend::read(config)? == Backend::Op && t.section == format!("{project}-{env}"),
            REFUSED
        );
        let names = plan(config, Backend::Op, env)?
            .assignments
            .into_iter()
            .filter(|(_, name)| name == &t.item)
            .map(|(k, _)| k.to_owned())
            .collect::<BTreeSet<_>>();
        ensure!(names.contains(t.field), REFUSED);
        let mut preserved = BTreeSet::new();
        for other in others {
            ensure!(
                other != env
                    && (1..=32).contains(&other.len())
                    && other
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    && preserved.insert(format!("{project}-{other}")),
                REFUSED
            );
        }
        Ok(Self {
            add,
            preserved,
            names,
        })
    }

    pub(super) fn verb(&self) -> &'static str {
        if self.add { "ADD" } else { "UPDATE" }
    }

    pub(super) fn review(&self) -> String {
        format!(
            "Intent: {} one field. Other allowed sections to preserve: {:?}.\n",
            self.verb(),
            self.preserved
        )
    }

    pub(super) fn warning(&self, item: &Template, t: &Target) -> String {
        let count = item.fields.iter().filter(|f| f.kind == "CONCEALED").count();
        let action = if !self.add {
            "Overwrite one matching field"
        } else if item.sections.iter().any(|g| g.label == t.section) {
            "Append one field to the selected section"
        } else {
            "Append a new section and one field"
        };
        format!(
            "{} existing sections, {count} concealed fields. {action}. Preserve all other fields, including their values.",
            item.sections.len()
        )
    }

    pub(super) fn validate(
        &self,
        item: &Template,
        t: &Target,
        id: &str,
        version: u64,
    ) -> Result<Option<usize>> {
        let (index, count) = self.inspect(item, t, id, version)?;
        ensure!(
            count + usize::from(self.add) <= LIMIT_FIELDS && self.add == index.is_none(),
            REFUSED
        );
        Ok(index)
    }

    // A read-only comparison can also report a missing field.
    pub(super) fn inspect(
        &self,
        item: &Template,
        t: &Target,
        id: &str,
        version: u64,
    ) -> Result<(Option<usize>, usize)> {
        ensure!(
            item.id == id
                && item.title == t.item
                && item.category == "API_CREDENTIAL"
                && item.version == version
                && item.vault.id == t.vault_id
                && item.vault.name == t.vault
                && (1..=LIMIT_SECTIONS).contains(&item.sections.len())
                && (1..=LIMIT_FIELDS + 1).contains(&item.fields.len()),
            REFUSED
        );
        let mut groups = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for group in &item.sections {
            ensure!(
                (group.label == t.section || self.preserved.contains(&group.label))
                    && custom_id(&group.id)
                    && ids.insert(group.id.to_ascii_lowercase())
                    && groups.insert(&group.label, group).is_none(),
                REFUSED
            );
        }
        ensure!(
            self.preserved.iter().all(|s| groups.contains_key(s)),
            REFUSED
        );
        let mut seen = BTreeSet::new();
        let mut populated = BTreeSet::new();
        let mut index = None;
        for (i, f) in item.fields.iter().enumerate() {
            ensure!(ids.insert(f.id.to_ascii_lowercase()), REFUSED);
            if f.id == "notesPlain" {
                ensure!(
                    f.kind == "STRING"
                        && f.purpose.as_deref() == Some("NOTES")
                        && f.section.is_none()
                        && f.value.as_ref().is_none_or(|v| v.0.is_empty()),
                    REFUSED
                );
                continue;
            }
            let g = f.section.as_ref().context(REFUSED)?;
            ensure!(
                groups.get(&g.label).copied() == Some(g)
                    && custom_id(&f.id)
                    && f.kind == "CONCEALED"
                    && f.purpose.is_none()
                    && self.names.contains(&f.label)
                    && seen.insert((&g.id, &f.label))
                    && f.value
                        .as_ref()
                        .is_some_and(|v| valid_secret(v.0.as_bytes())),
                REFUSED
            );
            populated.insert(&g.id);
            if g.label == t.section && f.label == t.field {
                index = Some(i);
            }
        }
        ensure!(
            populated.len() == groups.len() && seen.len() <= LIMIT_FIELDS,
            REFUSED
        );
        Ok((index, seen.len()))
    }

    pub(super) fn append(&self, item: &mut Template, t: &Target, value: Secret) -> Result<()> {
        ensure!(self.add, REFUSED);
        let mut ids: BTreeSet<_> = item
            .sections
            .iter()
            .map(|g| g.id.to_ascii_lowercase())
            .chain(item.fields.iter().map(|f| f.id.to_ascii_lowercase()))
            .collect();
        let mut fresh = || -> Result<String> {
            let id = new_id()[..13].to_owned();
            ensure!(ids.insert(id.clone()), REFUSED);
            Ok(id)
        };
        let label = t.section.clone();
        let id = match item.sections.iter().find(|g| g.label == label) {
            Some(g) => g.id.clone(),
            None => {
                ensure!(item.sections.len() < LIMIT_SECTIONS, REFUSED);
                let id = fresh()?;
                item.sections.push(Group {
                    id: id.clone(),
                    label: label.clone(),
                });
                id
            }
        };
        item.fields.push(Entry {
            id: fresh()?,
            label: t.field.into(),
            kind: "CONCEALED".into(),
            purpose: None,
            section: Some(Group { id, label }),
            reference: None,
            value: Some(value),
        });
        Ok(())
    }

    pub(super) fn verify(
        &self,
        before: Template,
        mut after: Template,
        t: &Target,
        version: u64,
        current: bool,
    ) -> Result<Value> {
        // op may generate a reference for the newly created field. Never
        // ignore changes to any existing field, including its reference.
        if self.add {
            let last = after.fields.last_mut().context(UNKNOWN)?;
            if let Some(reference) = last.reference.take() {
                ensure!(
                    reference == format!("op://{}/{}/{}/{}", t.vault, t.item, t.section, t.field),
                    UNKNOWN
                );
            }
        }
        let preserved = before
            .fields
            .iter()
            .filter(|f| f.kind == "CONCEALED")
            .count()
            - 1;
        ensure!(current && before.matches_result(after), UNKNOWN);
        Ok(
            json!({"added":self.add,"updated":!self.add,"preservedFields":preserved,
            "valuesRead":true,"valueVerified":true,"version":version}),
        )
    }
}

pub(in crate::scan::project::vault::op) fn execute(
    cli: &impl Editor,
    t: &Target,
    id: &str,
    scope: &Scope,
    unchanged: impl FnMut() -> bool,
    prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    edit(cli, t, id, Some(scope), unchanged, prompt)
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(
    add: bool,
    args: [&str; 5],
    extra: &[String],
) -> Result<()> {
    let [env, field, account, vault, id] = args;
    let (config, backend) = active().map_err(|_| anyhow::anyhow!(REFUSED))?;
    let t = Target::from_config(&config, backend, env, field, account, vault)
        .map_err(|_| anyhow::anyhow!(REFUSED))?;
    let scope = Scope::new(&config, &t, env, add, extra).map_err(|_| anyhow::anyhow!(REFUSED))?;
    ensure!(valid_id(id), REFUSED);
    let cli = client::Op::local(account).map_err(|_| anyhow::anyhow!(REFUSED))?;
    let _guard = batch_push::guard_single(&cli.home)?;
    let result = execute(
        &cli,
        &t,
        id,
        &scope,
        || batch_push::missing(&cli.home) && active().ok().is_some_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{result}");
    Ok(())
}
