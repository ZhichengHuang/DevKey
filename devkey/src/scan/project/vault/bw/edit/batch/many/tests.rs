use super::super::super::tests::{FOLDER, Lab, USER};
use super::*;
use std::cell::Cell;

const SCRIPT: &[u8] = include_bytes!("fixture.py");
const DOTENV:&[u8]=b"KEY_1=PRIVATE_NEW_1\nKEY_2=PRIVATE_NEW_2\nKEY_3=PRIVATE_NEW_3\nEXTRA=PRIVATE_MORE\nUNUSED=PRIVATE_SKIP\n";
const READ: &str = "READ 6c801a";
const PUSH: &str = "PUSH NOTES 3 6c801a";

fn setup(mode: &str) -> Lab {
    let lab = Lab::new(mode);
    fs::write(lab.0.join(".local/bin/bw"), SCRIPT).unwrap();
    lab
}
fn config(count: usize) -> Value {
    let mut cfg = json!({"project":"example-devkey","backend":"bitwarden","vault":"Demo Vault","providers":{}});
    for i in 1..=count {
        cfg["providers"][format!("Note {i}")] =
            json!({"fields":[format!("KEY_{i}"),format!("ADD_{i}")]});
    }
    cfg["providers"]["Note 1"]["fields"] = json!(["KEY_1", "EXTRA", "ADD_1"]);
    cfg
}
fn args(count: usize) -> Vec<String> {
    let mut a = ["dev", ".env.dev", USER, FOLDER, "sha"]
        .map(str::to_owned)
        .to_vec();
    for i in 1..=count {
        a.push("--item".into());
        a.push(format!("68b73687-5007-4e1f-8291-c872c2857e1{i}"));
        let verb = if i == 2 { "add" } else { "update" };
        a.push(format!("{verb}:KEY_{i}"));
        if i == 1 {
            a.push("add:EXTRA".into());
        }
    }
    a
}
fn submissions(lab: &Lab) -> Vec<String> {
    let log = fs::read_to_string(lab.0.join("calls")).unwrap_or_default();
    assert!(!log.contains("PRIVATE_"));
    log.lines()
        .filter_map(|s| s.strip_prefix("edit item ").map(|id| id[35..].to_owned()))
        .collect()
}
fn attempt(
    lab: &Lab,
    argv: &[String],
    verify: bool,
    replies: &[&str],
    source: &[u8],
    drift: bool,
) -> Result<Value> {
    let sha = crate::policy::digest(SCRIPT);
    let cli = Local {
        home: lab.0.clone(),
        sha: &sha,
        session: Zeroizing::new("FAKE_SESSION".to_owned()),
    };
    let cfg = config(3);
    let groups = prepare_many(&cfg, argv)?;
    let changed = Cell::new(false);
    let mut lines = replies.iter();
    let out = execute_many(
        &cli,
        &groups,
        verify,
        |file| {
            assert_eq!(file, ".env.dev");
            Ok(Input {
                mode: 0o600,
                bytes: Zeroizing::new(if changed.get() {
                    vec![]
                } else {
                    source.to_vec()
                }),
            })
        },
        || true,
        |message| {
            assert!(!message.contains("PRIVATE_") && !message.contains("FAKE_SESSION"));
            if message.contains("PUSH ") {
                assert!(!verify);
                changed.set(drift);
            }
            Ok(Zeroizing::new(
                lines.next().expect("unexpected prompt").as_bytes().to_vec(),
            ))
        },
    )?;
    assert!(!out.to_string().contains("PRIVATE_") && !out.to_string().contains("KEY_"));
    assert!(lines.next().is_none());
    Ok(out)
}
fn states(v: &Value) -> Vec<&str> {
    v["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["state"].as_str().unwrap())
        .collect()
}

#[test]
fn bitwarden_many_resumes_only_after_exact_recovery() {
    let lab = setup("lost");
    let a = args(3);
    let result = attempt(&lab, &a, false, &[READ, PUSH], DOTENV, false).unwrap();
    assert_eq!(
        states(&result),
        ["verified", "unconfirmed", "not-submitted"]
    );
    assert_eq!(result["complete"], false);
    assert_eq!(submissions(&lab), ["1", "2"]);
    assert!(lab.record().exists());
    assert!(attempt(&lab, &a, false, &[READ], DOTENV, false).is_err());
    let mut wrong = a.clone();
    wrong[14] = "add:KEY_3".into();
    assert!(attempt(&lab, &wrong, true, &[READ], DOTENV, false).is_err());
    let changed = std::str::from_utf8(DOTENV)
        .unwrap()
        .replace("PRIVATE_NEW_2", "WRONG");
    assert!(attempt(&lab, &a, true, &[READ], changed.as_bytes(), false).is_err());
    assert!(lab.record().exists());
    let verified = attempt(&lab, &a, true, &[READ], DOTENV, false).unwrap();
    assert_eq!(states(&verified), ["matches", "matches", "different"]);
    assert_eq!(verified["recoveredPosition"], 2);
    assert_eq!(verified["verifiedSubmissions"], 0);
    assert!(!lab.record().exists());
    assert_eq!(submissions(&lab), ["1", "2"]);
    let done = attempt(
        &lab,
        &a,
        false,
        &[READ, "PUSH NOTES 1 6c801a"],
        DOTENV,
        false,
    )
    .unwrap();
    assert_eq!(states(&done), ["matches", "matches", "verified"]);
    assert_eq!(done["complete"], true);
    let again = attempt(&lab, &a, false, &[READ], DOTENV, false).unwrap();
    assert_eq!(states(&again), ["matches"; 3]);
    assert_eq!(submissions(&lab), ["1", "2", "3"]);
}

#[test]
fn bitwarden_many_preflights_every_note_and_stops_on_late_change() {
    let a = args(3);
    for (mode, replies, drift) in [
        ("cancel", vec!["cancel"], false),
        ("cancel", vec![READ, "cancel"], false),
        ("conflict", vec![READ], false),
        ("race", vec![READ, PUSH], false),
        ("source", vec![READ, PUSH], true),
    ] {
        let lab = setup(mode);
        assert!(
            attempt(&lab, &a, false, &replies, DOTENV, drift).is_err(),
            "{mode}"
        );
        assert!(submissions(&lab).is_empty() && !lab.record().exists());
    }
    for mode in ["late", "switch"] {
        let lab = setup(mode);
        let out = attempt(&lab, &a, false, &[READ, PUSH], DOTENV, false).unwrap();
        assert_eq!(
            states(&out),
            [
                if mode == "late" {
                    "verified"
                } else {
                    "unconfirmed"
                },
                "not-submitted",
                "not-submitted"
            ]
        );
        assert_eq!(submissions(&lab), ["1"]);
    }
}
#[test]
fn bitwarden_many_binds_distinct_notes_and_limits_fields() {
    let cfg = config(9);
    for n in [1, 2, 8, 9] {
        assert_eq!(prepare_many(&cfg, &args(n)).is_ok(), (2..=8).contains(&n));
    }
    let a = args(3);
    for (i, val) in [
        (1, ".env.prod"),
        (5, "--other"),
        (10, &a[6]),
        (11, "add:KEY_1"),
        (11, "add:KEY_3"),
        (11, "update:EXTRA"),
        (11, "--item"),
    ] {
        let mut bad = a.clone();
        bad[i] = val.to_owned();
        assert!(prepare_many(&cfg, &bad).is_err());
    }
    let mut a = args(8);
    for i in (1..=8).rev() {
        let offset = if i == 1 { 9 } else { 3 * i + 6 };
        a.insert(offset, format!("add:ADD_{i}"));
    }
    assert!(prepare_many(&cfg, &a).is_err());
    a.pop();
    assert_eq!(prepare_many(&cfg, &a).unwrap().len(), 8);
}
