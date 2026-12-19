//! Read a bounded set of items in two passes under one configuration
//! and one immutable snapshot of the ShipKey synchronization ledger.
use super::*;

struct Selection<'a> {
    id: &'a str,
    target: Target<'a>,
    scope: fields::Scope,
    extra: &'a [String],
}

fn select<'a>(config: &'a Value, args: &'a [String]) -> Result<Vec<Selection<'a>>> {
    let [env, account, vault, flag, rest @ ..] = args else {
        bail!(FAILED)
    };
    ensure!(flag == "--item" && rest.len() <= 87, FAILED);
    let mut ids = BTreeSet::new();
    let mut titles = BTreeSet::new();
    let mut groups = Vec::new();
    for chunk in rest.split(|s| s == "--item") {
        let [field, id, extra @ ..] = chunk else {
            bail!(FAILED)
        };
        ensure!(
            groups.len() < 8 && valid_id(id) && ids.insert(id.to_ascii_lowercase()),
            FAILED
        );
        let target =
            Target::from_config(config, Backend::read(config)?, env, field, account, vault)?;
        ensure!(titles.insert(target.item.to_ascii_lowercase()), FAILED);
        let scope = fields::Scope::comparison(config, &target, env, extra)?;
        groups.push(Selection {
            id,
            target,
            scope,
            extra,
        });
    }
    ensure!(groups.len() >= 2, FAILED);
    Ok(groups)
}

pub(in crate::scan::project::vault::op) fn inspect_many(
    cli: &impl Editor,
    config: &Value,
    path: &str,
    args: &[String],
    unchanged: impl Fn() -> bool,
    prompt: impl FnOnce(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<(Value, bool)> {
    let check = || -> Result<_> {
        let groups = select(config, args)?;
        ensure!(unchanged(), FAILED);
        let titles = groups
            .iter()
            .map(|g| g.target.item.as_str())
            .collect::<Vec<_>>();
        let result = destination::ledger::vault_records(
            config,
            Some(&titles),
            &args[0],
            path,
            || {
                let first = &groups[0].target;
                let mut review = format!(
                    "1Password account {}\nVault {} ({})\nCompare all mapped fields from {} against ~/.shipkey/synced.json.\n",
                    first.account, first.vault, first.vault_id, first.section
                );
                let mut identities: Vec<Identity> = Vec::new();
                for g in &groups {
                    let t = &g.target;
                    let identity = locate(cli, t, g.id)?;
                    ensure!(
                        unchanged() && identities.first().is_none_or(|v| v.user == identity.user),
                        FAILED
                    );
                    review.push_str(&format!("API Credential {} ({}), version {}, selected by {}, other permitted environments {:?}\n",t.item,g.id,identity.version,t.field,g.extra.get(1..).unwrap_or_default()));
                    identities.push(identity);
                }
                let phrase = format!("COMPARE ITEMS {} {}", groups.len(), &first.vault_id[20..]);
                let answer = prompt(&format!(
                    "{review}Read ALL listed items twice, including values in other sections. No destination checks or writes. Type {phrase} (hidden): "
                ))?;
                ensure!(answer.as_slice() == phrase.as_bytes(), FAILED);
                let mut snapshots = Vec::new();
                for (g, identity) in groups.iter().zip(&identities) {
                    ensure!(unchanged(), FAILED);
                    let item = read_template(cli, &g.target, g.id, identity)?;
                    g.scope
                        .validate(&item, &g.target, g.id, identity.version)?
                        .context(FAILED)?;
                    snapshots.push(item);
                }
                let mut values = BTreeMap::new();
                for ((g, identity), item) in groups.iter().zip(&identities).zip(snapshots) {
                    ensure!(
                        unchanged()
                            && read_template(cli, &g.target, g.id, identity)? == item
                            && locate(cli, &g.target, g.id)? == *identity,
                        FAILED
                    );
                    for entry in item.fields {
                        if entry
                            .section
                            .as_ref()
                            .is_some_and(|s| s.label == g.target.section)
                        {
                            ensure!(
                                values
                                    .insert(entry.label, entry.value.context(FAILED)?.0)
                                    .is_none(),
                                FAILED
                            );
                        }
                    }
                }
                ensure!(unchanged(), FAILED);
                Ok(values)
            },
        )?;
        ensure!(unchanged(), FAILED);
        Ok(result)
    };
    check().map_err(|_| anyhow::anyhow!(FAILED))
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(args: &[String]) -> Result<()> {
    let (config, _) = active().map_err(|_| anyhow::anyhow!(FAILED))?;
    select(&config, args).map_err(|_| anyhow::anyhow!(FAILED))?;
    let cli = client::Op::local(&args[1]).map_err(|_| anyhow::anyhow!(FAILED))?;
    ensure!(
        cli.home.canonicalize().ok().as_ref() == Some(&cli.home),
        FAILED
    );
    let path = cli.home.join(".shipkey/synced.json");
    let (report, ok) = inspect_many(
        &cli,
        &config,
        path.to_str().context(FAILED)?,
        args,
        || active().is_ok_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    ensure!(
        ok,
        "Selected items have different or unconfirmed synchronization records."
    );
    Ok(())
}
