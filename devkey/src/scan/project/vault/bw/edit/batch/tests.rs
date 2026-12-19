use super::super::tests::{CLI, FOLDER, ID, Lab, USER};
use super::*;
use std::cell::Cell;

const SOURCE: &[u8] =
    b"# private\nDEMO_TEST='SYNTHETIC_ONLY'\nDEMO_EXTRA=PRIVATE_ADDED\nUNRELATED=PRIVATE_UNUSED\n";
const ANSWERS: [&str; 2] = ["READ 857e11", "PUSH 2 857e11"];
fn config() -> Value {
    json!({"backend":"bitwarden","project":"example-devkey","vault":"Demo Vault",
        "providers":{"Example (Test)":{"fields":["DEMO_TEST","DEMO_KEEP","DEMO_EXTRA"]},"Other":{"fields":["DEMO_OTHER"]}}})
}
fn args() -> Vec<String> {
    [
        "dev",
        ".env.dev",
        USER,
        FOLDER,
        ID,
        "digest",
        "update:DEMO_TEST",
        "add:DEMO_EXTRA",
    ]
    .map(str::to_owned)
    .to_vec()
}
fn input(bytes: &[u8]) -> Input {
    Input {
        mode: 0o600,
        bytes: Zeroizing::new(bytes.to_vec()),
    }
}
fn attempt(
    lab: &Lab,
    argv: &[String],
    verify: bool,
    answers: &[&str],
    bytes: &[u8],
    drift: bool,
) -> Result<Value> {
    let sha = crate::policy::digest(CLI);
    let cli = Local {
        home: lab.0.clone(),
        sha: &sha,
        session: Zeroizing::new("FAKE_SESSION".into()),
    };
    let cfg = config();
    let t = prepare(&cfg, argv)?;
    let mut lines = answers.iter();
    let changed = Cell::new(false);
    execute_batch(
        &cli,
        &t,
        verify,
        |name| {
            assert_eq!(name, ".env.dev");
            Ok(input(if changed.get() { b"changed" } else { bytes }))
        },
        || true,
        |message| {
            assert!(!message.contains("PRIVATE_") && !message.contains("SYNTHETIC_ONLY"));
            if message.contains("PUSH ") {
                assert!(message.contains("Line 2: UPDATE example-devkey-dev.DEMO_TEST"));
                assert!(message.contains("Line 3: ADD example-devkey-dev.DEMO_EXTRA"));
                changed.set(drift);
            }
            Ok(Zeroizing::new(
                lines.next().expect("unexpected prompt").as_bytes().to_vec(),
            ))
        },
    )
}

#[test]
fn bitwarden_batch_once_preserves_unselected_and_blocks_drift() {
    let lab = Lab::new("batch");
    let out = attempt(&lab, &args(), false, &ANSWERS, SOURCE, false).unwrap();
    assert_eq!(
        out,
        json!({"backend":"bitwarden","submitted":true,"recovered":false,"selectedFieldsVerified":2,"otherContentsVerified":true,"sourceChanged":false})
    );
    assert_eq!(lab.submits(), 1);
    assert!(!lab.record().exists());
    let log = fs::read_to_string(lab.0.join("calls")).unwrap();
    assert!(!log.contains("PRIVATE_") && !log.contains("SYNTHETIC_ONLY"));
    for mode in ["batch-race", "batch-misplaced", "switch", "duplicate"] {
        let lab = Lab::new(mode);
        assert!(
            attempt(&lab, &args(), false, &ANSWERS, SOURCE, false).is_err(),
            "{mode}"
        );
        assert_eq!(lab.submits(), 0);
        assert!(!lab.record().exists());
    }
    let lab = Lab::new("batch");
    assert!(attempt(&lab, &args(), false, &["cancel"], SOURCE, false).is_err());
    assert!(!lab.0.join("calls").exists());
    assert!(attempt(&lab, &args(), false, &[ANSWERS[0], "cancel"], SOURCE, false).is_err());
    assert!(attempt(&lab, &args(), false, &ANSWERS, SOURCE, true).is_err());
    for (i, spec) in [(6, "add:DEMO_TEST"), (7, "update:DEMO_EXTRA")] {
        let mut cmd = args();
        cmd[i] = spec.to_owned();
        assert!(attempt(&lab, &cmd, false, &ANSWERS[..1], SOURCE, false).is_err());
    }
    assert_eq!(lab.submits(), 0);
}
#[test]
fn bitwarden_batch_recovery_requires_all_values_and_exact_scope() {
    let lab = Lab::new("batch-lost");
    assert!(attempt(&lab, &args(), false, &ANSWERS, SOURCE, false).is_err());
    let marker = fs::read_to_string(lab.record()).unwrap();
    for s in ["PRIVATE_", "SYNTHETIC_ONLY", "DEMO_", ".env.dev"] {
        assert!(!marker.contains(s));
    }
    let read = &ANSWERS[..1];
    assert!(attempt(&lab, &args(), false, read, SOURCE, false).is_err());
    assert!(lab.attempt(Action::Verify, read, false).is_err());
    let mut other = args();
    other.swap(6, 7);
    assert!(attempt(&lab, &other, true, read, SOURCE, false).is_err());
    let wrong = b"DEMO_TEST=SYNTHETIC_ONLY\nDEMO_EXTRA=WRONG";
    assert!(attempt(&lab, &args(), true, read, wrong, false).is_err());
    assert_eq!(fs::read_to_string(lab.record()).unwrap(), marker);
    let out = attempt(&lab, &args(), true, read, SOURCE, false).unwrap();
    assert_eq!(
        out,
        json!({"backend":"bitwarden","submitted":false,"recovered":true,"selectedFieldsVerified":2,"otherContentsVerified":false,"sourceChanged":false})
    );
    assert_eq!(lab.submits(), 1);
    assert!(!lab.record().exists());
    let lab = Lab::new("batch-partial");
    assert!(attempt(&lab, &args(), false, &ANSWERS, SOURCE, false).is_err());
    assert!(attempt(&lab, &args(), true, read, SOURCE, false).is_err());
    assert!(lab.record().exists());
    assert_eq!(lab.submits(), 1);
}
#[test]
fn bitwarden_batch_rejects_ambiguous_sources_and_mixed_scopes() {
    let cfg = config();
    let a = args();
    for (i, spec) in [
        (1, ".env"),
        (1, ".env.prod"),
        (1, ".env.example"),
        (1, "../.env.dev"),
        (7, "add:DEMO_OTHER"),
        (7, "add:DEMO_TEST"),
        (7, "add:demo_test"),
        (7, "set:DEMO_EXTRA"),
    ] {
        let mut bad = args();
        bad[i] = spec.to_owned();
        assert!(prepare(&cfg, &bad).is_err(), "{spec}");
    }
    assert!(prepare(&cfg, &a[..7]).is_err());
    let target = prepare(&cfg, &a).unwrap();
    let spec = target.batch.unwrap();
    for value in [
        "",
        "op://ref",
        "OP://ref",
        "$KEY",
        "a b",
        "abc#suffix",
        "foo\\bar",
        "a\nDEMO_TEST=b",
        "a\ndemo_test=b",
        "a\nUNRELATED=x\nunrelated=y",
        &"x".repeat(513),
    ] {
        let source = input(format!("DEMO_EXTRA=PRIVATE_ADDED\nDEMO_TEST={value}\n").as_bytes());
        assert!(spec.select(&source).is_err());
    }
    let mut bad = input(SOURCE);
    bad.mode = 0o644;
    assert!(spec.select(&bad).is_err());
    let mut fields = Vec::new();
    let mut cmd = a[..6].to_vec();
    for i in 0..9 {
        fields.push(format!("KEY_{i}"));
        cmd.push(format!("add:KEY_{i}"));
    }
    let mut cfg = config();
    cfg["providers"]["Example (Test)"]["fields"] = json!(fields);
    assert!(prepare(&cfg, &cmd).is_err());
    cmd.pop();
    assert!(prepare(&cfg, &cmd).is_ok());
}

#[test]
fn bitwarden_batch_matches_shipkey_combined() {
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
                "providers":{(title):{"fields":[field,"DEMO_KEEP","DEMO_EXTRA"]}}});
            let mut a = args();
            a[0] = stage.to_owned();
            a[1] = format!(".env.{stage}");
            a[6] = format!("update:{field}");
            let t = prepare(&cfg, &a).unwrap();
            let source =
                input(format!("{field}=SYNTHETIC_ONLY\nDEMO_EXTRA=PRIVATE_ADDED\n").as_bytes());
            let selection = t.batch.as_ref().unwrap().select(&source).unwrap();
            let mut expected = super::super::tests::sample(title);
            expected["fields"].as_array_mut().unwrap().insert(0,json!({
                "type":1,"name":custom.replace("-dev.",&format!("-{stage}.")),"value":"PRIVATE_OLD"
            }));
            let Object(mut note): Object<Item> = serde_json::from_value(expected.clone()).unwrap();
            t.validate(&note).unwrap();
            check(&note, &selection).unwrap();
            apply(&mut note, &selection).unwrap();
            t.validate(&note).unwrap();
            expected["fields"][0]["value"] = json!("SYNTHETIC_ONLY");
            expected["fields"].as_array_mut().unwrap().push(json!({
                "type":1,"name":format!("example-devkey-{stage}.DEMO_EXTRA"),"value":"PRIVATE_ADDED"
            }));
            let encoded = note.encoded().unwrap();
            let data = STANDARD
                .decode(encoded.strip_suffix(b"\n").unwrap())
                .unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&data).unwrap(), expected);
            count += 1;
        }
    }
    assert_eq!(count, 156);
}
