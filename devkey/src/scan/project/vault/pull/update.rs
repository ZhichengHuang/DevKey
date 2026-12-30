//! Update an exact set of reference-only files. Stage and verify all
//! replacements before the first exchange. The project and its private
//! recovery directory are the journal, including after an interrupted undo.
use super::*;
use crate::scan::project::vault::exchange::{
    Identity, Locations, SEAL, create, identified, inode, read,
};
use sha2::{Digest, Sha256};
use std::path::Path;

const FAIL: &str = "Reference update not verified. Check all selected files, current and previous mappings, selection, inventory format, private recovery directory and reviewed digest. An exchange may have completed. Keep the recovery files and use pull-update-status before continuing.";
const VARS: &str = ".dev.vars";

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Original,
    // A sealed set with exactly the first n replacements in the project.
    Staged(usize),
}

impl Phase {
    fn name(self, count: usize) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Staged(0) => "prepared",
            Self::Staged(n) if n == count => "updated",
            Self::Staged(1) => "primaryUpdated",
            Self::Staged(_) => "devVarsUpdated",
        }
    }
}

struct Target<'a> {
    name: &'a str,
    staged: &'static str,
    old: &'a [u8],
    new: &'a [u8],
}

struct Update<'a> {
    paths: Locations<'a>,
    files: Vec<Target<'a>>,
    scope: Sha256,
}

fn seal(pin: &str, replacements: &[Identity]) -> Result<[u8; 32]> {
    let payload = serde_json::to_vec(&("devkey.pull.update.staged.v1", pin, replacements))?;
    Ok(Sha256::digest(payload).into())
}

impl Update<'_> {
    // Require an empty directory or exactly one sealed version per file.
    // No project file is exchanged during initial staging.
    fn staged(&self) -> Result<bool> {
        self.paths.validate()?;
        let mut count = 0;
        for entry in Dir::read_from(&self.paths.recovery)? {
            let entry = entry?;
            match entry.file_name().to_str()? {
                "." | ".." => (),
                name if name == SEAL || self.files.iter().any(|f| f.staged == name) => count += 1,
                _ => bail!(FAIL),
            }
        }
        ensure!(count == 0 || count == self.files.len() + 1, FAIL);
        Ok(count != 0)
    }

    fn inspect(&self) -> Result<(Phase, String)> {
        let staged = self.staged()?;
        let mut originals = Vec::new();
        let mut replacements = Vec::new();
        let mut applied = 0;
        for (i, file) in self.files.iter().enumerate() {
            let (local, id) = identified(&self.paths.project, file.name)?;
            if !staged {
                ensure!(local.as_slice() == file.old, FAIL);
                originals.push(id);
                continue;
            }
            let (other, backup_id) = identified(&self.paths.recovery, file.staged)?;
            if local.as_slice() == file.old && other.as_slice() == file.new {
                originals.push(id);
                replacements.push(backup_id);
            } else {
                // Both forward and reverse exchanges must leave a prefix.
                ensure!(
                    i == applied && local.as_slice() == file.new && other.as_slice() == file.old,
                    FAIL
                );
                originals.push(backup_id);
                replacements.push(id);
                applied += 1;
            }
        }
        let phase = if staged {
            Phase::Staged(applied)
        } else {
            Phase::Original
        };
        let mut hash = self.scope.clone();
        hash.update(serde_json::to_vec(&originals)?);
        let pin = format!("{:x}", hash.finalize());
        if staged {
            ensure!(
                read(&self.paths.recovery, SEAL)?.as_slice() == seal(&pin, &replacements)?,
                FAIL
            );
        }
        ensure!(self.staged()? == staged, FAIL);
        Ok((phase, pin))
    }

    fn stage(&self, pin: &str) -> Result<()> {
        let recovery = &self.paths.recovery;
        let mut ids = Vec::new();
        for file in &self.files {
            create(recovery, file.staged, file.new)?;
            let (contents, id) = identified(recovery, file.staged)?;
            ensure!(contents.as_slice() == file.new, FAIL);
            ids.push(id);
        }
        create(recovery, SEAL, &seal(pin, &ids)?)?;
        recovery.sync_all()?;
        Ok(())
    }

    fn change(
        &self,
        from: Phase,
        pin: &str,
        undo: bool,
        current: impl Fn() -> Result<()>,
    ) -> Result<Phase> {
        let mut phase = from;
        loop {
            current()?;
            let (actual, digest) = self.inspect()?;
            ensure!(actual == phase && digest == pin, FAIL);
            current()?;
            let (index, next) = match (undo, phase) {
                (false, Phase::Original) => {
                    self.stage(pin)?;
                    phase = Phase::Staged(0);
                    continue;
                }
                (true, Phase::Original) => bail!(FAIL),
                (true, Phase::Staged(0)) => return Ok(phase),
                (true, Phase::Staged(n)) => (n - 1, Phase::Staged(n - 1)),
                (false, Phase::Staged(n)) if n == self.files.len() => return Ok(phase),
                (false, Phase::Staged(n)) => (n, Phase::Staged(n + 1)),
            };
            let file = &self.files[index];
            self.paths.swap(file.name, file.staged)?;
            phase = next;
        }
    }
}

fn process(action: &str, env: &str, args: &[String]) -> Result<Value> {
    let (args, from_cli) = match args {
        [rest @ .., flag] if flag == "--shipkey-list" => (rest, true),
        _ => (args, false),
    };
    let preview = action == "pull-update-plan";
    let update = action == "pull-update";
    let undo = action == "pull-update-undo";
    let (requested, args) = if preview {
        (None, args)
    } else {
        let (pin, rest) = args.split_first().context(FAIL)?;
        (Some(pin), rest)
    };
    let (dir, selection) = args.split_first().context(FAIL)?;
    let (selection, with_vars, with_rc) = match selection {
        [fields @ .., vars, rc] if vars == "--with-dev-vars" && rc == "--no-envrc" => {
            (fields, true, false)
        }
        [fields @ .., vars] if vars == "--with-dev-vars" => (fields, true, true),
        _ => (selection, false, true),
    };
    let (template, mut fields) = match selection {
        [flag, file] if flag == "--template" => (Some(file), review::template_fields(env, file)?),
        _ => (None, selection.to_vec()),
    };
    fields.sort();
    let primary = target(env)?;
    // As in ShipKey, the unsuffixed companion only follows an ordinary
    // .env primary. Never create it or write it for a Wrangler project.
    ensure!(!with_vars || primary.starts_with(".env."), FAIL);
    let paths = Locations::open(Path::new("."), Path::new(dir), &primary)?;
    let (config, backend) = active()?;
    let previous = merge::Previous::read()?;
    ensure!(
        backend == Backend::Op && previous["project"] == config["project"],
        FAIL
    );
    let old = plan(&previous, backend, env)?;
    let new = plan(&config, backend, env)?;
    let (old_file, old_rc) = set::render_pair(&previous, &old, env, &fields)?;
    let (new_file, new_rc) = set::render_pair(&config, &new, env, &fields)?;
    ensure!(old_file != new_file && old_rc != new_rc, FAIL);
    // Match the one-based, full-inventory numbering of pull-merge.
    let mut selected = Vec::new();
    let mut refreshed = Vec::new();
    for (i, (field, item)) in new.assignments.iter().enumerate() {
        if fields.binary_search_by(|s| s.as_str().cmp(*field)).is_ok() {
            selected.push(i + 1);
            if previous["vault"] != config["vault"] || old.assignments.get(field) != Some(item) {
                refreshed.push(i + 1);
            }
        }
    }
    ensure!(
        selected.len() == fields.len() && !refreshed.is_empty(),
        FAIL
    );
    let mut files = vec![Target {
        name: &primary,
        staged: "DevKey.primary",
        old: &old_file,
        new: &new_file,
    }];
    if with_vars {
        files.push(Target {
            name: VARS,
            staged: "DevKey.vars",
            old: &old_file,
            new: &new_file,
        });
    }
    if with_rc {
        files.push(Target {
            name: envrc::FILE,
            staged: "DevKey.envrc",
            old: &old_rc,
            new: &new_rc,
        });
    }
    let mut scope = Sha256::new();
    // Preserve the v1 digest byte-for-byte for outstanding two-file
    // recoveries. Bind the ordered destination list for the new modes.
    if with_vars {
        let names: Vec<_> = files.iter().map(|file| file.name).collect();
        scope.update(serde_json::to_vec(&("devkey.pull.update.vars.v1", names))?);
    }
    scope.update(serde_json::to_vec(&(
        "devkey.pull.update.v1",
        env,
        &primary,
        files[1].name,
        from_cli,
        template,
        &fields,
        inode(&paths.project)?,
        inode(&paths.recovery)?,
    ))?);
    // Bind only validated reference renderings, never local user values.
    for part in [&old.bytes[..], &new.bytes] {
        scope.update(Sha256::digest(part));
    }
    for file in &files {
        scope.update(Sha256::digest(file.old));
        scope.update(Sha256::digest(file.new));
    }
    let set = Update {
        paths,
        files,
        scope,
    };
    if preview || update {
        let inventory = review::read_inventory(&config, backend, env, &new, from_cli)?;
        ensure!(
            inventory.unmatched.is_empty() && inventory.report["additionalEntries"] == 0,
            FAIL
        );
    }
    // Reading a pipe must not monopolize either directory lock.
    set.paths.project.try_lock()?;
    set.paths.recovery.try_lock()?;
    let current = || {
        ensure!(
            target(env)? == primary
                && active()?.0 == config
                && merge::Previous::read()? == previous,
            FAIL
        );
        if let Some(file) = template {
            ensure!(review::template_fields(env, file)? == fields, FAIL);
        }
        Ok(())
    };
    current()?;
    let (before, pin) = set.inspect()?;
    ensure!(
        requested.is_none_or(|s| *s == pin) && (!preview || before == Phase::Original),
        FAIL
    );
    let after = if update || undo {
        set.change(before, &pin, undo, current)?
    } else {
        before
    };
    current()?;
    let (confirmed, digest) = set.inspect()?;
    ensure!(after == confirmed && pin == digest, FAIL);
    let count = set.files.len();
    let mut report = json!({
        "target":primary, "secondary":set.files[1].name, "sha256":pin,
        "fields":fields.len(), "templateSelected":template.is_some(),
        "selectedPositions":selected, "refreshPositions":refreshed,
        "vaultNameCompared":(preview || update) && !from_cli,
        "before":before.name(count), "phase":after.name(count), "complete":after == Phase::Staged(count),
        "changed":before != after, "restored":undo && after == Phase::Staged(0),
        "inventoryChecked":preview || update, "referencesOnly":true,
        "vaultAccessed":false,"valuesVerified":false,"direnvInvoked":false
    });
    if with_vars {
        report["tertiary"] = json!(set.files.get(2).map(|file| file.name));
    }
    Ok(report)
}

pub(super) fn run(action: &str, env: &str, args: &[String]) -> Result<()> {
    let report = process(action, env, args).map_err(|_| anyhow::anyhow!(FAIL))?;
    println!("{report}");
    Ok(())
}
