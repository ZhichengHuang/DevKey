//! Explicit, reference-only counterpart to ShipKey pull's primary file and
//! .envrc. No overwrite or automatic rollback. A matching first file makes
//! a partial operation resumable without a journal containing references.
use super::*;
use sha2::{Digest, Sha256};

const FAIL: &str = "Reference set not confirmed. Check the selected fields or blank template, inventory, target, digest and selected private files. A partial write may remain. Inspect before retrying. No existing file is replaced.";
const RC: &str = ".envrc";

fn matches(path: &str, expected: &[u8]) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
        Ok(_) => {
            let file = load(path)?;
            ensure!(
                file.mode == 0o600 && file.bytes.as_slice() == expected,
                FAIL
            );
            Ok(true)
        }
    }
}

// Length framing keeps the file names, two renderers, full inventory scope
// and input format inseparable. Do not hash user files or any vault values.
fn digest(parts: &[&[u8]], with_rc: bool) -> String {
    let mut hash = Sha256::new();
    if with_rc {
        hash.update(b"devkey.pull-set.v1\0");
    } else {
        hash.update(b"devkey.pull-set.primary.v1\0");
    }
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    format!("{:x}", hash.finalize())
}

pub(super) fn render_pair(
    config: &Value,
    expected: &Plan<'_>,
    env: &str,
    fields: &[String],
) -> Result<(Zeroizing<Vec<u8>>, Vec<u8>)> {
    // The same explicit allowlist, including all shell restrictions, applies
    // to both outputs. The inventory must still cover the entire project.
    let rc = envrc::script(expected, fields)?;
    let mut selected = BTreeMap::new();
    for key in fields {
        let item = expected.assignments.get(key.as_str()).context(FAIL)?;
        selected.insert(key.as_str(), item.clone());
    }
    let bytes = render(
        config["vault"].as_str().context(FAIL)?,
        config["project"].as_str().context(FAIL)?,
        env,
        Backend::Op,
        &selected,
    )?;
    Ok((bytes, rc))
}

fn process(action: &str, env: &str, args: &[String]) -> Result<(Value, bool)> {
    let (args, from_cli) = match args {
        [rest @ .., flag] if flag == "--shipkey-list" => (rest, true),
        _ => (args, false),
    };
    let (pin, fields) = match (action, args) {
        ("pull-set-plan", fields) => (None, fields),
        ("pull-set" | "pull-set-check", [pin, fields @ ..]) => (Some(pin), fields),
        _ => bail!(FAIL),
    };
    let (fields, with_rc) = match fields {
        [rest @ .., flag] if flag == "--no-envrc" => (rest, false),
        _ => (fields, true),
    };
    let template = match fields {
        [flag, file] if flag == "--template" => Some((file, review::template_fields(env, file)?)),
        _ => None,
    };
    let fields = template
        .as_ref()
        .map_or(fields, |(_, keys)| keys.as_slice());
    let primary = target(env)?;
    let (config, backend) = active()?;
    ensure!(backend == Backend::Op, FAIL);
    let expected = plan(&config, backend, env)?;
    let (bytes, rc) = render_pair(&config, &expected, env, fields)?;
    let format = [from_cli as u8];
    let mut parts: Vec<&[u8]> = vec![
        env.as_bytes(),
        &format,
        &expected.bytes,
        primary.as_bytes(),
        &bytes,
    ];
    if with_rc {
        parts.extend([RC.as_bytes(), rc.as_slice()]);
    }
    // Preserve explicit-field plans byte for byte. A template plan must
    // identify the same file as well as the same effective selection.
    if let Some((file, _)) = &template {
        parts.extend([b"--template".as_slice(), file.as_bytes()]);
    }
    let hash = digest(&parts, with_rc);
    ensure!(pin.is_none_or(|p| *p == hash), FAIL);
    let inventory = review::read_inventory(&config, backend, env, &expected, from_cli)?;
    ensure!(
        inventory.unmatched.is_empty() && inventory.report["additionalEntries"] == 0,
        FAIL
    );

    let inspect = || -> Result<[bool; 2]> {
        ensure!(active()?.0 == config && target(env)? == primary, FAIL);
        // In primary-only mode never even inspect a user-managed .envrc.
        let present = [matches(&primary, &bytes)?, with_rc && matches(RC, &rc)?];
        if let Some((file, keys)) = &template {
            ensure!(review::template_fields(env, file)? == *keys, FAIL);
        }
        ensure!(target(env)? == primary && active()?.0 == config, FAIL);
        Ok(present)
    };
    let before = inspect()?;
    let apply = action == "pull-set";
    let check = action == "pull-set-check";
    let mut after = before;
    if apply {
        // Publish the shell file last. Recheck both roles before advancing.
        for (i, (name, data)) in [(primary.as_str(), bytes.as_slice()), (RC, rc.as_slice())]
            .into_iter()
            .take(if with_rc { 2 } else { 1 })
            .enumerate()
        {
            if !after[i] {
                ensure!(inspect()? == after, FAIL);
                publish_private(name, data)?;
                after[i] = true;
                ensure!(inspect()? == after, FAIL);
            }
        }
    }
    let complete = after[0] && (!with_rc || after[1]);
    Ok((
        json!({
            "target":primary, "secondary":with_rc.then_some(RC), "templateSelected":template.is_some(), "sha256":hash, "fields":fields.len(),
            "primaryPresent":after[0], "envrcPresent":with_rc.then_some(after[1]),
            "primaryCreated":apply && !before[0], "envrcCreated":apply && with_rc && !before[1],
            "complete":complete, "checked":check && complete,
            "inventoryChecked":true,"vaultNameCompared":!from_cli,
            "referencesOnly":true,"vaultAccessed":false,"valuesVerified":false,"direnvInvoked":false
        }),
        (!apply && !check) || complete,
    ))
}

pub(super) fn run(action: &str, env: &str, args: &[String]) -> Result<()> {
    let (report, ok) = process(action, env, args).map_err(|_| anyhow::anyhow!(FAIL))?;
    println!("{report}");
    ensure!(ok, FAIL);
    Ok(())
}
