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
