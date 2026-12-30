//! Explicit first Secure Note creation, following ShipKey 5f0f7d6
//! BitwardenBackend.write (MIT, Copyright (c) 2026 chekusu, Inc.).
//! Never edit, create folders, submit twice or keep a copy of the value.
use super::*;
pub(in crate::scan::project::vault) mod fields;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::path::Path;

const STOP: &str = "Bitwarden stopped before submission. Check consent, the CLI, account, folder, unique title and field, configuration and pending creation record.";
const PENDING: &str = "Bitwarden creation is unconfirmed. Do not resubmit. Inspect the account, sync separately and use bw-recover for manual entry or bw-verify-create for file input.";
const EDIT_PENDING: &str = "An edit needs review. Use bw-verify-edit for a single edit, bw-verify-push for one batch or bw-verify-many for multiple notes.";
use super::CREATE_RECORD as RECORD;

pub(super) struct Target<'a> {
    pub(super) user: &'a str,
    pub(super) folder: &'a str,
    vault: &'a str,
    pub(super) title: String,
    pub(super) field: String,
}
impl<'a> Target<'a> {
    pub(super) fn new(
        config: &'a Value,
        stage: &str,
        field: &str,
        user: &'a str,
        folder: &'a str,
    ) -> Result<Self> {
        ensure!(Backend::read(config)? == Backend::Bw, STOP);
        let scope = plan(config, Backend::Bw, stage)?;
        let project = config["project"].as_str().context(STOP)?;
        Ok(Self {
            user,
            folder,
            vault: config["vault"].as_str().context(STOP)?,
            title: scope.assignments.get(field).context(STOP)?.clone(),
            field: format!("{project}-{stage}.{field}"),
        })
    }

    pub(super) fn binding(&self, account: &Status) -> Result<String> {
        Ok(crate::policy::digest(&serde_json::to_vec(&(
            "bw-create-v1",
            self.user,
            &account.server_url,
            self.folder,
            self.vault,
            &self.title,
            &self.field,
        ))?))
    }

    pub(super) fn identity(&self, cli: &Local) -> Result<Status> {
        let s = status(&cli.read(&["status"])?, self.user)?;
        check_folders(&cli.read(&["list", "folders"])?, self.folder, self.vault)?;
        Ok(s)
    }

    fn absent(&self, cli: &Local, names: &[&str]) -> Result<Status> {
        let before = self.identity(cli)?;
        for flags in [
            &[][..],
            &["--archived"],
            &["--trash"],
            &["--trash", "--archived"],
        ] {
            let mut args = vec!["list", "items", "--folderid", self.folder];
            args.extend_from_slice(flags);
            let bytes = cli.read(&args)?;
            let notes: Vec<Object<Note>> = serde_json::from_slice(&bytes)?;
            ensure!(notes.len() <= MAX_ROWS, STOP);
            let mut ids = BTreeSet::new();
            for Object(n) in notes {
                ensure!(
                    n.folder_id == self.folder
                        && valid_id(&n.id)
                        && ids.insert(n.id)
                        && n.kind == 2
                        && n.organization_id.is_none()
                        && n.deleted_date.is_some() == flags.contains(&"--trash")
                        && !n.name.trim().eq_ignore_ascii_case(&self.title)
                        && !n.fields.iter().flatten().any(|Object(f)| names
                            .iter()
                            .any(|name| f.name.trim().eq_ignore_ascii_case(name))),
                    STOP
                );
            }
        }
        ensure!(self.identity(cli)? == before, STOP);
        Ok(before)
    }

    fn verify(&self, cli: &Local, binding: &str, tag: &str, names: &[&str]) -> Result<String> {
        let before = self.identity(cli)?;
        ensure!(self.binding(&before)? == binding, PENDING);
        let bytes = cli.read(&["list", "items", "--folderid", self.folder])?;
        let notes: Vec<Object<Note>> = serde_json::from_slice(&bytes)?;
        ensure!(notes.len() <= MAX_ROWS, PENDING);
        let mut ids = BTreeSet::new();
        let mut found = None;
        for (index, Object(n)) in notes.iter().enumerate() {
            ensure!(
                n.folder_id == self.folder
                    && valid_id(&n.id)
                    && ids.insert(&n.id)
                    && n.kind == 2
                    && n.organization_id.is_none()
                    && n.deleted_date.is_none(),
                PENDING
            );
            let fields = n.fields.as_deref().unwrap_or_default();
            if n.name.trim().eq_ignore_ascii_case(&self.title)
                || fields.iter().any(|Object(f)| {
                    names
                        .iter()
                        .any(|name| f.name.trim().eq_ignore_ascii_case(name))
                })
            {
                ensure!(
                    found.is_none()
                        && n.name == self.title
                        && fields.len() == names.len()
                        && fields
                            .iter()
                            .zip(names)
                            .all(|(Object(f), name)| f.kind == 1 && f.name == *name),
                    PENDING
                );
                found = Some(index);
            }
        }
        // Discard unrelated notes and never deserialize custom-field values.
        let marks: Vec<Object<Marker>> = serde_json::from_slice(&bytes)?;
        let index = found.context(PENDING)?;
        ensure!(
            marks[index].0.receipt.as_deref() == Some(tag)
                && marks
                    .iter()
                    .filter(|Object(m)| m.receipt.as_deref() == Some(tag))
                    .count()
                    == 1,
            PENDING
        );
        drop(bytes);
        ensure!(self.identity(cli)? == before, PENDING);
        Ok(notes[index].0.id.clone())
    }
}

#[derive(Deserialize)]
struct Marker {
    #[serde(rename = "notes", default, deserialize_with = "receipt")]
    receipt: Option<String>,
}

fn receipt<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    let Some(note) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    let note = Zeroizing::new(note);
    Ok(note
        .strip_prefix("devkey-bw-")
        .filter(|v| valid_id(v))
        .map(str::to_owned))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewNote<'a> {
    #[serde(rename = "type")]
    kind: u8,
    name: &'a str,
    folder_id: &'a str,
    notes: String,
    secure_note: Secure,
    fields: &'a [Hidden<'a>],
}
#[derive(Serialize)]
struct Secure {
    #[serde(rename = "type")]
    kind: u8,
}
#[derive(Serialize)]
pub(super) struct Hidden<'a> {
    #[serde(rename = "type")]
    kind: u8,
    pub(super) name: &'a str,
    pub(super) value: &'a str,
}

fn encode(t: &Target, tag: &str, secret: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(
        valid_id(tag)
            && (1..=512).contains(&secret.len())
            && secret.iter().all(u8::is_ascii_graphic)
            && !secret.starts_with(b"op://"),
        STOP
    );
    encode_item(
        t,
        tag,
        &[Hidden {
            kind: 1,
            name: &t.field,
            value: std::str::from_utf8(secret)?,
        }],
    )
}

fn encode_item(t: &Target, tag: &str, fields: &[Hidden]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(valid_id(tag) && (1..=8).contains(&fields.len()), STOP);
    let item = NewNote {
        kind: 2,
        name: &t.title,
        folder_id: t.folder,
        notes: format!("devkey-bw-{tag}"),
        secure_note: Secure { kind: 0 },
        fields,
    };
    // Reserve enough for the largest batch before writing any secret bytes.
    let mut plain = Zeroizing::new(Vec::with_capacity(16384));
    serde_json::to_writer(&mut *plain, &item)?;
    let mut data = Zeroizing::new(vec![0u8; plain.len().div_ceil(3) * 4 + 1]);
    let n = STANDARD.encode_slice(&plain, &mut data[..])?;
    data[n] = b'\n';
    Ok(data)
}

// One small marker per local user, never inside a project. Refuse to start a
// new create while any earlier submission still needs a read-only check.
fn load_record(path: &Path, binding: &str) -> Result<String> {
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
            && m.len() == 102,
        PENDING
    );
    let mut text = String::new();
    f.take(103).read_to_string(&mut text)?;
    let tag = text
        .strip_prefix(binding)
        .and_then(|s| s.strip_prefix('\n'))
        .and_then(|s| s.strip_suffix('\n'))
        .context(PENDING)?;
    ensure!(valid_id(tag), PENDING);
    Ok(tag.to_owned())
}

fn arm(dir: &File, path: &Path, binding: &str, tag: &str) -> Result<()> {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    writeln!(f, "{binding}\n{tag}")?;
    f.sync_all()?;
    dir.sync_all()?;
    ensure!(load_record(path, binding)? == tag, STOP);
    Ok(())
}

fn execute(
    cli: &Local,
    t: &Target,
    recover: bool,
    unchanged: impl Fn() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let suffix = &t.folder[30..];
    let purpose = if recover {
        "verify an existing receipt without submitting"
    } else {
        "check availability for a new Secure Note"
    };
    let phrase = format!("READ {suffix}");
    let consent = prompt(&format!(
        "Bitwarden user {}\nFolder {} ({})\nTitle {}\nHidden field {}\nThe CLI returns values in this folder. Type {phrase} to {purpose} (hidden): ",
        t.user, t.vault, t.folder, t.title, t.field
    ))?;
    ensure!(consent.as_slice() == phrase.as_bytes() && unchanged(), STOP);
    submit(cli, t, None, recover, unchanged, prompt)
}

fn submit(
    cli: &Local,
    t: &Target,
    group: Option<&fields::Group<'_>>,
    recover: bool,
    unchanged: impl Fn() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let suffix = &t.folder[30..];
    let names = match group {
        Some(g) => g.fields.iter().map(|f| f.name).collect::<Vec<_>>(),
        None => vec![t.field.as_str()],
    };
    let root = cli.home.join(".local");
    let path = root.join(RECORD);
    // Validate the CLI, directory and current identity before taking a lock.
    let account = t.identity(cli)?;
    let base = t.binding(&account)?;
    // Domain separation keeps even a one-field file receipt out of manual recovery.
    let binding = match group {
        Some(g) => crate::policy::digest(&serde_json::to_vec(&(
            "bw-create-fields-v1",
            &base,
            g.file,
            &names,
        ))?),
        None => base.clone(),
    };
    let dir = File::open(&root)?;
    dir.try_lock()?;
    ensure!(unchanged(), STOP);
    ensure!(
        matches!(fs::symlink_metadata(root.join(EDIT_RECORD)), Err(e) if e.kind()==std::io::ErrorKind::NotFound),
        EDIT_PENDING
    );
    let tag = if recover {
        load_record(&path, &binding)?
    } else {
        ensure!(
            matches!(fs::symlink_metadata(&path), Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            PENDING
        );
        ensure!(t.absent(cli, &names)? == account && unchanged(), STOP);
        let (review, phrase) = match group {
            Some(g) => (
                g.review.as_str(),
                format!("CREATE FIELDS {} {suffix}", names.len()),
            ),
            None => ("", format!("CREATE {} {suffix}", t.field)),
        };
        let confirm = prompt(&format!(
            "{review}Create one personal Secure Note with a receipt in notes. Type {phrase} (hidden): "
        ))?;
        ensure!(confirm.as_slice() == phrase.as_bytes(), STOP);
        let tag = devkey::random();
        let data = if let Some(g) = group {
            encode_item(t, &tag, &g.fields)?
        } else {
            let key = prompt("New Bitwarden value (hidden): ")?;
            ensure!(key == prompt("Repeat Bitwarden value (hidden): ")?, STOP);
            encode(t, &tag, &key)?
        };
        ensure!(
            unchanged() && t.absent(cli, &names)? == account && unchanged(),
            STOP
        );
        let cmd = cli.command(&["create", "item"])?;
        ensure!(unchanged(), STOP);
        arm(&dir, &path, &binding, &tag)?;
        let result = transport::transport(cmd, Some(&data), false, Duration::from_secs(90));
        drop(data);
        result.map_err(|_| anyhow::anyhow!(PENDING))?;
        tag
    };
    let finish = || -> Result<()> {
        let id = t.verify(cli, &base, &tag, &names)?;
        if let Some(g) = group {
            ensure!(unchanged(), PENDING);
            edit::verify_created(cli, t, g, &id, &tag, &base)?;
        }
        ensure!(unchanged() && load_record(&path, &binding)? == tag, PENDING);
        fs::remove_file(path)?;
        dir.sync_all()?;
        Ok(())
    };
    finish().map_err(|_| anyhow::anyhow!(PENDING))?;
    if group.is_some() {
        return Ok(
            json!({"backend":"bitwarden","submitted":!recover,"recovered":recover,
        "receiptVerified":true,"selectedFieldsVerified":names.len(),"sourceChanged":false}),
        );
    }
    Ok(
        json!({"backend":"bitwarden","submitted":!recover,"recovered":recover,
        "receiptVerified":true,"fieldMetadataVerified":true,"valueVerified":false}),
    )
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(
    recover: bool,
    stage: &str,
    field: &str,
    user: &str,
    folder: &str,
    sha: &str,
) -> Result<()> {
    let initial = || -> Result<_> {
        let cli = local(user, folder, sha)?;
        let (config, backend) = active()?;
        ensure!(backend == Backend::Bw, STOP);
        Ok((cli, config))
    };
    let (cli, cfg) = initial().map_err(|_| anyhow::anyhow!(STOP))?;
    let t = Target::new(&cfg, stage, field, user, folder).map_err(|_| anyhow::anyhow!(STOP))?;
    let report = execute(
        &cli,
        &t,
        recover,
        || active().is_ok_and(|v| v.0 == cfg),
        crate::model_key::hidden_prompt,
    )
    .map_err(|e| {
        if e.to_string() == EDIT_PENDING {
            return e;
        }
        if recover || e.to_string() == PENDING {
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
