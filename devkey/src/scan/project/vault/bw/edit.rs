//! One explicit submission to an existing personal Secure Note. ShipKey 5f0f7d6
//! BitwardenBackend.write, MIT, Copyright (c) 2026 chekusu, Inc.
//! Never persist item contents or value fingerprints, or replay an edit.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::Path;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(in crate::scan::project::vault) mod batch;

const STOP: &str = "Bitwarden stopped before edit. Check the configuration, CLI, identity, personal Secure Note, hidden fields, current version and consent.";
const PENDING: &str = "Edit not confirmed. Do not resubmit. Inspect and sync the vault separately, then use bw-verify-edit for a single edit, bw-verify-push for one batch or bw-verify-many for multiple notes.";
const CREATE_PENDING: &str =
    "Resolve the existing Bitwarden creation with bw-recover before editing.";

#[derive(PartialEq)]
struct Private(Zeroizing<String>);

impl<'de> Deserialize<'de> for Private {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        Ok(Self(Zeroizing::new(String::deserialize(d)?)))
    }
}

impl Serialize for Private {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.0.as_str())
    }
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Hidden {
    name: String,
    #[serde(rename = "type")]
    kind: u8,
    value: Private,
    #[serde(skip_serializing_if = "Option::is_none")]
    linked_id: Option<()>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Secure {
    #[serde(rename = "type")]
    kind: u8,
}

// BW keeps history on the already decrypted view if the edit request omits it.
// It is managed by the official client. Never copy passwords from its history.
fn skip_history<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<(), D::Error> {
    serde::de::IgnoredAny::deserialize(d).map(|_| ())
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Item {
    object: String,
    id: String,
    folder_id: String,
    name: String,
    #[serde(rename = "type")]
    kind: u8,
    secure_note: Object<Secure>,
    favorite: bool,
    reprompt: u8,
    notes: Option<Private>,
    fields: Vec<Object<Hidden>>,
    creation_date: String,
    revision_date: String,
    organization_id: Option<()>,
    #[serde(skip_serializing_if = "Option::is_none")]
    collection_ids: Option<Vec<()>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attachments: Option<Vec<()>>,
    deleted_date: Option<()>,
    archived_date: Option<()>,
    #[serde(default, skip_serializing, deserialize_with = "skip_history")]
    password_history: (),
}

#[derive(Clone, Copy, PartialEq, Serialize)]
enum Action {
    Add,
    Update,
    Verify,
}

struct Edit<'a> {
    target: create::Target<'a>,
    folder: &'a str,
    id: &'a str,
    project: &'a str,
    allowed: BTreeSet<&'a str>,
    batch: Option<batch::Spec<'a>>,
}

impl<'a> Edit<'a> {
    fn new(
        config: &'a Value,
        stage: &str,
        field: &str,
        user: &'a str,
        folder: &'a str,
        id: &'a str,
    ) -> Result<Self> {
        ensure!(valid_id(id) && id != user && id != folder, STOP);
        let target = create::Target::new(config, stage, field, user, folder)?;
        let allowed = plan(config, Backend::Bw, stage)?
            .assignments
            .into_iter()
            .filter_map(|(k, title)| (title == target.title).then_some(k))
            .collect();
        Ok(Self {
            target,
            folder,
            id,
            project: config["project"].as_str().context(STOP)?,
            allowed,
            batch: None,
        })
    }

    fn validate(&self, n: &Item) -> Result<()> {
        ensure!(
            n.id == self.id
                && n.folder_id == self.folder
                && n.name == self.target.title
                && n.object == "item"
                && n.kind == 2
                && n.secure_note.0.kind == 0
                && n.reprompt == 0
                && n.collection_ids.as_ref().is_none_or(Vec::is_empty)
                && n.attachments.as_ref().is_none_or(Vec::is_empty)
                && (1..=32).contains(&n.fields.len())
                && n.notes.as_ref().is_none_or(|s| s.0.len() <= 8192)
                && date(&n.creation_date)? <= date(&n.revision_date)?,
            STOP
        );
        let mut seen = BTreeSet::new();
        for Object(f) in &n.fields {
            let (scope, key) = f.name.split_once('.').context(STOP)?;
            let (project, stage) = scope.rsplit_once('-').context(STOP)?;
            ensure!(
                project == self.project
                    && valid_env(stage)
                    && self.allowed.contains(key)
                    && f.kind == 1
                    && (1..=4096).contains(&f.value.0.len())
                    && seen.insert(&f.name),
                STOP
            );
        }
        Ok(())
    }

    fn fetch(&self, cli: &Local, account: &Status) -> Result<Item> {
        ensure!(self.target.identity(cli)? == *account, STOP);
        // Check folder membership before requesting the complete item by its ID.
        let list = cli.read(&["list", "items", "--folderid", self.folder])?;
        let notes: Vec<Object<Note>> = serde_json::from_slice(&list)?;
        ensure!(notes.len() <= MAX_ROWS, STOP);
        let mut selected = None;
        let mut ids = BTreeSet::new();
        for Object(n) in &notes {
            ensure!(
                n.folder_id == self.folder
                    && valid_id(&n.id)
                    && ids.insert(&n.id)
                    && n.kind == 2
                    && n.organization_id.is_none()
                    && n.deleted_date.is_none(),
                STOP
            );
            if n.id == self.id
                || n.name.trim().eq_ignore_ascii_case(&self.target.title)
                || n.fields
                    .iter()
                    .flatten()
                    .any(|Object(f)| self.selected(f.name.trim()))
            {
                ensure!(
                    selected.is_none() && n.id == self.id && n.name == self.target.title,
                    STOP
                );
                selected = Some(n);
            }
        }
        let fields = selected.context(STOP)?.fields.as_deref().context(STOP)?;
        drop(list);
        let Object(item): Object<Item> =
            serde_json::from_slice(&cli.read(&["get", "item", self.id])?)?;
        self.validate(&item)?;
        ensure!(
            fields.len() == item.fields.len()
                && fields
                    .iter()
                    .zip(&item.fields)
                    .all(|(Object(a), Object(b))| a.kind == b.kind && a.name == b.name),
            STOP
        );
        ensure!(self.target.identity(cli)? == *account, STOP);
        Ok(item)
    }

    fn selected(&self, name: &str) -> bool {
        match &self.batch {
            None => self.target.field.eq_ignore_ascii_case(name),
            Some(spec) => spec
                .changes
                .iter()
                .any(|(_, field)| field.eq_ignore_ascii_case(name)),
        }
    }

    fn binding(&self, account: &Status, n: &Item) -> Result<String> {
        let base = crate::policy::digest(&serde_json::to_vec(&(
            "bw-edit-v1",
            self.target.binding(account)?,
            self.id,
            &n.creation_date,
            n.favorite,
            n.fields.iter().map(|Object(f)| &f.name).collect::<Vec<_>>(),
        ))?);
        // Keep existing single-field receipts readable. A batch must never
        // be cleared by a single-field verification or a different selection.
        match &self.batch {
            None => Ok(base),
            Some(spec) => Ok(crate::policy::digest(&serde_json::to_vec(&(
                "bw-push-v1",
                base,
                spec,
            ))?)),
        }
    }
}

fn date(s: &str) -> Result<OffsetDateTime> {
    ensure!(s.len() <= 40, STOP);
    Ok(OffsetDateTime::parse(s, &Rfc3339)?)
}

impl Item {
    fn find(&self, field: &str) -> Option<usize> {
        self.fields.iter().position(|Object(f)| f.name == field)
    }

    fn change(&mut self, field: &str, action: Action, key: Private) -> Result<()> {
        match (action, self.find(field)) {
            (Action::Update, Some(i)) if self.fields[i].0.value != key => {
                self.fields[i].0.value = key
            }
            (Action::Add, None) if self.fields.len() < 32 => self.fields.push(Object(Hidden {
                name: field.to_owned(),
                kind: 1,
                value: key,
                linked_id: None,
            })),
            _ => bail!(STOP),
        }
        Ok(())
    }

    fn encoded(&self) -> Result<Zeroizing<Vec<u8>>> {
        // Allocate once for the worst case including JSON control escapes.
        let mut plain = Zeroizing::new(Vec::with_capacity(1024 * 1024));
        serde_json::to_writer(&mut *plain, self)?;
        ensure!(plain.len() <= 1024 * 1024, STOP);
        let mut data = Zeroizing::new(vec![0u8; plain.len().div_ceil(3) * 4 + 1]);
        let n = STANDARD.encode_slice(&plain, &mut data[..])?;
        data[n] = b'\n';
        Ok(data)
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Record {
    binding: String,
    previous: String,
}

impl Record {
    fn read(path: &Path) -> Result<Self> {
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let m = f.metadata()?;
        ensure!(
            m.is_file()
                && m.uid() == crate::uid()
                && m.mode() & 0o7777 == 0o600
                && m.nlink() == 1
                && m.len() <= 256,
            PENDING
        );
        let mut bytes = Vec::new();
        f.take(257).read_to_end(&mut bytes)?;
        let Object(record): Object<Self> = serde_json::from_slice(&bytes)?;
        ensure!(serde_json::to_vec(&record)? == bytes, PENDING);
        Ok(record)
    }
    fn arm(&self, dir: &File, path: &Path) -> Result<()> {
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        serde_json::to_writer(&mut f, self)?;
        f.sync_all()?;
        dir.sync_all()?;
        ensure!(Self::read(path)? == *self, PENDING);
        Ok(())
    }
    fn finish(&self, dir: &File, path: &Path) -> Result<()> {
        ensure!(Self::read(path)? == *self, PENDING);
        fs::remove_file(path)?;
        dir.sync_all()?;
        Ok(())
    }
}

fn key(bytes: &[u8]) -> Result<Private> {
    ensure!(
        (1..=512).contains(&bytes.len())
            && bytes.iter().all(u8::is_ascii_graphic)
            && !bytes.starts_with(b"op://"),
        STOP
    );
    Ok(Private(Zeroizing::new(
        std::str::from_utf8(bytes)?.to_owned(),
    )))
}

fn missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
}

fn execute(
    cli: &Local,
    t: &Edit,
    action: Action,
    unchanged: impl Fn() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let suffix = &t.id[30..];
    let field = t.target.field.as_str();
    let read = format!("READ {suffix}");
    let purpose = match action {
        Action::Add => "add",
        Action::Update => "replace",
        Action::Verify => "verify without writing",
    };
    let answer = prompt(&format!(
        "Bitwarden user {}\nFolder {}\nSecure Note {} ({})\nTarget {field} ({purpose})\nThe CLI returns the folder contents and values. Type {read} to inspect (hidden): ",
        t.target.user, t.folder, t.target.title, t.id
    ))?;
    ensure!(answer.as_slice() == read.as_bytes() && unchanged(), STOP);
    let account = t.target.identity(cli)?;
    let root = cli.home.join(".local");
    let path = root.join(EDIT_RECORD);
    let dir = File::open(&root)?;
    dir.try_lock()?;
    ensure!(missing(&root.join(CREATE_RECORD)), CREATE_PENDING);
    if action != Action::Verify {
        ensure!(missing(&path), PENDING);
    }
    let item = t.fetch(cli, &account)?;
    ensure!(unchanged(), STOP);
    if action == Action::Verify {
        let record = Record::read(&path)?;
        ensure!(
            t.binding(&account, &item)? == record.binding
                && date(&item.revision_date)? > date(&record.previous)?,
            PENDING
        );
        let i = item.find(field).context(PENDING)?;
        let expected = key(&prompt(
            "Re-enter expected new value for local comparison (hidden): ",
        )?)?;
        ensure!(
            item.fields[i].0.value == expected && t.fetch(cli, &account)? == item && unchanged(),
            PENDING
        );
        record.finish(&dir, &path)?;
        return Ok(
            json!({"backend":"bitwarden","submitted":false,"recovered":true,"targetValueVerified":true,"otherContentsVerified":false}),
        );
    }
    let verb = match (action, item.find(field)) {
        (Action::Add, None) if item.fields.len() < 32 => "ADD",
        (Action::Update, Some(_)) => "UPDATE",
        _ => bail!(STOP),
    };
    let keep = item
        .fields
        .iter()
        .filter_map(|Object(f)| (f.name != field).then_some(f.name.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let phrase = format!("{verb} {field} {suffix}");
    let confirm = prompt(&format!(
        "Preserve other hidden fields [{keep}] and notes. Submit the complete personal note. Type {phrase} (hidden): "
    ))?;
    ensure!(confirm.as_slice() == phrase.as_bytes(), STOP);
    let new = prompt("New Bitwarden value (hidden): ")?;
    ensure!(
        new == prompt("Repeat Bitwarden value (hidden): ")? && unchanged(),
        STOP
    );
    let mut expected = t.fetch(cli, &account)?;
    ensure!(item == expected && unchanged(), STOP);
    expected.change(field, action, key(&new)?)?;
    drop(new);
    t.submit(cli, &account, expected, &dir, unchanged)
}

impl Edit<'_> {
    fn submit(
        &self,
        cli: &Local,
        account: &Status,
        expected: Item,
        dir: &File,
        unchanged: impl Fn() -> bool,
    ) -> Result<Value> {
        let path = cli.home.join(".local").join(EDIT_RECORD);
        let data = expected.encoded()?;
        let record = Record {
            binding: self.binding(account, &expected)?,
            previous: expected.revision_date.clone(),
        };
        let cmd = cli.command(&["edit", "item", self.id])?;
        ensure!(unchanged(), STOP);
        record.arm(dir, &path)?;
        let result = transport::transport(cmd, Some(&data), false, Duration::from_secs(90));
        drop(data);
        result.map_err(|_| anyhow::anyhow!(PENDING))?;
        let finish = || -> Result<()> {
            let after = self.target.identity(cli)?;
            ensure!(after.server_url == account.server_url, PENDING);
            let mut actual = self.fetch(cli, &after)?;
            ensure!(
                date(&actual.revision_date)? > date(&record.previous)?,
                PENDING
            );
            actual.revision_date.clone_from(&record.previous);
            ensure!(actual == expected && unchanged(), PENDING);
            record.finish(dir, &path)
        };
        finish().map_err(|_| anyhow::anyhow!(PENDING))?;
        Ok(
            json!({"backend":"bitwarden","submitted":true,"recovered":false,"targetValueVerified":true,"otherContentsVerified":true}),
        )
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(
    action: &str,
    stage: &str,
    field: &str,
    user: &str,
    folder: &str,
    id: &str,
    sha: &str,
) -> Result<()> {
    let action = match action {
        "bw-add-field" => Action::Add,
        "bw-update-field" => Action::Update,
        "bw-verify-edit" => Action::Verify,
        _ => bail!(STOP),
    };
    let cli = local(user, folder, sha).map_err(|_| anyhow::anyhow!(STOP))?;
    let (config, _) = active().map_err(|_| anyhow::anyhow!(STOP))?;
    let t =
        Edit::new(&config, stage, field, user, folder, id).map_err(|_| anyhow::anyhow!(STOP))?;
    let report = execute(
        &cli,
        &t,
        action,
        || active().is_ok_and(|v| v.0 == config),
        crate::model_key::hidden_prompt,
    )
    .map_err(|e| {
        if e.to_string() == CREATE_PENDING {
            anyhow::anyhow!(CREATE_PENDING)
        } else if action == Action::Verify || e.to_string() == PENDING {
            anyhow::anyhow!(PENDING)
        } else {
            anyhow::anyhow!(STOP)
        }
    })?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests;
