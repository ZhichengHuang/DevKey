//! Compare configured titles with visible metadata. A title match says
//! nothing about the section, fields, permissions or freshness of a value.
use super::*;

const FAILED: &str = "Could not verify a consistent 1Password listing. No fields were requested.";

pub(super) struct Scope<'a> {
    account: &'a str,
    vault_id: &'a str,
    vault_name: &'a str,
    titles: BTreeMap<String, usize>,
}

impl<'a> Scope<'a> {
    pub(super) fn new(
        config: &'a Value,
        backend: Backend,
        env: &str,
        account: &'a str,
        vault_id: &'a str,
    ) -> Result<Self> {
        ensure!(
            backend == Backend::Op && valid_id(account) && valid_id(vault_id),
            SCOPE
        );
        let mut titles = BTreeMap::new();
        for title in plan(config, backend, env)?.assignments.into_values() {
            *titles.entry(title).or_default() += 1;
        }
        Ok(Self {
            account,
            vault_id,
            vault_name: config["vault"].as_str().context(SCOPE)?,
            titles,
        })
    }
}

// Compare by ID, independently of list order. Discard URLs, usernames,
// notes, tags and other incidental metadata from the CLI response.
#[derive(PartialEq)]
struct ItemSummary {
    title: String,
    category: String,
}
fn snapshot(
    cli: &impl Client,
    vault: &str,
    archived: bool,
) -> Result<BTreeMap<String, ItemSummary>> {
    let mut items = BTreeMap::new();
    visit_items(cli, vault, archived, |item, id, title| {
        let category = item["category"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context(FAILED)?;
        items.insert(
            id.to_owned(),
            ItemSummary {
                title: title.to_owned(),
                category: category.to_owned(),
            },
        );
        Ok(())
    })?;
    Ok(items)
}

pub(super) struct Report {
    pub(super) counts: Value,
    pub(super) details: Vec<String>,
}

fn compare(cli: &impl Client, scope: &Scope, show: bool) -> Result<Report> {
    let verify = || identity(cli, scope.account, scope.vault_id, scope.vault_name);
    let user = verify()?;
    // Bracket the active list with inclusive reads. Otherwise a new item
    // created after an active read could be misreported as archive-only.
    let all = snapshot(cli, scope.vault_id, true)?;
    let active = snapshot(cli, scope.vault_id, false)?;
    ensure!(
        active.iter().all(|(id, item)| all.get(id) == Some(item))
            && all == snapshot(cli, scope.vault_id, true)?
            && verify()? == user,
        FAILED
    );

    let mut index = BTreeMap::<String, Vec<_>>::new();
    for (id, item) in &all {
        index
            .entry(item.title.to_ascii_lowercase())
            .or_default()
            .push((id, item));
    }
    let mut counts = json!({
        "configuredItems": scope.titles.len(), "configuredFields": scope.titles.values().sum::<usize>(),
        "matched": 0, "missing": 0, "ambiguous": 0, "archiveOnly": 0,
        "caseMismatch": 0, "otherCategory": 0, "fieldsVerified": false, "valuesRead": false
    });
    let mut details = Vec::new();
    for (title, fields) in &scope.titles {
        let matches = index
            .get(&title.to_ascii_lowercase())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let status = match matches {
            [] => "missing",
            [(id, _)] if !active.contains_key(*id) => "archiveOnly",
            [(_, item)] if &item.title != title => "caseMismatch",
            [(_, item)] if item.category != "API_CREDENTIAL" => "otherCategory",
            [_] => "matched",
            _ => "ambiguous",
        };
        counts[status] = json!(counts[status].as_u64().context(FAILED)? + 1);
        if show {
            // Only locally configured, validated titles can reach the terminal.
            details.push(format!("{status}\t{fields}\t{title}"));
        }
    }
    Ok(Report { counts, details })
}

pub(super) fn checked(
    cli: &impl Client,
    scope: &Scope,
    show: bool,
    unchanged: impl FnOnce() -> bool,
) -> Result<Report> {
    let report = compare(cli, scope, show).map_err(|_| anyhow::anyhow!(FAILED))?;
    ensure!(unchanged(), FAILED);
    Ok(report)
}

#[cfg(target_os = "macos")]
pub(in super::super) fn run(env: &str, account: &str, vault: &str, show: bool) -> Result<()> {
    let (config, backend) = active().map_err(|_| anyhow::anyhow!(SCOPE))?;
    let scope =
        Scope::new(&config, backend, env, account, vault).map_err(|_| anyhow::anyhow!(SCOPE))?;
    let cli = client::Op::local(account).map_err(|_| anyhow::anyhow!(FAILED))?;
    let report = checked(&cli, &scope, show, || {
        active().ok().is_some_and(|v| v.0 == config)
    })?;
    if show {
        eprintln!("Status\tConfigured fields\tConfigured title");
        for line in report.details {
            eprintln!("{line}");
        }
    }
    println!("{}", report.counts);
    Ok(())
}
