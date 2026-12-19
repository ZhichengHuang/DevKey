//! Read-only Bitwarden source for ShipKey 5f0f7d6 buildStatus.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Never expose values to the agent, store them on disk or contact destinations.
use super::*;

const STOP: &str = "Bitwarden ledger comparison stopped. Check consent, CLI, account, personal folder, pending changes and matching private ShipKey records. No write requested.";
type Fields = BTreeMap<String, Zeroizing<String>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    folder_id: String,
    name: String,
    object: String,
    #[serde(rename = "type")]
    kind: u8,
    secure_note: Object<Secure>,
    reprompt: u8,
    organization_id: Option<()>,
    archived_date: Option<()>,
    deleted_date: Option<()>,
    collection_ids: Option<Vec<()>>,
    fields: Vec<Object<Hidden>>,
}

#[derive(Deserialize)]
struct Secure {
    #[serde(rename = "type")]
    kind: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hidden {
    name: String,
    #[serde(rename = "type")]
    kind: u8,
    #[serde(deserialize_with = "private")]
    value: Zeroizing<String>,
    linked_id: Option<()>,
}

fn private<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Zeroizing<String>, D::Error> {
    String::deserialize(d).map(Zeroizing::new)
}

fn values(bytes: &[u8], folder: &str, project: &str, env: &str, plan: &Plan<'_>) -> Result<Fields> {
    let notes: Vec<Object<Entry>> = serde_json::from_slice(bytes)?;
    ensure!(notes.len() <= MAX_ROWS, STOP);
    let mut ids = BTreeSet::new();
    let mut titles = BTreeSet::new();
    let mut result = Fields::new();
    let mut count = 0;
    for Object(note) in notes {
        ensure!(
            valid_id(&note.id)
                && ids.insert(note.id)
                && titles.insert(note.name.to_ascii_lowercase())
                && note.folder_id == folder
                && note.object == "item"
                && note.kind == 2
                && note.secure_note.0.kind == 0
                && note.reprompt == 0
                && note.organization_id.is_none()
                && note.archived_date.is_none()
                && note.deleted_date.is_none()
                && note.collection_ids.as_ref().is_none_or(Vec::is_empty)
                && !note.fields.is_empty(),
            STOP
        );
        let mut seen = BTreeSet::new();
        for Object(f) in note.fields {
            count += 1;
            let (section, key) = f.name.split_once('.').context(STOP)?;
            let (owner, stage) = section.rsplit_once('-').context(STOP)?;
            ensure!(
                count <= 8192
                    && f.kind == 1
                    && f.linked_id.is_none()
                    && (1..=4096).contains(&f.value.len())
                    && owner == project
                    && valid_env(stage)
                    && plan.assignments.get(key) == Some(&note.name)
                    && seen.insert(f.name.to_ascii_lowercase()),
                STOP
            );
            if stage == env {
                ensure!(result.insert(key.to_owned(), f.value).is_none(), STOP);
            }
        }
    }
    Ok(result)
}

fn inspect(stage: &str, user: &str, folder: &str, sha: &str) -> Result<(Value, bool)> {
    let cli = local(user, folder, sha)?;
    let (config, backend) = active()?;
    ensure!(backend == Backend::Bw, STOP);
    let mapping = plan(&config, backend, stage)?;
    let project = config["project"].as_str().context(STOP)?;
    let vault = config["vault"].as_str().context(STOP)?;
    let root = cli.home.join(".local");
    let path = cli.home.join(".shipkey/synced.json");
    ensure!(
        cli.home.is_absolute() && cli.home.canonicalize()? == cli.home,
        STOP
    );
    let phrase = format!("COMPARE {stage} {}", &folder[30..]);
    eprintln!(
        "Bitwarden user {user}\nFolder {vault} ({folder})\nProject {project}, environment {stage}\nRead the dedicated folder including values and compare with ~/.shipkey/synced.json. No remote target check. Type {phrase} to compare records."
    );
    let mut answer = String::new();
    std::io::stdin().lock().take(96).read_line(&mut answer)?;
    ensure!(
        answer == format!("{phrase}\n") && active()?.0 == config,
        STOP
    );

    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(&root)?;
    dir.try_lock()?;
    let stable = || -> Result<()> {
        for file in [CREATE_RECORD, EDIT_RECORD] {
            ensure!(
                matches!(fs::symlink_metadata(root.join(file)),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                STOP
            );
        }
        ensure!(active()?.0 == config, STOP);
        Ok(())
    };
    stable()?;
    let report = destination::ledger::vault_records(
        &config,
        None,
        stage,
        path.to_str().context(STOP)?,
        || {
            let identity = || -> Result<Status> {
                let account = status(&cli.read(&["status"])?, user)?;
                check_folders(&cli.read(&["list", "folders"])?, folder, vault)?;
                Ok(account)
            };
            let list = || cli.read(&["list", "items", "--folderid", folder]);
            let before = identity()?;
            stable()?;
            let first = list()?;
            let selected = values(&first, folder, project, stage, &mapping)?;
            ensure!(identity()? == before, STOP);
            stable()?;
            // Re-read all bytes, including revision metadata and out-of-scope
            // environments. Refuse even a reordering rather than mix snapshots.
            ensure!(list()? == first && identity()? == before, STOP);
            Ok(selected)
        },
    )?;
    stable()?;
    Ok(report)
}

pub(in crate::scan::project::vault) fn run(
    stage: &str,
    user: &str,
    folder: &str,
    sha: &str,
) -> Result<()> {
    let (report, ok) = inspect(stage, user, folder, sha).map_err(|_| anyhow::anyhow!(STOP))?;
    println!("{report}");
    ensure!(
        ok,
        "Review the local records and current vault separately. Do not resubmit automatically."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FOLDER: &str = "62b0293a-f456-475f-ac46-0b08b26c801a";
    fn sample() -> Value {
        json!([{
            "id":"68b73687-5007-4e1f-8291-c872c2857e11","name":"First","folderId":FOLDER,
            "type":2,"secureNote":{"type":0},"object":"item","reprompt":0,
            "fields":[{"type":1,"name":"sample-dev.A","value":"  synthetic € "},
                      {"type":1,"name":"sample-prod.A","value":"out-of-scope"}]
        },{
            "id":"c5aad752-108f-4252-aaa0-6423d4655dbe","name":"Second","folderId":FOLDER,
            "type":2,"secureNote":{"type":0},"object":"item","reprompt":0,"collectionIds":[],
            "fields":[{"type":1,"name":"sample-dev.B","value":"synthetic+/="}]
        }])
    }
    fn read(bytes: &[u8]) -> Result<Fields> {
        let config = json!({"project":"sample","vault":"Test","providers":{"First":{"fields":["A"]},"Second":{"fields":["B"]}}});
        values(
            bytes,
            FOLDER,
            "sample",
            "dev",
            &plan(&config, Backend::Bw, "dev")?,
        )
    }
    #[test]
    fn bitwarden_ledger_selects_exact_values_across_notes_and_scopes() {
        let data = read(&serde_json::to_vec(&sample()).unwrap()).unwrap();
        assert_eq!(data.len(), 2);
        assert!(data["A"].as_str() == "  synthetic € " && data["B"].as_str() == "synthetic+/=");
    }
    #[test]
    fn bitwarden_ledger_rejects_ambiguous_or_unreadable_fields() {
        for (path, v) in [
            ("/0/reprompt", json!(1)),
            ("/0/archivedDate", json!("archived")),
            ("/0/organizationId", json!(FOLDER)),
            ("/0/deletedDate", json!("deleted")),
            ("/0/collectionIds", json!([FOLDER])),
            ("/0/folderId", Value::Null),
            ("/0/fields/0/name", json!("other-dev.A")),
            ("/0/fields/0/name", json!("sample-prod.A")),
            ("/0/fields/0/name", json!("sample-dev.B")),
            ("/0/fields/0/type", json!(0)),
            ("/0/fields/0/value", Value::Null),
            ("/0/fields/0/value", json!("")),
            ("/0/fields/0/linkedId", json!(2)),
            ("/0/fields/0/value", json!("x".repeat(4097))),
            ("/0/fields/0", json!(["sample-dev.A", 1, "test"])),
            ("/1/id", sample()[0]["id"].clone()),
        ] {
            let mut n = sample();
            let (parent, k) = path.rsplit_once('/').unwrap();
            if let Some(v0) = n.pointer_mut(path) {
                *v0 = v;
            } else {
                n.pointer_mut(parent).unwrap()[k] = v;
            }
            assert!(read(&serde_json::to_vec(&n).unwrap()).is_err(), "{path}");
        }
        let duplicate =
            sample()
                .to_string()
                .replacen("\"reprompt\":0", "\"reprompt\":1,\"reprompt\":0", 1);
        assert!(read(duplicate.as_bytes()).is_err());
    }
}
