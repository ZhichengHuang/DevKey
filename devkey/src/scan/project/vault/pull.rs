//! ShipKey 5f0f7d6 src/env-writer.ts detectEnvFile, MIT, Copyright (c)
//! 2026 chekusu, Inc. Only materialize verified placements as references.
use super::*;
use std::io::ErrorKind;
pub(super) mod merge;
mod set;
mod update;

const ERROR: &str = "Check the 1Password configuration, names-only inventory, environment, Wrangler markers and exact target. Existing files are never replaced.";

fn target(env: &str) -> Result<String> {
    ensure!(
        valid_env(env)
            && !matches!(
                env,
                "development" | "production" | "local" | "example" | "template"
            ),
        ERROR
    );
    let mut worker = false;
    for path in ["wrangler.toml", "wrangler.jsonc", "wrangler.json"] {
        match fs::symlink_metadata(path) {
            Ok(m) => {
                ensure!(
                    m.is_file()
                        && m.uid() == crate::uid()
                        && m.nlink() == 1
                        && m.mode() & 0o022 == 0,
                    ERROR
                );
                worker = true;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ => bail!(ERROR),
        }
    }
    let suffix = match env {
        "dev" => "development",
        "prod" => "production",
        other => other,
    };
    Ok(match (worker, env) {
        (true, "dev") => ".dev.vars".to_owned(),
        (true, _) => format!(".dev.vars.{suffix}"),
        _ => format!(".env.{suffix}.local"),
    })
}

fn process(action: &str, env: &str, args: &[String]) -> Result<(Value, bool)> {
    let (args, from_cli) = match args {
        [args @ .., flag] if flag == "--shipkey-list" => (args, true),
        _ => (args, false),
    };
    let path = target(env)?;
    let create = action == "pull-refs";
    let check = action == "pull-check";
    // A changed project type between plan and write must not redirect output.
    match args {
        [] if action == "pull-plan" => (),
        [dest] if (create || check) && *dest == path => (),
        _ => bail!(ERROR),
    }
    let (config, backend) = active()?;
    ensure!(backend == Backend::Op, ERROR);
    let expected = plan(&config, backend, env)?;
    let inventory = review::read_inventory(&config, backend, env, &expected, from_cli)?;
    let exact = inventory.unmatched.is_empty() && inventory.report["additionalEntries"] == 0;
    let exists = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Ok(_) => true,
        _ => bail!(ERROR),
    };
    let mut ready = exact && (exists == check);
    if check && ready {
        let file = load(&path)?;
        ready = file.mode == 0o600 && file.bytes == expected.bytes;
    }
    ensure!(target(env)? == path && active()?.0 == config, ERROR);
    if create && ready {
        publish_private(&path, &expected.bytes)?;
    }
    Ok((
        json!({"target":path,"inventory":inventory.report,"ready":ready,
        "created":create && ready,"checked":check && ready,"existingBefore":exists,
        "inlineReferences":true,"vaultAccessed":false,"valuesVerified":false}),
        ready,
    ))
}

pub(super) fn run(action: &str, env: &str, args: &[String]) -> Result<()> {
    if matches!(
        action,
        "pull-update-plan" | "pull-update" | "pull-update-status" | "pull-update-undo"
    ) {
        return update::run(action, env, args);
    }
    if matches!(action, "pull-set-plan" | "pull-set" | "pull-set-check") {
        return set::run(action, env, args);
    }
    let (report, ready) = process(action, env, args).map_err(|_| anyhow::anyhow!(ERROR))?;
    println!("{report}");
    ensure!(ready, ERROR);
    Ok(())
}
