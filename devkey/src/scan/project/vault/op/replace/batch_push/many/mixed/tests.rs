use super::super::super::super::super::tests::SERIAL;
use super::super::super::super::tests::{Fake, ID, OLD, item, target};
use super::*;
use std::{
    cell::{Cell, RefCell},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
};

const SOURCE: &str = "KEY_NAME=SYNTHETIC_FIRST\nEXTRA=SYNTHETIC_ADD\nSECOND=SYNTHETIC_SECOND\nTHIRD=SYNTHETIC_THIRD\nREMOTE=SYNTHETIC_OTHER\nNOT_SENT=LOCAL_ONLY\n";
fn config() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","EXTRA"]},"Beta":{"fields":["SECOND","REMOTE"]},"Gamma":{"fields":["THIRD"]}}})
}
fn args() -> Vec<String> {
    [
        "dev",
        ".env.dev",
        target().account,
        target().vault_id,
        "--create",
        "SECOND",
        "REMOTE",
        "--item",
        ID,
        "update:KEY_NAME",
        "add:EXTRA",
        "--create",
        "THIRD",
    ]
    .map(String::from)
    .to_vec()
}

struct Lab {
    home: PathBuf,
    items: RefCell<Vec<Value>>,
    writes: RefCell<Vec<String>>,
    reads: Cell<usize>,
    mode: Cell<&'static str>,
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
            items: RefCell::new(vec![item(7, OLD)]),
            writes: RefCell::new(Vec::new()),
            reads: 0.into(),
            mode: mode.into(),
            prompts: 0.into(),
        }
    }
    fn run(&self, cmd: &[String], source: &str, recover: bool) -> Result<Value> {
        self.prompts.set(0);
        let mode = self.mode.get();
        let cfg = config();
        let plan = Mixed::new(&cfg, cmd)?;
        let result = plan.execute(
            self,
            &self.home,
            recover,
            || {
                let bytes = if mode == "changed" && self.prompts.get() == 2 {
                    vec![]
                } else {
                    source.as_bytes().to_vec()
                };
                Ok(Input {
                    mode: if mode == "unsafe" { 0o644 } else { 0o600 },
                    bytes: Zeroizing::new(bytes),
                })
            },
            || mode != "config" || self.prompts.get() != 2,
            |msg| {
                assert!(!msg.contains("SYNTHETIC") && !msg.contains("LOCAL_ONLY"));
                let n = self.prompts.get() + 1;
                self.prompts.set(n);
                let phrase = if recover {
                    assert_eq!(n, 1);
                    let i = self.writes.borrow().len();
                    format!("VERIFY MIXED {i} cccccc")
                } else if n == 1 {
                    assert!(
                        msg.contains("CREATE Beta")
                            && msg.contains("EDIT Test Provider")
                            && msg.contains("CREATE Gamma")
                    );
                    "READ MIXED 3 cccccc".into()
                } else {
                    assert_eq!(n, 2);
                    assert!(
                        msg.contains("NOT atomic")
                            && msg.contains("Line 3: SECOND")
                            && msg.contains("Line 4: THIRD")
                    );
                    if mode == "preflight" {
                        self.items.borrow_mut()[0]["tags"] = json!(["changed"]);
                    }
                    if mode == "skip" {
                        "PUSH MIXED 2 0 cccccc".into()
                    } else {
                        "PUSH MIXED 2 1 cccccc".into()
                    }
                };
                assert!(msg.contains(&phrase));
                Ok(Zeroizing::new(
                    if matches!((n, mode), (1, "cancel-read") | (2, "cancel-write")) {
                        vec![]
                    } else {
                        phrase.into_bytes()
                    },
                ))
            },
        );
        let text = match &result {
            Ok(v) => v.to_string(),
            Err(e) => e.to_string(),
        };
        for private in [
            "SYNTHETIC",
            "Beta",
            ID,
            "KEY_NAME",
            "SECRET",
            "LOCAL_ONLY",
            ".env.dev",
        ] {
            assert!(!text.contains(private));
        }
        result
    }
}

impl Client for Lab {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        match args {
            ["item", "list", ..] => {
                let mut rows=self.items.borrow().iter().map(|r|json!({"title":r["title"],"id":r["id"],"category":r["category"],"version":r["version"],"vault":r["vault"],"tags":r["tags"]})).collect::<Vec<_>>();
                if args.contains(&"--include-archive")
                    && (self.mode.get() == "archive"
                        || self.mode.get() == "race" && self.prompts.get() == 2)
                {
                    rows.push(json!({"title":"GaMma","id":"x".repeat(26),"vault":{"id":target().vault_id}}));
                }
                Ok(json!(rows))
            }
            _ => Fake::default().metadata(args),
        }
    }
    fn create(&self, vault: &str, bytes: &[u8]) -> Result<()> {
        assert_eq!(vault, target().vault_id);
        let mut raw: Value = serde_json::from_slice(bytes)?;
        let r = Record::read(&self.home.join(MARKER))?;
        assert_eq!(raw["tags"][0], r.previous);
        assert!(!raw.to_string().contains("LOCAL_ONLY"));
        let title = raw["title"].as_str().unwrap().to_owned();
        assert!(!self.writes.borrow().contains(&title));
        let letter = match title.as_str() {
            "Beta" => {
                assert_eq!(raw["fields"][0]["value"], "SYNTHETIC_SECOND");
                assert_eq!(raw["fields"][1]["value"], "SYNTHETIC_OTHER");
                "e"
            }
            "Gamma" => {
                assert_eq!(raw["fields"][0]["value"], "SYNTHETIC_THIRD");
                "f"
            }
            _ => panic!(),
        };
        raw["id"] = json!(letter.repeat(26));
        raw["vault"] = json!({"id":vault,"name":"Demo Vault"});
        raw["version"] = json!(1);
        self.writes.borrow_mut().push(title);
        self.items.borrow_mut().push(raw);
        match self.mode.get() {
            "create-lost" => bail!("SYNTHETIC_PRIVATE_ERROR"),
            "drift" => self.items.borrow_mut()[0]["version"] = json!(11),
            _ => (),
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
            items.iter().find(|r| r["id"] == id).unwrap(),
        )?))
    }
    fn edit(&self, vault: &str, id: &str, bytes: &[u8]) -> Result<()> {
        assert_eq!(vault, target().vault_id);
        assert_eq!(id, ID);
        assert_eq!(Record::read(&self.home.join(MARKER))?.previous, "7");
        let mut raw: Value = serde_json::from_slice(bytes)?;
        assert_eq!(raw["id"], ID);
        assert_eq!(raw["favorite"], true);
        assert_eq!(raw["fields"][1]["value"], "SYNTHETIC_FIRST");
        assert_eq!(raw["fields"][2]["value"], "SYNTHETIC_ADD");
        assert!(!raw.to_string().contains("LOCAL_ONLY"));
        self.writes.borrow_mut().push("Test Provider".into());
        raw["version"] = json!(8);
        self.items.borrow_mut()[0] = raw;
        if self.mode.get() == "edit-lost" {
            bail!("SYNTHETIC_PRIVATE_ERROR")
        }
        Ok(())
    }
}

#[test]
fn mixed_preserves_order_skips_matching_edits_and_never_reuses_a_title() {
    let _lease = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for first in [true, false] {
        let lab = Lab::new("");
        let mut cmd = args();
        if first {
            cmd[4..11].rotate_left(3);
        }
        let report = lab.run(&cmd, SOURCE, false).unwrap();
        assert_eq!(report["complete"], true);
        assert_eq!(
            report["items"][2],
            json!({"position":3,"operation":"create","fieldCount":1,"state":"verified"})
        );
        assert_eq!(
            *lab.writes.borrow(),
            if first {
                ["Test Provider", "Beta", "Gamma"]
            } else {
                ["Beta", "Test Provider", "Gamma"]
            }
        );
        assert!(missing(&lab.home));
        assert!(lab.run(&cmd, SOURCE, false).is_err());
        assert!(lab.run(&cmd, SOURCE, true).is_err());
        assert_eq!(lab.writes.borrow().len(), 3);
        lab.items.borrow_mut().truncate(1);
        lab.writes.borrow_mut().clear();
        lab.mode.set("skip");
        let report = lab.run(&cmd, SOURCE, false).unwrap();
        assert_eq!(report["items"][usize::from(!first)]["state"], "matches");
        assert_eq!(*lab.writes.borrow(), ["Beta", "Gamma"]);
    }
}

#[test]
fn mixed_recovers_only_the_pending_creation_or_edit_without_replay() {
    let _lease = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (mode, pos, secret) in [
        ("create-lost", 1, "SYNTHETIC_SECOND"),
        ("edit-lost", 2, "SYNTHETIC_FIRST"),
    ] {
        let lab = Lab::new(mode);
        let cmd = args();
        let report = lab.run(&cmd, SOURCE, false).unwrap();
        assert_eq!(report["complete"], false);
        assert_eq!(report["items"][pos - 1]["state"], "unconfirmed");
        assert_eq!(report["items"][pos]["state"], "not-submitted");
        let marker = lab.home.join(MARKER);
        let raw = fs::read_to_string(&marker).unwrap();
        for text in ["SYNTHETIC", "SECOND", "Beta", ID, ".env.dev"] {
            assert!(!raw.contains(text));
        }
        lab.mode.set("");
        assert!(lab.run(&cmd, SOURCE, false).is_err());
        let mut reordered = cmd.clone();
        reordered[4..11].rotate_left(3);
        assert!(lab.run(&reordered, SOURCE, true).is_err());
        assert_eq!(lab.prompts.get(), 0);
        assert!(
            lab.run(&cmd, &SOURCE.replace(secret, "SYNTHETIC_DRIFT"), true)
                .is_err()
        );
        let index = usize::from(pos == 1);
        let saved = lab.items.borrow()[index].clone();
        lab.items.borrow_mut()[index]["fields"][0]["id"] = json!("zzzzzzzzzzzzz");
        assert!(lab.run(&cmd, SOURCE, true).is_err());
        lab.items.borrow_mut()[index] = saved;
        assert_eq!(fs::read_to_string(&marker).unwrap(), raw);
        let reads = lab.reads.get();
        let verified = lab.run(&cmd, SOURCE, true).unwrap();
        assert_eq!(
            verified,
            json!({"backend":"1password","verifyOnly":true,"recoveredPosition":pos,"submitted":false})
        );
        assert_eq!(lab.reads.get() - reads, 2);
        assert_eq!(lab.writes.borrow().len(), pos);
        assert!(missing(&lab.home));
    }
}

#[test]
fn mixed_blocks_drift_cancellation_and_ineligible_selections() {
    let _lease = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for mode in [
        "archive",
        "race",
        "preflight",
        "cancel-read",
        "cancel-write",
        "unsafe",
        "config",
        "changed",
    ] {
        let lab = Lab::new(mode);
        assert!(lab.run(&args(), SOURCE, false).is_err(), "{mode}");
        assert!(lab.writes.borrow().is_empty());
        assert!(missing(&lab.home));
        if matches!(mode, "archive" | "cancel-read") {
            assert_eq!(lab.reads.get(), 0);
        }
    }
    let lab = Lab::new("drift");
    let report = lab.run(&args(), SOURCE, false).unwrap();
    assert_eq!(report["items"][1]["state"], "changed");
    assert_eq!(*lab.writes.borrow(), ["Beta"]);
    assert!(missing(&lab.home));
    for (i, invalid) in [
        (1, ".env"),
        (4, "--item"),
        (5, "THIRD"),
        (6, "SECOND"),
        (7, "--create"),
        (8, "new"),
        (9, "create:KEY_NAME"),
        (12, "SECOND"),
    ] {
        let mut cmd = args();
        cmd[i] = invalid.into();
        assert!(Mixed::new(&config(), &cmd).is_err(), "{invalid}");
    }
    let cmd = args();
    assert!(Mixed::new(&config(), &cmd[..7]).is_err());
    assert!(Mixed::new(&config(), &cmd[..12]).is_err());
}

#[test]
fn mixed_bounds_all_groups_and_fields_together() {
    let mut cfg = config();
    let mut cmd = args()[..4].to_vec();
    cmd.extend([
        "--item".into(),
        ID.into(),
        "update:KEY_NAME".into(),
        "add:EXTRA".into(),
    ]);
    assert!(Mixed::new(&cfg, &cmd).is_err());
    for i in 0..8 {
        let names = (0..9)
            .map(|j| format!("PROVIDER_{i}_KEY_{j}"))
            .collect::<Vec<_>>();
        cfg["providers"][format!("Provider {i}")] = json!({"fields":names});
        cmd.push("--create".into());
        cmd.extend_from_slice(&names[..2]);
        if i == 0 {
            let mut large = cmd.clone();
            large.extend_from_slice(&names[2..8]);
            assert!(Mixed::new(&cfg, &large).is_ok());
            large.push(names[8].clone());
            assert!(Mixed::new(&cfg, &large).is_err());
        }
        if i == 6 {
            assert!(Mixed::new(&cfg, &cmd).is_ok());
            cmd.push(names[2].clone());
            assert!(Mixed::new(&cfg, &cmd).is_err());
            cmd.pop();
        }
    }
    cmd.remove(10);
    cmd.remove(12);
    assert!(Mixed::new(&cfg, &cmd).is_err());
}
