//! Explicit, reference-only counterpart to ShipKey pull's primary file and
//! .envrc. No overwrite or automatic rollback. A matching first file makes
//! a partial operation resumable without a journal containing references.
use super::*;
use sha2::{Digest, Sha256};

const FAIL: &str = "Reference set not confirmed. Check the selected fields, inventory, target, digest and both private files. A partial write may remain. Inspect before retrying. No existing file is replaced.";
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
fn digest(parts: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"devkey.pull-set.v1\0");
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    format!("{:x}", hash.finalize())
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
    let primary = target(env)?;
    let (config, backend) = active()?;
    ensure!(backend == Backend::Op, FAIL);
    let expected = plan(&config, backend, env)?;
    // The same explicit allowlist, including all shell restrictions, applies
    // to both outputs. The inventory must still cover the entire project.
    let rc = envrc::script(&expected, fields)?;
    let mut selected = BTreeMap::new();
    for key in fields {
        let item = expected.assignments.get(key.as_str()).context(FAIL)?;
        selected.insert(key.as_str(), item.clone());
    }
    let bytes = render(
        config["vault"].as_str().context(FAIL)?,
        config["project"].as_str().context(FAIL)?,
        env,
        backend,
        &selected,
    )?;
    let hash = digest(&[
        env.as_bytes(),
        &[from_cli as u8],
        &expected.bytes,
        primary.as_bytes(),
        &bytes,
        RC.as_bytes(),
        &rc,
    ]);
    ensure!(pin.is_none_or(|p| *p == hash), FAIL);
    let inventory = review::read_inventory(&config, backend, env, &expected, from_cli)?;
    ensure!(
        inventory.unmatched.is_empty() && inventory.report["additionalEntries"] == 0,
        FAIL
    );

    let inspect = || -> Result<[bool; 2]> {
        ensure!(active()?.0 == config && target(env)? == primary, FAIL);
        let present = [matches(&primary, &bytes)?, matches(RC, &rc)?];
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
    let complete = after == [true, true];
    Ok((
        json!({
            "target":primary, "secondary":RC, "sha256":hash, "fields":selected.len(),
            "primaryPresent":after[0], "envrcPresent":after[1],
            "primaryCreated":apply && !before[0], "envrcCreated":apply && !before[1],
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
