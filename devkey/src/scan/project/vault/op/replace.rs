//! Update a dedicated single-field API credential. 1Password JSON templates
//! can replace an entire item. Reject additional data we cannot round-trip.
use super::*;
use serde::{Deserialize, Deserializer, Serializer};

pub(in crate::scan::project::vault) mod migration;
#[cfg(test)]
mod tests;

const STOP: &str = "Replacement stopped before submission. Check the signed client, account, active item ID, version, single-field structure and confirmations.";
const UNKNOWN: &str = "Replacement outcome uncertain. Check the item and its history in 1Password. Do not retry automatically.";
const MAX_ITEM: usize = 32 * 1024;

pub(super) trait Editor: Client {
    fn read_item(&self, vault: &str, id: &str) -> Result<Zeroizing<Vec<u8>>>;
    fn edit(&self, vault: &str, id: &str, bytes: &[u8]) -> Result<()>;
}

// Never derive Debug or Clone for the template or put its contents into a
// general JSON report. Keep the old value out of the outgoing template.
#[derive(PartialEq)]
struct Secret(Zeroizing<String>);

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(de).map(|s| Self(Zeroizing::new(s)))
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.0.as_str())
    }
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Vault {
    id: String,
    name: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Group {
    id: String,
    label: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    label: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    section: Option<Group>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Secret>,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Template {
    id: String,
    title: String,
    category: String,
    vault: Vault,
    version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_edited_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    favorite: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tags: Option<Vec<String>>,
    sections: [Group; 1],
    fields: Vec<Entry>,
}

fn custom_id(s: &str) -> bool {
    matches!(s.len(), 13 | 26) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

impl Template {
    fn index(&self, t: &Target, id: &str, version: u64) -> Result<usize> {
        let group = &self.sections[0];
        ensure!(
            self.id == id
                && self.title == t.item
                && self.version == version
                && self.category == "API_CREDENTIAL"
                && self.vault.id == t.vault_id
                && self.vault.name == t.vault
                && group.label == t.section
                && custom_id(&group.id)
                && (1..=2).contains(&self.fields.len()),
            STOP
        );
        let mut index = None;
        for (i, f) in self.fields.iter().enumerate() {
            if f.id == "notesPlain" {
                ensure!(
                    f.kind == "STRING"
                        && f.purpose.as_deref() == Some("NOTES")
                        && f.section.is_none()
                        && f.value.as_ref().is_none_or(|v| v.0.is_empty()),
                    STOP
                );
                continue;
            }
            ensure!(
                index.is_none()
                    && custom_id(&f.id)
                    && f.id != group.id
                    && f.kind == "CONCEALED"
                    && f.label == t.field
                    && f.purpose.is_none()
                    && f.section.as_ref() == Some(group)
                    && f.value
                        .as_ref()
                        .is_some_and(|v| valid_secret(v.0.as_bytes())),
                STOP
            );
            index = Some(i);
        }
        index.context(STOP)
    }

    fn matches_result(&self, mut after: Self) -> bool {
        if after.version != self.version + 1 {
            return false;
        }
        after.version = self.version;
        after.updated_at.clone_from(&self.updated_at);
        after.last_edited_by.clone_from(&self.last_edited_by);
        *self == after
    }
}

#[derive(PartialEq)]
struct Identity {
    user: String,
    version: u64,
}

// An archived duplicate must block an edit. An archived-only item must
// never authorize one. Both views must agree before each item read.
fn locate(cli: &impl Editor, t: &Target, id: &str) -> Result<Identity> {
    ensure!(valid_id(id), STOP);
    let query = |archived| -> Result<Identity> {
        let (user, matches) = inventory(cli, t, archived)?;
        let [item] = matches.as_slice() else {
            bail!(STOP)
        };
        let version = item["version"].as_u64().context(STOP)?;
        ensure!(
            item["id"] == id
                && item["title"] == t.item
                && item["category"] == "API_CREDENTIAL"
                && (1..u64::MAX).contains(&version),
            STOP
        );
        Ok(Identity { user, version })
    };
    let active = query(false)?;
    ensure!(query(true)? == active, STOP);
    Ok(active)
}

fn snapshot(
    cli: &impl Editor,
    t: &Target,
    id: &str,
    expected: &Identity,
) -> Result<(Template, usize)> {
    ensure!(locate(cli, t, id)? == *expected, STOP);
    let raw = cli.read_item(t.vault_id, id)?;
    ensure!(raw.len() <= MAX_ITEM, STOP);
    // Derived structs reject duplicate keys and unknown fields at every level.
    let item: Template = serde_json::from_slice(&raw).ok().context(STOP)?;
    let index = item.index(t, id, expected.version)?;
    Ok((item, index))
}

pub(super) fn execute(
    cli: &impl Editor,
    t: &Target,
    id: &str,
    mut unchanged: impl FnMut() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let mut prepare = || -> Result<_> {
        let identity = locate(cli, t, id)?;
        ensure!(unchanged(), STOP);
        let version = identity.version;
        let suffix = &id[20..];
        let read = format!("REVIEW {suffix} {version}");
        let answer = prompt(&format!(
            "1Password account {}\nVault {} ({})\nExisting API Credential: {} ({id}), version {version}\nSection: {}\nField: {}\nThis reads the WHOLE item, including values, for local review and verification. Use only a dedicated test item. Type {read} (hidden): ",
            t.account, t.vault, t.vault_id, t.item, t.section, t.field
        ))?;
        ensure!(answer.as_slice() == read.as_bytes() && unchanged(), STOP);
        let (mut reviewed, index) = snapshot(cli, t, id, &identity)?;
        let confirm = format!("REPLACE {} {suffix} {version}", t.field);
        let answer = prompt(&format!(
            "One concealed field. Stop other writers first. This will overwrite the current value and read back the item. Type {confirm} (hidden): "
        ))?;
        ensure!(answer.as_slice() == confirm.as_bytes(), STOP);
        let value = prompt("New value (hidden): ")?;
        ensure!(
            valid_secret(&value) && value == prompt("Repeat new value (hidden): ")?,
            STOP
        );
        ensure!(
            reviewed.fields[index]
                .value
                .as_ref()
                .context(STOP)?
                .0
                .as_bytes()
                != value.as_slice(),
            STOP
        );
        let dir = File::open(".")?;
        dir.try_lock()?;
        ensure!(unchanged(), STOP);
        let (current, _) = snapshot(cli, t, id, &identity)?;
        ensure!(current == reviewed && unchanged(), STOP);
        reviewed.fields[index].value = Some(Secret(Zeroizing::new(
            std::str::from_utf8(&value)?.to_owned(),
        )));
        let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_ITEM * 2));
        serde_json::to_writer(&mut *bytes, &reviewed)?;
        ensure!(bytes.len() <= MAX_ITEM && unchanged(), STOP);
        Ok((dir, identity, reviewed, bytes))
    };
    let (_lock, mut identity, reviewed, bytes) = prepare().map_err(|_| anyhow::anyhow!(STOP))?;
    // The CLI offers no atomic compare-and-swap. Never retry a submission or
    // attempt an automatic rollback, even when the response is lost.
    let outcome = cli.edit(t.vault_id, id, &bytes);
    drop(bytes);
    outcome.map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    identity.version += 1;
    let (after, _) = snapshot(cli, t, id, &identity).map_err(|_| anyhow::anyhow!(UNKNOWN))?;
    ensure!(reviewed.matches_result(after) && unchanged(), UNKNOWN);
    Ok(json!({"replaced":true,"valuesRead":true,"valueVerified":true,"version":identity.version}))
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(
    env: &str,
    field: &str,
    account: &str,
    vault: &str,
    id: &str,
) -> Result<()> {
    let (config, backend) = active().map_err(|_| anyhow::anyhow!(STOP))?;
    let t = Target::from_config(&config, backend, env, field, account, vault)
        .map_err(|_| anyhow::anyhow!(STOP))?;
    let cli = client::Op::local(account).map_err(|_| anyhow::anyhow!(STOP))?;
    let report = execute(
        &cli,
        &t,
        id,
        || active().ok().is_some_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )?;
    println!("{report}");
    Ok(())
}
