use super::*;
use std::cell::{Cell, RefCell};

pub(super) static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
const ACCOUNT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const USER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const VAULT: &str = "cccccccccccccccccccccccccc";
const ITEM: &str = "dddddddddddddddddddddddddd";
const TITLE: &str = "Test Provider";
const SAMPLE: &str = "CANARY_FAKE_VALUE_01";

fn fixture() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","ANOTHER_KEY"]}}})
}

fn target(c: &Value) -> Target<'_> {
    Target::from_config(c, Backend::Op, "dev", "KEY_NAME", ACCOUNT, VAULT).unwrap()
}

#[derive(Default)]
struct Fake {
    mode: &'static str,
    preflight: Cell<usize>,
    attempts: Cell<usize>,
    tag: RefCell<String>,
}
impl Client for Fake {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        let count = self.preflight.get();
        let after = self.attempts.get() != 0;
        match args {
            ["whoami"] => {
                self.preflight.set(count + 1);
                let account = if self.mode == "account" {
                    VAULT
                } else {
                    ACCOUNT
                };
                let user = if self.mode == "user" && count > 0 {
                    ACCOUNT
                } else {
                    USER
                };
                Ok(
                    json!({"account_uuid":account,"user_uuid":user,"url":"example.invalid","user_type":"HUMAN"}),
                )
            }
            ["vault", "list"] => {
                let vault = json!({"id":VAULT,"name":"Demo Vault"});
                Ok(match self.mode {
                    "duplicate" => json!([vault,{"id":ITEM,"name":"DEMO VAULT"}]),
                    "wrong-vault" => json!([{"id":VAULT,"name":"Another Vault"}]),
                    _ => json!([vault]),
                })
            }
            ["item", "list", "--include-archive", "--vault", VAULT] => {
                let item = json!({"id":ITEM,"title":TITLE,"vault":{"id":VAULT},"category":"API_CREDENTIAL","tags":[self.tag.borrow().clone()]});
                Ok(match self.mode {
                    "offline" => bail!("CANARY"),
                    "malformed" => json!([null]),
                    "existing" => json!([{"title":"test provider","id":ITEM,"vault":{"id":VAULT}}]),
                    "collision" if count == 2 => json!([item]),
                    "lost" if after => json!([]),
                    "race" if after => json!([item,{"id":USER,"title":TITLE,"vault":{"id":VAULT}}]),
                    _ if after => json!([item]),
                    _ => json!([]),
                })
            }
            _ => panic!("unplanned operation"),
        }
    }

    fn create(&self, vault_id: &str, bytes: &[u8]) -> Result<()> {
        assert_eq!(vault_id, VAULT);
        assert_eq!(self.attempts.replace(1), 0);
        let item: Value = serde_json::from_slice(bytes)?;
        assert_eq!(item["title"], TITLE);
        assert_eq!(item["category"], "API_CREDENTIAL");
        assert_eq!(item["sections"][0]["label"], "demo-dev");
        assert_eq!(item["fields"].as_array().unwrap().len(), 1);
        assert_eq!(item["sections"][0], item["fields"][0]["section"]);
        assert_eq!(item["fields"][0]["type"], "CONCEALED");
        assert_eq!(item["fields"][0]["label"], "KEY_NAME");
        assert_eq!(item["fields"][0]["value"], SAMPLE);
        if self.mode == "rejected" {
            bail!("CANARY")
        }
        if self.mode != "wrong-tag" {
            self.tag
                .replace(item["tags"][0].as_str().unwrap().to_owned());
        }
        Ok(())
    }
}

fn answers(t: &Target) -> impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>> + use<> {
    let mut replies = [t.confirmation(), SAMPLE.to_owned(), SAMPLE.to_owned()].into_iter();
    move |_| Ok(Zeroizing::new(replies.next().unwrap().into_bytes()))
}

#[test]
fn op_creation_is_confirmed_scoped_and_never_retries_an_uncertain_result() {
    let _lease = SERIAL.lock().unwrap();
    let c = fixture();
    let t = target(&c);
    let fake = Fake::default();
    let result = execute(&fake, &t, false, || true, |_| panic!("unexpected prompt")).unwrap();
    assert_eq!(result["created"], false);
    assert_eq!(fake.attempts.get(), 0);
    for mode in [
        "account",
        "duplicate",
        "wrong-vault",
        "offline",
        "malformed",
        "existing",
        "collision",
        "user",
        "lost",
        "race",
        "wrong-tag",
        "rejected",
    ] {
        let fake = Fake {
            mode,
            ..Default::default()
        };
        let err = execute(&fake, &t, true, || true, answers(&t)).unwrap_err();
        let uncertain = matches!(mode, "lost" | "race" | "wrong-tag" | "rejected");
        assert_eq!(fake.attempts.get(), usize::from(uncertain), "{mode}");
        assert_eq!(err.to_string() == UNKNOWN, uncertain);
        assert!(!format!("{err:#}").contains("CANARY"));
    }
    let ok = execute(&fake, &t, true, || true, answers(&t)).unwrap();
    assert_eq!(
        ok,
        json!({"created":true,"valueVerified":false,"valuesRead":false,"titleAndTagVerified":true})
    );
    assert_eq!(fake.attempts.get(), 1);
    assert!(execute(&fake, &t, true, || true, |_| panic!("already exists")).is_err());
    assert_eq!(fake.attempts.get(), 1);
    let fake = Fake::default();
    let mut calls = 0;
    assert!(
        execute(
            &fake,
            &t,
            true,
            || {
                calls += 1;
                calls < 3
            },
            answers(&t)
        )
        .is_err()
    );
    assert_eq!(fake.attempts.get(), 0);
}

#[test]
fn op_rejects_invalid_scope_inputs_and_cancellation_without_submission() {
    let config = fixture();
    let t = target(&config);
    for (backend, env, field, account, vault) in [
        (Backend::Bw, "dev", "KEY_NAME", ACCOUNT, VAULT),
        (Backend::Op, "../prod", "KEY_NAME", ACCOUNT, VAULT),
        (Backend::Op, "dev", "UNKNOWN", ACCOUNT, VAULT),
        (Backend::Op, "dev", "KEY_NAME", "--config", VAULT),
        (Backend::Op, "dev", "KEY_NAME", ACCOUNT, "Demo Vault"),
    ] {
        assert!(Target::from_config(&config, backend, env, field, account, vault).is_err());
    }
    for value in [
        b"".as_slice(),
        b"foo\nbar",
        b"with space",
        b"op://nested/foo/bar",
        &vec![b'x'; 513],
    ] {
        assert!(encode(&t, value, "tag").is_err());
    }
    let fake = Fake::default();
    for replies in [
        vec!["cancel"],
        vec!["CREATE KEY_NAME cccccc", "CANARY", "different"],
    ] {
        let mut replies = replies.into_iter();
        assert!(
            execute(
                &fake,
                &t,
                true,
                || true,
                |_| Ok(Zeroizing::new(replies.next().unwrap().as_bytes().to_vec()))
            )
            .is_err()
        );
        assert_eq!(fake.attempts.get(), 0);
    }
    for title in [
        "Test Provider",
        "KEY_NAME",
        "demo-dev",
        "Demo Vault",
        ACCOUNT,
        VAULT,
    ] {
        assert!(t.review().contains(title));
    }
}

struct Listing(RefCell<std::collections::VecDeque<Value>>);

impl Client for Listing {
    fn metadata(&self, _: &[&str]) -> Result<Value> {
        self.0.borrow_mut().pop_front().context(SAMPLE)
    }
    fn create(&self, _: &str, _: &[u8]) -> Result<()> {
        panic!("listing must never create an item")
    }
}

fn lists() -> Vec<Value> {
    let user = json!({"user_uuid":USER,"account_uuid":ACCOUNT,"url":"example.invalid","user_type":"HUMAN"});
    let vaults = json!([{"id":VAULT,"name":"Demo Vault"}]);
    let item = |i: &str, title: &str, category: &str| {
        json!({
            "id":i.repeat(26),"title":title,"vault":{"id":VAULT},"category":category,"tags":[SAMPLE]
        })
    };
    let active = vec![
        item("a", TITLE, "API_CREDENTIAL"),
        item("b", "Capital", "API_CREDENTIAL"),
        item("c", "Login", "LOGIN"),
        item("d", "Dup", "API_CREDENTIAL"),
        item("e", SAMPLE, "SECURE_NOTE"),
    ];
    let mut all = active.clone();
    all.push(item("f", "Archive", "API_CREDENTIAL"));
    all.push(item("g", "DUP", "API_CREDENTIAL"));
    let before = json!(all);
    all.reverse();
    vec![
        user.clone(),
        vaults.clone(),
        before,
        json!(active),
        json!(all),
        user,
        vaults,
    ]
}

#[test]
fn op_list_distinguishes_six_states_and_only_shows_local_titles_on_request() {
    let mut config = fixture();
    for name in ["capital", "Login", "Dup", "Archive", "Missing"] {
        config["providers"][name] = json!({"fields":[format!("KEY_{name}")]});
    }
    let scope = listing::Scope::new(&config, Backend::Op, "dev", ACCOUNT, VAULT).unwrap();
    for show in [true, false] {
        let cli = Listing(RefCell::new(lists().into()));
        let report = listing::checked(&cli, &scope, show, || true).unwrap();
        assert!(cli.0.borrow().is_empty());
        assert_eq!(
            report.counts,
            json!({
                "configuredItems":6,"configuredFields":7,"matched":1,"archiveOnly":1,
                "missing":1,"caseMismatch":1,"ambiguous":1,"otherCategory":1,
                "fieldsVerified":false,"valuesRead":false
            })
        );
        if show {
            assert_eq!(
                report.details,
                [
                    "archiveOnly\t1\tArchive",
                    "ambiguous\t1\tDup",
                    "otherCategory\t1\tLogin",
                    "missing\t1\tMissing",
                    "matched\t2\tTest Provider",
                    "caseMismatch\t1\tcapital"
                ]
            );
        } else {
            assert!(report.details.is_empty());
        }
    }
}

#[test]
fn op_list_refuses_drift_bad_scope_and_incomplete_or_inconsistent_lists() {
    let config = fixture();
    for (backend, env, account, vault) in [
        (Backend::Bw, "dev", ACCOUNT, VAULT),
        (Backend::Op, "bad-env", ACCOUNT, VAULT),
        (Backend::Op, "dev", "", VAULT),
        (Backend::Op, "dev", ACCOUNT, ""),
    ] {
        assert!(listing::Scope::new(&config, backend, env, account, vault).is_err());
    }
    let scope = listing::Scope::new(&config, Backend::Op, "dev", ACCOUNT, VAULT).unwrap();
    let reject = |data: Vec<Value>, unchanged: bool| {
        let cli = Listing(RefCell::new(data.into()));
        let err = listing::checked(&cli, &scope, true, || unchanged)
            .err()
            .unwrap();
        assert_eq!(
            err.to_string(),
            "Could not verify a consistent 1Password listing. No fields were requested."
        );
    };
    for n in 0..7 {
        reject(lists()[..n].to_vec(), true);
    }
    reject(lists(), false);
    let cases: &[fn(&mut [Value])] = &[
        |r| r[0]["account_uuid"] = json!(USER),
        |r| r[0]["user_type"] = json!("SERVICE_ACCOUNT"),
        |r| r[1] = json!([{"id":VAULT,"name":"Demo Vault"},{"id":USER,"name":"demo vault"}]),
        |r| r[2][0]["vault"]["id"] = json!(USER),
        |r| r[2][0]["category"] = Value::Null,
        |r| r[3][1]["id"] = r[3][0]["id"].clone(),
        |r| r[3][0]["title"] = json!(SAMPLE),
        |r| r[3][0]["id"] = json!(USER.to_uppercase()),
        |r| r[3] = Value::Null,
        |r| r[4][1]["title"] = json!(SAMPLE),
        |r| r[5]["user_uuid"] = json!(ACCOUNT),
        |r| r[6][0]["name"] = json!(SAMPLE),
    ];
    for change in cases {
        let mut data = lists();
        change(&mut data);
        reject(data, true);
    }
}
