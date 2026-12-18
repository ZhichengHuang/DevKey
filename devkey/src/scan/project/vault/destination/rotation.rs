//! Operator checklist based on ShipKey 5f0f7d6 commands/rotate.ts.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Only name inventories and local receipts. No upstream credentials,
//! provider calls, automatic revocation or proof of a successful deployment.
use super::*;
#[cfg(any(test, target_os = "macos"))]
mod link;
use crate::policy::digest;
#[cfg(any(test, target_os = "macos"))]
pub(in crate::scan::project::vault) use link::Link;
use serde::Deserialize;
use std::path::Path;

const JOURNAL: &str = ".devkey-rotation.json";
const INVALID_ROTATION: &str = "Check the field, environment, rotation config and every target mapping. Use --manual for a separate manual replacement.";
const STALE: &str = "Check the private rotation record, project, mode and configuration. Preserve any existing record. No automatic recovery or remote changes.";
const STEP: &str = "Unexpected or repeated rotation step. Recheck the run and remaining steps. For target steps supply a complete name inventory.";

struct Destination {
    #[cfg(any(test, target_os = "macos"))]
    dest: String,
    kind: Target,
    index: usize,
    positions: Vec<usize>,
    names: Vec<String>,
}

struct Scope {
    backend: Backend,
    immediate: bool,
    admin: bool,
    account: bool,
    binding: String,
    targets: Vec<Destination>,
}

fn spec(config: &Value, plan: &Plan<'_>, field: &str, manual: bool) -> Result<(bool, bool, bool)> {
    ensure!(plan.assignments.contains_key(field), INVALID_ROTATION);
    let Some(spec) = config["rotation"].get(field) else {
        ensure!(manual, INVALID_ROTATION);
        return Ok((false, false, false));
    };
    ensure!(
        spec.as_object().is_some_and(|m| m
            .keys()
            .all(|k| matches!(k.as_str(), "rotator" | "options" | "admin_field"))),
        INVALID_ROTATION
    );
    let cloud = match spec["rotator"].as_str() {
        Some("manual") => false,
        Some("cloudflare") => true,
        _ => bail!(INVALID_ROTATION),
    };
    let admin = if let Some(v) = spec.get("admin_field") {
        let key = v.as_str().context(INVALID_ROTATION)?;
        ensure!(
            cloud && key != field && plan.assignments.contains_key(key),
            INVALID_ROTATION
        );
        true
    } else {
        false
    };
    let mut account = false;
    if let Some(options) = spec.get("options") {
        for (k, v) in options.as_object().context(INVALID_ROTATION)? {
            let option = v.as_str().context(INVALID_ROTATION)?;
            match k.as_str() {
                "account_id" if cloud => {
                    ensure!(
                        option.len() == 32 && option.bytes().all(|c| c.is_ascii_hexdigit()),
                        INVALID_ROTATION
                    );
                    account = true;
                }
                // Opaque metadata only. Never print, fetch or open these links.
                "guide_url" | "revoke_url" if option.starts_with("https://") => (),
                _ => bail!(INVALID_ROTATION),
            }
        }
    }
    Ok((cloud && !manual, admin && !manual, account && !manual))
}

fn scope(config: &Value, backend: Backend, env: &str, field: &str, manual: bool) -> Result<Scope> {
    let plan = plan(config, backend, env)?;
    let (immediate, admin, account) = spec(config, &plan, field, manual)?;
    let mut targets = Vec::new();
    for entry in configured(config, backend, env, &plan)? {
        let selection = entry.selection;
        let mut positions = Vec::new();
        let mut names = Vec::new();
        for (pos, (source, name)) in selection.sources.iter().zip(selection.names).enumerate() {
            if source == field {
                positions.push(pos + 1);
                names.push(name)
            }
        }
        if !names.is_empty() {
            targets.push(Destination {
                #[cfg(any(test, target_os = "macos"))]
                dest: entry.dest.to_owned(),
                kind: entry.target,
                index: entry.index,
                positions,
                names,
            })
        }
    }
    let dir = fs::metadata(".")?;
    let binding = digest(&serde_json::to_vec(&(
        "devkey.rotation.v1",
        dir.dev(),
        dir.ino(),
        config,
        env,
        field,
        manual,
    ))?);
    Ok(Scope {
        backend,
        immediate,
        admin,
        account,
        binding,
        targets,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    run: String,
    binding: String,
    steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reviewed_sync: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    journal: Journal,
    checksum: String,
}

impl Scope {
    fn sync_positions(&self) -> usize {
        self.targets.iter().map(|t| t.names.len()).sum()
    }

    // GitHub supplies per-name metadata. Updating one Worker binding
    // changes the deployment tracked by all bindings on that script.
    fn supports_link(&self) -> bool {
        self.backend == Backend::Op
            && !self.immediate
            && (2..=8).contains(&self.sync_positions())
            && self.targets.iter().all(|t| {
                t.kind == Target::GitHub
                    || t.names
                        .iter()
                        .map(|n| n.to_ascii_uppercase())
                        .collect::<BTreeSet<_>>()
                        .len()
                        == t.names.len()
            })
    }

    fn next(&self, steps: &[String]) -> Vec<String> {
        if steps.is_empty() {
            return vec![
                if self.immediate {
                    "rolled-and-saved"
                } else {
                    "saved"
                }
                .into(),
            ];
        }
        let remaining: Vec<_> = (1..=self.targets.len())
            .map(|i| format!("target-{i}"))
            .filter(|id| !steps.contains(id))
            .collect();
        if !remaining.is_empty() {
            return remaining;
        }
        if !steps.iter().any(|s| s == "tested") {
            return vec!["tested".into()];
        }
        if !self.immediate && !steps.iter().any(|s| s == "retired") {
            return vec!["retired".into()];
        }
        vec![]
    }

    fn journal(&self) -> Result<Option<Journal>> {
        match fs::symlink_metadata(JOURNAL) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(m) if m.is_file() => (),
            _ => bail!(STALE),
        }
        let data = load(JOURNAL)?;
        ensure!(data.mode == 0o600, STALE);
        let record: Record = serde_json::from_slice(&data.bytes)?;
        let j = record.journal;
        ensure!(
            record.version == if j.reviewed_sync.is_some() { 2 } else { 1 }
                && record.checksum == digest(&serde_json::to_vec(&j)?)
                && j.binding == self.binding
                && uuid::Uuid::parse_str(&j.run)?.to_string() == j.run
                && j.steps.len() <= self.targets.len() + 3,
            STALE
        );
        if let Some(run) = &j.reviewed_sync {
            ensure!(
                uuid::Uuid::parse_str(run)?.to_string() == *run
                    && self.supports_link()
                    && j.steps.len() >= self.targets.len() + 1,
                STALE
            );
        }
        for (i, step) in j.steps.iter().enumerate() {
            ensure!(self.next(&j.steps[..i]).contains(step), STALE)
        }
        Ok(Some(j))
    }

    fn report(&self, journal: Option<&Journal>) -> Value {
        let steps = journal.map_or(&[][..], |j| j.steps.as_slice());
        let targets: Vec<_> = self
            .targets
            .iter()
            .enumerate()
            .map(|(i, target)| {
                let step = format!("target-{}", i + 1);
                let kind = match target.kind {
                    Target::GitHub => "github",
                    Target::Worker => "cloudflare",
                };
                json!({
                    "kind": kind, "destinationPosition": target.index,
                    "namePositions": target.positions, "recorded": steps.contains(&step),
                    "step": step
                })
            })
            .collect();
        let next = if journal.is_none() {
            vec!["start".into()]
        } else {
            self.next(steps)
        };
        let mut report = json!({
            "backend": self.backend.name(),
            "rotator": if self.immediate { "cloudflare" } else { "manual" },
            "accountScope": self.account, "adminField": self.admin,
            "oldValueInvalidatedOnRoll": self.immediate,
            "syncLayout":{"positions":self.sync_positions(),"supported":self.supports_link()},
            "targets": targets, "run": journal.map(|j| &j.run), "recorded": steps,
            "next": next, "checklistComplete": next.is_empty(),
            "operatorReported": true, "valuesVerified": false,
            "remoteChangedByDevKey": false
        });
        if let Some(run) = journal.and_then(|j| j.reviewed_sync.as_ref()) {
            report["reviewedSync"] = json!(run);
            report["targetEvidence"] = json!("reviewed-metadata");
        }
        report
    }
}

fn persist(journal: Journal, first: bool) -> Result<()> {
    let checksum = digest(&serde_json::to_vec(&journal)?);
    let data = serde_json::to_vec(&Record {
        version: if journal.reviewed_sync.is_some() {
            2
        } else {
            1
        },
        journal,
        checksum,
    })?;
    if first {
        publish_private(JOURNAL, &data)
    } else {
        crate::storage::write(Path::new("."), JOURNAL, &data)
    }
}

pub(in crate::scan::project::vault) fn run(env: &str, field: &str, args: &[String]) -> Result<()> {
    let manual = args.first().is_some_and(|s| s == "--manual");
    let args = &args[usize::from(manual)..];
    let (config, backend) = active().map_err(|_| anyhow::anyhow!(INVALID_ROTATION))?;
    let plan = scope(&config, backend, env, field, manual)
        .map_err(|_| anyhow::anyhow!(INVALID_ROTATION))?;
    let read = || plan.journal().map_err(|_| anyhow::anyhow!(STALE));
    // Keep the lock through readback, but release it before writing to a pipe.
    let guard = match args {
        [] => None,
        [start] if start == "start" => {
            let dir = File::open(".")?;
            dir.try_lock().map_err(|_| anyhow::anyhow!(STALE))?;
            ensure!(
                read()?.is_none() && active().ok().is_some_and(|v| v.0 == config),
                STALE
            );
            persist(
                Journal {
                    run: devkey::random(),
                    binding: plan.binding.clone(),
                    steps: vec![],
                    reviewed_sync: None,
                },
                true,
            )
            .map_err(|_| anyhow::anyhow!(STALE))?;
            Some(dir)
        }
        [verb, run] if verb == "archive" => {
            let dir = File::open(".")?;
            dir.try_lock().map_err(|_| anyhow::anyhow!(STALE))?;
            let journal = read()?.context(STALE)?;
            ensure!(
                &journal.run == run && plan.next(&journal.steps).is_empty(),
                STEP
            );
            ensure!(active().ok().is_some_and(|v| v.0 == config), STALE);
            // Use the validated UUID from the receipt. Never accept a path.
            let archive = format!(".devkey-rotation-{}.json", journal.run);
            rustix::fs::renameat_with(
                &dir,
                JOURNAL,
                &dir,
                &archive,
                rustix::fs::RenameFlags::NOREPLACE,
            )
            .map_err(|_| {
                anyhow::anyhow!("Could not archive without replacement. Inspect existing records.")
            })?;
            dir.sync_all()
                .context("Record moved but directory sync failed. Check both paths.")?;
            drop(dir);
            let mut report = plan.report(Some(&journal));
            report["archived"] = json!(true);
            println!("{report}");
            return Ok(());
        }
        [verb, run, step] if verb == "record" => {
            // A prerequisite is recorded before the potentially slow pipe.
            // Recheck after reading it. Never lock a directory waiting for I/O.
            let validate = |j: &Journal| -> Result<()> {
                ensure!(&j.run == run && plan.next(&j.steps).contains(step), STEP);
                Ok(())
            };
            let before = read()?.context(STALE)?;
            validate(&before)?;
            if let Some(id) = step.strip_prefix("target-") {
                let index = id
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .context(STEP)?;
                let target = plan.targets.get(index).context(STEP)?;
                let inventory = target
                    .kind
                    .inventory()
                    .map_err(|_| anyhow::anyhow!(INPUT))?;
                ensure!(target.names.iter().all(|n| inventory.contains(n)), STEP)
            }
            let dir = File::open(".")?;
            dir.try_lock().map_err(|_| anyhow::anyhow!(STALE))?;
            let mut journal = read()?.context(STALE)?;
            validate(&journal)?;
            ensure!(active().ok().is_some_and(|v| v.0 == config), STALE);
            journal.steps.push(step.clone());
            persist(journal, false).map_err(|_| anyhow::anyhow!(STALE))?;
            Some(dir)
        }
        _ => bail!(USAGE),
    };
    let journal = read()?;
    ensure!(guard.is_none() || journal.is_some(), STALE);
    ensure!(active().ok().is_some_and(|v| v.0 == config), STALE);
    drop(guard);
    println!("{}", plan.report(journal.as_ref()));
    Ok(())
}
