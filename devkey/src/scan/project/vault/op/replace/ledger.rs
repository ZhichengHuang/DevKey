//! Read one 1Password API Credential to compare with ShipKey 5f0f7d6
//! buildStatus (MIT, Copyright (c) 2026 chekusu, Inc.). No outbound writes.
use super::*;
pub(in crate::scan::project::vault) mod many;

const FAILED: &str = "1Password ledger comparison stopped. Check consent, active configuration, synced.json, account, item version, field and included sections. No write requested.";

pub(in crate::scan::project::vault::op) fn inspect(
    cli: &impl Editor,
    config: &Value,
    path: &str,
    args: [&str; 5],
    extra: &[String],
    mut unchanged: impl FnMut() -> bool,
    prompt: impl FnOnce(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<(Value, bool)> {
    let check = || -> Result<_> {
        let [env, field, account, vault, id] = args;
        ensure!(valid_id(id) && unchanged(), FAILED);
        let t = Target::from_config(config, Backend::read(config)?, env, field, account, vault)?;
        let scope = fields::Scope::comparison(config, &t, env, extra)?;
        let result = destination::ledger::vault_records(
            config,
            Some(&[t.item.as_str()]),
            env,
            path,
            || {
                let identity = locate(cli, &t, id)?;
                ensure!(unchanged(), FAILED);
                let version = identity.version;
                let phrase = format!("COMPARE {field} {} {version}", &id[20..]);
                let other = extra.get(1..).unwrap_or_default();
                let answer = prompt(&format!(
                    "1Password account {account}\nVault {} ({vault})\nAPI Credential {} ({id}), version {version}\nRead the WHOLE item twice, including values. Other permitted environments: {other:?}. Compare only mappings from {} against ~/.shipkey/synced.json. No remote checks or writes. Type {phrase} (hidden): ",
                    t.vault, t.item, t.section
                ))?;
                ensure!(
                    answer.as_slice() == phrase.as_bytes() && unchanged(),
                    FAILED
                );
                let read = || -> Result<Template> {
                    let item = read_template(cli, &t, id, &identity)?;
                    scope.validate(&item, &t, id, version)?.context(FAILED)?;
                    Ok(item)
                };
                let first = read()?;
                ensure!(
                    unchanged()
                        && read()? == first
                        && locate(cli, &t, id)? == identity
                        && unchanged(),
                    FAILED
                );
                let mut values = BTreeMap::new();
                for entry in first.fields {
                    if entry.section.as_ref().is_some_and(|s| s.label == t.section) {
                        ensure!(
                            values
                                .insert(entry.label, entry.value.context(FAILED)?.0)
                                .is_none(),
                            FAILED
                        );
                    }
                }
                Ok(values)
            },
        )?;
        ensure!(unchanged(), FAILED);
        Ok(result)
    };
    check().map_err(|_| anyhow::anyhow!(FAILED))
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(args: [&str; 5], extra: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(FAILED))?;
    let cli = client::Op::local(args[2]).map_err(|_| anyhow::anyhow!(FAILED))?;
    let home = &cli.home;
    ensure!(home.canonicalize().ok().as_ref() == Some(home), FAILED);
    let path = home.join(".shipkey/synced.json");
    let (report, ok) = inspect(
        &cli,
        &config,
        path.to_str().context(FAILED)?,
        args,
        extra,
        || active().is_ok_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    ensure!(
        ok,
        "Selected item has different or unconfirmed synchronization records."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
