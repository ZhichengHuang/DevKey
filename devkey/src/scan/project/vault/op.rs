//! Explicit first-item creation. Mirrors the new-item shape in ShipKey
//! 5f0f7d6 mergeConcealedFields (MIT, Copyright (c) 2026 chekusu, Inc.).
//! Editing is isolated in replace, with separate review and write confirmations.
use super::*;

mod client;
pub(super) mod listing;
pub(super) mod replace;
#[cfg(test)]
mod tests;

const SCOPE: &str = "Check the active 1Password configuration, field, account and vault IDs.";
const CHECK: &str = "Could not confirm the signed CLI, signed-in user, vault and complete item listing. No create was attempted.";
const EXISTS: &str =
    "That title already exists or is ambiguous, including archived items. No item was changed.";
const CHANGED: &str = "Configuration or account changed, or another operation is in progress. No create was attempted.";
const UNKNOWN: &str = "Creation outcome uncertain. Check the vault in 1Password before doing anything else. Do not retry automatically.";
const CANCEL: &str = "Cancelled or invalid input. No create was attempted.";

struct Target<'a> {
    account: &'a str,
    vault_id: &'a str,
    vault: &'a str,
    item: String,
    section: String,
    field: &'a str,
}

fn valid_id(s: &str) -> bool {
    s.len() == 26 && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl<'a> Target<'a> {
    fn from_config(
        config: &'a Value,
        backend: Backend,
        env: &str,
        field: &'a str,
        account: &'a str,
        vault_id: &'a str,
    ) -> Result<Self> {
        ensure!(
            backend == Backend::Op && valid_id(account) && valid_id(vault_id),
            SCOPE
        );
        let plan = plan(config, backend, env)?;
        let project = config["project"].as_str().context(SCOPE)?;
        let vault = config["vault"].as_str().context(SCOPE)?;
        let item = plan.assignments.get(field).context(SCOPE)?.clone();
        Ok(Self {
            account,
            vault_id,
            vault,
            item,
            section: format!("{project}-{env}"),
            field,
        })
    }

    fn confirmation(&self) -> String {
        format!("CREATE {} {}", self.field, &self.vault_id[20..])
    }

    fn review(&self) -> String {
        format!(
            "1Password account {}\nVault {} ({})\nNew API Credential: {}\nSection: {}\nOne concealed field: {}\n",
            self.account, self.vault, self.vault_id, self.item, self.section, self.field
        )
    }
}

trait Client {
    fn metadata(&self, args: &[&str]) -> Result<Value>;
    fn create(&self, vault_id: &str, data: &[u8]) -> Result<()>;
}

// A successful listing is mandatory. Authentication errors are not evidence
// that an item is missing. Check IDs and names, not just the active account.
fn identity(cli: &impl Client, account: &str, vault_id: &str, vault_name: &str) -> Result<String> {
    let identity = cli.metadata(&["whoami"])?;
    let user = identity["user_uuid"].as_str().context(CHECK)?;
    ensure!(
        valid_id(user)
            && identity["account_uuid"] == account
            && identity.get("user_type").is_none_or(|v| v == "HUMAN")
            && identity["url"].as_str().is_some_and(|v| !v.is_empty()),
        CHECK
    );
    let vaults = cli.metadata(&["vault", "list"])?;
    let mut found = false;
    for vault in vaults.as_array().context(CHECK)? {
        let id = vault["id"].as_str().context(CHECK)?;
        let name = vault["name"].as_str().context(CHECK)?;
        ensure!(valid_id(id) && !name.is_empty(), CHECK);
        if id == vault_id || name.eq_ignore_ascii_case(vault_name) {
            ensure!(!found && id == vault_id && name == vault_name, CHECK);
            found = true;
        }
    }
    ensure!(found, CHECK);
    Ok(user.to_owned())
}

fn visit_items(
    cli: &impl Client,
    vault_id: &str,
    archived: bool,
    mut visit: impl FnMut(&Value, &str, &str) -> Result<()>,
) -> Result<()> {
    let items = if archived {
        cli.metadata(&["item", "list", "--include-archive", "--vault", vault_id])?
    } else {
        cli.metadata(&["item", "list", "--vault", vault_id])?
    };
    let mut ids = BTreeSet::new();
    for item in items.as_array().context(CHECK)? {
        let id = item["id"].as_str().context(CHECK)?;
        let title = item["title"].as_str().context(CHECK)?;
        ensure!(
            valid_id(id) && ids.insert(id) && !title.is_empty() && item["vault"]["id"] == vault_id,
            CHECK
        );
        visit(item, id, title)?;
    }
    Ok(())
}

fn inventory(cli: &impl Client, t: &Target, archived: bool) -> Result<(String, Vec<Value>)> {
    let user = identity(cli, t.account, t.vault_id, t.vault)?;
    let mut matching = Vec::new();
    visit_items(cli, t.vault_id, archived, |item, _, title| {
        if title.eq_ignore_ascii_case(&t.item) {
            matching.push(item.clone());
        }
        Ok(())
    })?;
    Ok((user, matching))
}

fn inspect(cli: &impl Client, t: &Target, receipt: Option<&str>) -> Result<(String, bool)> {
    let (user, matching) = inventory(cli, t, true)?;
    if let (Some(tag), Some(item)) = (receipt, matching.first()) {
        ensure!(
            matching.len() == 1
                && item["title"] == t.item
                && item["category"] == "API_CREDENTIAL"
                && item["tags"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|s| s == tag)),
            UNKNOWN
        );
    }
    Ok((user, !matching.is_empty()))
}

fn new_id() -> String {
    let mut x = uuid::Uuid::new_v4().as_u128();
    (0..26)
        .map(|_| {
            let c = b"abcdefghijklmnopqrstuvwxyz234567"[(x & 31) as usize];
            x >>= 5;
            c as char
        })
        .collect()
}

// Borrow the value directly from the terminal buffer. Do not put it into
// serde_json::Value, a normal String, a file, argv, diagnostics or a report.
#[derive(Serialize)]
struct Item<'a> {
    title: &'a str,
    category: &'static str,
    tags: [&'a str; 1],
    sections: [Section<'a>; 1],
    fields: Vec<Field<'a>>,
}
#[derive(Serialize, Clone, Copy)]
struct Section<'a> {
    id: &'a str,
    label: &'a str,
}
#[derive(Serialize)]
struct Field<'a> {
    id: &'a str,
    label: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    section: Section<'a>,
    value: &'a str,
}

fn valid_secret(secret: &[u8]) -> bool {
    (1..=512).contains(&secret.len())
        && secret.iter().all(|b| matches!(b, 0x21..=0x7e))
        && !secret.starts_with(b"op://")
}

fn encode(t: &Target, secret: &[u8], tag: &str) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(valid_secret(secret), CANCEL);
    let sid = new_id();
    let fid = new_id();
    let section = Section {
        id: &sid,
        label: &t.section,
    };
    let item = Item {
        title: &t.item,
        category: "API_CREDENTIAL",
        tags: [tag],
        sections: [section],
        fields: vec![Field {
            id: &fid,
            label: t.field,
            kind: "CONCEALED",
            section,
            value: std::str::from_utf8(secret).ok().context(CANCEL)?,
        }],
    };
    let mut data = Zeroizing::new(Vec::with_capacity(4096));
    serde_json::to_writer(&mut *data, &item).map_err(|_| anyhow::anyhow!(CANCEL))?;
    ensure!(data.len() <= 4096, CANCEL);
    Ok(data)
}

fn execute(
    cli: &impl Client,
    t: &Target,
    create: bool,
    mut unchanged: impl FnMut() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let (user, exists) = inspect(cli, t, None).map_err(|_| anyhow::anyhow!(CHECK))?;
    ensure!(!exists, EXISTS);
    ensure!(unchanged(), CHANGED);
    if !create {
        return Ok(json!({"available":true,"created":false,"valuesRead":false}));
    }
    let confirmation = t.confirmation();
    let answered=prompt(&format!("{}Check the account, vault, project and field. Type {confirmation} to create one item (hidden): ",t.review()))
        .map_err(|_|anyhow::anyhow!(CANCEL))?;
    ensure!(answered.as_slice() == confirmation.as_bytes(), CANCEL);
    let tag = format!("devkey-{}", devkey::random());
    let data = {
        let value = prompt("New value (hidden): ").map_err(|_| anyhow::anyhow!(CANCEL))?;
        ensure!(
            value == prompt("Repeat new value (hidden): ").map_err(|_| anyhow::anyhow!(CANCEL))?,
            CANCEL
        );
        encode(t, &value, &tag)?
    };
    // Serialize creates from this project. A different device may still
    // race us. Require exactly one matching title with our tag afterwards.
    let dir = File::open(".").map_err(|_| anyhow::anyhow!(CHANGED))?;
    dir.try_lock().map_err(|_| anyhow::anyhow!(CHANGED))?;
    ensure!(unchanged(), CHANGED);
    let (again, present) = inspect(cli, t, None).map_err(|_| anyhow::anyhow!(CHECK))?;
    ensure!(!present, EXISTS);
    ensure!(again == user && unchanged(), CHANGED);
    let outcome = cli.create(t.vault_id, &data);
    drop(data);
    outcome.map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    let (after, visible) = inspect(cli, t, Some(&tag)).map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    ensure!(visible && after == user && unchanged(), UNKNOWN);
    Ok(json!({"created":true,"titleAndTagVerified":true,"valuesRead":false,"valueVerified":false}))
}

#[cfg(target_os = "macos")]
pub(super) fn run(create: bool, env: &str, field: &str, account: &str, vault: &str) -> Result<()> {
    let (config, backend) = active().map_err(|_| anyhow::anyhow!(SCOPE))?;
    let t = Target::from_config(&config, backend, env, field, account, vault)
        .map_err(|_| anyhow::anyhow!(SCOPE))?;
    let cli = client::Op::local(account).map_err(|_| anyhow::anyhow!(CHECK))?;
    let _guard = if create {
        replace::batch_push::guard_single(&cli.home)?
    } else {
        None
    };
    let report = execute(
        &cli,
        &t,
        create,
        || {
            (!create || replace::batch_push::missing(&cli.home))
                && active().ok().is_some_and(|v| v.0 == config)
        },
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    Ok(())
}
