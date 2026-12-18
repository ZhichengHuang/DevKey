//! Compare a single explicit, project-bound run with fresh metadata. An
//! archived run is historical evidence, never an assertion it was the last.
use super::*;

#[derive(PartialEq)]
struct Selected {
    journal: Journal,
    archived: bool,
    other_active: Option<Journal>,
}

impl Selected {
    fn find(run: &str) -> Result<Self> {
        ensure!(uuid::Uuid::parse_str(run)?.to_string() == run, STOP);
        let active = read()?;
        let archived = read_file(&format!(".devkey-sync-{run}.json"))?;
        match (active, archived) {
            (Some(j), None) if j.run == run => Ok(Self {
                journal: j,
                archived: false,
                other_active: None,
            }),
            (other_active, Some(j))
                if j.run == run && !other_active.as_ref().is_some_and(|x| x.run == run) =>
            {
                Ok(Self {
                    journal: j,
                    archived: true,
                    other_active,
                })
            }
            _ => bail!(STOP),
        }
    }

    fn report(&self) -> Value {
        let mut r = self.journal.report();
        r["archived"] = json!(self.archived);
        r["abandoned"] = json!(self.archived && !self.journal.done());
        r["otherActiveRun"] = json!(self.other_active.is_some());
        if self.archived {
            r["next"] = Value::Null;
        }
        r
    }
}

pub(super) fn status(run: &str) -> Result<Value> {
    let _guard = lock()?;
    Ok(Selected::find(run)?.report())
}

impl Scope<'_> {
    pub(super) fn review(
        &self,
        run: &str,
        op: &impl Editor,
        record_rotation: Option<&str>,
        mut inspect: impl FnMut(&Selection) -> Result<Option<Observation>>,
    ) -> Result<Value> {
        let selected = {
            let _guard = lock()?;
            Selected::find(run)?
        };
        let j = &selected.journal;
        ensure!(
            self.unchanged() && self.binding == j.binding && self.matches_scope(j),
            STOP
        );

        let link = if let Some(id) = record_rotation {
            let link = j.rotation.as_ref().context(STOP)?;
            ensure!(!selected.archived && j.done() && link.run == id, STOP);
            link.unchanged()?;
            Some(link)
        } else {
            None
        };
        // Never call read_item. A user/version mismatch does not prove that a
        // particular field changed. Fail if inventory cannot identify the item.
        let id = locate(op, &self.target, self.item_id)?;
        let source_matches = source(&id)? == j.source;
        let mut report = selected.report();
        let mut attention = !j.done() || !source_matches || selected.other_active.is_some();
        for (i, (entry, t)) in self.entries.iter().zip(&j.targets).enumerate() {
            ensure!(self.unchanged(), STOP);
            let observation = inspect(entry)?;
            let recorded = i < j.completed;
            let uncertain = j.pending && i == j.completed;
            // Every later confirmed write on this Worker supersedes the
            // deployment, while preserving every other name and type.
            let latest = if entry.kind == "cloudflare" {
                self.entries[..j.completed]
                    .iter()
                    .rposition(|other| other.kind == entry.kind && other.args[2] == entry.args[2])
            } else {
                None
            };
            if let Some(last) = latest.filter(|last| *last != i) {
                report["targets"][i]["deploymentReceiptPosition"] = json!(last + 1);
            }
            let state = match observation {
                None => "unavailable",
                Some(_) if uncertain => "uncertain",
                Some(v) if recorded && !v.exists => "missing",
                Some(v) if latest.is_some_and(|last| last != i) => {
                    let last = latest.context(STOP)?;
                    let matches = j.targets[last]
                        .receipt
                        .as_ref()
                        .is_some_and(|r| *r == v.fingerprint);
                    match (recorded, matches) {
                        (true, true) => "matches-latest-deployment",
                        (true, false) => "changed",
                        (false, true) => "matches-prior-deployment",
                        (false, false) => "changed-before-send",
                    }
                }
                Some(v) if recorded => match t.receipt.as_ref() {
                    None => "no-receipt",
                    Some(expected) if *expected == v.fingerprint => "matches-receipt",
                    Some(_) => "changed",
                },
                Some(v) if v.fingerprint == t.state => "matches-preflight",
                Some(_) => "changed-before-send",
            };
            attention |= !matches!(state, "matches-receipt" | "matches-latest-deployment");
            report["targets"][i]["comparison"] = json!(state);
        }
        ensure!(locate(op, &self.target, self.item_id)? == id, STOP);
        let _guard = lock()?;
        ensure!(self.unchanged() && Selected::find(run)? == selected, STOP);
        if let Some(link) = link {
            link.unchanged()?;
            if !attention {
                link.record(
                    self.config,
                    self.env,
                    self.target.field,
                    &j.run,
                    &self.mappings(),
                )?;
            }
            report["rotationRecorded"] = json!(!attention);
        }
        report["sourceMetadata"] = json!(if source_matches {
            "unchanged"
        } else {
            "changed"
        });
        report["attentionRequired"] = json!(attention);
        report["valuesRead"] = json!(false);
        report["submitted"] = json!(false);
        // No review can authorize the next write or clear an uncertain state.
        report["next"] = Value::Null;
        Ok(report)
    }
}

#[cfg(target_os = "macos")]
pub(super) fn dispatch(
    run: &str,
    record_rotation: Option<&str>,
    params: &[String],
) -> Result<Value> {
    let (config, _) = active()?;
    let scope = Scope::new(&config, params)?;
    let op = client::Op::local(scope.target.account)?;
    scope.review(run, &op, record_rotation, |entry| match entry.kind {
        "github" => github::review(&config, &entry.args),
        "cloudflare" => worker::review(&config, &entry.args),
        _ => bail!(STOP),
    })
}
