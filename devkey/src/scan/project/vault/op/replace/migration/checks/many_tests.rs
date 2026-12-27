use super::super::super::tests::item;
use super::*;
use std::cell::Cell;

const SECOND: &str = "eeeeeeeeeeeeeeeeeeeeeeeeee";
const REVIEW: &str = "REVIEW 2 ITEMS dddddd 7 eeeeee 9";
const APPLY: &str = "REFERENCE 2 ITEMS 2 FIELDS dddddd 7 eeeeee 9";
const RESTORE: &str = "RESTORE 2 ITEMS 2 FIELDS dddddd 7 eeeeee 9";

#[derive(Default)]
struct Pair {
    first: Fake,
    reads: Cell<usize>,
    fault: &'static str,
}

impl Client for Pair {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        let mut result = self.first.metadata(args)?;
        match args {
            ["item", "list", ..] => {
                let mut second = result[0].clone();
                second["id"] = json!(SECOND);
                second["title"] = json!("Other Provider");
                second["version"] = json!(9);
                if self.fault == "first-changed" && self.reads.get() == 2 {
                    result[0]["version"] = json!(8);
                }
                let items = result.as_array_mut().unwrap();
                if self.fault == "archived" && args.len() == 5 {
                    let mut duplicate = second.clone();
                    duplicate["id"] = json!("ffffffffffffffffffffffffff");
                    items.push(duplicate);
                }
                items.push(second);
            }
            ["whoami"] if self.fault == "user" && self.first.reads.get() > 0 => {
                result["user_uuid"] = json!(SECOND);
            }
            _ => {}
        }
        Ok(result)
    }
    fn create(&self, _: &str, _: &[u8]) -> Result<()> {
        panic!("reference migration cannot create vault items")
    }
}

impl Editor for Pair {
    fn read_item(&self, vault: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        if id == ID {
            return self.first.read_item(vault, id);
        }
        assert_eq!((vault, id), (target().vault_id, SECOND));
        self.reads.set(self.reads.get() + 1);
        let mut data = item(9, "unchanged");
        data["id"] = json!(SECOND);
        data["title"] = json!("Other Provider");
        data["fields"][1]["label"] = json!("REST");
        match self.fault {
            "wrong" => data["fields"][1]["value"] = json!("WRONG"),
            "tag" if self.reads.get() == 2 => data["tags"] = json!(["different"]),
            "section" => data["sections"][0]["label"] = json!("other"),
            _ => {}
        }
        Ok(Zeroizing::new(serde_json::to_vec(&data)?))
    }
    fn edit(&self, _: &str, _: &str, _: &[u8]) -> Result<()> {
        panic!("reference migration cannot edit vault items")
    }
}

fn setup() -> Lab {
    let mut lab = Lab::new();
    lab.config["providers"]["Other Provider"] = json!({"fields":["REST"]});
    lab
}

fn perform(lab: &Lab, cli: &Pair, undo: bool, args: &[&str], answers: &[&str]) -> Result<Value> {
    let args = args.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let groups = reference::many(&args, true)?;
    let op = Operation {
        undo,
        env: "dev",
        account: target().account,
        vault: target().vault_id,
        groups: &groups,
        config: &lab.config,
        paths: Locations::open(&lab.project, &lab.recovery, SOURCE)?,
    };
    let mut replies = answers.iter();
    op.execute(
        cli,
        || true,
        |message| {
            assert!(!message.contains("SYNTHETIC") && !message.contains("unchanged"));
            if message.contains("Type REVIEW") {
                assert!(message.contains(&format!("Test Provider ({ID}), version 7")));
                assert!(message.contains(&format!("Other Provider ({SECOND}), version 9")));
                assert!(message.contains("KEY_NAME line 2") && message.contains("REST line "));
            }
            Ok(Zeroizing::new(
                replies
                    .next()
                    .expect("unexpected prompt")
                    .as_bytes()
                    .to_vec(),
            ))
        },
    )
}

const ARGS: [&str; 6] = ["--item", ID, "KEY_NAME", "--item", SECOND, "REST"];

#[test]
fn op_reference_many_reversible_single_exchange_and_bound_order() {
    let lab = setup();
    let cli = Pair::default();
    let file = lab.project.join(SOURCE);
    let inode = fs::metadata(&file).unwrap().ino();
    let result = perform(&lab, &cli, false, &ARGS, &[REVIEW, APPLY]).unwrap();
    assert_eq!(
        result,
        json!({"items":2,"selected":2,"lines":[2,3],"otherLiterals":0,
        "localFileChanged":true,"restored":false,"versions":[7,9],"vaultChanged":false,"valueMatched":true})
    );
    let rewritten = b"# comment\r\nexport KEY_NAME = \"op://Demo Vault/Test Provider/demo-dev/KEY_NAME\"  # keep\r\nREST=\"op://Demo Vault/Other Provider/demo-dev/REST\"";
    assert_eq!(fs::read(&file).unwrap(), rewritten);
    assert_eq!(fs::metadata(lab.recovery.join(COPY)).unwrap().ino(), inode);
    let mut backwards = ARGS;
    backwards.rotate_left(3);
    assert!(perform(&lab, &cli, true, &backwards, &[]).is_err());
    assert!(perform(&lab, &cli, true, &ARGS, &[REVIEW, APPLY]).is_err());
    assert_eq!(fs::read(&file).unwrap(), rewritten);
    assert_eq!(fs::read(lab.recovery.join(COPY)).unwrap(), ORIGINAL);
    assert_eq!(
        perform(&lab, &cli, true, &ARGS, &[REVIEW, RESTORE]).unwrap()["restored"],
        true
    );
    assert_eq!(fs::read(&file).unwrap(), ORIGINAL);
    assert_eq!(fs::metadata(&file).unwrap().ino(), inode);
    assert_eq!((cli.first.reads.get(), cli.reads.get()), (5, 5));
}

#[test]
fn op_reference_many_no_partial_result_on_drift_or_invalid_scope() {
    let lab = setup();
    for (fault, answers) in [
        ("archived", &[][..]),
        ("user", &[REVIEW]),
        ("section", &[REVIEW]),
        ("wrong", &[REVIEW]),
        ("tag", &[REVIEW, APPLY]),
        ("first-changed", &[REVIEW, APPLY]),
        ("", &[ANSWERS[0]]),
        ("", &[REVIEW, RESTORE]),
    ] {
        let cli = Pair {
            fault,
            ..Default::default()
        };
        assert!(
            perform(&lab, &cli, false, &ARGS, answers).is_err(),
            "{fault}"
        );
        lab.untouched();
    }
    for id in [
        ID,
        "DDDDDDDDDDDDDDDDDDDDDDDDDD",
        "invalid",
        "ffffffffffffffffffffffffff",
    ] {
        let mut args = ARGS;
        args[4] = id;
        assert!(perform(&lab, &Pair::default(), false, &args, &[]).is_err());
        lab.untouched();
    }
}

#[test]
fn op_reference_many_mixed_field_counts_follow_group_order() {
    let mut lab = batch();
    lab.config["providers"]["Other Provider"] = json!({"fields":["REST"]});
    let file = lab.project.join(SOURCE);
    fs::write(
        &file,
        [BATCH.strip_suffix(b"local").unwrap(), b"unchanged"].concat(),
    )
    .unwrap();
    let cli = Pair {
        first: Fake {
            mode: "reference-all",
            ..Default::default()
        },
        ..Default::default()
    };
    let args = [
        "--item", ID, "KEY_NAME", "THIRD", "PEER", "--item", SECOND, "REST",
    ];
    let result = perform(
        &lab,
        &cli,
        false,
        &args,
        &[REVIEW, "REFERENCE 2 ITEMS 4 FIELDS dddddd 7 eeeeee 9"],
    )
    .unwrap();
    assert_eq!(result["lines"], json!([2, 3, 1, 4]));
    let output = fs::read_to_string(&file).unwrap();
    assert!(output.ends_with("REST=\"op://Demo Vault/Other Provider/demo-dev/REST\""));
    assert!(!output.contains("SYNTHETIC"));
}
