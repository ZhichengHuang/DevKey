//! Update one exact reference-only pull-set pair. Stage and verify both
//! replacements before the first exchange. The project and its private
//! recovery directory are the journal, including after an interrupted undo.
use super::*;
use crate::scan::project::vault::exchange::{
    Identity, Locations, SEAL, create, identified, inode, read,
};
use sha2::{Digest, Sha256};
use std::path::Path;

const FAIL: &str = "Reference update not verified. Check both generated files, current and previous mappings, selection, inventory format, private recovery directory and reviewed digest. An exchange may have completed. Keep the recovery files and use pull-update-status before continuing.";
const STAGED: [&str; 2] = ["DevKey.primary", "DevKey.envrc"];

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Original,
    Prepared,
    Primary,
    Updated,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Prepared => "prepared",
            Self::Primary => "primaryUpdated",
            Self::Updated => "updated",
        }
    }
}

struct Pair<'a> {
    paths: Locations<'a>,
    old: [&'a [u8]; 2],
    new: [&'a [u8]; 2],
    scope: Sha256,
}

fn seal(pin: &str, replacements: &[Identity; 2]) -> Result<[u8; 32]> {
    let payload = serde_json::to_vec(&("devkey.pull.update.staged.v1", pin, replacements))?;
    Ok(Sha256::digest(payload).into())
}

impl Pair<'_> {
    fn names(&self) -> [&str; 2] {
        [self.paths.file, envrc::FILE]
    }

    // Empty or exactly the sealed three files. Interrupted staging cannot
    // authorize either exchange and never requires rolling back project files.
    fn staged(&self) -> Result<bool> {
        self.paths.validate()?;
        let mut count = 0;
        for entry in Dir::read_from(&self.paths.recovery)? {
            let entry = entry?;
            match entry.file_name().to_str()? {
                "." | ".." => (),
                name if name == SEAL || STAGED.contains(&name) => count += 1,
                _ => bail!(FAIL),
            }
        }
        ensure!(matches!(count, 0 | 3), FAIL);
        Ok(count == 3)
    }

    fn inspect(&self) -> Result<(Phase, String)> {
        let staged = self.staged()?;
        let mut originals = [(0, 0); 2];
        let mut replacements = [(0, 0); 2];
        let mut applied = [false; 2];
        for (i, name) in self.names().iter().enumerate() {
            let (local, id) = identified(&self.paths.project, name)?;
            if !staged {
                ensure!(local.as_slice() == self.old[i], FAIL);
                originals[i] = id;
                continue;
            }
            let (other, backup_id) = identified(&self.paths.recovery, STAGED[i])?;
            if local.as_slice() == self.old[i] && other.as_slice() == self.new[i] {
                originals[i] = id;
                replacements[i] = backup_id;
            } else {
                ensure!(
                    local.as_slice() == self.new[i] && other.as_slice() == self.old[i],
                    FAIL
                );
                originals[i] = backup_id;
                replacements[i] = id;
                applied[i] = true;
            }
        }
        let phase = match applied {
            [false, false] if !staged => Phase::Original,
            [false, false] => Phase::Prepared,
            [true, false] => Phase::Primary,
            [true, true] => Phase::Updated,
            [false, true] => bail!(FAIL),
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
        let mut ids = [(0, 0); 2];
        for (i, name) in STAGED.iter().enumerate() {
            create(recovery, name, self.new[i])?;
            let (contents, id) = identified(recovery, name)?;
            ensure!(contents.as_slice() == self.new[i], FAIL);
            ids[i] = id;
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
                    phase = Phase::Prepared;
                    continue;
                }
                (false, Phase::Prepared) => (0, Phase::Primary),
                (false, Phase::Primary) => (1, Phase::Updated),
                (true, Phase::Updated) => (1, Phase::Primary),
                (true, Phase::Primary) => (0, Phase::Prepared),
                (false, Phase::Updated) | (true, Phase::Prepared) => return Ok(phase),
                (true, Phase::Original) => bail!(FAIL),
            };
            self.paths.swap(self.names()[index], STAGED[index])?;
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
    let (template, mut fields) = match selection {
        [flag, file] if flag == "--template" => (Some(file), review::template_fields(env, file)?),
        _ => (None, selection.to_vec()),
    };
    fields.sort();
    let primary = target(env)?;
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
    let mut scope = Sha256::new();
    scope.update(serde_json::to_vec(&(
        "devkey.pull.update.v1",
        env,
        &primary,
        envrc::FILE,
        from_cli,
        template,
        &fields,
        inode(&paths.project)?,
        inode(&paths.recovery)?,
    ))?);
    // Bind only validated reference renderings, never local user values.
    for part in [
        &old.bytes[..],
        &new.bytes,
        &old_file,
        &new_file,
        &old_rc,
        &new_rc,
    ] {
        scope.update(Sha256::digest(part));
    }
    let pair = Pair {
        paths,
        old: [&old_file, &old_rc],
        new: [&new_file, &new_rc],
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
    pair.paths.project.try_lock()?;
    pair.paths.recovery.try_lock()?;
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
    let (before, pin) = pair.inspect()?;
    ensure!(
        requested.is_none_or(|s| *s == pin) && (!preview || before == Phase::Original),
        FAIL
    );
    let after = if update || undo {
        pair.change(before, &pin, undo, current)?
    } else {
        before
    };
    current()?;
    let (confirmed, digest) = pair.inspect()?;
    ensure!(after == confirmed && pin == digest, FAIL);
    Ok(json!({
        "target":primary, "secondary":envrc::FILE, "sha256":pin,
        "fields":fields.len(), "templateSelected":template.is_some(),
        "selectedPositions":selected, "refreshPositions":refreshed,
        "vaultNameCompared":(preview || update) && !from_cli,
        "before":before.name(), "phase":after.name(), "complete":after == Phase::Updated,
        "changed":before != after, "restored":undo && after == Phase::Prepared,
        "inventoryChecked":preview || update, "referencesOnly":true,
        "vaultAccessed":false,"valuesVerified":false,"direnvInvoked":false
    }))
}

pub(super) fn run(action: &str, env: &str, args: &[String]) -> Result<()> {
    let report = process(action, env, args).map_err(|_| anyhow::anyhow!(FAIL))?;
    println!("{report}");
    Ok(())
}
