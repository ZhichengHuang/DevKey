//! One explicit review for multiple existing personal notes. Bitwarden edits
//! are independent. Never infer that an earlier write can be undone safely.
use super::*;

const STOP_MANY: &str = "Bitwarden multi-note operation stopped. Check the private source, exact personal note IDs, field actions, account and approval. Use bw-verify-many before retrying interrupted work.";

fn prepare_many<'a>(config: &'a Value, args: &'a [String]) -> Result<Vec<Edit<'a>>> {
    let [stage, file, user, folder, _, first, rest @ ..] = args else {
        bail!(STOP_MANY)
    };
    ensure!(first == "--item" && rest.len() <= 31, STOP_MANY);
    let mut groups = Vec::new();
    let mut ids = BTreeSet::new();
    let mut titles = BTreeSet::new();
    let mut total = 0;
    for chunk in rest.split(|s| s == "--item") {
        let [id, changes @ ..] = chunk else {
            bail!(STOP_MANY)
        };
        total += changes.len();
        ensure!(total <= 16 && groups.len() < 8 && ids.insert(id), STOP_MANY);
        let target = group(config, stage, file, user, folder, id, changes)?;
        ensure!(
            titles.insert(target.target.title.to_ascii_lowercase()),
            STOP_MANY
        );
        groups.push(target);
    }
    ensure!(groups.len() >= 2, STOP_MANY);
    // Only validated metadata. Do not persist source bytes or value hashes.
    let scope = crate::policy::digest(&serde_json::to_vec(&(
        "bw-many-v1",
        stage,
        file,
        user,
        folder,
        groups
            .iter()
            .map(|g| (g.id, &g.target.title, &g.batch))
            .collect::<Vec<_>>(),
    ))?);
    for g in &mut groups {
        g.batch.as_mut().context(STOP_MANY)?.group_plan = Some(scope.clone());
    }
    Ok(groups)
}

struct Snapshot<'a> {
    item: Item,
    selected: Vec<Choice<'a>>,
    state: &'static str,
}

fn outcome(notes: &[Snapshot], verify: bool, recovered: Option<usize>) -> Value {
    let complete = notes
        .iter()
        .all(|n| matches!(n.state, "matches" | "verified"));
    let rows = notes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            json!({
                "position":i+1,"fieldCount":n.selected.len(),"state":n.state
            })
        })
        .collect::<Vec<_>>();
    json!({"backend":"bitwarden","verifyOnly":verify,"complete":complete,"recoveredPosition":recovered,
        "notes":rows,"verifiedSubmissions":notes.iter().filter(|n|n.state=="verified").count()})
}

fn execute_many(
    cli: &Local,
    groups: &[Edit],
    verify: bool,
    read: impl Fn(&str) -> Result<Input>,
    stable: impl Fn() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let first = groups.first().context(STOP_MANY)?;
    let file = first.batch.as_ref().context(STOP_MANY)?.file;
    let suffix = &first.folder[30..];
    let mut summary = format!(
        "Bitwarden user {}\nFolder {}\nFile {file}\n",
        first.target.user, first.folder
    );
    for (i, t) in groups.iter().enumerate() {
        summary.push_str(&format!("Note {}: {} ({})\n", i + 1, t.target.title, t.id));
        for (action, name) in &t.batch.as_ref().context(STOP_MANY)?.changes {
            let intent = match action {
                Action::Add => "ADD",
                Action::Update => "UPDATE",
                Action::Verify => bail!(STOP_MANY),
            };
            summary.push_str(&format!("  {intent} {name}\n"));
        }
    }
    let purpose = if verify {
        "compare values and reconcile a pending submission without writing to Bitwarden"
    } else {
        "review proposed edits"
    };
    let phrase = format!("READ {suffix}");
    let answer = prompt(&format!(
        "{summary}Read this file and the folder including values to {purpose}. Type {phrase} (hidden): "
    ))?;
    ensure!(
        answer.as_slice() == phrase.as_bytes() && stable(),
        STOP_MANY
    );
    let source = read(file)?;
    let chosen = groups
        .iter()
        .map(|t| t.batch.as_ref().context(STOP_MANY)?.select(&source))
        .collect::<Result<Vec<_>>>()?;
    let unchanged =
        || stable() && read(file).is_ok_and(|s| s.mode == source.mode && s.bytes == source.bytes);
    let account = first.target.identity(cli)?;
    let root = cli.home.join(".local");
    let dir = File::open(&root)?;
    dir.try_lock()?;
    let path = root.join(EDIT_RECORD);
    ensure!(missing(&root.join(CREATE_RECORD)), CREATE_PENDING);
    let pending = if missing(&path) {
        None
    } else {
        ensure!(verify, PENDING);
        Some(Record::read(&path)?)
    };
    let mut notes = Vec::new();
    let mut recovered = None;
    let mut writes = 0;
    summary.clear();
    for (i, (t, selected)) in groups.iter().zip(chosen).enumerate() {
        ensure!(unchanged(), STOP_MANY);
        let item = t.fetch(cli, &account)?;
        let same = selected.iter().all(|f| {
            item.find(f.name)
                .is_some_and(|j| item.fields[j].0.value.0.as_str() == f.value)
        });
        let state = if same {
            if let Some(record) = &pending
                && t.binding(&account, &item)? == record.binding
            {
                ensure!(
                    recovered.is_none() && date(&item.revision_date)? > date(&record.previous)?,
                    PENDING
                );
                recovered = Some(i + 1);
            }
            summary.push_str(&format!(
                "Note {} {} ({}): SKIP, all selected values match.\n",
                i + 1,
                t.target.title,
                t.id
            ));
            "matches"
        } else if verify {
            "different"
        } else {
            let changes = check(&item, &selected)?;
            let keep = item
                .fields
                .iter()
                .filter_map(|Object(f)| (!t.selected(&f.name)).then_some(f.name.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            summary.push_str(&format!(
                "Note {} {} ({})\n{changes}Preserve [{keep}] and notes.\n",
                i + 1,
                t.target.title,
                t.id
            ));
            writes += 1;
            "not-submitted"
        };
        notes.push(Snapshot {
            item,
            selected,
            state,
        });
    }
    ensure!(unchanged(), STOP_MANY);
    if writes > 0 {
        let phrase = format!("PUSH NOTES {writes} {suffix}");
        let answer = prompt(&format!(
            "{summary}Submit each listed change in order, one whole note at a time. Earlier changes remain if a later edit fails. Leave {file} unchanged. Type {phrase} (hidden): "
        ))?;
        ensure!(
            answer.as_slice() == phrase.as_bytes() && unchanged(),
            STOP_MANY
        );
    }
    // Check the entire reviewed selection again before the first submission.
    for (t, n) in groups.iter().zip(&notes) {
        ensure!(t.fetch(cli, &account)? == n.item && unchanged(), STOP_MANY);
    }
    if let Some(record) = pending {
        ensure!(recovered.is_some(), PENDING);
        record.finish(&dir, &path)?;
    }
    if verify || writes == 0 {
        return Ok(outcome(&notes, verify, recovered));
    }
    for (t, n) in groups.iter().zip(&mut notes) {
        if n.state == "matches" {
            continue;
        }
        let step = || -> Result<(Status, Item)> {
            ensure!(
                unchanged() && missing(&path) && missing(&root.join(CREATE_RECORD)),
                STOP_MANY
            );
            let now = t.target.identity(cli)?;
            ensure!(now.server_url == account.server_url, STOP_MANY);
            let mut fresh = t.fetch(cli, &now)?;
            ensure!(fresh == n.item && unchanged(), STOP_MANY);
            apply(&mut fresh, &n.selected)?;
            Ok((now, fresh))
        };
        let Ok((now, expected)) = step() else { break };
        if t.submit(cli, &now, expected, &dir, unchanged).is_err() {
            n.state = "unconfirmed";
            break;
        }
        n.state = "verified";
    }
    Ok(outcome(&notes, false, None))
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(verify: bool, args: &[String]) -> Result<()> {
    let operation = || -> Result<Value> {
        let (config, _) = active()?;
        let groups = prepare_many(&config, args)?;
        let cli = local(&args[2], &args[3], &args[4])?;
        execute_many(
            &cli,
            &groups,
            verify,
            |file| Ok(load(file)?),
            || active().is_ok_and(|c| c.0 == config),
            crate::model_key::hidden_prompt,
        )
    };
    let report = operation().map_err(|e| match e.to_string().as_str() {
        CREATE_PENDING => anyhow::anyhow!(CREATE_PENDING),
        PENDING => anyhow::anyhow!(PENDING),
        _ => anyhow::anyhow!(STOP_MANY),
    })?;
    println!("{report}");
    ensure!(
        report["complete"] == true,
        "Some notes need attention. Check positions and verify separately. No automatic replay or rollback."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
