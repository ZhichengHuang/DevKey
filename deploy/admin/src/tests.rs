use super::*;
use serde_json::json;

fn id() -> Id {
    Id::read("A".repeat(43).as_bytes(), false).unwrap()
}

fn snapshot(disabled: i64, approval: u64, active: u64) -> Value {
    json!({"disabled":disabled,"approval":approval,"active":active,"checked":10_000,"triggers":3})
}

#[test]
fn accepts_only_one_canonical_public_account_id() {
    let prefix = "-_".repeat(21);
    for (i, c) in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
        .chars()
        .enumerate()
    {
        let data = format!("{prefix}{c}\r\n");
        assert_eq!(Id::read(data.as_bytes(), false).is_ok(), i % 4 == 0);
    }
    for s in [
        "".into(),
        "A".repeat(42),
        "A".repeat(44),
        format!("{prefix}'"),
        format!("'{prefix}"),
        format!("{prefix}A\nsecond"),
        format!("{prefix}A\n\n"),
        "A".repeat(500),
        "123' OR 1=1 --".into(),
        format!(" {prefix}A"),
    ] {
        assert!(Id::read(s.as_bytes(), false).is_err());
    }
    let line = "B".repeat(42) + "A\nconfirm\n";
    let mut input = line.as_bytes();
    assert_eq!(Id::read(&mut input, true).unwrap().as_str(), &line[..43]);
    assert_eq!(input, b"confirm\n");
}

#[test]
fn one_successful_row_required_even_when_wranger_exits_zero() {
    for data in [
        json!([]),
        json!([{"success":false,"results":[{}]}]),
        json!([{"success":true,"results":[]}]),
        json!([{"success":true,"results":[{},{}]}]),
        json!([{"success":true,"results":[{}]},{}]),
    ] {
        assert!(row(data.to_string().as_bytes()).is_err());
    }
    assert_eq!(row(b"private response body"), Err(FAILED));
    assert_eq!(
        row(br#"[{"success":true,"results":[{"result":1}]}]"#).unwrap(),
        json!({"result":1})
    );
}

#[test]
fn reject_missing_triggers_and_inconsistent_account_evidence() {
    for broken in [
        snapshot(-1, 0, 1),
        snapshot(0, 12000, 0),
        snapshot(1, 0, 1),
        snapshot(2, 0, 0),
        snapshot(-1, 96_401, 0),
    ] {
        assert!(Status::parse(&broken).is_err());
    }
    let mut s = snapshot(1, 0, 0);
    s["triggers"] = json!(2);
    assert!(Status::parse(&s).is_err());
    s["triggers"] = json!(3);
    s["checked"] = json!("untrusted");
    assert!(Status::parse(&s).is_err());
}

#[test]
fn operations_do_not_renew_active_approvals_or_reopen_disabled_accounts() {
    let id = id();
    let cases = [
        (snapshot(-1, 0, 0), vec![Action::Approve]),
        (
            snapshot(-1, 10_000, 0),
            vec![Action::Approve, Action::Cancel],
        ),
        (snapshot(-1, 10_001, 0), vec![Action::Cancel]),
        (snapshot(0, 0, 2), vec![Action::Disable]),
        (snapshot(1, 0, 0), vec![]),
    ];
    for (s, allowed) in cases {
        let status = Status::parse(&s).unwrap();
        for action in [
            Action::Status,
            Action::Approve,
            Action::Cancel,
            Action::Disable,
        ] {
            let sql = action.sql(&id, &status);
            assert_eq!(sql.is_ok(), allowed.contains(&action));
            if let Ok(sql) = sql {
                assert!(
                    sql.contains(id.as_str())
                        && sql.contains("unixepoch() BETWEEN 10000 AND 10120")
                );
                assert!(!sql.contains(';'));
            }
        }
    }
    assert!(Action::parse("enable").is_err());
}

#[test]
fn verify_requires_matching_write_receipt_and_fresh_account_state() {
    let absent = Status::parse(&snapshot(-1, 0, 0)).unwrap();
    let pending = Status::parse(&snapshot(-1, 10900, 0)).unwrap();
    let enabled = Status::parse(&snapshot(0, 0, 1)).unwrap();
    let disabled = Status::parse(&snapshot(1, 0, 0)).unwrap();
    for (action, before, result, after) in [
        (Action::Approve, &absent, 10900, &pending),
        (Action::Cancel, &pending, 10900, &absent),
        (Action::Disable, &enabled, 1, &disabled),
    ] {
        let receipt = json!({"result":result});
        action.verify(before, &receipt, after).unwrap();
        assert_eq!(action.verify(before, &receipt, before), Err(UNCERTAIN));
        assert_eq!(
            action.verify(before, &json!({"result":result+1}), after),
            Err(UNCERTAIN)
        );
        assert_eq!(action.verify(before, &receipt, &enabled), Err(UNCERTAIN));
    }
    let stale = Status::parse(&snapshot(-1, 10_500, 0)).unwrap();
    assert_eq!(
        Action::Approve.verify(&absent, &json!({"result":10500}), &stale),
        Err(UNCERTAIN)
    );
}

fn totals() -> Value {
    json!({"migrations":1,"definitions":9,"triggers":3,"inconsistent":0,
        "accounts":4,"disabled":1,"sessions":8,"unrevoked":0,"approvals":0})
}

fn recovery() -> inspection::Inspection {
    inspection::Inspection::Restore {
        accounts: 4,
        disabled: 1,
        sessions: 8,
    }
}

#[test]
fn restore_requires_closed_plan_and_canonical_expected_totals() {
    use inspection::Inspection;
    let args: Vec<_> = [
        "--expect-accounts",
        "4",
        "--expect-disabled",
        "1",
        "--expect-sessions",
        "8",
        "test.org",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    let (check, plan) = Inspection::parse("check-restore", &args).unwrap();
    assert_eq!(check, recovery());
    assert_eq!(plan, &args[6..]);
    assert!(check.plan(false).is_ok() && check.plan(true).is_err());
    assert!(Inspection::Site.plan(true).is_ok());
    for i in 0..6 {
        assert!(Inspection::parse("check-restore", &args[..i]).is_err());
    }
    for (index, bad) in [
        (0, "--expect-disabled"),
        (1, "0"),
        (1, "+4"),
        (1, " 4"),
        (3, "5"),
        (3, "01"),
        (5, "9007199254740992"),
        (5, "-1"),
        (5, "0;"),
    ] {
        let mut changed = args.clone();
        changed[index] = bad.into();
        assert!(Inspection::parse("check-restore", &changed).is_err());
    }
}

#[test]
fn restore_distinguishes_missing_rows_and_remaining_session_or_approval() {
    let row = totals();
    assert_eq!(
        recovery().verify(&row).unwrap(),
        "check-restore verified. accounts=4 disabled=1 sessions=8 unrevoked_sessions=0 approvals=0"
    );
    for (field, value) in [
        ("accounts", 3),
        ("disabled", 0),
        ("sessions", 7),
        ("unrevoked", 1),
        ("approvals", 1),
    ] {
        let mut changed = row.clone();
        changed[field] = json!(value);
        assert!(inspection::Inspection::Site.verify(&changed).is_ok());
        assert!(recovery().verify(&changed).is_err());
    }
}

#[test]
fn inspection_refuses_incomplete_inconsistent_or_untrusted_results() {
    for (field, value) in [
        ("migrations", json!(0)),
        ("definitions", json!(8)),
        ("triggers", json!(4)),
        ("inconsistent", json!(1)),
        ("disabled", json!(5)),
        ("unrevoked", json!(9)),
        ("approvals", json!(-1)),
        ("sessions", json!("8")),
        ("accounts", json!(9007199254740992u64)),
    ] {
        let mut row = totals();
        row[field] = value;
        assert!(inspection::Inspection::Site.verify(&row).is_err());
        assert!(recovery().verify(&row).is_err());
    }
    for field in totals().as_object().unwrap().keys() {
        let mut row = totals();
        row.as_object_mut().unwrap().remove(field);
        assert!(inspection::Inspection::Site.verify(&row).is_err());
    }
}

#[test]
fn inspection_uses_one_fixed_aggregate_query_with_the_packaged_definitions() {
    let sql = inspection::query();
    assert!(sql.starts_with("SELECT") && !sql.contains(';'));
    assert_eq!(sql.matches("CREATE TABLE ").count(), 4);
    assert_eq!(sql.matches("CREATE TRIGGER ").count(), 3);
    assert_eq!(sql.matches("CREATE INDEX ").count(), 2);
    assert!(sql.len() < 8192);
}
