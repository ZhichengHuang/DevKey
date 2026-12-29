//! Bounded subprocess transport for the signed desktop CLI.
//! No inherited project environment, no shell, no captured write responses.
use super::*;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(90);
pub(super) use super::super::transport::transport;

pub(super) struct Op<'a> {
    account: &'a str,
    pub(super) home: PathBuf,
    #[cfg(test)]
    stub: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
const BIN: &str = "/usr/local/bin/op";

#[cfg(target_os = "macos")]
fn verify(path: &Path) -> Result<()> {
    let requirement = r#"=anchor apple generic and identifier "com.1password.op" and certificate leaf[subject.OU] = "2BUA8C4S2C" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"#;
    let mut check = Command::new("/usr/bin/codesign");
    check
        .args([
            "--verify",
            "--strict",
            "--all-architectures",
            "-R",
            requirement,
        ])
        .arg(path)
        .current_dir("/")
        .env_clear();
    transport(check, None, false, Duration::from_secs(15))?;
    Ok(())
}

impl<'a> Op<'a> {
    #[cfg(target_os = "macos")]
    pub(super) fn local(account: &'a str) -> Result<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").context(CHECK)?);
        let meta = fs::symlink_metadata(&home)?;
        ensure!(
            home.is_absolute()
                && meta.is_dir()
                && meta.uid() == crate::uid()
                && meta.mode() & 0o022 == 0,
            CHECK
        );
        Ok(Self {
            account,
            home,
            #[cfg(test)]
            stub: None,
        })
    }

    fn binary(&self) -> Result<&Path> {
        #[cfg(test)]
        if let Some(path) = &self.stub {
            return Ok(path);
        }
        #[cfg(target_os = "macos")]
        {
            let path = Path::new(BIN);
            for parent in path.ancestors() {
                let meta = fs::symlink_metadata(parent)?;
                ensure!(
                    (meta.uid() == 0 || meta.uid() == crate::uid())
                        && meta.mode() & 0o022 == 0
                        && if parent == path {
                            meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o6000 == 0
                        } else {
                            meta.is_dir()
                        },
                    CHECK
                );
            }
            verify(path)?;
            Ok(path)
        }
        #[cfg(not(target_os = "macos"))]
        bail!(CHECK)
    }

    fn command(&self, args: &[&str]) -> Result<Command> {
        let mut command = Command::new(self.binary()?);
        command
            .current_dir("/")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.home)
            .env("OP_BIOMETRIC_UNLOCK_ENABLED", "true")
            .args(["--account", self.account, "--cache=false", "--format=json"])
            .args(args);
        Ok(command)
    }
}
impl Client for Op<'_> {
    fn metadata(&self, args: &[&str]) -> Result<Value> {
        let body = transport(self.command(args)?, None, true, TIMEOUT)?;
        draft::unique_json(&body)
    }
    fn create(&self, vault_id: &str, data: &[u8]) -> Result<()> {
        let cmd = self.command(&["item", "create", "--vault", vault_id, "-"])?;
        transport(cmd, Some(data), false, TIMEOUT)?;
        Ok(())
    }
}

impl replace::Editor for Op<'_> {
    fn read_item(&self, vault: &str, id: &str) -> Result<Zeroizing<Vec<u8>>> {
        let cmd = self.command(&["item", "get", id, "--vault", vault])?;
        transport(cmd, None, true, TIMEOUT)
    }
    fn edit(&self, vault: &str, id: &str, bytes: &[u8]) -> Result<()> {
        let cmd = self.command(&["item", "edit", id, "--vault", vault])?;
        transport(cmd, Some(bytes), false, TIMEOUT)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transport_only_accepts_metadata_and_drops_all_create_output() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "printf '{\"ok\":true}'; printf CANARY >&2"]);
        assert_eq!(
            transport(cmd, None, true, TIMEOUT).unwrap().as_slice(),
            br#"{"ok":true}"#
        );
        let mut cmd = Command::new("/bin/cat");
        cmd.env_clear();
        assert!(
            transport(cmd, Some(b"CANARY"), false, TIMEOUT)
                .unwrap()
                .is_empty()
        );
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "exec /bin/sleep 10"]);
        assert!(transport(cmd, None, true, Duration::from_millis(40)).is_err());
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "while :; do printf '%4096s' x; done"]);
        assert!(transport(cmd, None, true, Duration::from_secs(5)).is_err());
    }

    #[test]
    fn fixed_arguments_do_not_inherit_environment_or_pass_secret_values() {
        let path = PathBuf::from("/usr/bin/false");
        let op = Op {
            account: "fixture",
            home: PathBuf::from("/tmp"),
            stub: Some(path),
        };
        let command = op
            .command(&["item", "create", "--vault", "EXAMPLE", "-"])
            .unwrap();
        assert_eq!(command.get_current_dir(), Some(Path::new("/")));
        let names = command
            .get_envs()
            .map(|(k, _)| k.to_str().unwrap())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            names,
            BTreeSet::from(["HOME", "OP_BIOMETRIC_UNLOCK_ENABLED", "PATH"])
        );
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--account",
                "fixture",
                "--cache=false",
                "--format=json",
                "item",
                "create",
                "--vault",
                "EXAMPLE",
                "-"
            ]
        );
    }
}

#[cfg(test)]
mod process_tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    struct Lab(PathBuf);
    impl Lab {
        fn new() -> Self {
            let path = std::env::temp_dir().join(devkey::random());
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn op_list_process_requests_only_metadata_and_returns_counts() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let program = lab.0.join("simulated-op");
        fs::write(&program, include_str!("fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(lab.0.join("listing"), []).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let vault = "cccccccccccccccccccccccccc";
        let client = Op {
            account,
            home: lab.0.clone(),
            stub: Some(program),
        };
        let config = json!({"project":"demo","vault":"Demo Vault",
            "providers":{"Test (Provider)":{"fields":["KEY_NAME","NOT_SELECTED"]}}});
        let scope = listing::Scope::new(&config, Backend::Op, "dev", account, vault).unwrap();
        let result = listing::checked(&client, &scope, false, || true).unwrap();
        assert!(result.details.is_empty());
        assert_eq!(
            result.counts,
            json!({"configuredItems":1,"configuredFields":2,
            "matched":1,"missing":0,"ambiguous":0,"caseMismatch":0,"archiveOnly":0,
            "otherCategory":0,"fieldsVerified":false,"valuesRead":false})
        );
        assert_eq!(fs::read_to_string(lab.0.join("calls")).unwrap(), "UVLALUV");
        assert!(!lab.0.join("tag").exists());
    }

    #[test]
    fn op_process_receives_one_concealed_field_on_stdin_and_returns_only_metadata() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let program = lab.0.join("simulated-op");
        fs::write(&program, include_str!("fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let vault = "cccccccccccccccccccccccccc";
        let client = Op {
            account,
            home: lab.0.clone(),
            stub: Some(program),
        };
        let config = json!({"project":"demo","vault":"Demo Vault",
            "providers":{"Test (Provider)":{"fields":["KEY_NAME","NOT_SELECTED"]}}});
        let target =
            Target::from_config(&config, Backend::Op, "dev", "KEY_NAME", account, vault).unwrap();
        let mut input = ["CREATE KEY_NAME cccccc", "SYNTHETIC_123", "SYNTHETIC_123"].into_iter();
        let result = execute(
            &client,
            &target,
            true,
            || true,
            |_| Ok(Zeroizing::new(input.next().unwrap().as_bytes().to_vec())),
        )
        .unwrap();
        assert_eq!(result["titleAndTagVerified"], true);
        assert!(!result.to_string().contains("SYNTHETIC"));
        assert_eq!(
            fs::read_to_string(lab.0.join("calls")).unwrap(),
            "UVLUVLCUVL"
        );
        assert!(execute(&client, &target, true, || true, |_| panic!()).is_err());
        assert_eq!(
            fs::read_to_string(lab.0.join("calls")).unwrap(),
            "UVLUVLCUVLUVL"
        );
    }

    #[test]
    fn op_ledger_many_process_observes_two_whole_item_passes_without_writes() {
        use sha2::{Digest, Sha256};
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let home = lab.0.canonicalize().unwrap();
        let program = home.join("simulated-op");
        fs::write(&program, include_str!("replace/batch_push/many/fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let audit = home.join("audit");
        fs::write(&audit, b"").unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let args = [
            "dev",
            account,
            "cccccccccccccccccccccccccc",
            "--item",
            "KEY_NAME",
            "dddddddddddddddddddddddddd",
            "--include",
            "staging",
            "--item",
            "SECOND",
            "eeeeeeeeeeeeeeeeeeeeeeeeee",
        ]
        .map(String::from);
        let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]},"Beta":{"fields":["SECOND"]}},"targets":{"github":{"owner/repo":{"FIRST":"KEY_NAME","NEXT":"SECOND"}}}});
        let path = home.join("synced.json");
        let salt = "b".repeat(32);
        let entry = json!({"env":"dev","at":"2025-01-01T00:00:00.000Z","fp":&format!("{:x}",Sha256::digest(format!("{salt}\0SYNTHETIC_OLD")))[..8]});
        let bytes=serde_json::to_vec(&json!({"salt":salt,"entries":{"demo\0github\0owner/repo\0FIRST":entry,"demo\0github\0owner/repo\0NEXT":entry}})).unwrap();
        fs::write(&path, &bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let cli = Op {
            account,
            home: home.clone(),
            stub: Some(program),
        };
        let (report, ok) = replace::ledger::many::inspect_many(
            &cli,
            &config,
            path.to_str().unwrap(),
            &args,
            || true,
            |message| {
                assert!(
                    message.contains("staging")
                        && message.contains("Beta")
                        && !message.contains("SYNTHETIC")
                );
                assert!(fs::read(&audit)?.is_empty());
                Ok(Zeroizing::new(b"COMPARE ITEMS 2 cccccc".to_vec()))
            },
        )
        .unwrap();
        assert!(ok && !report.to_string().contains("SYNTHETIC"));
        assert_eq!(report["itemCount"], 2);
        assert_eq!(fs::read(&audit).unwrap(), b"getd gete getd gete ");
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert!(!home.join("written").try_exists().unwrap());
    }

    #[test]
    fn op_ledger_process_reads_only_the_reviewed_item_and_rechecks_other_sections() {
        use sha2::{Digest, Sha256};
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let vault = "cccccccccccccccccccccccccc";
        let id = "dddddddddddddddddddddddddd";
        let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","PEER"]}},"targets":{"github":{"owner/repo":{"FIRST":"KEY_NAME","SECOND":"PEER"}}}});
        let salt = "b".repeat(32);
        let entry = |value: &str| {
            json!({"env":"dev","at":"2025-01-01T00:00:00.000Z",
            "fp":&format!("{:x}",Sha256::digest(format!("{salt}\0{value}")))[..8]})
        };
        for mode in ["update", "drift"] {
            let lab = Lab::new();
            let program = lab.0.join("simulated-op");
            fs::write(&program, include_str!("replace/fields_fixture.py")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(lab.0.join("scenario"), mode).unwrap();
            let path = lab.0.join("synced.json");
            let data = json!({"salt":salt,"entries":{"demo\0github\0owner/repo\0FIRST":entry("SYNTHETIC_OLD_42"),"demo\0github\0owner/repo\0SECOND":entry("SYNTHETIC_PEER")}});
            fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            let cli = Op {
                account,
                home: lab.0.clone(),
                stub: Some(program),
            };
            let result = replace::ledger::inspect(
                &cli,
                &config,
                path.to_str().unwrap(),
                ["dev", "KEY_NAME", account, vault, id],
                &["--include".into(), "staging".into()],
                || true,
                |message| {
                    assert!(
                        message.contains("staging")
                            && message.contains("demo-dev")
                            && !message.contains("SYNTHETIC")
                    );
                    Ok(Zeroizing::new(b"COMPARE KEY_NAME dddddd 7".to_vec()))
                },
            );
            let calls = fs::read_to_string(lab.0.join("calls")).unwrap();
            assert_eq!(calls.matches('G').count(), 2);
            assert!(calls.chars().all(|c| "UVALG".contains(c)));
            assert!(!lab.0.join("generated").exists());
            if mode == "update" {
                let (report, ok) = result.unwrap();
                assert!(ok);
                assert_eq!(report["differentCount"], 0);
                assert!(!report.to_string().contains("SYNTHETIC"));
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[test]
    fn op_mixed_process_matches_both_shipkey_orders_and_keeps_staging() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        for order in ["ce", "ec"] {
            let lab = Lab::new();
            let home = lab.0.canonicalize().unwrap();
            let program = home.join("simulated-op");
            fs::write(
                &program,
                include_str!("replace/batch_push/create/fixture.py"),
            )
            .unwrap();
            fs::write(home.join("mixed"), []).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
            let cli = Op {
                account,
                home: home.clone(),
                stub: Some(program),
            };
            let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","EXTRA"]},"Beta":{"fields":["SECOND"]}}});
            let mut args = [
                "dev",
                ".env.dev",
                account,
                "cccccccccccccccccccccccccc",
                "--create",
                "KEY_NAME",
                "EXTRA",
                "--item",
                "eeeeeeeeeeeeeeeeeeeeeeeeee",
                "update:SECOND",
                "--preserve",
                "staging",
            ]
            .map(String::from);
            if order == "ec" {
                args[4..].rotate_left(3);
            }
            let plan = replace::batch_push::many::mixed::Mixed::new(&config, &args).unwrap();
            let report=plan.execute(&cli,&home,false,|| Ok(Input{
                mode:0o600,bytes:Zeroizing::new(b"KEY_NAME=SYNTHETIC_KEY_NAME\nSECOND=SYNTHETIC_SECOND\nEXTRA=SYNTHETIC_EXTRA\nNOT_SENT=SYNTHETIC_LOCAL\n".to_vec())
            }),||true,|msg|{
                assert!(!msg.contains("SYNTHETIC"));
                let answer=if msg.contains("Type READ"){"READ MIXED 2 cccccc"}else{"PUSH MIXED 1 1 cccccc"};
                assert!(msg.contains(answer));
                Ok(Zeroizing::new(answer.as_bytes().to_vec()))
            }).unwrap();
            assert_eq!(report["complete"], true);
            assert!(!report.to_string().contains("SYNTHETIC"));
            assert_eq!(fs::read_to_string(home.join("order")).unwrap(), order);
            assert!(!home.join(".devkey-op-push.pending").exists());
        }
    }

    #[test]
    fn op_create_many_process_groups_new_items_and_only_reads_back_tagged_creations() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let home = lab.0.canonicalize().unwrap();
        let program = home.join("simulated-op");
        fs::write(
            &program,
            include_str!("replace/batch_push/create/fixture.py"),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let args = [
            "dev",
            ".env.dev",
            account,
            "cccccccccccccccccccccccccc",
            "KEY_NAME",
            "SECOND",
            "EXTRA",
        ]
        .map(String::from);
        let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","EXTRA"]},"Beta":{"fields":["SECOND"]}}});
        let cli = Op {
            account,
            home: home.clone(),
            stub: Some(program),
        };
        let plan = replace::batch_push::create::Plan::new(&config, &args).unwrap();
        let run = |recover| {
            plan.execute(&cli,&home,recover,||Ok(Input{mode:0o600,bytes:Zeroizing::new(b"KEY_NAME=SYNTHETIC_KEY_NAME\nSECOND=SYNTHETIC_SECOND\nEXTRA=SYNTHETIC_EXTRA\nNOT_SENT=SYNTHETIC_LOCAL\n".to_vec())}),||true,|msg|{
            assert!(!msg.contains("SYNTHETIC"));
            let answer=if recover{"VERIFY CREATE 2 cccccc"}else if msg.contains("Type READ"){"READ FILE 2 cccccc"}else{"CREATE ITEMS 2 cccccc"};
            assert!(msg.contains(answer));
            Ok(Zeroizing::new(answer.as_bytes().to_vec()))
        })
        };
        let report = run(false).unwrap();
        assert_eq!(report["verifiedCreations"], 1);
        assert_eq!(report["items"][1]["state"], "unconfirmed");
        assert!(!report.to_string().contains("SYNTHETIC"));
        let saved = fs::read(home.join("items")).unwrap();
        assert_eq!(fs::read(home.join("reads")).unwrap(), b"dd");
        assert!(run(false).is_err());
        assert_eq!(run(true).unwrap()["recoveredPosition"], 2);
        assert_eq!(fs::read(home.join("reads")).unwrap(), b"ddee");
        assert!(run(false).is_err());
        assert_eq!(fs::read(home.join("items")).unwrap(), saved);
    }

    #[test]
    fn op_push_many_process_preserves_sections_and_verifies_lost_reply() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let home = lab.0.canonicalize().unwrap();
        let program = home.join("simulated-op");
        fs::write(&program, include_str!("replace/batch_push/many/fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let args = [
            "dev",
            ".env.dev",
            account,
            "cccccccccccccccccccccccccc",
            "--item",
            "dddddddddddddddddddddddddd",
            "update:KEY_NAME",
            "--preserve",
            "staging",
            "--item",
            "eeeeeeeeeeeeeeeeeeeeeeeeee",
            "update:SECOND",
        ]
        .map(String::from);
        let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]},"Beta":{"fields":["SECOND"]}}});
        let cli = Op {
            account,
            home: home.clone(),
            stub: Some(program),
        };
        let plan = replace::batch_push::many::Many::new(&config, &args).unwrap();
        let run = |verify| {
            plan.execute(&cli,&home,verify,||Ok(Input{mode:0o600,bytes:Zeroizing::new(b"KEY_NAME=SYNTHETIC_KEY_NAME\nSECOND=SYNTHETIC_SECOND\nNOT_SENT=SYNTHETIC_LOCAL\n".to_vec())}),||true,|msg|{
            assert!(!msg.contains("SYNTHETIC"));
            let text=if msg.contains("Type READ"){
                assert!(msg.contains("staging"));
                "READ ITEMS 2 cccccc"
            }else{
                assert!(!verify);
                "PUSH ITEMS 2 cccccc"
            };
            Ok(Zeroizing::new(text.as_bytes().to_vec()))
        })
        };
        let report = run(false).unwrap();
        assert_eq!(report["items"][0]["state"], "verified");
        assert_eq!(report["items"][1]["state"], "unconfirmed");
        assert!(!report.to_string().contains("SYNTHETIC"));
        assert!(run(false).is_err());
        let verified = run(true).unwrap();
        assert_eq!(verified["complete"], true);
        assert_eq!(verified["recoveredPosition"], 2);
        assert_eq!(verified["verifiedSubmissions"], 0);
        assert_eq!(fs::read(home.join("written")).unwrap(), b"de");
        assert!(!home.join(".devkey-op-push.pending").try_exists().unwrap());
    }

    #[test]
    fn op_push_process_submits_one_template_even_when_the_response_is_lost() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        for mode in ["batch", "batch-lost"] {
            let lab = Lab::new();
            let home = lab.0.canonicalize().unwrap();
            let program = home.join("simulated-op");
            fs::write(&program, include_str!("replace/fields_fixture.py")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(home.join("scenario"), mode).unwrap();
            let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
            let args = [
                "dev",
                ".env.dev",
                account,
                "cccccccccccccccccccccccccc",
                "dddddddddddddddddddddddddd",
                "update:KEY_NAME",
                "add:EXTRA",
                "--preserve",
                "staging",
            ]
            .map(String::from);
            let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","PEER","EXTRA"]}}});
            let cli = Op {
                account,
                home: home.clone(),
                stub: Some(program),
            };
            let batch = replace::batch_push::Batch::new(&config, &args).unwrap();
            let submit = |verify| {
                batch.execute(
                    &cli,
                    &home,
                    verify,
                    || {
                        Ok(Input {
                            mode: 0o600,
                            bytes: Zeroizing::new(
                                b"KEY_NAME=SYNTHETIC_NEW_42\nEXTRA=SYNTHETIC_EXTRA\n".to_vec(),
                            ),
                        })
                    },
                    || true,
                    |message| {
                        assert!(!message.contains("SYNTHETIC"));
                        let text = if message.contains("Type READ") {
                            assert!(message.contains("staging"));
                            if verify {
                                "READ dddddd 8"
                            } else {
                                "READ dddddd 7"
                            }
                        } else {
                            assert!(!verify);
                            "PUSH 2 dddddd 7"
                        };
                        Ok(Zeroizing::new(text.as_bytes().to_vec()))
                    },
                )
            };
            let outcome = submit(false);
            let report = if mode == "batch-lost" {
                assert!(!outcome.unwrap_err().to_string().contains("SYNTHETIC"));
                assert!(submit(false).is_err());
                submit(true).unwrap()
            } else {
                outcome.unwrap()
            };
            assert_eq!(report["submitted"], mode == "batch");
            assert_eq!(report["selectedFieldsVerified"], 2);
            assert_eq!(
                fs::read_to_string(home.join("calls"))
                    .unwrap()
                    .matches('E')
                    .count(),
                1
            );
            assert!(!home.join(".devkey-op-push.pending").exists());
        }
    }

    #[test]
    fn multiple_fields_process_preserves_other_sections_and_refuses_uncertain_results() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        for mode in [
            "update", "add", "section", "drift", "changed", "corrupt", "lost",
        ] {
            let lab = Lab::new();
            let program = lab.0.join("simulated-op");
            fs::write(&program, include_str!("replace/fields_fixture.py")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(lab.0.join("scenario"), mode).unwrap();
            let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
            let vault = "cccccccccccccccccccccccccc";
            let id = "dddddddddddddddddddddddddd";
            let client = Op {
                account,
                home: lab.0.clone(),
                stub: Some(program),
            };
            let config = json!({"project":"demo","vault":"Demo Vault","providers":{"Test (Provider)":{"fields":["KEY_NAME","PEER"]}}});
            let t = Target::from_config(&config, Backend::Op, "dev", "KEY_NAME", account, vault)
                .unwrap();
            let add = matches!(mode, "add" | "section");
            let scope = replace::fields::Scope::new(
                &config,
                &t,
                "dev",
                add,
                &["--preserve".into(), "staging".into()],
            )
            .unwrap();
            let mut answers = [
                "REVIEW dddddd 7",
                if add {
                    "ADD KEY_NAME dddddd 7"
                } else {
                    "UPDATE KEY_NAME dddddd 7"
                },
                "SYNTHETIC_NEW_42",
                "SYNTHETIC_NEW_42",
            ]
            .into_iter();
            let result = replace::fields::execute(
                &client,
                &t,
                id,
                &scope,
                || true,
                |msg| {
                    assert!(!msg.contains("SYNTHETIC"));
                    if msg.contains("REVIEW dddddd") {
                        assert!(msg.contains("demo-staging"));
                    }
                    Ok(Zeroizing::new(answers.next().unwrap().as_bytes().to_vec()))
                },
            );
            let calls = fs::read_to_string(lab.0.join("calls")).unwrap();
            match mode {
                "drift" => {
                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("before submission")
                    );
                    assert_eq!(calls, "UVAUVLUVAUVLGUVAUVLG");
                }
                "lost" | "changed" | "corrupt" => {
                    assert!(result.unwrap_err().to_string().contains("uncertain"));
                    assert_eq!(
                        calls,
                        if mode == "lost" {
                            "UVAUVLUVAUVLGUVAUVLGE"
                        } else {
                            "UVAUVLUVAUVLGUVAUVLGEUVAUVLG"
                        }
                    );
                }
                _ => {
                    assert_eq!(
                        result.unwrap(),
                        json!({"added":add,"updated":!add,"preservedFields":if mode=="section"{1}else{2},"valuesRead":true,"valueVerified":true,"version":8})
                    );
                    assert_eq!(calls, "UVAUVLUVAUVLGUVAUVLGEUVAUVLG");
                }
            }
        }
    }

    #[test]
    fn replacement_process_receives_only_the_reviewed_template_on_stdin() {
        let _lease = super::super::tests::SERIAL.lock().unwrap();
        let lab = Lab::new();
        let program = lab.0.join("simulated-op");
        fs::write(&program, include_str!("replace/fixture.py")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let account = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let vault = "cccccccccccccccccccccccccc";
        let id = "dddddddddddddddddddddddddd";
        let client = Op {
            account,
            home: lab.0.clone(),
            stub: Some(program),
        };
        let config = json!({"project":"demo","vault":"Demo Vault",
            "providers":{"Test (Provider)":{"fields":["KEY_NAME"]}}});
        let target =
            Target::from_config(&config, Backend::Op, "dev", "KEY_NAME", account, vault).unwrap();
        let mut input = [
            "REVIEW dddddd 7",
            "REPLACE KEY_NAME dddddd 7",
            "SYNTHETIC_NEW_42",
            "SYNTHETIC_NEW_42",
        ]
        .into_iter();
        let result = replace::execute(
            &client,
            &target,
            id,
            || true,
            |_| Ok(Zeroizing::new(input.next().unwrap().as_bytes().to_vec())),
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"replaced":true,"valuesRead":true,"valueVerified":true,"version":8})
        );
        assert_eq!(
            fs::read_to_string(lab.0.join("calls")).unwrap(),
            "UVAUVLUVAUVLGUVAUVLGEUVAUVLG"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Requires the pinned, uninstalled Apple CLI package from the Mac workflow"]
    fn signed_op_package_identity_and_unrelated_binary_refusal() {
        let path = PathBuf::from(std::env::var_os("DEVKEY_TEST_OP_PACKAGE_BIN").unwrap());
        verify(&path).unwrap();
        assert!(verify(Path::new("/bin/echo")).is_err());
    }
}
