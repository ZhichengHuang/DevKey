use super::*;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

pub(super) const USER: &str = "1194ff34-5ab1-4000-8093-c64fbbd2b359";
pub(super) const FOLDER: &str = "62b0293a-f456-475f-ac46-0b08b26c801a";
pub(super) const CLI: &[u8] = include_bytes!("fixture.py");
const ANSWERS: [&str; 4] = [
    "READ 857e11",
    "UPDATE example-devkey-dev.DEMO_TEST 857e11",
    "SYNTHETIC_ONLY",
    "SYNTHETIC_ONLY",
];

pub(super) struct Lab(pub(super) PathBuf);
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Lab {
    pub(super) fn new(mode: &str) -> Self {
        let root = env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(devkey::random());
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(root.join(".local/bin"))
            .unwrap();
        let exe = root.join(".local/bin/bw");
        fs::write(&exe, CLI).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(root.join("mode"), mode).unwrap();
        Self(root)
    }
    pub(super) fn record(&self) -> PathBuf {
        self.0.join(".local").join(EDIT_RECORD)
    }
    pub(super) fn submits(&self) -> usize {
        fs::read_to_string(self.0.join("calls"))
            .unwrap_or_default()
            .lines()
            .filter(|l| *l == format!("edit item {ID}"))
            .count()
    }
    pub(super) fn attempt(&self, action: Action, answers: &[&str], drift: bool) -> Result<Value> {
        let sha = crate::policy::digest(CLI);
        let cli = Local {
            home: self.0.clone(),
            sha: &sha,
            session: Zeroizing::new("FAKE_SESSION".to_owned()),
        };
        let cfg = json!({"backend":"bitwarden","project":"example-devkey","vault":"Demo Vault",
            "providers":{"Example (Test)":{"fields":["DEMO_TEST","DEMO_KEEP"]}}});
        let target = Edit::new(&cfg, "dev", "DEMO_TEST", USER, FOLDER, ID)?;
        let mut lines = answers.iter();
        let stable = std::cell::Cell::new(true);
        execute(
            &cli,
            &target,
            action,
            || stable.get(),
            |msg| {
                assert!(!msg.contains("SYNTHETIC_ONLY") && !msg.contains("PRIVATE_"));
                if drift && msg.starts_with("Repeat") {
                    stable.set(false)
                }
                Ok(Zeroizing::new(
                    lines.next().expect("unexpected prompt").as_bytes().to_vec(),
                ))
            },
        )
    }
}

pub(super) const ID: &str = "68b73687-5007-4e1f-8291-c872c2857e11";

#[test]
fn bitwarden_edit_preserves_notes_order_and_other_environments() {
    for (action, mode, verb) in [
        (Action::Update, "ok", "UPDATE"),
        (Action::Add, "add", "ADD"),
    ] {
        let lab = Lab::new(mode);
        let mut lines = ANSWERS;
        let phrase = format!("{verb} example-devkey-dev.DEMO_TEST 857e11");
        lines[1] = &phrase;
        let out = lab.attempt(action, &lines, false).unwrap();
        assert_eq!(
            out,
            json!({"backend":"bitwarden","submitted":true,"recovered":false,"targetValueVerified":true,"otherContentsVerified":true})
        );
        assert_eq!(lab.submits(), 1);
        assert!(!lab.record().exists());
        let calls = fs::read_to_string(lab.0.join("calls")).unwrap();
        assert!(!calls.contains("PRIVATE_") && !calls.contains("SYNTHETIC_ONLY"));
    }
}

#[test]
fn bitwarden_edit_refuses_drift_conflict_and_redaction() {
    for mode in [
        "redacted",
        "unknown",
        "duplicate",
        "race",
        "version",
        "switch",
        "add",
    ] {
        let lab = Lab::new(mode);
        assert!(
            lab.attempt(Action::Update, &ANSWERS, false).is_err(),
            "{mode}"
        );
        assert_eq!(lab.submits(), 0);
        assert!(!lab.record().exists());
    }
    let lab = Lab::new("ok");
    assert!(lab.attempt(Action::Update, &["cancel"], false).is_err());
    assert!(!lab.0.join("calls").exists());
    assert!(lab.attempt(Action::Add, &ANSWERS[..1], false).is_err());
    assert!(
        lab.attempt(Action::Update, &[ANSWERS[0], "cancel"], false)
            .is_err()
    );
    assert!(lab.attempt(Action::Update, &ANSWERS, true).is_err());
    for other in ["PRIVATE_OLD", "op://x", ""] {
        let mut lines = ANSWERS;
        lines[2] = other;
        lines[3] = other;
        assert!(lab.attempt(Action::Update, &lines, false).is_err());
    }
    let creating = lab.0.join(".local").join(CREATE_RECORD);
    symlink(lab.0.join("missing"), creating).unwrap();
    assert_eq!(
        lab.attempt(Action::Update, &ANSWERS[..1], false)
            .unwrap_err()
            .to_string(),
        CREATE_PENDING
    );
    assert_eq!(lab.submits(), 0);
}

#[test]
fn bitwarden_edit_recovery_is_read_only_and_version_bound() {
    let lab = Lab::new("lost");
    assert!(lab.attempt(Action::Update, &ANSWERS, false).is_err());
    let bytes = fs::read_to_string(lab.record()).unwrap();
    assert!(!bytes.contains("PRIVATE_") && !bytes.contains("SYNTHETIC_ONLY"));
    assert!(lab.attempt(Action::Update, &ANSWERS[..1], false).is_err());
    assert!(
        lab.attempt(Action::Verify, &[ANSWERS[0], "wrong"], false)
            .is_err()
    );
    assert_eq!(fs::read_to_string(lab.record()).unwrap(), bytes);
    let out = lab
        .attempt(Action::Verify, &[ANSWERS[0], ANSWERS[2]], false)
        .unwrap();
    assert_eq!(
        out,
        json!({"backend":"bitwarden","recovered":true,"submitted":false,"targetValueVerified":true,"otherContentsVerified":false})
    );
    assert!(!lab.record().exists());
    assert_eq!(lab.submits(), 1);
    for mode in ["mismatch", "stale"] {
        let lab = Lab::new(mode);
        assert!(lab.attempt(Action::Update, &ANSWERS, false).is_err());
        assert!(lab.record().exists());
        if mode == "stale" {
            assert!(lab.attempt(Action::Verify, &ANSWERS[..1], false).is_err());
        }
        assert_eq!(lab.submits(), 1);
    }
}

pub(super) fn sample(title: &str) -> Value {
    json!({"id":ID,"name":title,"object":"item","folderId":FOLDER,"type":2,"secureNote":{"type":0},
        "favorite":true,"reprompt":0,"notes":"PRIVATE_NOTE","creationDate":"2026-12-16T00:00:00Z",
        "revisionDate":"2026-12-17T00:00:00Z","organizationId":null,"deletedDate":null,"archivedDate":null,
        "fields":[{"type":1,"name":"example-devkey-qa.DEMO_KEEP","value":"PRIVATE_KEEP"}]})
}

#[test]
fn bitwarden_edit_matches_shipkey_merge() {
    let rows = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../checks/fixtures/vault.tsv"
    ));
    let mut count = 0;
    for stage in ["dev", "test_2", "prod"] {
        for row in rows.lines() {
            let [title, field, _, custom]: [&str; 4] =
                row.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let cfg = json!({"backend":"bitwarden","project":"example-devkey","vault":"Demo Vault",
                "providers":{(title):{"fields":[field,"DEMO_KEEP"]}}});
            let t = Edit::new(&cfg, stage, field, USER, FOLDER, ID).unwrap();
            let name = custom.replace("-dev.", &format!("-{stage}."));
            for action in [Action::Add, Action::Update] {
                let mut note = sample(title);
                let fields = note["fields"].as_array_mut().unwrap();
                if action == Action::Update {
                    fields.insert(0, json!({"name":name,"type":1,"value":"PRIVATE_OLD"}));
                }
                let Object(mut item): Object<Item> = serde_json::from_value(note.clone()).unwrap();
                t.validate(&item).unwrap();
                item.change(&t.target.field, action, key(b"SYNTHETIC_ONLY").unwrap())
                    .unwrap();
                if action == Action::Update {
                    note["fields"][0]["value"] = json!("SYNTHETIC_ONLY");
                } else {
                    note["fields"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"name":name,"type":1,"value":"SYNTHETIC_ONLY"}));
                }
                let data = item.encoded().unwrap();
                let decoded = STANDARD.decode(data.strip_suffix(b"\n").unwrap()).unwrap();
                assert_eq!(serde_json::from_slice::<Value>(&decoded).unwrap(), note);
                count += 1;
            }
        }
    }
    assert_eq!(count, 312);
}

#[test]
fn bitwarden_edit_rejects_unsupported_notes() {
    let cfg = json!({"backend":"bitwarden","project":"example-devkey","vault":"Demo Vault",
        "providers":{"Example":{"fields":["DEMO_KEEP"]}}});
    let t = Edit::new(&cfg, "qa", "DEMO_KEEP", USER, FOLDER, ID).unwrap();
    let accepts =
        |n| serde_json::from_value::<Object<Item>>(n).is_ok_and(|n| t.validate(&n.0).is_ok());
    for (path, value) in [
        ("/reprompt", json!(1)),
        ("/organizationId", json!(USER)),
        ("/deletedDate", json!("2026-12-19")),
        ("/archivedDate", json!("2026-12-19")),
        ("/revisionDate", json!("2020-01-01T00:00:00Z")),
        ("/fields/0/type", json!(0)),
        ("/fields/0/value", Value::Null),
        ("/fields/0/name", json!("other-qa.DEMO_KEEP")),
        ("/fields/0/name", json!("example-devkey-qa.UNKNOWN")),
        ("/secureNote", json!([0])),
        ("/fields", json!([])),
        ("/favorite", json!("true")),
    ] {
        let mut n = sample("Example");
        *n.pointer_mut(path).unwrap() = value;
        assert!(!accepts(n), "{path}");
    }
    for (k, v) in [
        ("key", json!("PRIVATE")),
        ("attachments", json!([{}])),
        ("collectionIds", json!([ID])),
        ("extra", Value::Null),
    ] {
        let mut n = sample("Example");
        n[k] = v;
        assert!(!accepts(n));
    }
    let mut n = sample("Example");
    n["fields"] = json!([n["fields"][0], n["fields"][0]]);
    assert!(!accepts(n));
}
