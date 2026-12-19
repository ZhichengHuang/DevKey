use super::super::super::super::tests::SERIAL;
use super::super::super::tests::{Fake, ID, OLD, item, target};
use super::*;
use std::{
    cell::{Cell, RefCell},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
};

const IDS: [&str; 3] = [
    ID,
    "eeeeeeeeeeeeeeeeeeeeeeeeee",
    "ffffffffffffffffffffffffff",
];
const SOURCE: &str = "KEY_NAME=SYNTHETIC_FIRST\nEXTRA=SYNTHETIC_ADD\nSECOND=SYNTHETIC_SECOND\nTHIRD=SYNTHETIC_THIRD\nNOT_SENT=LOCAL_ONLY\n";
fn config() -> Value {
    json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","EXTRA"]},"Beta":{"fields":["SECOND"]},"Gamma":{"fields":["THIRD"]}}})
}
fn args() -> Vec<String> {
    [
        "dev",
        ".env.dev",
        target().account,
        target().vault_id,
        "--item",
        ID,
        "update:KEY_NAME",
        "add:EXTRA",
        "--item",
        IDS[1],
        "update:SECOND",
        "--item",
        IDS[2],
        "update:THIRD",
    ]
    .map(String::from)
    .to_vec()
}

struct Lab {
    home: PathBuf,
    data: RefCell<Vec<Value>>,
    calls: RefCell<Vec<String>>,
    reads: Cell<usize>,
    mode: Cell<&'static str>,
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
        let data = IDS
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let mut raw = item(7 + i as u64, OLD);
                raw["title"] = json!(["Test Provider", "Beta", "Gamma"][i]);
                raw["fields"][1]["label"] = json!(["KEY_NAME", "SECOND", "THIRD"][i]);
                raw["id"] = json!(id);
                raw
            })
            .collect();
        Self {
            home,
            data: RefCell::new(data),
            calls: RefCell::new(Vec::new()),
            reads: Cell::new(0),
            mode: Cell::new(""),
        }
    }
    fn run(&self, cmd: &[String], source: &str, verify: bool, expected: usize) -> Result<Value> {
        let mode = self.mode.get();
        let prompts = Cell::new(0);
        let result = Many::new(&config(), cmd)?.execute(
            self,
            &self.home,
            verify,
            || {
                let bytes = if mode == "changed" && prompts.get() == 2 {
                    b"changed".to_vec()
                } else {
                    source.as_bytes().to_vec()
                };
                Ok(Input {
                    mode: if mode == "unsafe" { 0o644 } else { 0o600 },
                    bytes: Zeroizing::new(bytes),
                })
            },
            || mode != "config" || prompts.get() < 2,
            |msg| {
                assert!(!msg.contains("SYNTHETIC") && !msg.contains("LOCAL_ONLY"));
                let n = prompts.get() + 1;
                prompts.set(n);
                let phrase = if n == 1 {
                    assert!(
                        msg.contains("Beta") && msg.contains("Gamma") && msg.contains("add:EXTRA")
                    );
                    "READ ITEMS 3 cccccc".to_owned()
                } else {
                    assert!(!verify && n == 2 && expected > 0);
                    assert!(msg.contains("NOT atomic") && msg.contains("Line 4: UPDATE THIRD"));
                    if mode == "preflight" {
                        self.data.borrow_mut()[2]["tags"] = json!(["changed"]);
                    }
                    format!("PUSH ITEMS {expected} cccccc")
                };
                assert!(msg.contains(&phrase));
                let cancel = (mode == "cancel-read" && n == 1) || (mode == "cancel-push" && n == 2);
                Ok(Zeroizing::new(if cancel {
                    vec![]
                } else {
                    phrase.into_bytes()
                }))
            },
        );
        let text = match &result {
            Ok(v) => v.to_string(),
            Err(e) => e.to_string(),
        };
        for name in [
            "SYNTHETIC",
            "LOCAL_ONLY",
            "KEY_NAME",
            ID,
            "Gamma",
            "demo-dev",
        ] {
            assert!(!text.contains(name));
        }
        result
    }
}
impl Client for Lab {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        match args {
            ["item", "list", ..] => {
                let mut rows=self.data.borrow().iter().map(|r|json!({"title":r["title"],"id":r["id"],"category":r["category"],"version":r["version"],"vault":r["vault"]})).collect::<Vec<_>>();
                if self.mode.get() == "archived" && args.contains(&"--include-archive") {
                    let mut extra = rows[2].clone();
                    extra["id"] = json!("xxxxxxxxxxxxxxxxxxxxxxxxxx");
                    extra["title"] = json!("gamma");
                    rows.push(extra);
                }
                Ok(json!(rows))
            }
            ["whoami"] if self.mode.get() == "user" => {
                Ok(json!({"account_uuid":target().account,"url":"example.invalid","user_uuid":ID}))
            }
            _ => Fake::default().metadata(args),
        }
    }
    fn create(&self, _: &str, _: &[u8]) -> Result<()> {
        panic!("unexpected creation")
    }
}
impl Editor for Lab {
    fn read_item(&self, v: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        self.reads.set(self.reads.get() + 1);
        assert_eq!(v, target().vault_id);
        let i = IDS.iter().position(|s| *s == id).unwrap();
        Ok(Zeroizing::new(serde_json::to_vec(&self.data.borrow()[i])?))
    }
    fn edit(&self, v: &str, id: &str, bytes: &[u8]) -> Result<()> {
        assert_eq!(v, target().vault_id);
        let i = IDS.iter().position(|s| *s == id).unwrap();
        let marker = Record::read(&self.home.join(MARKER))?;
        assert_eq!(marker.previous, (7 + i).to_string());
        assert!(!self.calls.borrow().iter().any(|s| s == id));
        assert!(!std::str::from_utf8(bytes).unwrap().contains("LOCAL_ONLY"));
        let mut raw: Value = serde_json::from_slice(bytes)?;
        assert_eq!(raw["id"], id);
        assert_eq!(
            raw["fields"][1]["value"],
            ["SYNTHETIC_FIRST", "SYNTHETIC_SECOND", "SYNTHETIC_THIRD"][i]
        );
        if i == 0 {
            assert_eq!(raw["fields"][2]["value"], "SYNTHETIC_ADD");
        }
        self.calls.borrow_mut().push(id.to_owned());
        raw["version"] = json!(8 + i);
        self.data.borrow_mut()[i] = raw;
        match (self.mode.get(), i) {
            ("lost", 1) => bail!("SYNTHETIC_FAILURE"),
            ("drift", 0) => self.data.borrow_mut()[1]["version"] = json!(11),
            _ => (),
        }
        Ok(())
    }
}

#[test]
fn op_push_many_recovers_only_bound_item_and_resumes_without_replay() {
    let _lease = SERIAL.lock().unwrap();
    let lab = Lab::new();
    let mut cmd = args();
    let before = lab.run(&cmd, SOURCE, true, 0).unwrap();
    assert_eq!(before["complete"], false);
    assert!(lab.calls.borrow().is_empty());
    lab.mode.set("lost");
    let report = lab.run(&cmd, SOURCE, false, 3).unwrap();
    assert_eq!(
        report,
        json!({"backend":"1password","verifyOnly":false,"complete":false,"recoveredPosition":null,"verifiedSubmissions":1,
        "items":[{"position":1,"fieldCount":2,"state":"verified"},{"position":2,"fieldCount":1,"state":"unconfirmed"},{"position":3,"fieldCount":1,"state":"not-submitted"}]})
    );
    assert_eq!(*lab.calls.borrow(), IDS[..2]);
    let marker = lab.home.join(MARKER);
    let raw = fs::read_to_string(&marker).unwrap();
    for s in [ID, IDS[1], "SYNTHETIC", "SECOND", "Beta", ".env.dev"] {
        assert!(!raw.contains(s));
    }
    assert!(guard_single(&lab.home).is_err());
    let reads = lab.reads.get();
    assert!(lab.run(&cmd, SOURCE, false, 0).is_err());
    cmd.swap(6, 7);
    assert!(lab.run(&cmd, SOURCE, true, 0).is_err());
    cmd.swap(6, 7);
    lab.mode.set("user");
    assert!(lab.run(&cmd, SOURCE, true, 0).is_err());
    lab.mode.set("");
    assert_eq!(reads, lab.reads.get());
    assert!(
        lab.run(&cmd, &SOURCE.replace("SYNTHETIC_SECOND", "other"), true, 0)
            .is_err()
    );
    lab.data.borrow_mut()[1]["fields"][1]["id"] = json!("xxxxxxxxxxxxx");
    assert!(lab.run(&cmd, SOURCE, true, 0).is_err());
    lab.data.borrow_mut()[1]["fields"][1]["id"] = json!("fffffffffffff");
    assert_eq!(fs::read_to_string(&marker).unwrap(), raw);
    let verified = lab.run(&cmd, SOURCE, true, 0).unwrap();
    assert_eq!(verified["complete"], false);
    assert_eq!(verified["recoveredPosition"], 2);
    assert_eq!(verified["items"][2]["state"], "different");
    assert_eq!(verified["verifiedSubmissions"], 0);
    assert_eq!(*lab.calls.borrow(), IDS[..2]);
    assert!(missing(&lab.home));
    let resumed = lab.run(&cmd, SOURCE, false, 1).unwrap();
    assert_eq!(resumed["complete"], true);
    assert_eq!(resumed["verifiedSubmissions"], 1);
    assert_eq!(resumed["items"][0]["state"], "matches");
    assert_eq!(*lab.calls.borrow(), IDS);
    for verify in [true, false] {
        let report = lab.run(&cmd, SOURCE, verify, 0).unwrap();
        assert_eq!(report["complete"], true);
        assert_eq!(report["verifiedSubmissions"], 0);
    }
}

#[test]
fn op_push_many_checks_every_group_before_writing_and_stops_on_drift() {
    let _lease = SERIAL.lock().unwrap();
    for mode in [
        "unsafe",
        "changed",
        "config",
        "cancel-read",
        "cancel-push",
        "preflight",
        "archived",
        "invalid-last",
        "mixed",
        "bad-value",
    ] {
        let lab = Lab::new();
        lab.mode.set(mode);
        if mode == "invalid-last" {
            lab.data.borrow_mut()[2]["unknown"] = json!("secret");
        }
        if mode == "mixed" {
            lab.data.borrow_mut()[0]["fields"][1]["value"] = json!("SYNTHETIC_FIRST");
        }
        let source = if mode == "bad-value" {
            SOURCE.replace("SYNTHETIC_THIRD", "op://bad")
        } else {
            SOURCE.to_owned()
        };
        assert!(lab.run(&args(), &source, false, 3).is_err(), "{mode}");
        assert!(lab.calls.borrow().is_empty() && missing(&lab.home));
        if matches!(mode, "bad-value" | "cancel-read" | "archived" | "unsafe") {
            assert_eq!(lab.reads.get(), 0);
        }
    }
    let lab = Lab::new();
    lab.mode.set("drift");
    let partial = lab.run(&args(), SOURCE, false, 3).unwrap();
    assert_eq!(partial["verifiedSubmissions"], 1);
    assert_eq!(partial["items"][1]["state"], "not-submitted");
    assert_eq!(*lab.calls.borrow(), IDS[..1]);
    assert!(missing(&lab.home));
}

#[test]
fn op_push_many_enforces_distinct_groups_and_total_limits() {
    let cfg = config();
    for (i, value) in [
        (1, ".env"),
        (4, "item"),
        (7, "update:SECOND"),
        (9, "DDDDDDDDDDDDDDDDDDDDDDDDDD"),
        (10, "add:EXTRA"),
        (11, "--preserve"),
        (13, "bad:THIRD"),
    ] {
        let mut cmd = args();
        cmd[i] = value.into();
        assert!(Many::new(&cfg, &cmd).is_err());
    }
    assert!(Many::new(&cfg, &args()[..8]).is_err());
    let mut cmd = args()[..4].to_vec();
    let mut cfg = config();
    for i in 0..9 {
        let a = format!("FIELD_{i}");
        let b = format!("ANOTHER_{i}");
        let c = format!("THIRD_{i}");
        cfg["providers"][format!("Provider {i}")] = json!({"fields":[a,b,c]});
        cmd.extend([
            "--item".into(),
            i.to_string().repeat(26),
            format!("add:{a}"),
            format!("update:{b}"),
        ]);
        if i == 7 {
            Many::new(&cfg, &cmd).unwrap();
            cmd.push(format!("add:{c}"));
            assert!(Many::new(&cfg, &cmd).is_err());
            cmd.pop();
        }
    }
    cmd.remove(7);
    cmd.remove(10);
    assert!(Many::new(&cfg, &cmd).is_err());
}
