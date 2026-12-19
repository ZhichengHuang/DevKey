//! Selected ShipKey 5f0f7d6 push entries in one personal Secure Note.
//! MIT, Copyright (c) 2026 chekusu, Inc. No dotenv rewriting or secret journal.
use super::*;

pub(in crate::scan::project::vault) mod many;

const INVALID: &str = "Bitwarden batch stopped. Check the selected private environment file, distinct add:FIELD or update:FIELD arguments, personal note, account and confirmations.";

#[derive(Serialize)]
pub(super) struct Spec<'a> {
    file: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    group_plan: Option<String>,
    pub(super) changes: Vec<(Action, String)>,
}

fn prepare<'a>(config: &'a Value, args: &'a [String]) -> Result<Edit<'a>> {
    let [stage, file, user, folder, id, _, changes @ ..] = args else {
        bail!(INVALID)
    };
    ensure!((2..=8).contains(&changes.len()), INVALID);
    group(config, stage, file, user, folder, id, changes)
}

fn group<'a>(
    config: &'a Value,
    stage: &str,
    file: &'a str,
    user: &'a str,
    folder: &'a str,
    id: &'a str,
    changes: &[String],
) -> Result<Edit<'a>> {
    ensure!((1..=8).contains(&changes.len()), INVALID);
    reference::scoped(stage, file)?;
    ensure!(push::scope(file, stage)? == push::Scope::Specific, INVALID);
    let (_, first) = changes[0].split_once(':').context(INVALID)?;
    let mut target = Edit::new(config, stage, first, user, folder, id)?;
    let mut seen = BTreeSet::new();
    let mut selected = Vec::new();
    for spec in changes {
        let (verb, name) = spec.split_once(':').context(INVALID)?;
        let action = match verb {
            "add" => Action::Add,
            "update" => Action::Update,
            _ => bail!(INVALID),
        };
        ensure!(
            target.allowed.contains(name) && seen.insert(name.to_ascii_lowercase()),
            INVALID
        );
        selected.push((action, format!("{}-{stage}.{name}", target.project)));
    }
    target.batch = Some(Spec {
        file,
        group_plan: None,
        changes: selected,
    });
    Ok(target)
}

struct Choice<'a> {
    action: Action,
    name: &'a str,
    line: usize,
    value: &'a str,
}

impl Spec<'_> {
    fn select<'a>(&'a self, source: &'a Input) -> Result<Vec<Choice<'a>>> {
        ensure!(matches!(source.mode, 0o400 | 0o600), INVALID);
        let mut entries = BTreeMap::new();
        let mut unique = BTreeSet::new();
        let (rows, _) = parse_with(&source.bytes, |line, name, value| {
            unique.insert(name.to_ascii_lowercase());
            entries.insert(name, (line, value));
        })
        .map_err(|_| anyhow::anyhow!(INVALID))?;
        ensure!(rows.len() == unique.len(), INVALID);
        self.changes
            .iter()
            .map(|(action, name)| {
                let (_, field) = name.split_once('.').context(INVALID)?;
                let &(line, value) = entries.get(field).context(INVALID)?;
                ensure!(
                    (1..=512).contains(&value.len())
                        && !value
                            .get(..5)
                            .is_some_and(|p| p.eq_ignore_ascii_case("op://"))
                        && value
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_./:+~=-".contains(&b)),
                    INVALID
                );
                Ok(Choice {
                    action: *action,
                    name,
                    line,
                    value,
                })
            })
            .collect()
    }
}

fn check(item: &Item, selected: &[Choice]) -> Result<String> {
    let mut add = 0;
    let mut summary = String::new();
    for change in selected {
        let verb = match (change.action, item.find(change.name)) {
            (Action::Update, Some(i)) if item.fields[i].0.value.0.as_str() != change.value => {
                "UPDATE"
            }
            (Action::Add, None) => {
                add += 1;
                "ADD"
            }
            _ => bail!(INVALID),
        };
        summary.push_str(&format!("Line {}: {verb} {}\n", change.line, change.name));
    }
    ensure!(item.fields.len() + add <= 32, INVALID);
    Ok(summary)
}

fn apply(expected: &mut Item, selected: &[Choice]) -> Result<()> {
    for field in selected {
        expected.change(field.name, field.action, key(field.value.as_bytes())?)?;
    }
    Ok(())
}

fn execute_batch(
    cli: &Local,
    t: &Edit,
    verify: bool,
    read: impl Fn(&str) -> Result<Input>,
    stable: impl Fn() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let spec = t.batch.as_ref().context(INVALID)?;
    let suffix = &t.id[30..];
    let count = spec.changes.len();
    let purpose = if verify {
        "verify only"
    } else {
        "review changes"
    };
    let phrase = format!("READ {suffix}");
    let answer = prompt(&format!(
        "Bitwarden user {}\nFolder {}\nSecure Note {} ({})\nFile {}, {count} selected fields ({purpose})\nRead this file and the personal folder including values. Type {phrase} (hidden): ",
        t.target.user, t.folder, t.target.title, t.id, spec.file
    ))?;
    ensure!(answer.as_slice() == phrase.as_bytes() && stable(), INVALID);
    let source = read(spec.file)?;
    let selected = spec.select(&source)?;
    let unchanged = || {
        stable() && read(spec.file).is_ok_and(|f| f.mode == source.mode && f.bytes == source.bytes)
    };
    let account = t.target.identity(cli)?;
    let root = cli.home.join(".local");
    let path = root.join(EDIT_RECORD);
    let dir = File::open(&root)?;
    dir.try_lock()?;
    ensure!(missing(&root.join(CREATE_RECORD)), CREATE_PENDING);
    let pending = if verify {
        Some(Record::read(&path)?)
    } else {
        ensure!(missing(&path), PENDING);
        None
    };
    ensure!(unchanged(), INVALID);
    let item = t.fetch(cli, &account)?;
    ensure!(unchanged(), INVALID);
    if let Some(record) = pending {
        ensure!(
            t.binding(&account, &item)? == record.binding
                && date(&item.revision_date)? > date(&record.previous)?,
            PENDING
        );
        for field in &selected {
            let i = item.find(field.name).context(PENDING)?;
            ensure!(item.fields[i].0.value.0.as_str() == field.value, PENDING);
        }
        ensure!(t.fetch(cli, &account)? == item && unchanged(), PENDING);
        record.finish(&dir, &path)?;
        return Ok(
            json!({"backend":"bitwarden","submitted":false,"recovered":true,"selectedFieldsVerified":count,"otherContentsVerified":false,"sourceChanged":false}),
        );
    }

    let summary = check(&item, &selected)?;
    let keep = item
        .fields
        .iter()
        .filter_map(|Object(f)| (!t.selected(&f.name)).then_some(f.name.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let phrase = format!("PUSH {count} {suffix}");
    let answer = prompt(&format!(
        "{summary}Preserve other fields [{keep}] and notes. Submit the complete note once. Leave {} unchanged. Type {phrase} (hidden): ",
        spec.file
    ))?;
    ensure!(
        answer.as_slice() == phrase.as_bytes() && unchanged(),
        INVALID
    );
    let mut expected = t.fetch(cli, &account)?;
    ensure!(item == expected && unchanged(), INVALID);
    apply(&mut expected, &selected)?;
    t.submit(cli, &account, expected, &dir, unchanged)?;
    Ok(
        json!({"backend":"bitwarden","submitted":true,"recovered":false,"selectedFieldsVerified":count,"otherContentsVerified":true,"sourceChanged":false}),
    )
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(verify: bool, args: &[String]) -> Result<()> {
    let inspect = || -> Result<Value> {
        let (config, _) = active()?;
        let t = prepare(&config, args)?;
        let cli = local(t.target.user, t.folder, &args[5])?;
        execute_batch(
            &cli,
            &t,
            verify,
            |file| Ok(load(file)?),
            || active().is_ok_and(|c| c.0 == config),
            crate::model_key::hidden_prompt,
        )
    };
    let report = inspect().map_err(|e| {
        if e.to_string() == CREATE_PENDING {
            anyhow::anyhow!(CREATE_PENDING)
        } else if verify || e.to_string() == PENDING {
            anyhow::anyhow!(PENDING)
        } else {
            anyhow::anyhow!(INVALID)
        }
    })?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests;
