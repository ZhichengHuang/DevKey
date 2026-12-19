//! Local adapter for the custom-field layout in ShipKey 5f0f7d6
//! packages/core/src/backends/bitwarden.ts (MIT, Copyright (c) 2026 chekusu, Inc.).
//! The official client includes values even for "list". bw-list decodes only metadata.
use super::*;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use sha2::{Digest, Sha256};
use std::{env, io::BufRead, path::PathBuf, process::Command, time::Duration};

#[cfg(any(test, target_os = "macos"))]
pub(super) mod create;
#[cfg(any(test, target_os = "macos"))]
pub(super) mod edit;
pub(super) mod ledger;
const CREATE_RECORD: &str = "devkey-bw-create.pending";
const EDIT_RECORD: &str = "devkey-bw-edit.pending";

const FAILED: &str = "Bitwarden check stopped. Verify the local CLI digest, unlocked user, dedicated folder, personal Secure Notes and active configuration. No vault write requested.";

fn valid_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|v| !v.is_nil() && v.to_string() == id)
}

struct Local<'a> {
    home: PathBuf,
    sha: &'a str,
    session: Zeroizing<String>,
}

impl Local<'_> {
    fn command(&self, args: &[&str]) -> Result<Command> {
        let bin = self.home.join(".local/bin/bw");
        ensure!(
            self.home.is_absolute() && self.home.canonicalize()? == self.home,
            FAILED
        );
        for dir in [
            self.home.clone(),
            self.home.join(".local"),
            self.home.join(".local/bin"),
        ] {
            let m = fs::symlink_metadata(dir)?;
            ensure!(
                m.is_dir() && m.uid() == crate::uid() && m.mode() & 0o022 == 0,
                FAILED
            );
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&bin)?;
        let m = file.metadata()?;
        ensure!(
            m.is_file()
                && m.nlink() == 1
                && m.uid() == crate::uid()
                && m.mode() & 0o6022 == 0
                && m.mode() & 0o100 != 0
                && (1..=256 * 1024 * 1024).contains(&m.len()),
            FAILED
        );
        let mut h = Sha256::new();
        let n = std::io::copy(&mut (&mut file).take(m.len() + 1), &mut h)?;
        ensure!(
            n == m.len() && format!("{:x}", h.finalize()) == self.sha,
            FAILED
        );
        let mut cmd = Command::new(bin);
        cmd.env_clear()
            .current_dir("/")
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("BW_SESSION", self.session.as_str())
            .env("BW_NOINTERACTION", "true")
            .args(args);
        Ok(cmd)
    }

    fn read(&self, args: &[&str]) -> Result<Zeroizing<Vec<u8>>> {
        transport::transport(self.command(args)?, None, true, Duration::from_secs(45))
    }
}

// Derived structs also accept positional arrays. Request a map so an
// incompatible array can never silently substitute for named metadata.
// Unknown fields (including values) go through serde's IgnoredAny path.
#[derive(Serialize, PartialEq)]
#[serde(transparent)]
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct OnlyMap<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for OnlyMap<T> {
            type Value = Object<T>;
            fn expecting(&self, fmt: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                fmt.write_str("Bitwarden metadata object")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(OnlyMap(std::marker::PhantomData))
    }
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Status {
    status: String,
    user_id: String,
    server_url: Option<String>,
    last_sync: String,
}

#[derive(Deserialize)]
struct Folder {
    id: Option<String>,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    id: String,
    name: String,
    folder_id: String,
    organization_id: Option<String>,
    deleted_date: Option<String>,
    #[serde(rename = "type")]
    kind: u8,
    fields: Option<Vec<Object<Field>>>,
}

#[derive(Deserialize)]
struct Field {
    name: String,
    #[serde(rename = "type")]
    kind: u8,
}

fn check_folders(bytes: &[u8], folder: &str, title: &str) -> Result<()> {
    let list: Vec<Object<Folder>> = serde_json::from_slice(bytes)?;
    ensure!(list.len() <= MAX_ROWS, FAILED);
    let mut found = false;
    for Object(f) in list {
        if f.id.as_deref() == Some(folder) || f.name.eq_ignore_ascii_case(title) {
            ensure!(
                !found && f.id.as_deref() == Some(folder) && f.name == title,
                FAILED
            );
            found = true;
        }
    }
    ensure!(found, FAILED);
    Ok(())
}

fn inventory(
    bytes: &[u8],
    folder: &str,
    prefix: &str,
    plan: &Plan<'_>,
) -> Result<review::Inventory> {
    let notes: Vec<Object<Note>> = serde_json::from_slice(bytes)?;
    ensure!(notes.len() <= MAX_ROWS, FAILED);
    let mut ids = BTreeSet::new();
    let mut titles = BTreeSet::new();
    let mut pairs = Vec::new();
    let mut field_count = 0;
    for Object(note) in &notes {
        ensure!(
            note.folder_id == folder
                && valid_id(&note.id)
                && ids.insert(&note.id)
                && titles.insert(note.name.to_ascii_lowercase())
                && note.kind == 2
                && note.organization_id.is_none()
                && note.deleted_date.is_none(),
            FAILED
        );
        for Object(field) in note.fields.iter().flatten() {
            field_count += 1;
            ensure!(field_count <= 8192, FAILED);
            // Config validation excludes dots in the project and dashes in
            // the environment, so this prefix has exactly one interpretation.
            if let Some(name) = field.name.strip_prefix(prefix) {
                ensure!(field.kind == 1 && pairs.len() < MAX_ROWS, FAILED);
                pairs.push((note.name.as_str(), name));
            }
        }
    }
    let mut result = review::compare(pairs, Backend::Bw, plan, true)?;
    result.report["folderIdCompared"] = json!(true);
    result.report["userIdCompared"] = json!(true);
    result.report["cliMayReturnValues"] = json!(true);
    Ok(result)
}

fn status(bytes: &[u8], user: &str) -> Result<Status> {
    let Object(s): Object<Status> = serde_json::from_slice(bytes)?;
    ensure!(
        s.status == "unlocked" && s.user_id == user && !s.last_sync.is_empty(),
        FAILED
    );
    Ok(s)
}

fn checked(
    config: &Value,
    stage: &str,
    plan: &Plan<'_>,
    user: &str,
    folder: &str,
    read: impl Fn(&[&str]) -> Result<Zeroizing<Vec<u8>>>,
    unchanged: impl Fn() -> bool,
) -> Result<review::Inventory> {
    let status = || status(&read(&["status"])?, user);
    let folders = || {
        check_folders(
            &read(&["list", "folders"])?,
            folder,
            config["vault"].as_str().context(FAILED)?,
        )
    };
    let before = status()?;
    folders()?;
    ensure!(unchanged(), FAILED);
    let prefix = format!("{}-{stage}.", config["project"].as_str().context(FAILED)?);
    let report = inventory(
        &read(&["list", "items", "--folderid", folder])?,
        folder,
        &prefix,
        plan,
    )?;
    folders()?;
    ensure!(status()? == before && unchanged(), FAILED);
    Ok(report)
}

fn local<'a>(user: &str, folder: &str, sha: &'a str) -> Result<Local<'a>> {
    ensure!(
        crate::uid() != 0
            && valid_id(user)
            && valid_id(folder)
            && user != folder
            && sha.len() == 64
            && sha
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        FAILED
    );
    let cli = Local {
        home: PathBuf::from(env::var_os("HOME").context(FAILED)?),
        session: Zeroizing::new(env::var("BW_SESSION")?),
        sha,
    };
    ensure!(
        !cli.session.is_empty()
            && cli.session.len() <= 4096
            && cli.session.bytes().all(|c| c.is_ascii_graphic()),
        FAILED
    );
    Ok(cli)
}

fn inspect(stage: &str, user: &str, folder: &str, sha: &str) -> Result<review::Inventory> {
    let cli = local(user, folder, sha)?;
    let (config, backend) = active()?;
    ensure!(backend == Backend::Bw, FAILED);
    let plan = plan(&config, backend, stage)?;
    let project = config["project"].as_str().context(FAILED)?;
    let vault = config["vault"].as_str().context(FAILED)?;
    let phrase = format!("CHECK {}", &folder[30..]);
    eprintln!(
        "Bitwarden user {user}\nFolder {vault} ({folder})\nProject {project}, environment {stage}\nThe CLI returns all items including values in this folder. Use a dedicated folder only. Type {phrase} to compare names."
    );
    let mut answer = String::new();
    std::io::stdin().lock().take(64).read_line(&mut answer)?;
    ensure!(answer == format!("{phrase}\n"), FAILED);
    checked(
        &config,
        stage,
        &plan,
        user,
        folder,
        |args| cli.read(args),
        || active().ok().is_some_and(|v| v.0 == config),
    )
}

pub(super) fn run(stage: &str, user: &str, folder: &str, sha: &str) -> Result<()> {
    // Never attach errors that may contain untrusted CLI data.
    let result = inspect(stage, user, folder, sha).map_err(|_| anyhow::anyhow!(FAILED))?;
    println!("{}", result.report);
    ensure!(
        result.unmatched.is_empty(),
        "Check missing, misplaced or ambiguous Bitwarden fields."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const USER: &str = "54bccfb1-49d7-4185-88c4-2ef771cd8ffb";
    const FOLDER: &str = "563f1868-4d72-49f3-aa52-2ef772ac8ffb";

    #[test]
    fn only_current_config_can_start_or_report_a_bitwarden_list() {
        let cfg = json!({"vault":"Test","project":"test","providers":{"Item":{"fields":["TEST"]}}});
        let plan = plan(&cfg, Backend::Bw, "dev").unwrap();
        for calls in [2, 5] {
            let query_count = std::cell::Cell::new(0);
            let result = checked(
                &cfg,
                "dev",
                &plan,
                USER,
                FOLDER,
                |args| {
                    query_count.set(query_count.get() + 1);
                    let v = match args {
                        ["status"] => {
                            json!({"userId":USER,"status":"unlocked","lastSync":"2026-12-01"})
                        }
                        ["list", "folders"] => json!([{"id":FOLDER,"name":"Test"}]),
                        ["list", "items", "--folderid", FOLDER] => json!([]),
                        _ => panic!("unexpected query"),
                    };
                    Ok(Zeroizing::new(serde_json::to_vec(&v)?))
                },
                || query_count.get() != calls,
            );
            assert!(result.is_err());
            assert_eq!(query_count.get(), calls);
        }
    }

    #[test]
    fn bitwarden_metadata_requires_unique_named_members() {
        for invalid in [
            r#"["test-dev.FIELD",1]"#,
            r#"{"name":"one","name":"two","type":1}"#,
            r#"{"type":1,"type":1,"name":"one"}"#,
        ] {
            assert!(serde_json::from_str::<Object<Field>>(invalid).is_err());
        }
        let Object(f): Object<Field> =
            serde_json::from_str(r#"{"name":"test-dev.FIELD","type":1,"value":"CANARY"}"#).unwrap();
        assert_eq!(f.name, "test-dev.FIELD");
    }
}
