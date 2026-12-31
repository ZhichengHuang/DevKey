use super::*;
use serde_json::json;

const HOST: &str = "devkey-accounts.example.org";
// P-256 base point and twice the base point. Reference IDs computed
// independently for the exact HTTPS origin in HOST.
const A: &str = "zE7OwLWMbZsic8vPfCpwTjpRqQLhBKwwmSEEOpaBuog";
const B: &str = "1bGkLN95k-0L6Jeqk5za68Ln6pVOpkJtxarSLRF3DFA";
const KA: &str =
    "BGsX0fLhLEJH+Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT+NC4v4af5uO5+tKfA+eFivOM1drMV7Oy7ZAaDe/UfU=";
const KB: &str =
    "BHzyexiNA09+ilI4AwS1GsPAiWnid/IbNaYLSPxHZpl4B3dVENuO0EApPZrGn3Qw27p9reY86YIpngS3nSJ4c9E=";

fn enrolled(id: &str, key: &str, disabled: bool, active: u64) -> Status {
    let mut row = snapshot(i64::from(disabled), 0, active);
    row["public_key"] = json!(key);
    row["devices"] = json!(1);
    row["unrevoked"] = json!(active);
    row["inconsistent"] = json!(0);
    let expected = if disabled {
        account::Expected::Disabled
    } else {
        account::Expected::Enabled
    };
    expected
        .checked(HOST, &Id::read(id.as_bytes(), false).unwrap(), &row)
        .unwrap()
}

fn id() -> Id {
    Id::read("A".repeat(43).as_bytes(), false).unwrap()
}

fn snapshot(disabled: i64, approval: u64, active: u64) -> Value {
    json!({"disabled":disabled,"approval":approval,"approval_start":approval.saturating_sub(900),"active":active,"checked":10_000,"triggers":3})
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
    let id = Id::read(A.as_bytes(), false).unwrap();
    let cases = [
        (snapshot(-1, 0, 0), vec![Action::Approve]),
        (
            snapshot(-1, 10_000, 0),
            vec![Action::Approve, Action::Cancel],
        ),
        (snapshot(-1, 10_001, 0), vec![Action::Cancel]),
        (snapshot(0, 0, 0), vec![Action::Disable]),
        (snapshot(0, 0, 2), vec![Action::Disable, Action::LogoutAll]),
        (snapshot(1, 0, 0), vec![]),
    ];
    for (s, allowed) in cases {
        let status = if s["disabled"] == -1 {
            Status::parse(&s).unwrap()
        } else {
            enrolled(A, KA, s["disabled"] == 1, s["active"].as_u64().unwrap())
        };
        for action in [
            Action::Status,
            Action::Approve,
            Action::Cancel,
            Action::LogoutAll,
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
fn logout_all_requires_exact_revocations_and_an_enabled_empty_account() {
    let action = Action::parse("logout-all").unwrap();
    let active = enrolled(A, KA, false, 2);
    let cleared = enrolled(A, KA, false, 0);
    let disabled = enrolled(A, KA, true, 0);
    let sql = action
        .sql(&Id::read(A.as_bytes(), false).unwrap(), &active)
        .unwrap();
    assert!(sql.starts_with("UPDATE sessions SET revoked=1"));
    assert!(sql.contains("live.expires>unixepoch())=2"));
    assert!(sql.ends_with("RETURNING revoked AS result"));
    let receipt = |rows: Value| {
        logout_receipt(
            json!([{"success":true,"results":rows}])
                .to_string()
                .as_bytes(),
        )
    };
    for invalid in [
        json!([]),
        json!([{"result":0}]),
        json!([{"result":1,"private":"PRIVATE"}]),
        json!([{"result":1},{"result":"1"}]),
        json!([{"result":2}]),
    ] {
        assert_eq!(receipt(invalid), Err(FAILED));
    }
    let row = json!({"result":1});
    let valid = receipt(json!([row, row])).unwrap();
    action.verify(&active, &valid, &cleared).unwrap();
    for after in [&active, &disabled] {
        assert_eq!(action.verify(&active, &valid, after), Err(UNCERTAIN));
    }
    for n in [1, 3] {
        let rows = receipt(json!(vec![row.clone(); n])).unwrap();
        assert_eq!(action.verify(&active, &rows, &cleared), Err(UNCERTAIN));
    }
    let mut stale = snapshot(0, 0, 0);
    stale["checked"] = json!(9999);
    assert_eq!(
        action.verify(&active, &valid, &Status::parse(&stale).unwrap()),
        Err(UNCERTAIN)
    );
}

#[test]
fn enrolled_changes_require_the_same_verified_key_before_during_and_after_write() {
    let owner = Id::read(A.as_bytes(), false).unwrap();
    let before = enrolled(A, KA, false, 1);
    let unchecked = Status::parse(&snapshot(0, 0, 1)).unwrap();
    let receipt = json!({"result":1});
    for action in [Action::Disable, Action::LogoutAll] {
        assert!(action.sql(&owner, &unchecked).is_err());
        assert!(action.sql(&id(), &before).is_err());
        let sql = action.sql(&owner, &before).unwrap();
        assert!(sql.contains(&format!("public_key='{KA}'")));
        let disabled = action == Action::Disable;
        let correct = enrolled(A, KA, disabled, 0);
        let wrong = enrolled(B, KB, disabled, 0);
        assert!(action.verify(&before, &receipt, &correct).is_ok());
        assert!(action.verify(&before, &receipt, &wrong).is_err());
        assert!(action.verify(&unchecked, &receipt, &correct).is_err());
        assert!(
            action
                .verify(
                    &before,
                    &receipt,
                    &Status::parse(&snapshot(i64::from(disabled), 0, 0)).unwrap()
                )
                .is_err()
        );
    }
    assert!(
        Action::Disable
            .verify(
                &before,
                &json!({"result":1,"extra":1}),
                &enrolled(A, KA, true, 0)
            )
            .is_err()
    );
}

#[test]
fn verify_requires_matching_write_receipt_and_fresh_account_state() {
    let absent = Status::parse(&snapshot(-1, 0, 0)).unwrap();
    let pending = Status::parse(&snapshot(-1, 10900, 0)).unwrap();
    let enabled = enrolled(A, KA, false, 1);
    let disabled = enrolled(A, KA, true, 0);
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
    json!({"migrations":1,"grant_access":0,"definitions":10,"triggers":3,"inconsistent":0,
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
        ("grant_access", 1),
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
    assert_eq!(sql.matches("CREATE TABLE ").count(), 7);
    assert_eq!(sql.matches("CREATE TRIGGER ").count(), 10);
    assert_eq!(sql.matches("CREATE INDEX ").count(), 4);
    assert!(sql.len() < 16 * 1024);
}

mod roster_checks {
    use super::*;
    use crate::roster::Roster;
    #[test]
    fn single_account_requires_an_explicit_state_and_matching_site_key() {
        use account::Expected::{self, *};
        assert!(Expected::parse(&[]).is_err());
        assert!(Expected::parse(&["--enable".into()]).is_err());
        let id = Id::read(A.as_bytes(), false).unwrap();
        let mut row = snapshot(0, 0, 1);
        row["public_key"] = json!(KA);
        row["unrevoked"] = json!(2);
        row["devices"] = json!(1);
        row["inconsistent"] = json!(0);
        assert_eq!(
            Enabled.verify(HOST, &id, &row).unwrap(),
            "check-account verified. account=enabled approval=none active_sessions=1 site_key=matched unrevoked_sessions=2 unrevoked_devices=1"
        );
        assert!(Disabled.verify(HOST, &id, &row).is_err());
        assert!(Enabled.verify("other.example.org", &id, &row).is_err());
        for (field, value) in [
            ("public_key", json!(KB)),
            ("public_key", json!(null)),
            ("devices", json!(1u64 << 53)),
            ("unrevoked", json!(0)),
            ("inconsistent", json!(1)),
            ("triggers", json!(2)),
        ] {
            let mut bad = row.clone();
            bad[field] = value;
            assert!(Enabled.verify(HOST, &id, &bad).is_err(), "{field}");
        }
        row["active"] = json!(0);
        row["disabled"] = json!(-1);
        assert!(Enabled.verify(HOST, &id, &row).is_err());
        row["disabled"] = json!(1);
        assert!(Disabled.verify(HOST, &id, &row).is_err());
        row["unrevoked"] = json!(0);
        assert!(Disabled.verify(HOST, &id, &row).is_ok());
    }

    fn manifest() -> String {
        format!("devkey-roster-v1 https://{HOST} 2\nenabled {A}\ndisabled {B}\n")
    }
    fn report(rows: Value) -> Value {
        json!({"accounts":2,"disabled":1,"roster":rows.to_string()})
    }

    #[test]
    fn roster_matches_site_and_public_keys_independent_of_row_order() {
        let row = report(json!([[B, KB, 1], [A, KA, 0]]));
        for text in [
            manifest(),
            manifest().replace('\n', "\r\n"),
            manifest().trim_end().into(),
        ] {
            Roster::read(HOST, text.as_bytes())
                .unwrap()
                .verify(&row)
                .unwrap();
        }
        let empty = format!("devkey-roster-v1 https://{HOST} 0\n");
        Roster::read(HOST, empty.as_bytes())
            .unwrap()
            .verify(&json!({"accounts":0,"disabled":0,"roster":"[]"}))
            .unwrap();
    }

    #[test]
    fn roster_rejects_swapped_status_keys_and_wrong_site_with_equal_totals() {
        for rows in [
            json!([[A, KA, 1], [B, KB, 0]]),
            json!([[A, KB, 0], [B, KA, 1]]),
            json!([[A, KA, 0], [A, KA, 0]]),
            json!([[A, KA, 0], [B, "A".repeat(88), 1]]),
            json!([[A, KA, 0], [B, KB, 2]]),
            json!([[A, KA, 0]]),
            json!([[A, KA, 0], [B, KB, 1], [A, KA, 0]]),
        ] {
            let error = Roster::read(HOST, manifest().as_bytes())
                .unwrap()
                .verify(&report(rows))
                .unwrap_err();
            for field in [A, B, KA, KB] {
                assert!(!error.contains(field));
            }
        }
        let different = "devkey-accounts.example.net";
        let roster =
            Roster::read(different, manifest().replace(HOST, different).as_bytes()).unwrap();
        assert!(
            roster
                .verify(&report(json!([[B, KB, 1], [A, KA, 0]])))
                .is_err()
        );
    }

    #[test]
    fn roster_requires_complete_bounded_canonical_input_and_consistent_response() {
        for text in [
            String::new(),
            manifest().replace(A, B),
            manifest().replace('g', "*"),
            manifest().replace("enabled", "other"),
            manifest().replace("enabled ", "enabled  "),
            manifest().replace(" 2\n", " 02\n"),
            manifest().replace(" 2\n", " 1\n"),
            manifest().replace(" 2\n", " 4097\n"),
            manifest().replace(" 2\n", " 3\n"),
            manifest().replace("https://", "http://"),
            manifest().replace(HOST, "another.example.org"),
            manifest().replace(A, &"B".repeat(43)),
            manifest() + "\n",
            "x".repeat(230000),
        ] {
            assert!(Roster::read(HOST, text.as_bytes()).is_err());
        }
        let good = json!([[A, KA, 0], [B, KB, 1]]).to_string();
        for row in [
            json!({}),
            json!({"accounts":2,"disabled":1,"roster":"malformed"}),
            json!({"accounts":2,"disabled":1,"roster":null}),
            json!({"accounts":3,"disabled":1,"roster":good}),
            json!({"accounts":2,"disabled":0,"roster":good}),
            report(json!([[A, KA, 0], [B, KB, 1, "extra"]])),
        ] {
            assert!(
                Roster::read(HOST, manifest().as_bytes())
                    .unwrap()
                    .verify(&row)
                    .is_err()
            );
        }
    }

    #[test]
    fn roster_uses_one_static_query_without_input_or_session_credentials() {
        let query = Roster::read(HOST, manifest().as_bytes()).unwrap().query();
        let empty = format!("devkey-roster-v1 https://{HOST} 0");
        assert_eq!(query, Roster::read(HOST, empty.as_bytes()).unwrap().query());
        assert!(query.starts_with("SELECT") && query.contains(&inspection::query()));
        // The standard comparison includes the literal trigger definition
        // for prune_expired_sessions. Inspect only the additional query here.
        let query = query.replace(&inspection::query(), "");
        for banned in [
            ";",
            A,
            B,
            KA,
            KB,
            HOST,
            "session_hash",
            "sessions",
            "devices",
        ] {
            assert!(!query.contains(banned));
        }
        assert!(!inspection::query().contains("json_group_array"));
    }
}

mod approval_checks {
    use super::*;
    use approvals::{List, Window};

    fn site() -> Accounts {
        Accounts {
            host: "devkey-accounts.example.org".into(),
            database: "test".into(),
            uuid: "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2".into(),
            config: "unused".into(),
            approved: true,
        }
    }

    fn header() -> String {
        format!(
            "devkey-approvals-v1 https://{} {} ",
            site().host,
            site().uuid
        )
    }

    fn snapshot_rows(rows: Value) -> Value {
        let mut result = totals();
        result["sampled_at"] = json!(10000);
        result["approvals"] = json!(rows.as_array().unwrap().len());
        result["windows"] = json!(rows.to_string());
        result
    }

    #[test]
    fn review_orders_private_list_and_counts_unlisted_windows() {
        let a = "A".repeat(43);
        let b = "B".repeat(42) + "I";
        let c = "C".repeat(42) + "A";
        let d = "D".repeat(42) + "A";
        let row = snapshot_rows(json!([
            [a, 10000, 10900],
            [b, 9500, 10000],
            [c, 10001, 10901]
        ]));
        let review = |ids: &str| {
            List::read(&site(), format!("{}{ids}", header()).as_bytes())
                .unwrap()
                .review(&site(), false, &row)
                .unwrap()
        };
        let (empty, ok) = review("0\n");
        assert!(!ok);
        assert_eq!(
            empty["unlisted"],
            json!({"pending":1,"expired":1,"scheduled":1})
        );
        let (report, ok) = review(&format!("4\r\n{d}\r\n{c}\r\n{a}\r\n{b}\r\n"));
        assert!(ok);
        for (index, state) in ["absent", "scheduled", "pending", "expired"]
            .iter()
            .enumerate()
        {
            assert_eq!(report["entries"][index]["position"], index + 1);
            assert_eq!(report["entries"][index]["state"], *state);
        }
        assert_eq!(report["entries"][0].as_object().unwrap().len(), 2);
        assert_eq!(
            report["entries"][2]["reviewSha256"],
            Window::new(10000, 10900, 10000)
                .unwrap()
                .pin(&site(), false, &a)
        );
        for id in [a, b, c, d] {
            assert!(!report.to_string().contains(&id));
            assert!(!List::query().contains(&id));
        }
    }

    #[test]
    fn review_rejects_wrong_site_bad_list_and_inconsistent_snapshot() {
        let h = header();
        let a = "A".repeat(43);
        for bad in [
            h.replace("example.org", "example.net") + "0",
            h.replace(&site().uuid, "wrong") + "0",
            format!("{h}01\n{a}"),
            format!("{h}0\n{a}"),
            format!("{h}1"),
            format!("{h}2\n{a}\n{a}"),
            format!("{h}1\n{}B", "A".repeat(42)),
            format!("{h}4097"),
            format!("{h}0\n{}", " ".repeat(200000)),
        ] {
            assert!(List::read(&site(), bad.as_bytes()).is_err());
        }
        let rejects = |row: Value| {
            let input = format!("{h}0");
            assert!(
                List::read(&site(), input.as_bytes())
                    .unwrap()
                    .review(&site(), false, &row)
                    .is_err()
            );
        };
        for rows in [
            json!([[a, 10, 20], [a, 10, 30]]),
            json!([["bad", 10, 20]]),
            json!([[a, 0, 1]]),
            json!([[a, 10000, 10000]]),
            json!([[a, 10, 86411]]),
            json!([[a, 96000, 97000]]),
            json!([[a, -1, 1]]),
        ] {
            rejects(snapshot_rows(rows));
        }
        for (key, value) in [
            ("inconsistent", json!(1)),
            ("triggers", json!(2)),
            ("approvals", json!(1)),
            ("sampled_at", json!(0)),
            ("windows", json!(null)),
        ] {
            let mut row = snapshot_rows(json!([]));
            row[key] = value;
            rejects(row);
        }
    }

    #[test]
    fn cancellation_matches_exact_window_account_and_deployment() {
        let mut row = snapshot(-1, 10901, 0);
        let status = Status::parse(&row).unwrap();
        assert!(status.describe().contains("scheduled (1s until start)"));
        assert!(Action::Approve.sql(&id(), &status).is_err());
        assert!(
            Action::Cancel
                .sql(&id(), &status)
                .unwrap()
                .contains("approved_at=10001 AND expires=10901")
        );
        let pin = Window::new(10001, 10901, 10000)
            .unwrap()
            .pin(&site(), true, id().as_str());
        let accepts = |s: &Status, target: &Accounts, remote: bool, who: &Id| {
            s.verify_review(target, remote, who, &pin).is_ok()
        };
        assert!(accepts(&status, &site(), true, &id()));
        assert!(!accepts(&status, &site(), false, &id()));
        let other = Id::read("0".repeat(43).as_bytes(), false).unwrap();
        assert!(!accepts(&status, &site(), true, &other));
        for changed in [
            Accounts {
                approved: false,
                ..site()
            },
            Accounts {
                host: "another.example.org".into(),
                ..site()
            },
            Accounts {
                uuid: "other".into(),
                ..site()
            },
        ] {
            assert!(!accepts(&status, &changed, true, &id()));
        }
        row["approval_start"] = json!(10000);
        assert!(!accepts(
            &Status::parse(&row).unwrap(),
            &site(),
            true,
            &id()
        ));
        row["approval_start"] = json!(0);
        assert!(Status::parse(&row).is_err());
    }
}

#[test]
fn history_backlog_is_bounded_read_only_and_reports_no_row_contents() {
    use inspection::HistoryTable::*;
    for (table, queue) in [(Catalog, "catalog"), (Paid, "paid")] {
        let sql = table.backlog();
        assert!(sql.starts_with("SELECT") && !sql.contains(';'));
        assert!(sql.contains("recorded<=unixepoch()-604800"));
        assert!(sql.contains("ORDER BY recorded,rowid LIMIT 501"));
        for (n, label) in [(0, "0"), (500, "500"), (501, "501+")] {
            assert_eq!(
                table.report(&json!({"installed":1,"expired":n})).unwrap(),
                format!("check-history queue={queue} expired={label}")
            );
        }
        for bad in [
            json!({"installed":0,"expired":0}),
            json!({"installed":1,"expired":502}),
            json!({"installed":1,"expired":-1}),
            json!({"installed":1,"expired":"0"}),
            json!({"installed":1,"expired":0,"owner":"private"}),
            json!({}),
        ] {
            assert!(table.report(&bad).is_err());
        }
    }
}
