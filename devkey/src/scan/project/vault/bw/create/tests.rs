use super::*;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

const USER: &str = "1194ff34-5ab1-4000-8093-c64fbbd2b359";
const FOLDER: &str = "62b0293a-f456-475f-ac46-0b08b26c801a";
const CLI: &[u8] = include_bytes!("fixture.py");
const ANSWERS: [&str; 4] = [
    "READ 6c801a",
    "CREATE example-devkey-dev.DEMO_TEST 6c801a",
    "SYNTHETIC_ONLY",
    "SYNTHETIC_ONLY",
];

struct Lab(PathBuf);
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Lab {
    fn new(mode: &str) -> Self {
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
    fn record(&self) -> PathBuf {
        self.0.join(".local").join(RECORD)
    }
    fn submits(&self) -> usize {
        fs::read_to_string(self.0.join("calls"))
            .unwrap_or_default()
            .lines()
            .filter(|l| *l == "create item")
            .count()
    }
    fn attempt(&self, recover: bool, answers: &[&str], drift: bool) -> Result<Value> {
        let sha = crate::policy::digest(CLI);
        let cli = Local {
            home: self.0.clone(),
            sha: &sha,
            session: Zeroizing::new("FAKE_SESSION".to_owned()),
        };
        let cfg = json!({"backend":"bitwarden","project":"example-devkey","vault":"Demo Vault",
            "providers":{"Example (Test)":{"fields":["DEMO_TEST"]}}});
        let target = Target::new(&cfg, "dev", "DEMO_TEST", USER, FOLDER)?;
        let mut lines = answers.iter();
        let stable = std::cell::Cell::new(true);
        execute(
            &cli,
            &target,
            recover,
            || stable.get(),
            |msg| {
                assert!(!msg.contains("SYNTHETIC_ONLY"));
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

#[test]
fn bitwarden_create_single_hidden_field_and_receipt() {
    let lab = Lab::new("ok");
    let out = lab.attempt(false, &ANSWERS, false).unwrap();
    assert_eq!(
        out,
        json!({"backend":"bitwarden","submitted":true,"recovered":false,"receiptVerified":true,"fieldMetadataVerified":true,"valueVerified":false})
    );
    assert_eq!(lab.submits(), 1);
    assert!(!lab.record().exists());
    assert!(lab.attempt(false, &ANSWERS[..1], false).is_err());
    assert_eq!(lab.submits(), 1);
    assert!(
        !fs::read_to_string(lab.0.join("calls"))
            .unwrap()
            .contains("SYNTHETIC_ONLY")
    );
}

#[test]
fn bitwarden_absence_requires_all_states_and_stable_identity() {
    for mode in ["exists", "misplaced", "trash", "archived", "race", "switch"] {
        let lab = Lab::new(mode);
        let prompts = if matches!(mode, "race" | "switch") {
            4
        } else {
            1
        };
        assert!(
            lab.attempt(false, &ANSWERS[..prompts], false).is_err(),
            "{mode}"
        );
        assert_eq!(lab.submits(), 0);
        assert!(!lab.record().exists());
    }
}

#[test]
fn bitwarden_unconfirmed_create_only_rechecks_the_original_receipt() {
    for mode in ["lost", "mismatch", "duplicate", "bad-field"] {
        let lab = Lab::new(mode);
        let error = lab.attempt(false, &ANSWERS, false).unwrap_err();
        assert_eq!(error.to_string(), PENDING);
        assert_eq!(lab.submits(), 1);
        let record = fs::read_to_string(lab.record()).unwrap();
        assert_eq!(record.len(), 102);
        assert!(!record.contains("SYNTHETIC_ONLY"));
        assert!(lab.attempt(false, &ANSWERS[..1], false).is_err());
        if mode != "lost" {
            assert!(lab.attempt(true, &ANSWERS[..1], false).is_err());
        }
        fs::write(lab.0.join("mode"), "other").unwrap();
        assert!(lab.attempt(true, &ANSWERS[..1], false).is_err());
        assert_eq!(record, fs::read_to_string(lab.record()).unwrap());
        fs::write(lab.0.join("mode"), "ok").unwrap();
        let out = lab.attempt(true, &ANSWERS[..1], false).unwrap();
        assert_eq!(out["recovered"], true);
        assert_eq!(out["submitted"], false);
        assert_eq!(lab.submits(), 1);
        assert!(!lab.record().exists());
    }
}

#[test]
fn bitwarden_cancel_and_config_drift_stop_before_submission() {
    let lab = Lab::new("ok");
    assert!(lab.attempt(false, &["cancel"], false).is_err());
    assert!(!lab.0.join("calls").exists());
    // Each case needs an uncontended directory at the start. An unrelated
    // concurrent fork can retain the previous flock until exec, making
    // later failures look like validation errors or breaking lock setup.
    let mut mismatch = ANSWERS;
    mismatch[3] = "other";
    for (answers, drift) in [
        (&[ANSWERS[0], "cancel"][..], false),
        (&mismatch[..], false),
        (&ANSWERS[..], true),
    ] {
        let lab = Lab::new("ok");
        assert_eq!(
            lab.attempt(false, answers, drift).unwrap_err().to_string(),
            STOP
        );
        assert_eq!(lab.submits(), 0);
        assert!(!lab.record().exists());
    }
}

#[test]
fn bitwarden_busy_directory_fails_with_would_block_before_submission() {
    let busy = Lab::new("ok");
    let dir = File::open(busy.0.join(".local")).unwrap();
    dir.try_lock().unwrap();
    let error = busy.attempt(false, &ANSWERS[..1], false).unwrap_err();
    assert!(matches!(
        error.downcast_ref::<std::fs::TryLockError>(),
        Some(std::fs::TryLockError::WouldBlock)
    ));
    assert_eq!(busy.submits(), 0);
    assert!(!busy.record().exists());
}

#[test]
fn bitwarden_unsafe_receipt_stops_create_and_recovery() {
    for recover in [true, false] {
        let lab = Lab::new("ok");
        symlink(lab.0.join("missing"), lab.record()).unwrap();
        let error = lab.attempt(recover, &ANSWERS[..1], false).unwrap_err();
        if recover {
            assert_eq!(
                error
                    .downcast_ref::<std::io::Error>()
                    .and_then(std::io::Error::raw_os_error),
                Some(libc::ELOOP)
            );
        } else {
            assert_eq!(error.to_string(), PENDING);
        }
        assert_eq!(lab.submits(), 0);
        assert!(!lab.0.join("missing").exists());
    }
}

#[test]
fn bitwarden_create_matches_shipkey_note_layout() {
    let rows = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../checks/fixtures/vault.tsv"
    ));
    let tag = devkey::random();
    let mut count = 0;
    for stage in ["dev", "test_2", "prod"] {
        for row in rows.lines() {
            let [title, field, _, custom]: [&str; 4] =
                row.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let cfg = json!({"backend":"bitwarden","project":"example-devkey","vault":"Demo Vault",
                "providers":{(title):{"fields":[field]}}});
            let t = Target::new(&cfg, stage, field, USER, FOLDER).unwrap();
            let data = encode(&t, &tag, b"SYNTHETIC_ONLY").unwrap();
            let bytes = STANDARD.decode(data.strip_suffix(b"\n").unwrap()).unwrap();
            let payload: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                payload,
                json!({"name":title,"type":2,"secureNote":{"type":0},
                "notes":format!("devkey-bw-{tag}"),"folderId":FOLDER,
                "fields":[{"type":1,"name":custom.replace("-dev.",&format!("-{stage}.")),"value":"SYNTHETIC_ONLY"}]})
            );
            count += 1;
        }
    }
    assert_eq!(count, 156);
}
