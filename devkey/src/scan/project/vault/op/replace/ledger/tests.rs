use super::super::tests::{Fake, ID, OLD, target};
use super::*;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;

struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        let path = std::env::temp_dir().join(devkey::random());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path.join("synced.json"))
    }
    fn store(&self, data: &Value) -> &str {
        fs::write(&self.0, serde_json::to_vec(data).unwrap()).unwrap();
        fs::set_permissions(&self.0, fs::Permissions::from_mode(0o600)).unwrap();
        self.0.to_str().unwrap()
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}

struct Matrix<'a>(&'a Value);
impl Client for Matrix<'_> {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        let mut data = Fake::default().metadata(args)?;
        if args[0] == "vault" {
            data[0]["name"] = json!("Synthetic");
        }
        if args[0] == "item" {
            data[0]["title"] = json!("Example");
        }
        Ok(data)
    }
    fn create(&self, _: &str, _: &[u8]) -> Result<()> {
        panic!("unexpected create")
    }
}
impl Editor for Matrix<'_> {
    fn read_item(&self, vault: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        assert_eq!((vault, id), (target().vault_id, ID));
        let section = json!({"label":format!("fixture-{}", self.0["env"].as_str().unwrap()),"id":"iiiiiiiiiiiii"});
        let fields: Vec<_> = ["ALPHA","BETA"].into_iter().zip(["aaaaaaaaaaaaa","bbbbbbbbbbbbb"]).map(|(label,id)|{
            json!({"label":label,"type":"CONCEALED","id":id,"section":section,"value":self.0["local"][label]})
        }).collect();
        let item = json!({"id":ID,"version":7,"category":"API_CREDENTIAL","title":"Example",
         "vault":{"id":vault,"name":"Synthetic"},"fields":fields,"sections":[section]});
        Ok(Zeroizing::new(serde_json::to_vec(&item)?))
    }
    fn edit(&self, _: &str, _: &str, _: &[u8]) -> Result<()> {
        panic!("unexpected edit")
    }
}

#[test]
fn op_ledger_compares_sixty_shipkey_positions_without_exporting_values() {
    // A concurrent fork can inherit another test's project lock until exec.
    // Serialize fixture launch with the operations that lock the working directory.
    let lease = super::super::super::tests::SERIAL.lock().unwrap();
    let output = std::process::Command::new("python3")
        .args([
            "-I",
            "-c",
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../checks/ledger-status.py"
            )),
            "--op-fixtures",
        ])
        .output()
        .unwrap();
    drop(lease);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rows: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(rows.len(), 15);
    let t = target();
    for row in rows {
        let lab = Lab::new();
        let path = lab.store(&row["ledger"]);
        let args = [
            row["env"].as_str().unwrap(),
            "ALPHA",
            t.account,
            t.vault_id,
            ID,
        ];
        let (report, ok) = inspect(
            &Matrix(&row),
            &row["config"],
            path,
            args,
            &[],
            || true,
            |_| Ok(Zeroizing::new(b"COMPARE ALPHA dddddd 7".to_vec())),
        )
        .unwrap();
        assert_eq!(report["singleItem"], true);
        assert_eq!(report["excludedPositionCount"], 0);
        assert_eq!(report["vaultAccessed"], true);
        for k in [
            "remoteChecked",
            "valuesVerified",
            "changed",
            "localFileCompared",
        ] {
            assert_eq!(report[k], false);
        }
        let outcomes: Vec<_> = report["destinations"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|d| d["entries"].as_array().unwrap())
            .map(|r| match r["vaultComparison"].as_str() {
                Some("same-short-fingerprint") => "in_sync",
                Some("different-short-fingerprint") => "stale",
                None => "unknown",
                _ => panic!("unexpected comparison"),
            })
            .collect();
        assert_eq!(outcomes.len(), 4);
        assert_eq!(row["states"], json!(outcomes));
        assert_eq!(ok, outcomes.iter().all(|s| *s == "in_sync"));
        for sensitive in [
            "CANARY",
            "Alias",
            "ALPHA",
            "BETA",
            "owner/demo",
            "demo-worker",
            "Synthetic",
            t.account,
            ID,
            row["ledger"]["salt"].as_str().unwrap(),
        ] {
            assert!(!report.to_string().contains(sensitive));
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(),
            row["ledger"]
        );
    }
}

#[test]
fn op_ledger_requires_approval_stable_account_item_and_records() {
    let t = target();
    let cfg = json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME","PEER"]},"Other":{"fields":["UNRELATED"]}},
        "targets":{"github":{"owner/demo":["UNRELATED","KEY_NAME","PEER"]}}});
    let args = ["dev", "KEY_NAME", t.account, t.vault_id, ID];
    for mode in [
        "ok",
        "archive",
        "duplicate",
        "user",
        "version",
        "stale",
        "passkey",
        "duplicate-key",
        "malformed",
        "cancel",
        "config",
        "change",
        "empty",
        "section",
        "wrong-flag",
    ] {
        let cli = Fake {
            mode,
            ..Default::default()
        };
        let lab = Lab::new();
        let key = if mode == "empty" {
            "UNRELATED"
        } else {
            "KEY_NAME"
        };
        let path = lab.store(&json!({"salt":"b".repeat(32),"entries":{format!("demo\0github\0owner/demo\0{key}"):{"at":"2025-01-01T00:00:00.000Z","env":"dev","fp":"12345678"}}}));
        let extra = match mode {
            "section" => vec!["--include".into(), "staging".into()],
            "wrong-flag" => vec!["--preserve".into(), "staging".into()],
            _ => vec![],
        };
        let result = inspect(
            &cli,
            &cfg,
            path,
            args,
            &extra,
            || mode != "config" || cli.reads.get() == 0,
            |prompt| {
                assert!(!prompt.contains(OLD));
                if mode == "change" {
                    fs::write(path, b"{}")?;
                }
                Ok(Zeroizing::new(if mode == "cancel" {
                    vec![]
                } else {
                    b"COMPARE KEY_NAME dddddd 7".to_vec()
                }))
            },
        );
        assert_eq!(cli.edits.get(), 0);
        if mode == "ok" {
            let (report, ok) = result.unwrap();
            assert!(!ok);
            assert_eq!(report["excludedPositionCount"], 1);
            assert_eq!(report["destinations"][0]["entries"][0]["position"], 2);
            assert_eq!(report["uncomparedCount"], 1);
            assert_eq!(report["differentCount"], 1);
            assert_eq!(cli.reads.get(), 2);
        } else {
            assert_eq!(result.unwrap_err().to_string(), FAILED, "{mode}");
            if matches!(
                mode,
                "archive" | "duplicate" | "cancel" | "empty" | "wrong-flag"
            ) {
                assert_eq!(cli.reads.get(), 0);
            }
        }
    }
}
