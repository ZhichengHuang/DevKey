use super::*;
use crate::cloudflare::{GROUP, Report, status, tests::scope, timestamp};
use std::{cell::RefCell, rc::Rc};
const AT: u64 = 1_800_000_000;
const ID: &str = "ca-abababababababababababab";
const TOKEN: &str = "1234567890abcdef1234567890abcdef";
const ROLE: &str = "0123456789abcdef0123456789abcdef";
const OTHER: &str = "f0000000000000000000000000000000";
fn spent() -> SpentStage {
    SpentStage {
        id: ID.into(),
        used: AT,
        expires: AT + 300,
    }
}
fn report() -> Report {
    Report {
        token_name: format!("devkey-stage-{ID}"),
        token_id: None,
        expires_on: timestamp(AT + 120).unwrap(),
        version: None,
        upload: Upload::NotAttempted,
        cleanup: Cleanup::Unknown,
        recovered_at: None,
    }
}
struct Provider<'a> {
    dir: &'a Path,
    fault: &'a str,
    calls: Rc<RefCell<Vec<&'static str>>>,
}
impl Api for Provider<'_> {
    fn clock(&self) -> Result<u64> {
        Ok(
            if self.fault == "slow" && self.calls.borrow().contains(&"details") {
                AT + 92
            } else {
                AT + 30
            },
        )
    }
    fn call(&mut self, op: Call<'_>) -> Result<Value> {
        let mut calls = self.calls.borrow_mut();
        let name = report().token_name;
        match op {
            Call::List(page) => {
                calls.push("list");
                let mut rows: Vec<_> = (1..=50)
                    .map(|i| json!({"id":format!("{i:032x}"),"name":"private unrelated"}))
                    .collect();
                if page == 1 {
                    if self.fault == "ambiguous" {
                        rows[7] = json!({"name":name,"id":OTHER});
                    }
                } else {
                    assert_eq!(page, 2);
                    ensure!(self.fault != "lost-page", "interrupted inventory");
                    rows = vec![json!({"id":TOKEN,"name":name})];
                    match self.fault {
                        "missing" | "renamed" => rows[0]["name"] = json!("other"),
                        "changed-id" => rows[0]["id"] = json!(OTHER),
                        "repeated" => rows[0]["id"] = json!(format!("{:032x}", 1)),
                        "sparse" => rows.clear(),
                        _ => (),
                    }
                }
                let mut info = json!({"count":rows.len(),"total_count":51,"page":page,"total_pages":2,"per_page":50});
                match self.fault {
                    "truncated" => info["total_count"] = json!(1001),
                    "bad-page" => info["page"] = json!(2),
                    "moving" if page == 2 => info["total_count"] = json!(52),
                    "bad-count" => info["count"] = json!(1),
                    "missing-info" => info = Value::Null,
                    _ => (),
                }
                Ok(json!({"result":rows,"result_info":info}))
            }
            Call::Groups => {
                calls.push("groups");
                Ok(json!([{"name":GROUP,"id":ROLE}]))
            }
            Call::Details(token) => {
                calls.push("details");
                assert_eq!(token, TOKEN);
                let mut detail = json!({"name":name,"id":TOKEN,"value":"secret-not-for-output","issued_on":timestamp(AT+2)?,"expires_on":timestamp(AT+120)?,
                "policies":[{"effect":"allow","permission_groups":[{"id":ROLE}],"resources":resource(&scope())}]});
                match self.fault {
                    "other-name" => detail["name"] = json!("other"),
                    "other-id" => detail["id"] = json!(OTHER),
                    "expired" => detail["expires_on"] = json!(timestamp(AT + 80)?),
                    "older" => detail["issued_on"] = json!(timestamp(AT - 25)?),
                    "later" => detail["issued_on"] = json!(timestamp(AT + 42)?),
                    "unknown-time" => detail["issued_on"] = Value::Null,
                    "role" => detail["policies"][0]["permission_groups"][0]["id"] = json!(OTHER),
                    "broad" => detail["policies"][0]["resources"] = json!({"*":"*"}),
                    "extra" => detail["policies"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"effect":"allow"})),
                    _ => (),
                }
                Ok(detail)
            }
            Call::Delete(token) => {
                calls.push("delete");
                assert_eq!(token, TOKEN);
                let disk = status(self.dir, ID)?;
                assert_eq!(disk["tokenId"], token);
                assert_eq!(disk["cleanup"], "unknown");
                match self.fault {
                    "timeout" => anyhow::bail!("timeout"),
                    "404" => Ok(Value::Null),
                    "bad-receipt" => Ok(json!({"id":OTHER})),
                    _ => Ok(json!({"id":TOKEN})),
                }
            }
            _ => panic!("recovery cannot mint or access Workers"),
        }
    }
}

#[test]
fn lost_issue_recovers_by_exact_identity_without_repeating_upload() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let calls = Rc::new(RefCell::new(vec![]));
    let provider = || {
        Ok(Provider {
            dir,
            fault: "",
            calls: calls.clone(),
        })
    };
    assert_eq!(pending(dir, vec![spent()])?[0]["result"], Value::Null);
    assert!(inspect(dir, &scope(), &spent(), None, provider).is_err());
    assert!(calls.borrow().is_empty());
    report().save(dir, ID, true)?;
    let audit = inspect(dir, &scope(), &spent(), None, provider)?;
    assert_eq!(audit["tokenId"], TOKEN);
    assert_eq!(audit["revoked"], false);
    assert!(!audit.to_string().contains("secret") && !audit.to_string().contains("unrelated"));
    assert!(status(dir, ID)?["tokenId"].is_null());
    assert_eq!(*calls.borrow(), ["list", "list", "groups", "details"]);
    calls.borrow_mut().clear();
    let result = inspect(dir, &scope(), &spent(), Some(TOKEN), provider)?;
    assert_eq!(result["revoked"], true);
    assert_eq!(
        *calls.borrow(),
        ["list", "list", "groups", "details", "delete"]
    );
    let disk = status(dir, ID)?;
    assert_eq!(disk["cleanup"], "confirmed");
    assert_eq!(disk["upload"], "not-attempted");
    assert_eq!(disk["recoveredAt"], AT + 30);
    assert!(!disk.to_string().contains("secret"));
    assert_eq!(pending(dir, vec![spent()])?, json!([]));
    assert!(inspect(dir, &scope(), &spent(), Some(TOKEN), provider).is_err());
    assert_eq!(calls.borrow().len(), 5);
    Ok(())
}

#[test]
fn incomplete_inventory_and_ambiguous_or_changed_tokens_never_delete() -> Result<()> {
    for fault in [
        "missing",
        "renamed",
        "ambiguous",
        "changed-id",
        "repeated",
        "sparse",
        "lost-page",
        "truncated",
        "bad-page",
        "moving",
        "bad-count",
        "missing-info",
        "other-name",
        "other-id",
        "expired",
        "older",
        "later",
        "unknown-time",
        "role",
        "broad",
        "extra",
        "slow",
        "wrong-confirmation",
        "bad-expiry",
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let calls = Rc::new(RefCell::new(vec![]));
        let mut r = report();
        if matches!(fault, "renamed" | "changed-id") {
            r.token_id = Some(TOKEN.into());
        }
        if fault == "bad-expiry" {
            r.expires_on = timestamp(AT + 320)?;
        }
        r.save(dir, ID, true)?;
        let provider = || {
            Ok(Provider {
                dir,
                fault,
                calls: calls.clone(),
            })
        };
        if fault == "missing" {
            let output = inspect(dir, &scope(), &spent(), None, provider)?;
            assert_eq!(output["observation"], "not-found");
        }
        let token = if fault == "wrong-confirmation" {
            OTHER
        } else {
            TOKEN
        };
        assert!(
            inspect(dir, &scope(), &spent(), Some(token), provider).is_err(),
            "{fault}"
        );
        assert!(!calls.borrow().contains(&"delete"), "{fault}");
        assert_eq!(status(dir, ID)?["cleanup"], "unknown");
    }
    Ok(())
}

#[test]
fn unconfirmed_delete_stays_pending_and_never_changes_upload() -> Result<()> {
    for fault in ["timeout", "404", "bad-receipt"] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let mut r = report();
        r.upload = Upload::Unknown;
        r.token_id = Some(TOKEN.into());
        r.save(dir, ID, true)?;
        let calls = Rc::new(RefCell::new(vec![]));
        assert!(
            inspect(dir, &scope(), &spent(), Some(TOKEN), || Ok(Provider {
                dir,
                fault,
                calls: calls.clone()
            }))
            .is_err()
        );
        assert_eq!(calls.borrow().last(), Some(&"delete"));
        let value = &pending(dir, vec![spent()])?[0]["result"];
        assert_eq!(value["upload"], "unknown");
        assert_eq!(
            value["cleanup"],
            if fault == "404" { "absent" } else { "unknown" }
        );
        assert!(value["recoveredAt"].is_null());
        inspect(dir, &scope(), &spent(), Some(TOKEN), || {
            Ok(Provider {
                dir,
                fault: "",
                calls: calls.clone(),
            })
        })?;
        assert_eq!(
            pending(dir, vec![spent()])?[0]["result"]["upload"],
            "unknown"
        );
    }
    Ok(())
}
