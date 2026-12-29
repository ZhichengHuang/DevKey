//! Explicit groups of independent whole-item edits. Shared recovery marker
//! with single batches, but the receipt also binds every group in order.
use super::*;
pub(in crate::scan::project::vault) mod mixed;

const STOP_MANY: &str = "1Password multi-item operation stopped. Check the account, private source, exact item IDs, sections, actions and confirmations. Use op-verify-many before resuming interrupted work.";

pub(in crate::scan::project::vault::op) struct Many<'a>(Vec<Batch<'a>>);

struct Snapshot {
    identity: Identity,
    item: Template,
    prepared: Option<Prepared>,
    state: &'static str,
}

impl Batch<'_> {
    fn matches(&self, item: &Template, source: &Input, version: u64) -> Result<bool> {
        let entries = push::batch_entries(source)?;
        let mut matches = true;
        for c in &self.changes {
            let (_, value) = entries.get(c.target.field).context(STOP_MANY)?;
            let (index, _) = c.scope.inspect(item, &c.target, self.id, version)?;
            matches &= index
                .and_then(|i| item.fields[i].value.as_ref())
                .is_some_and(|v| v.0.as_str() == *value);
        }
        Ok(matches)
    }

    fn recheck(&self, cli: &impl Editor, s: &Snapshot) -> Result<()> {
        let t = &self.changes[0].target;
        ensure!(
            read_template(cli, t, self.id, &s.identity)? == s.item
                && locate(cli, t, self.id)? == s.identity,
            STOP_MANY
        );
        Ok(())
    }
}

impl<'a> Many<'a> {
    pub(in crate::scan::project::vault::op) fn new(
        config: &'a Value,
        args: &'a [String],
    ) -> Result<Self> {
        let [_, _, _, _, first, rest @ ..] = args else {
            bail!(STOP_MANY)
        };
        ensure!(first == "--item" && rest.len() <= 95, STOP_MANY);
        let mut ids = BTreeSet::new();
        let mut titles = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut groups = Vec::new();
        for chunk in rest.split(|s| s == "--item") {
            let [id, changes @ ..] = chunk else {
                bail!(STOP_MANY)
            };
            ensure!(
                groups.len() < 8 && ids.insert(id.to_ascii_lowercase()),
                STOP_MANY
            );
            let group = Batch::group(config, args, id, changes, 1)?;
            let t = &group.changes[0].target;
            ensure!(
                titles.insert(t.item.to_ascii_lowercase())
                    && group
                        .changes
                        .iter()
                        .all(|c| names.insert(c.target.field.to_ascii_lowercase()))
                    && names.len() <= 16,
                STOP_MANY
            );
            groups.push(group);
        }
        ensure!(groups.len() >= 2, STOP_MANY);
        let plan = crate::policy::digest(&serde_json::to_vec(&(
            args,
            groups
                .iter()
                .map(|g| (g.id, &g.changes[0].target.item))
                .collect::<Vec<_>>(),
        ))?);
        for group in &mut groups {
            group.group_plan = Some(plan.clone());
        }
        Ok(Self(groups))
    }

    fn report(&self, items: &[Snapshot], verify: bool, recovered: Option<usize>) -> Value {
        let complete = items
            .iter()
            .all(|s| matches!(s.state, "verified" | "matches"));
        let rows = self
            .0
            .iter()
            .zip(items)
            .enumerate()
            .map(|(i, (g, s))| {
                json!({
                    "position":i+1,"fieldCount":g.changes.len(),"state":s.state
                })
            })
            .collect::<Vec<_>>();
        json!({"backend":"1password","verifyOnly":verify,"complete":complete,"recoveredPosition":recovered,
            "items":rows,"verifiedSubmissions":items.iter().filter(|s|s.state=="verified").count()})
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
        let mut perform = || -> Result<_> {
            let dir = lock(home)?;
            let path = home.join(MARKER);
            let record = if missing(home) {
                None
            } else {
                ensure!(verify, PENDING);
                Some(Record::read(&path)?)
            };
            let groups = &self.0;
            let t = &groups[0].changes[0].target;
            let file = &groups[0].args[1];
            let suffix = &t.vault_id[20..];
            let mut metadata: Vec<Identity> = Vec::new();
            let mut recovering = None;
            let mut review = format!(
                "1Password account {}\nVault {} ({})\n",
                t.account, t.vault, t.vault_id
            );
            for (i, g) in groups.iter().enumerate() {
                let t = &g.changes[0].target;
                let identity = locate(cli, t, g.id)?;
                ensure!(
                    metadata.first().is_none_or(|m| m.user == identity.user) && stable(),
                    STOP_MANY
                );
                let version = identity.version;
                if let Some(r) = &record {
                    let binding = g.binding(&identity.user, version - 1)?;
                    if r.previous == (version - 1).to_string()
                        && r.binding.split_once('.').is_some_and(|(b, _)| b == binding)
                    {
                        ensure!(recovering.replace(i).is_none(), PENDING);
                    }
                }
                review.push_str(&format!("{}. API Credential {} ({}), version {version}, section {}, preserve {:?}, selected {}\n",i+1,t.item,g.id,t.section,g.other.get(1..).unwrap_or_default(),g.specs.join(", ")));
                metadata.push(identity);
            }
            ensure!(record.is_none() || recovering.is_some(), PENDING);
            let phrase = format!("READ ITEMS {} {suffix}", groups.len());
            let purpose = if verify {
                "verify only"
            } else {
                "review independent edits"
            };
            let answer = prompt(&format!(
                "{review}Read {file} and ALL listed items including all values to {purpose}. Type {phrase} (hidden): "
            ))?;
            ensure!(
                answer.as_slice() == phrase.as_bytes() && stable(),
                STOP_MANY
            );
            let _project = lock_project(&dir)?;
            let source = read()?;
            let entries = push::batch_entries(&source)?;
            for c in groups.iter().flat_map(|g| &g.changes) {
                push::check_literal(entries.get(c.target.field).context(STOP_MANY)?.1)?;
            }
            let unchanged = || {
                stable() && read().is_ok_and(|s| s.mode == source.mode && s.bytes == source.bytes)
            };
            let mut items = Vec::new();
            let mut summary = String::new();
            let mut writes = 0;
            for (i, (g, identity)) in groups.iter().zip(metadata).enumerate() {
                let t = &g.changes[0].target;
                let version = identity.version;
                ensure!(unchanged(), STOP_MANY);
                let item = read_template(cli, t, g.id, &identity)?;
                let matches = g.matches(&item, &source, version)?;
                let mut prepared = None;
                summary.push_str(&format!(
                    "{}. {} ({}), version {version}: ",
                    i + 1,
                    t.item,
                    g.id
                ));
                let state = if matches {
                    summary.push_str("all selected fields match, skip\n");
                    "matches"
                } else if verify {
                    "different"
                } else {
                    ensure!(version < u64::MAX - 1 && unchanged(), STOP_MANY);
                    let copy = read_template(cli, t, g.id, &identity)?;
                    ensure!(copy == item, STOP_MANY);
                    let plan = g.prepare(copy, &source, version)?;
                    summary.push_str(&format!("submit whole item\n{}", plan.summary));
                    prepared = Some(plan);
                    writes += 1;
                    "not-submitted"
                };
                if recovering == Some(i) {
                    g.verify_values(&item, &source, version)?;
                    ensure!(
                        matches
                            && Some(&g.receipt(&item, &identity.user, version - 1)?)
                                == record.as_ref(),
                        PENDING
                    );
                }
                items.push(Snapshot {
                    identity,
                    item,
                    prepared,
                    state,
                });
            }
            ensure!(unchanged(), STOP_MANY);
            if writes > 0 {
                let phrase = format!("PUSH ITEMS {writes} {suffix}");
                let answer = prompt(&format!(
                    "{summary}Stop other writers. Submit {writes} whole items independently. NOT atomic. Earlier writes remain if a later one fails. Type {phrase} (hidden): "
                ))?;
                ensure!(answer.as_slice() == phrase.as_bytes(), STOP_MANY);
            }
            // Recheck the entire selection before clearing a receipt or
            // submitting anything. A bad last item must block the first edit.
            for (g, s) in groups.iter().zip(&items) {
                ensure!(unchanged(), STOP_MANY);
                g.recheck(cli, s)?;
            }
            ensure!(unchanged(), STOP_MANY);
            if let Some(r) = record {
                r.finish(&dir, &path)?;
            }
            for (g, s) in groups.iter().zip(&mut items) {
                let Some(plan) = s.prepared.take() else {
                    continue;
                };
                if !unchanged() || g.recheck(cli, s).is_err() || !unchanged() {
                    break;
                }
                s.state = "unconfirmed";
                if g.submit(cli, (&dir, &path), &s.identity, plan, &source, unchanged)
                    .is_err()
                {
                    break;
                }
                s.state = "verified";
            }
            Ok(self.report(&items, verify, recovering.map(|i| i + 1)))
        };
        perform().map_err(|_| anyhow::anyhow!(if missing(home) { STOP_MANY } else { PENDING }))
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(verify: bool, args: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(STOP_MANY))?;
    let many = Many::new(&config, args).map_err(|_| anyhow::anyhow!(STOP_MANY))?;
    let cli = client::Op::local(&args[2]).map_err(|_| anyhow::anyhow!(STOP_MANY))?;
    let report = many.execute(
        &cli,
        &cli.home,
        verify,
        || Ok(load(&args[1])?),
        || active().is_ok_and(|c| c.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    ensure!(
        report["complete"] == true,
        "Selection incomplete. Inspect each position. Use op-verify-many before resuming. No automatic rollback or retry."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
