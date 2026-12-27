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

pub(super) fn item(version: u64, secret: &str) -> Value {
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
            mode if mode.starts_with("reference-") => {
                let section = data["sections"][0].clone();
                let fields = data["fields"].as_array_mut().unwrap();
                for (id, name, value) in [
                    ("ppppppppppppp", "PEER", "SYNTHETIC_PEER"),
                    ("ttttttttttttt", "THIRD", "SYNTHETIC_THIRD"),
                ] {
                    fields.push(json!({"id":id,"label":name,"type":"CONCEALED","section":section,"value":value}));
                }
                match mode {
                    "reference-stale" if self.reads.get() == 2 => {
                        fields[3]["value"] = json!("CHANGED")
                    }
                    "reference-wrong" => fields[2]["value"] = json!(OLD),
                    "reference-missing" => {
                        fields.pop();
                    }
                    "reference-peer" => fields[3]["label"] = json!("UNSELECTED"),
                    "reference-duplicate" => fields[3]["label"] = json!("PEER"),
                    "reference-other" => data = two_sections(),
                    _ => (),
                }
            }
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

fn fields_config() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","PEER"]},"Other":{"fields":["UNRELATED"]}}})
}
fn two_sections() -> Value {
    let mut data = item(7, OLD);
    let other = json!({"id":"ttttttttttttt","label":"demo-staging"});
    data["sections"].as_array_mut().unwrap().push(other.clone());
    data["fields"].as_array_mut().unwrap().push(json!({"id":"ppppppppppppp","type":"CONCEALED","label":"KEY_NAME","section":other,"value":"SYNTHETIC_STAGE"}));
    data
}

#[test]
fn multiple_fields_requires_exact_declared_sections_and_provider_assignments() {
    let t = target();
    let cfg = fields_config();
    let preserve = ["--preserve".into(), "staging".into()];
    let scope = fields::Scope::new(&cfg, &t, "dev", false, &preserve).unwrap();
    let raw = two_sections();
    let valid: Template = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(scope.validate(&valid, &t, ID, 7).unwrap(), Some(1));
    assert!(valid.index(&t, ID, 7).is_err());
    let wrong = fields::Scope::new(&cfg, &t, "dev", false, &[]).unwrap();
    assert!(wrong.validate(&valid, &t, ID, 7).is_err());
    assert!(
        scope
            .validate(&serde_json::from_value(item(7, OLD)).unwrap(), &t, ID, 7)
            .is_err()
    );
    for extra in [
        vec!["--preserve"],
        vec!["--preserve", "dev"],
        vec!["--preserve", "prod", "prod"],
        vec!["--preserve", "prod/other"],
        vec!["--all", "prod"],
    ] {
        let extra: Vec<String> = extra.into_iter().map(String::from).collect();
        assert!(fields::Scope::new(&cfg, &t, "dev", true, &extra).is_err());
    }
    for (key, value) in [
        ("/fields/2/label", json!("UNRELATED")),
        ("/fields/2/label", json!("UNKNOWN")),
        ("/fields/2/id", raw["fields"][1]["id"].clone()),
        ("/fields/2/id", raw["sections"][0]["id"].clone()),
        ("/fields/2/section/label", json!("demo-dev")),
        ("/fields/2/type", json!("STRING")),
        ("/fields/2/value", json!("")),
        ("/sections/1/id", raw["sections"][0]["id"].clone()),
        ("/sections/1/label", json!("demo-dev")),
        ("/sections/1/label", json!("other-staging")),
        ("/fields/0/purpose", json!("PASSWORD")),
        ("/fields/0/label", json!(null)),
        ("/favorite", Value::Null),
        ("/tags", Value::Null),
    ] {
        let mut data = raw.clone();
        *data.pointer_mut(key).unwrap() = value;
        if let Ok(tmpl) = serde_json::from_value(data) {
            assert!(scope.validate(&tmpl, &t, ID, 7).is_err(), "{key}");
        }
    }
    for i in 0..3 {
        let mut data = raw.clone();
        let mut dupe = raw["fields"][i].clone();
        if i != 0 {
            dupe["id"] = json!("zzzzzzzzzzzzz");
        }
        data["fields"].as_array_mut().unwrap().push(dupe);
        assert!(
            scope
                .validate(&serde_json::from_value(data).unwrap(), &t, ID, 7)
                .is_err()
        );
    }
}

#[test]
fn multiple_fields_keeps_add_and_update_separate_and_requires_fresh_consent() {
    let _lock = SERIAL.lock().unwrap();
    let t = target();
    let cfg = fields_config();
    for (field, add, answers, reads) in [
        ("KEY_NAME", true, vec![ANSWERS[0]], 1),
        ("PEER", false, vec![ANSWERS[0]], 1),
        ("KEY_NAME", false, vec![""], 0),
        ("KEY_NAME", false, vec![ANSWERS[0], ANSWERS[1]], 1),
        (
            "KEY_NAME",
            false,
            vec![ANSWERS[0], "UPDATE KEY_NAME dddddd 7", OLD, OLD],
            1,
        ),
        (
            "PEER",
            true,
            vec![ANSWERS[0], "ADD PEER dddddd 7", NEW, OLD],
            1,
        ),
    ] {
        let t = Target { field, ..target() };
        let scope = fields::Scope::new(&cfg, &t, "dev", add, &[]).unwrap();
        let fake = Fake::default();
        let mut answers = answers.into_iter();
        let error = fields::execute(
            &fake,
            &t,
            ID,
            &scope,
            || true,
            |msg| {
                assert!(!msg.contains(NEW) && !msg.contains(OLD));
                Ok(Zeroizing::new(answers.next().unwrap().as_bytes().to_vec()))
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), fields::REFUSED);
        assert_eq!((fake.reads.get(), fake.edits.get()), (reads, 0));
    }
    let scope = fields::Scope::new(&cfg, &t, "dev", false, &[]).unwrap();
    let fake = Fake::default();
    let mut answers = [ANSWERS[0], "UPDATE KEY_NAME dddddd 7", NEW, NEW].into_iter();
    let result = fields::execute(
        &fake,
        &t,
        ID,
        &scope,
        || true,
        |_| Ok(Zeroizing::new(answers.next().unwrap().as_bytes().to_vec())),
    )
    .unwrap();
    assert_eq!(result["updated"], true);
    assert_eq!(fake.edits.get(), 1);
}

#[test]
fn multiple_fields_new_reference_must_match_exact_target_and_peers_must_survive() {
    let t = Target {
        field: "PEER",
        ..target()
    };
    let scope = fields::Scope::new(
        &fields_config(),
        &t,
        "dev",
        true,
        &["--preserve".into(), "staging".into()],
    )
    .unwrap();
    for mode in [
        "ok",
        "newRef",
        "otherRef",
        "peerRef",
        "tag",
        "reorder",
        "peerValue",
        "wrongId",
    ] {
        let mut record: Template = serde_json::from_value(two_sections()).unwrap();
        assert!(scope.validate(&record, &t, ID, 7).unwrap().is_none());
        scope
            .append(&mut record, &t, Secret(Zeroizing::new(NEW.to_owned())))
            .unwrap();
        let mut out: Template =
            serde_json::from_slice(&serde_json::to_vec(&record).unwrap()).unwrap();
        out.version += 1;
        match mode {
            "newRef" => {
                out.fields[3].reference = Some("op://Demo Vault/Test Provider/demo-dev/PEER".into())
            }
            "otherRef" => {
                out.fields[3].reference =
                    Some("op://Demo Vault/Test Provider/demo-staging/PEER".into())
            }
            "peerRef" => out.fields[1].reference = Some("unexpected".into()),
            "tag" => out.tags = None,
            "reorder" => out.fields.swap(1, 2),
            "peerValue" => out.fields[2].value = None,
            "wrongId" => out.fields[3].id = "zzzzzzzzzzzzz".into(),
            _ => (),
        }
        let result = scope.verify(record, out, &t, 8, true);
        assert_eq!(result.is_ok(), matches!(mode, "ok" | "newRef"));
    }
}
