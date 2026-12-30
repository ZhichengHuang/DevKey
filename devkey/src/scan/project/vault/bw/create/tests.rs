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
                "providers":{(title):{"fields":[field,"DEMO_EXTRA"]}}});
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
            let extra = Target::new(&cfg, stage, "DEMO_EXTRA", USER, FOLDER).unwrap();
            let data = encode_item(
                &t,
                &tag,
                &[
                    Hidden {
                        kind: 1,
                        name: &t.field,
                        value: "SYNTHETIC_ONLY",
                    },
                    Hidden {
                        kind: 1,
                        name: &extra.field,
                        value: "PRIVATE_ADDED",
                    },
                ],
            )
            .unwrap();
            let bytes = STANDARD.decode(data.strip_suffix(b"\n").unwrap()).unwrap();
            let mut expected = payload;
            expected["fields"].as_array_mut().unwrap().push(json!({
                "type":1,"name":format!("example-devkey-{stage}.DEMO_EXTRA"),"value":"PRIVATE_ADDED"
            }));
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected);
            count += 1;
        }
    }
    assert_eq!(count, 156);
}

const MULTI: &[u8] =
    b"DEMO_EXTRA='PRIVATE_ADDED'\nIGNORE=PRIVATE_UNUSED\nDEMO_TEST=SYNTHETIC_ONLY\n";
const CHOICES: [&str; 2] = ["READ 6c801a", "CREATE FIELDS 2 6c801a"];
fn request() -> Vec<String> {
    [
        "dev",
        ".env.dev",
        USER,
        FOLDER,
        "digest",
        "DEMO_TEST",
        "DEMO_EXTRA",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn file_attempt(
    lab: &Lab,
    args: &[String],
    verify: bool,
    answers: &[&str],
    source: &[u8],
    drift: bool,
) -> Result<Value> {
    let mut keys = vec!["DEMO_TEST".to_owned(), "DEMO_EXTRA".to_owned()];
    keys.extend((0..6).map(|i| format!("MORE_{i}")));
    let cfg = json!({"backend":"bitwarden","project":"example-devkey","vault":"Demo Vault",
        "providers":{"Example (Test)":{"fields":keys},"Other":{"fields":["OTHER"]}}});
    let cli = Local {
        home: lab.0.clone(),
        sha: &crate::policy::digest(CLI),
        session: Zeroizing::new("FAKE_SESSION".to_owned()),
    };
    let changed = std::cell::Cell::new(false);
    let mut replies = answers.iter();
    let result = fields::execute_fields(
        &cli,
        &cfg,
        args,
        verify,
        |name| {
            assert!(name.starts_with(".env.dev"));
            Ok(Input {
                mode: 0o600,
                bytes: Zeroizing::new(if changed.get() {
                    b"changed".to_vec()
                } else {
                    source.to_vec()
                }),
            })
        },
        || true,
        |msg| {
            assert!(!msg.contains("PRIVATE_") && !msg.contains("SYNTHETIC_ONLY"));
            if msg.contains("CREATE FIELDS") {
                assert!(msg.contains("Line 3: ADD example-devkey-dev.DEMO_TEST"));
                if args.len() == 7 {
                    assert!(msg.contains("Line 1: ADD example-devkey-dev.DEMO_EXTRA"));
                }
                changed.set(drift);
            }
            Ok(Zeroizing::new(
                replies
                    .next()
                    .expect("unexpected prompt")
                    .as_bytes()
                    .to_vec(),
            ))
        },
    );
    assert!(replies.next().is_none());
    result
}

#[test]
fn bitwarden_create_fields_submits_once_and_checks_all_values() {
    for mode in ["fields", "fields-one", "fields-eight"] {
        let mut source = MULTI.to_vec();
        let lab = Lab::new(mode);
        let mut args = request();
        let mut choices = CHOICES;
        if mode == "fields-one" {
            args.pop();
            choices[1] = "CREATE FIELDS 1 6c801a";
        }
        if mode == "fields-eight" {
            choices[1] = "CREATE FIELDS 8 6c801a";
            for i in 0..6 {
                args.push(format!("MORE_{i}"));
                source.extend_from_slice(format!("MORE_{i}={}\n", "X".repeat(512)).as_bytes());
            }
        }
        let result = file_attempt(&lab, &args, false, &choices, &source, false).unwrap();
        assert_eq!(
            result,
            json!({"backend":"bitwarden","submitted":true,"recovered":false,
            "receiptVerified":true,"selectedFieldsVerified":args.len()-5,"sourceChanged":false})
        );
        assert!(!lab.record().exists());
        assert!(file_attempt(&lab, &args, false, &choices[..1], &source, false).is_err());
        assert_eq!(lab.submits(), 1);
        let calls = fs::read_to_string(lab.0.join("calls")).unwrap();
        assert!(
            calls.contains("get item ")
                && !calls.contains("edit item")
                && !calls.contains("PRIVATE_")
                && !calls.contains("SYNTHETIC_ONLY")
        );
    }
}

#[test]
fn bitwarden_create_fields_refuses_wrong_scope_conflicts_drift_and_cancellation() {
    let lab = Lab::new("fields");
    for (index, value) in [
        (1, ".env"),
        (1, ".env.test"),
        (1, "../.env.dev"),
        (6, "OTHER"),
        (6, "DEMO_TEST"),
        (6, "demo_test"),
    ] {
        let mut args = request();
        args[index] = value.to_owned();
        assert!(file_attempt(&lab, &args, false, &[], MULTI, false).is_err());
    }
    let mut too_many = request();
    too_many.extend((0..7).map(|i| format!("MORE_{i}")));
    for invalid in [&too_many[..], &request()[..5]] {
        assert!(file_attempt(&lab, invalid, false, &[], MULTI, false).is_err());
    }
    for bad in [
        "",
        "DEMO_TEST=A\nDEMO_EXTRA=op://x",
        "DEMO_TEST=A\nDEMO_EXTRA=${OTHER}",
        "DEMO_TEST=A\nDEMO_EXTRA=B\nDEMO_test=C",
    ] {
        assert!(
            file_attempt(
                &lab,
                &request(),
                false,
                &CHOICES[..1],
                bad.as_bytes(),
                false
            )
            .is_err()
        );
    }
    assert!(!lab.0.join("calls").exists());
    assert!(
        file_attempt(
            &lab,
            &request(),
            false,
            &[CHOICES[0], "cancel"],
            MULTI,
            false
        )
        .is_err()
    );
    assert!(file_attempt(&lab, &request(), false, &CHOICES, MULTI, true).is_err());
    fs::write(lab.0.join("mode"), "fields-conflict").unwrap();
    assert!(file_attempt(&lab, &request(), false, &CHOICES[..1], MULTI, false).is_err());
    assert_eq!(lab.submits(), 0);
    assert!(!lab.record().exists());
}

#[test]
fn bitwarden_create_fields_recovery_binds_source_order_and_receipt_without_replay() {
    for mode in [
        "fields-lost",
        "fields-corrupt",
        "fields-order",
        "fields-replaced",
    ] {
        let lab = Lab::new(mode);
        let args = request();
        assert_eq!(
            file_attempt(&lab, &args, false, &CHOICES, MULTI, false)
                .unwrap_err()
                .to_string(),
            PENDING
        );
        let record = fs::read_to_string(lab.record()).unwrap();
        assert_eq!(record.len(), 102);
        assert!(!record.contains("PRIVATE_") && !record.contains("SYNTHETIC_ONLY"));
        let mut wrong = args.clone();
        wrong.swap(5, 6);
        assert!(file_attempt(&lab, &wrong, true, &CHOICES[..1], MULTI, false).is_err());
        wrong = args.clone();
        wrong[1] = ".env.dev.local".into();
        assert!(file_attempt(&lab, &wrong, true, &CHOICES[..1], MULTI, false).is_err());
        assert!(lab.attempt(true, &CHOICES[..1], false).is_err());
        assert!(file_attempt(&lab, &args, false, &CHOICES[..1], MULTI, false).is_err());
        fs::write(lab.0.join("mode"), "fields").unwrap();
        let other = String::from_utf8(MULTI.to_vec())
            .unwrap()
            .replace("PRIVATE_ADDED", "PRIVATE_NEW");
        assert!(file_attempt(&lab, &args, true, &CHOICES[..1], other.as_bytes(), false).is_err());
        assert_eq!(fs::read_to_string(lab.record()).unwrap(), record);
        let result = file_attempt(&lab, &args, true, &CHOICES[..1], MULTI, false).unwrap();
        assert_eq!(result["recovered"], true);
        assert_eq!(result["submitted"], false);
        assert_eq!(lab.submits(), 1);
        assert!(!lab.record().exists());
    }
}
