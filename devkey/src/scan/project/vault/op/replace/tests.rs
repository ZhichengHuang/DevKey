use super::super::tests::SERIAL;
use super::*;
use std::cell::Cell;

const VAULT: &str = "cccccccccccccccccccccccccc";
pub(super) const ID: &str = "dddddddddddddddddddddddddd";
const NEW: &str = "SYNTHETIC_NEW_42";
pub(super) const OLD: &str = "SYNTHETIC_OLD_42";
const ANSWERS: [&str; 4] = ["REVIEW dddddd 7", "REPLACE KEY_NAME dddddd 7", NEW, NEW];

pub(super) fn target() -> Target<'static> {
    Target {
        account: "aaaaaaaaaaaaaaaaaaaaaaaaaa",
        vault_id: VAULT,
        vault: "Demo Vault",
        item: "Test Provider".to_string(),
        section: "demo-dev".to_string(),
        field: "KEY_NAME",
    }
}

fn item(version: u64, secret: &str) -> Value {
    let section = json!({"id":"sssssssssssss","label":"demo-dev"});
    json!({"title":"Test Provider","id":ID,"version":version,"category":"API_CREDENTIAL",
        "vault":{"id":VAULT,"name":"Demo Vault"},"tags":["test-tag"],"favorite":true,
        "updated_at":"2026-01-01","sections":[section],
        "fields":[{"id":"notesPlain","label":"notesPlain","type":"STRING","purpose":"NOTES"},
                  {"id":"fffffffffffff","label":"KEY_NAME","type":"CONCEALED","section":section,"value":secret}]})
}

#[derive(Default)]
pub(super) struct Fake {
    pub(super) mode: &'static str,
    pub(super) reads: Cell<usize>,
    pub(super) edits: Cell<usize>,
}

impl Client for Fake {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        let submitted = self.edits.get() == 1;
        match args {
            ["whoami"] => Ok(
                json!({"account_uuid":target().account,"url":"example.invalid",
                "user_uuid":if self.mode=="user" && self.reads.get()>0 {ID} else {"bbbbbbbbbbbbbbbbbbbbbbbbbb"}}),
            ),
            ["vault", "list"] => Ok(json!([{"id":VAULT,"name":"Demo Vault"}])),
            ["item", "list", "--vault", VAULT]
            | ["item", "list", "--include-archive", "--vault", VAULT] => {
                let archived = args.len() == 5;
                let version = if submitted && self.mode == "jump" {
                    9
                } else if submitted || (self.mode == "version" && self.reads.get() > 0) {
                    8
                } else {
                    7
                };
                let row = json!({"title":"Test Provider","id":ID,"version":version,"category":"API_CREDENTIAL","vault":{"id":VAULT}});
                Ok(match self.mode {
                    "archive" if !archived => json!([]),
                    "duplicate" if archived => {
                        json!([row,{"title":"test provider","id":VAULT,"vault":{"id":VAULT}}])
                    }
                    "missing" if submitted => json!([]),
                    _ => json!([row]),
                })
            }
            _ => panic!("unexpected call"),
        }
    }
    fn create(&self, _: &str, _: &[u8]) -> Result<()> {
        panic!("never recreate")
    }
}

impl Editor for Fake {
    fn read_item(&self, vault: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        assert_eq!((vault, id), (VAULT, ID));
        self.reads.set(self.reads.get() + 1);
        let mut data = if self.edits.get() == 1 {
            item(8, NEW)
        } else {
            item(7, OLD)
        };
        match self.mode {
            "stale" if self.reads.get() == 2 => data["fields"][1]["value"] = json!("CHANGED"),
            "tag" if self.edits.get() == 1 => data["tags"] = json!([]),
            "wrong" if self.edits.get() == 1 => data["fields"][1]["value"] = json!(OLD),
            "passkey" => data["passkey"] = json!({}),
            "duplicate-key" => return Ok(Zeroizing::new(br#"{"id":"x","id":"y"}"#.to_vec())),
            "malformed" => bail!(OLD),
            _ => (),
        }
        Ok(Zeroizing::new(serde_json::to_vec(&data)?))
    }
    fn edit(&self, vault: &str, id: &str, data: &[u8]) -> Result<()> {
        assert_eq!((vault, id), (VAULT, ID));
        assert_eq!(self.edits.replace(1), 0);
        assert!(serde_json::from_slice::<Value>(data).unwrap() == item(7, NEW));
        if self.mode == "timeout" {
            bail!(NEW)
        }
        Ok(())
    }
}

fn run(
    fake: &Fake,
    mut answers: impl Iterator<Item = &'static str>,
    unchanged: impl FnMut() -> bool,
) -> Result<Value> {
    execute(fake, &target(), ID, unchanged, |message| {
        assert!(!message.contains(NEW) && !message.contains(OLD));
        Ok(Zeroizing::new(answers.next().unwrap().as_bytes().to_vec()))
    })
}

#[test]
fn replacement_reads_only_after_consent_and_requires_distinct_matching_values() {
    let _lease = SERIAL.lock().unwrap();
    for (answers, reads) in [
        (vec![""], 0),
        (vec![ANSWERS[0], "wrong"], 1),
        (vec![ANSWERS[0], ANSWERS[1], "op://placeholder"], 1),
        (vec![ANSWERS[0], ANSWERS[1], NEW, "different"], 1),
        (vec![ANSWERS[0], ANSWERS[1], OLD, OLD], 1),
    ] {
        let fake = Fake::default();
        assert_eq!(
            run(&fake, answers.into_iter(), || true)
                .unwrap_err()
                .to_string(),
            STOP
        );
        assert_eq!((fake.reads.get(), fake.edits.get()), (reads, 0));
    }
    let fake = Fake::default();
    let mut n = 0;
    assert!(
        run(&fake, ANSWERS.into_iter(), || {
            n += 1;
            n < 4
        })
        .is_err()
    );
    assert_eq!((fake.reads.get(), fake.edits.get()), (2, 0));
}

#[test]
fn replacement_rejects_archived_duplicates_identity_changes_and_stale_snapshots() {
    let _lease = SERIAL.lock().unwrap();
    for mode in [
        "archive",
        "duplicate",
        "version",
        "user",
        "stale",
        "passkey",
        "duplicate-key",
        "malformed",
    ] {
        let fake = Fake {
            mode,
            ..Default::default()
        };
        assert_eq!(
            run(&fake, ANSWERS.into_iter(), || true)
                .unwrap_err()
                .to_string(),
            STOP,
            "{mode}"
        );
        assert_eq!(fake.edits.get(), 0);
    }
    let fake = Fake::default();
    for id in ["", VAULT] {
        assert!(execute(&fake, &target(), id, || true, |_| panic!()).is_err());
    }
    assert_eq!(fake.reads.get(), 0);
}

#[test]
fn replacement_never_retries_or_reports_success_without_exact_readback() {
    let _lease = SERIAL.lock().unwrap();
    for mode in ["timeout", "jump", "missing", "wrong", "tag"] {
        let fake = Fake {
            mode,
            ..Default::default()
        };
        assert_eq!(
            run(&fake, ANSWERS.into_iter(), || true)
                .unwrap_err()
                .to_string(),
            UNKNOWN,
            "{mode}"
        );
        assert_eq!(fake.edits.get(), 1);
    }
    let fake = Fake::default();
    assert_eq!(
        run(&fake, ANSWERS.into_iter(), || true).unwrap(),
        json!({"replaced":true,"valuesRead":true,"valueVerified":true,"version":8})
    );
    assert_eq!((fake.reads.get(), fake.edits.get()), (3, 1));
}

#[test]
fn replacement_rejects_extra_content_unknown_types_and_wrong_scope() {
    let sample = item(7, OLD);
    let rejected = |data: Value| {
        if let Ok(t) = serde_json::from_value::<Template>(data) {
            assert!(t.index(&target(), ID, 7).is_err());
        }
    };
    for (path, value) in [
        ("/id", json!(VAULT)),
        ("/version", json!(6)),
        ("/title", json!("Different")),
        ("/vault/id", json!(ID)),
        ("/vault/name", json!("Other")),
        ("/category", json!("LOGIN")),
        ("/sections/0/label", json!("demo-prod")),
        ("/fields/1/type", json!("STRING")),
        ("/fields/1/label", json!("OTHER")),
        ("/fields/1/section/id", json!("wrong")),
        ("/fields/1/value", json!(null)),
        ("/fields/1/value", json!("")),
    ] {
        let mut data = sample.clone();
        *data.pointer_mut(path).unwrap() = value;
        rejected(data);
    }
    for key in ["files", "passkeys", "urls", "unknown"] {
        let mut data = sample.clone();
        data[key] = json!([]);
        rejected(data);
    }
    let mut data = sample.clone();
    data["fields"][0]["value"] = json!("notes");
    rejected(data);
    let mut data = sample.clone();
    data["fields"][0] = sample["fields"][1].clone();
    rejected(data);
    let mut data = sample.clone();
    data["fields"][1]["password_details"] = json!({});
    rejected(data);
    let valid = serde_json::to_string(&sample).unwrap();
    let duplicate = valid.replacen("\"version\":7", "\"version\":6,\"version\":7", 1);
    assert!(serde_json::from_str::<Template>(&duplicate).is_err());
}
