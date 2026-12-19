use super::super::tests::{Fake, ID, OLD, item, target};
use super::*;
use std::{
    cell::{Cell, RefCell},
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::PathBuf,
};

const SOURCE: &str = "KEY_NAME=SYNTHETIC_CHANGE\nEXTRA='SYNTHETIC_EXTRA'\nNOT_SENT=LOCAL_ONLY\n";
const NEW: &str = "SYNTHETIC_CHANGE";

fn args() -> Vec<String> {
    let t = target();
    [
        "dev",
        ".env.dev",
        t.account,
        t.vault_id,
        ID,
        "update:KEY_NAME",
        "add:EXTRA",
    ]
    .map(String::from)
    .to_vec()
}
fn config() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","EXTRA","PEER"]},"Other":{"fields":["UNRELATED"]}}})
}
fn input(s: &str) -> Input {
    Input {
        mode: 0o600,
        bytes: Zeroizing::new(s.as_bytes().to_vec()),
    }
}
struct Lab {
    home: PathBuf,
    cli: Fake,
    current: RefCell<Value>,
    lost: Cell<bool>,
    corrupt: Cell<bool>,
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}
impl Lab {
    fn new() -> Self {
        let home = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(devkey::random());
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let mut data = item(7, OLD);
        let mut peer = data["fields"][1].clone();
        peer["id"] = json!("ppppppppppppp");
        peer["label"] = json!("PEER");
        peer["value"] = json!("UNCHANGED");
        data["fields"].as_array_mut().unwrap().push(peer);
        Self {
            home,
            cli: Fake::default(),
            current: RefCell::new(data),
            lost: Cell::new(false),
            corrupt: Cell::new(false),
        }
    }
    fn run(&self, args: &[String], source: &str, verify: bool) -> Result<Value> {
        Batch::new(&config(), args)?.execute(
            self,
            &self.home,
            verify,
            || Ok(input(source)),
            || true,
            |msg| {
                for private in [OLD, NEW, "LOCAL_ONLY", "SYNTHETIC_EXTRA", "UNCHANGED"] {
                    assert!(!msg.contains(private));
                }
                let answer = if msg.contains("Type READ") {
                    if verify {
                        "READ dddddd 8"
                    } else {
                        "READ dddddd 7"
                    }
                } else {
                    assert!(
                        !verify
                            && msg.contains("Line 1: UPDATE KEY_NAME")
                            && msg.contains("Line 2: ADD EXTRA")
                    );
                    "PUSH 2 dddddd 7"
                };
                Ok(Zeroizing::new(answer.as_bytes().to_vec()))
            },
        )
    }
}
impl Client for Lab {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        self.cli.metadata(args)
    }
    fn create(&self, _: &str, _: &[u8]) -> Result<()> {
        panic!("create forbidden")
    }
}
impl Editor for Lab {
    fn read_item(&self, v: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        assert_eq!((v, id), (target().vault_id, ID));
        self.cli.reads.set(self.cli.reads.get() + 1);
        Ok(Zeroizing::new(serde_json::to_vec(&*self.current.borrow())?))
    }
    fn edit(&self, v: &str, id: &str, bytes: &[u8]) -> Result<()> {
        assert_eq!((v, id), (target().vault_id, ID));
        assert_eq!(self.cli.edits.replace(1), 0);
        let r = Record::read(&self.home.join(MARKER))?;
        assert_eq!(r.previous, "7");
        let mut data: Value = serde_json::from_slice(bytes)?;
        assert_eq!(data["fields"].as_array().unwrap().len(), 4);
        assert_eq!(data["fields"][1]["value"], NEW);
        assert_eq!(data["fields"][2], self.current.borrow()["fields"][2]);
        assert_eq!(data["fields"][3]["value"], "SYNTHETIC_EXTRA");
        assert!(!data.to_string().contains("LOCAL_ONLY"));
        data["version"] = json!(8);
        data["fields"][3]["reference"] = json!("op://Demo Vault/Test Provider/demo-dev/EXTRA");
        if self.corrupt.get() {
            data["fields"][2]["value"] = json!("UNEXPECTED");
        }
        self.current.replace(data);
        if self.lost.get() {
            bail!("SYNTHETIC_EXTRA")
        }
        Ok(())
    }
}

#[test]
fn op_push_preserves_other_contents_and_checks_post_write_version() {
    let _lease = super::super::super::tests::SERIAL.lock().unwrap();
    let lab = Lab::new();
    let report = lab.run(&args(), SOURCE, false).unwrap();
    assert_eq!(
        report,
        json!({"backend":"1password","version":8,"submitted":true,"recovered":false,
        "selectedFieldsVerified":2,"otherContentsVerified":true,"sourceChanged":false})
    );
    assert!(missing(&lab.home));
    assert_eq!(lab.cli.edits.get(), 1);
    assert!(lab.run(&args(), SOURCE, true).is_err());
    let lab = Lab::new();
    lab.corrupt.set(true);
    assert_eq!(
        lab.run(&args(), SOURCE, false).unwrap_err().to_string(),
        PENDING
    );
    assert!(!missing(&lab.home));
}

#[test]
fn op_push_uncertain_write_can_only_verify_exact_selection_and_layout() {
    let _lease = super::super::super::tests::SERIAL.lock().unwrap();
    let lab = Lab::new();
    lab.lost.set(true);
    let mut cmd = args();
    assert_eq!(
        lab.run(&cmd, SOURCE, false).unwrap_err().to_string(),
        PENDING
    );
    let path = lab.home.join(MARKER);
    let raw = fs::read_to_string(&path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    for value in [NEW, OLD, "KEY_NAME", "LOCAL_ONLY", "EXTRA", ID, ".env.dev"] {
        assert!(!raw.contains(value));
    }
    assert!(guard_single(&lab.home).is_err());
    let reads = lab.cli.reads.get();
    assert!(lab.run(&cmd, SOURCE, false).is_err());
    cmd.swap(5, 6);
    assert!(lab.run(&cmd, SOURCE, true).is_err());
    assert_eq!(lab.cli.reads.get(), reads);
    cmd.swap(5, 6);
    for x in [NEW, "SYNTHETIC_EXTRA"] {
        assert!(lab.run(&cmd, &SOURCE.replace(x, "OTHER"), true).is_err());
    }
    for (pointer, changed) in [
        ("/version", json!(9)),
        ("/fields/3/id", json!("zzzzzzzzzzzzz")),
        ("/fields/3/reference", json!("op://other")),
    ] {
        let previous = lab.current.borrow().clone();
        *lab.current.borrow_mut().pointer_mut(pointer).unwrap() = changed;
        assert!(lab.run(&cmd, SOURCE, true).is_err());
        lab.current.replace(previous);
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    let report = lab.run(&cmd, SOURCE, true).unwrap();
    assert_eq!(report["recovered"], true);
    assert_eq!(report["submitted"], false);
    assert_eq!(report["otherContentsVerified"], false);
    assert_eq!(lab.cli.edits.get(), 1);
    assert!(missing(&lab.home));
    assert!(guard_single(&lab.home).is_ok());
}

#[test]
fn op_push_refuses_unsafe_inputs_and_cross_item_requests() {
    let _lease = super::super::super::tests::SERIAL.lock().unwrap();
    let cfg = config();
    let lab = Lab::new();
    let mut a = args();
    for (index, bad) in [
        (0, "production"),
        (1, ".env"),
        (1, ".env.prod"),
        (1, "../.env.dev"),
        (1, ".env.dev.template"),
        (2, "wrong"),
        (3, "../vault"),
        (4, "wrong"),
        (6, "add:KEY_NAME"),
        (6, "add:UNRELATED"),
        (6, "append:EXTRA"),
        (6, "add:MISSING"),
    ] {
        a[index] = bad.into();
        assert!(Batch::new(&cfg, &a).is_err());
        a = args();
    }
    assert!(Batch::new(&cfg, &a[..6]).is_err());
    for wrong in [
        ["--preserve", "dev"],
        ["--preserve", "../prod"],
        ["--include", "prod"],
    ] {
        let mut more = a.clone();
        more.extend(wrong.map(String::from));
        assert!(Batch::new(&cfg, &more).is_err());
    }
    for bad in [
        "",
        "KEY_NAME=ONLY",
        "KEY_NAME=one\nEXTRA=two\nextra=three",
        "KEY_NAME=$OTHER\nEXTRA=x",
        "KEY_NAME=OP://Test\nEXTRA=x",
        "KEY_NAME=\nEXTRA=x",
        "KEY_NAME='a b'\nEXTRA=x",
    ] {
        assert!(lab.run(&a, bad, false).is_err());
    }
    assert_eq!(lab.cli.reads.get(), 0);
    for (idx, bad) in [(5, "add:KEY_NAME"), (6, "update:EXTRA")] {
        a[idx] = bad.into();
        assert!(lab.run(&a, SOURCE, false).is_err());
        a = args();
    }
    assert!(lab.run(&a, &SOURCE.replace(NEW, OLD), false).is_err());
    let batch = Batch::new(&cfg, &a).unwrap();
    for mode in [
        "permissions",
        "stale",
        "cancel-read",
        "cancel-push",
        "config",
        "lock",
    ] {
        let prompted = Cell::new(0);
        let _busy = (mode == "lock").then(|| lock(&lab.home).unwrap());
        let result = batch.execute(
            &lab,
            &lab.home,
            false,
            || {
                let mut src = input(SOURCE);
                if mode == "permissions" {
                    src.mode = 0o644;
                }
                if mode == "stale" && prompted.get() == 2 {
                    src = input(&SOURCE.replace(NEW, "NEWER"));
                }
                Ok(src)
            },
            || mode != "config" || prompted.get() < 2,
            |_| {
                prompted.set(prompted.get() + 1);
                let answer = match (mode, prompted.get()) {
                    ("cancel-read", 1) | ("cancel-push", 2) => "",
                    (_, 1) => "READ dddddd 7",
                    _ => "PUSH 2 dddddd 7",
                };
                Ok(Zeroizing::new(answer.as_bytes().to_vec()))
            },
        );
        assert!(result.is_err(), "{mode}");
        assert!(missing(&lab.home));
    }
    let path = lab.home.join(MARKER);
    let real = lab.home.join("other");
    fs::write(&real, b"untouched").unwrap();
    symlink(&real, &path).unwrap();
    assert!(lab.run(&a, SOURCE, false).is_err());
    assert!(lab.run(&a, SOURCE, true).is_err());
    assert_eq!(fs::read(&real).unwrap(), b"untouched");
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"{}").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(lab.run(&a, SOURCE, true).is_err());
    assert_eq!(lab.cli.edits.get(), 0);
}

#[test]
fn op_push_merges_up_to_eight_changes_and_rejects_overflow() {
    let mut config = config();
    let mut cmd = args();
    let mut names = vec!["KEY_NAME".to_owned(), "EXTRA".to_owned()];
    let mut source = SOURCE.to_owned();
    for i in 0..7 {
        names.push(format!("ADDED_{i}"));
        cmd.push(format!("add:ADDED_{i}"));
        source.push_str(&format!("ADDED_{i}=DEMO_{i}\n"));
    }
    config["providers"]["Test Provider"]["fields"] = json!(names);
    assert!(Batch::new(&config, &cmd).is_err());
    cmd.pop();
    let batch = Batch::new(&config, &cmd).unwrap();
    let mut data: Template = serde_json::from_value(item(7, OLD)).unwrap();
    batch.merge(&mut data, &input(&source), 7).unwrap();
    assert_eq!(data.fields.len(), 9);
    batch.verify_values(&data, &input(&source), 7).unwrap();
}

#[test]
fn op_push_matches_shipkey_combined_fields() {
    let rows = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../checks/fixtures/vault.tsv"
    ));
    let mut count = 0;
    for stage in ["dev", "test_2", "prod"] {
        for row in rows.lines() {
            let [title, field, reference, _]: [&str; 4] =
                row.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let cfg = json!({"backend":"1password","project":"example-devkey","vault":"Demo Vault",
                "providers":{(title):{"fields":[field,"EXTRA"]}}});
            let mut a = args();
            a[0] = stage.into();
            a[1] = format!(".env.{stage}");
            a[5] = format!("update:{field}");
            let mut raw = item(7, OLD);
            let section = json!({"id":"sssssssssssss","label":format!("example-devkey-{stage}")});
            raw["title"] = json!(reference.split('/').nth(3).unwrap());
            raw["sections"][0] = section.clone();
            raw["fields"][1]["section"] = section.clone();
            raw["fields"][1]["label"] = json!(field);
            let mut template: Template = serde_json::from_value(raw.clone()).unwrap();
            let source = input(&SOURCE.replace("KEY_NAME", field));
            let batch = Batch::new(&cfg, &a).unwrap();
            batch.merge(&mut template, &source, 7).unwrap();
            batch.verify_values(&template, &source, 7).unwrap();
            let added = &template.fields[2].id;
            assert!(custom_id(added) && added != &template.fields[1].id);
            raw["fields"][1]["value"] = json!(NEW);
            raw["fields"].as_array_mut().unwrap().push(json!({"id":added,"label":"EXTRA","type":"CONCEALED","value":"SYNTHETIC_EXTRA","section":section}));
            assert!(serde_json::to_value(template).unwrap() == raw);
            count += 1;
        }
    }
    assert_eq!(count, 156);
}
