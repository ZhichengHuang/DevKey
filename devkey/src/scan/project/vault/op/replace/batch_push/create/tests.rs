use super::super::super::super::tests::SERIAL;
use super::super::super::tests::{Fake, target};
use super::*;
use std::{
    cell::{Cell, RefCell},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
};

const SOURCE: &str = "KEY_NAME=SYNTHETIC_FIRST\nSECOND=SYNTHETIC_SECOND\nEXTRA=SYNTHETIC_EXTRA\nTHIRD=SYNTHETIC_THIRD\nLOCAL=SYNTHETIC_LOCAL\n";
fn config() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","EXTRA"]},"Beta":{"fields":["SECOND"]},"Gamma":{"fields":["THIRD"]}}})
}
fn args() -> Vec<String> {
    [
        "dev",
        ".env.dev",
        target().account,
        target().vault_id,
        "KEY_NAME",
        "SECOND",
        "EXTRA",
        "THIRD",
    ]
    .map(String::from)
    .to_vec()
}
struct Lab {
    home: PathBuf,
    mode: Cell<&'static str>,
    items: RefCell<Vec<Value>>,
    reads: Cell<usize>,
    prompts: Cell<usize>,
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}
impl Lab {
    fn new(mode: &'static str) -> Self {
        let home = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(devkey::random());
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        Self {
            home,
            mode: Cell::new(mode),
            items: RefCell::new(vec![]),
            reads: 0.into(),
            prompts: 0.into(),
        }
    }
    fn run(&self, args: &[String], source: &str, recover: bool) -> Result<Value> {
        self.prompts.set(0);
        let mode = self.mode.get();
        let cfg = config();
        let plan = Plan::new(&cfg, args)?;
        let n = plan.groups.len();
        let result = plan.execute(
            self,
            &self.home,
            recover,
            || {
                let bytes = if mode == "drift" && self.prompts.get() == 2 {
                    b"changed".to_vec()
                } else {
                    source.as_bytes().to_vec()
                };
                Ok(Input {
                    bytes: Zeroizing::new(bytes),
                    mode: if mode == "unsafe" { 0o644 } else { 0o600 },
                })
            },
            || mode != "config" || self.prompts.get() < 2,
            |message| {
                assert!(!message.contains("SYNTHETIC"));
                self.prompts.set(self.prompts.get() + 1);
                let phrase = if recover {
                    assert_eq!(self.prompts.get(), 1);
                    "VERIFY CREATE 2 cccccc".into()
                } else if self.prompts.get() == 1 {
                    format!("READ FILE {n} cccccc")
                } else {
                    assert!(message.contains("NOT atomic"));
                    if n == 3 {
                        assert!(message.contains("Item 1, line 3: EXTRA"));
                    }
                    format!("CREATE ITEMS {n} cccccc")
                };
                assert!(message.contains(&phrase));
                let cancel = matches!((mode, self.prompts.get()), ("cancel", 1) | ("abort", 2));
                Ok(Zeroizing::new(if cancel {
                    vec![]
                } else {
                    phrase.into_bytes()
                }))
            },
        );
        let output = match &result {
            Ok(v) => v.to_string(),
            Err(e) => e.to_string(),
        };
        for text in [
            "SYNTHETIC",
            "KEY_NAME",
            "EXTRA",
            "Beta",
            "devkey-",
            ".env.dev",
            target().account,
        ] {
            assert!(!output.contains(text));
        }
        result
    }
}
impl Client for Lab {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        match args {
            ["item", "list", ..] => {
                let mut rows=self.items.borrow().iter().map(|v|json!({"title":v["title"],"id":v["id"],"category":v["category"],"version":v["version"],"vault":v["vault"],"tags":v["tags"]})).collect::<Vec<_>>();
                if args.contains(&"--include-archive")
                    && (self.mode.get() == "archived"
                        || self.mode.get() == "race" && self.prompts.get() == 2
                        || self.mode.get() == "late" && rows.len() == 1)
                {
                    rows.push(json!({"title":"gAmMa","id":"z".repeat(26),"vault":{"id":target().vault_id}}));
                }
                Ok(json!(rows))
            }
            ["whoami"] if self.mode.get() == "user" => Ok(
                json!({"account_uuid":target().account,"user_uuid":"q".repeat(26),"url":"example.invalid"}),
            ),
            _ => Fake::default().metadata(args),
        }
    }
    fn create(&self, vault: &str, bytes: &[u8]) -> Result<()> {
        assert_eq!(vault, target().vault_id);
        let mut item: Value = serde_json::from_slice(bytes)?;
        let r = Record::read(&self.home.join(MARKER))?;
        assert_eq!(item["tags"][0], r.previous);
        assert!(!item.to_string().contains("SYNTHETIC_LOCAL"));
        let i = self.items.borrow().len();
        assert_eq!(item["title"], ["Test Provider", "Beta", "Gamma"][i]);
        assert_eq!(item["sections"][0]["label"], "demo-dev");
        assert_eq!(
            item["fields"][0]["value"],
            ["SYNTHETIC_FIRST", "SYNTHETIC_SECOND", "SYNTHETIC_THIRD"][i]
        );
        if i == 0 {
            assert_eq!(item["fields"][1]["value"], "SYNTHETIC_EXTRA");
        }
        item["id"] = json!(["d", "e", "f"][i].repeat(26));
        item["vault"] = json!({"id":vault,"name":"Demo Vault"});
        item["version"] = json!(1);
        if self.mode.get() == "corrupt" {
            item["fields"][1]["value"] = json!("unexpected");
        }
        self.items.borrow_mut().push(item);
        if self.mode.get() == "lost" && i == 1 {
            bail!("SYNTHETIC_FAILURE");
        }
        Ok(())
    }
}
impl Editor for Lab {
    fn read_item(&self, vault: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        assert_eq!(vault, target().vault_id);
        self.reads.set(self.reads.get() + 1);
        let items = self.items.borrow();
        Ok(Zeroizing::new(serde_json::to_vec(
            items.iter().find(|v| v["id"] == id).unwrap(),
        )?))
    }
    fn edit(&self, _: &str, _: &str, _: &[u8]) -> Result<()> {
        panic!("unexpected edit")
    }
}

#[test]
fn op_create_many_groups_fields_and_recovers_lost_reply_without_replay() {
    let _lease = SERIAL.lock().unwrap();
    let lab = Lab::new("lost");
    let mut cmd = args();
    let report = lab.run(&cmd, SOURCE, false).unwrap();
    assert_eq!(
        report,
        json!({"backend":"1password","verifyOnly":false,"complete":false,"verifiedCreations":1,"items":[
        {"position":1,"fieldCount":2,"state":"verified"},{"position":2,"fieldCount":1,"state":"unconfirmed"},{"position":3,"fieldCount":1,"state":"not-submitted"}]})
    );
    let path = lab.home.join(MARKER);
    let raw = fs::read_to_string(&path).unwrap();
    for s in ["SYNTHETIC", "SECOND", "Beta", "KEY_NAME", ".env.dev"] {
        assert!(!raw.contains(s));
    }
    assert!(guard_single(&lab.home).is_err());
    assert!(lab.run(&cmd, SOURCE, false).is_err());
    cmd.swap(4, 6);
    assert!(lab.run(&cmd, SOURCE, true).is_err());
    cmd.swap(4, 6);
    for mode in ["user", "cancel"] {
        lab.mode.set(mode);
        assert!(lab.run(&cmd, SOURCE, true).is_err());
    }
    assert_eq!(lab.reads.get(), 2);
    lab.mode.set("");
    assert!(
        lab.run(&cmd, &SOURCE.replace("SYNTHETIC_SECOND", "changed"), true)
            .is_err()
    );
    for (ptr, change) in [
        ("/version", json!(2)),
        ("/tags/0", json!("other")),
        ("/fields/0/id", json!("x".repeat(13))),
        ("/fields/0/value", json!("different")),
    ] {
        let original = lab.items.borrow()[1].clone();
        *lab.items.borrow_mut()[1].pointer_mut(ptr).unwrap() = change;
        assert!(lab.run(&cmd, SOURCE, true).is_err());
        lab.items.borrow_mut()[1] = original;
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    assert_eq!(
        lab.run(&cmd, SOURCE, true).unwrap(),
        json!({"backend":"1password","verifyOnly":true,"recoveredPosition":2,"fieldCount":1,"submitted":false})
    );
    assert!(missing(&lab.home));
    assert!(lab.run(&cmd, SOURCE, false).is_err());
    assert!(lab.run(&cmd, SOURCE, true).is_err());
    assert_eq!(lab.items.borrow().len(), 2);
    cmd.drain(4..7);
    assert_eq!(
        lab.run(&cmd, SOURCE, false).unwrap()["verifiedCreations"],
        1
    );
    assert_eq!(lab.items.borrow().len(), 3);
}

#[test]
fn op_create_many_refuses_collisions_and_stops_on_partial_completion() {
    let _lease = SERIAL.lock().unwrap();
    for mode in [
        "unsafe",
        "archived",
        "race",
        "cancel",
        "abort",
        "drift",
        "config",
        "literal",
        "duplicate",
    ] {
        let lab = Lab::new(mode);
        let source = match mode {
            "literal" => SOURCE.replace("SYNTHETIC_THIRD", "op://bad"),
            "duplicate" => format!("{SOURCE}local=again\n"),
            _ => SOURCE.into(),
        };
        assert!(lab.run(&args(), &source, false).is_err(), "{mode}");
        assert!(lab.items.borrow().is_empty() && missing(&lab.home));
        if mode == "archived" {
            assert_eq!(lab.prompts.get(), 0);
        }
    }
    for mode in ["late", "corrupt", "ok"] {
        let lab = Lab::new(mode);
        let report = lab.run(&args(), SOURCE, false).unwrap();
        let states = match mode {
            "late" => ["verified", "not-submitted", "not-submitted"],
            "corrupt" => ["unconfirmed", "not-submitted", "not-submitted"],
            _ => ["verified"; 3],
        };
        for (i, state) in states.iter().enumerate() {
            assert_eq!(report["items"][i]["state"], *state);
        }
        assert_eq!(report["complete"], mode == "ok");
        assert_eq!(missing(&lab.home), mode != "corrupt");
        assert_eq!(lab.items.borrow().len(), if mode == "ok" { 3 } else { 1 });
    }
}
#[test]
fn op_create_many_limits_scope_and_group_size() {
    let mut cfg = config();
    for (i, bad) in [
        (1, ".env"),
        (1, ".env.prod"),
        (2, "bad"),
        (3, "bad"),
        (6, "KEY_NAME"),
        (7, "UNKNOWN"),
    ] {
        let mut cmd = args();
        cmd[i] = bad.into();
        assert!(Plan::new(&cfg, &cmd).is_err());
    }
    let mut cmd = args()[..4].to_vec();
    assert!(Plan::new(&cfg, &cmd).is_err());
    for i in 0..9 {
        let field = format!("FIELD_{i}");
        cfg["providers"][format!("Provider {i}")] = json!({"fields":[field]});
        cmd.push(field);
        assert_eq!(Plan::new(&cfg, &cmd).is_ok(), i < 8);
    }
    cfg["providers"] = json!({"All":{"fields":cmd[4..].to_vec()}});
    assert!(Plan::new(&cfg, &cmd).is_err());
    cmd.pop();
    Plan::new(&cfg, &cmd).unwrap();
}
