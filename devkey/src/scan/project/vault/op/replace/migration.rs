//! Compare dedicated items with selected local literals. Exchange the original
//! and the replacement on one volume. Never edit the vault or reconstruct a
//! secret from a vault response. Undo exchanges the exact original back.
use super::*;
use crate::scan::project::vault::exchange::{COPY, Locations, inode, read};
#[cfg(test)]
use crate::scan::project::vault::exchange::{SEAL, create, directory};
use sha2::{Digest, Sha256};
#[cfg(target_os = "macos")]
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;

#[cfg(target_os = "macos")]
const FAILED: &str = "Reference migration stopped. Check the private files, recovery directory, account, dedicated item and confirmations. Inspect both files before retrying.";
const INVALID: &str = "Reference migration not verified.";
struct Operation<'a> {
    undo: bool,
    env: &'a str,
    account: &'a str,
    vault: &'a str,
    groups: &'a [reference::Group<'a>],
    config: &'a Value,
    paths: Locations<'a>,
}

struct CheckedGroup<'a> {
    target: Target<'a>,
    id: &'a str,
    fields: &'a [&'a str],
    identity: Identity,
}

impl Operation<'_> {
    fn identify(&self, cli: &impl Editor) -> Result<Vec<CheckedGroup<'_>>> {
        let mut ids = BTreeSet::new();
        let mut items = Vec::new();
        for group in self.groups {
            let id = group.id.context(INVALID)?;
            ensure!(valid_id(id) && ids.insert(id.to_ascii_lowercase()), INVALID);
            let field = group.fields.first().context(INVALID)?;
            let target = Target::from_config(
                self.config,
                Backend::Op,
                self.env,
                field,
                self.account,
                self.vault,
            )?;
            items.push((target, id, &group.fields));
        }
        let mut checked: Vec<CheckedGroup<'_>> = Vec::new();
        for (target, id, fields) in items {
            let identity = locate(cli, &target, id)?;
            if let Some(first) = checked.first() {
                ensure!(identity.user == first.identity.user, INVALID);
            }
            checked.push(CheckedGroup {
                target,
                id,
                fields,
                identity,
            });
        }
        Ok(checked)
    }

    fn verify_values(
        &self,
        cli: &impl Editor,
        groups: &[CheckedGroup<'_>],
        change: &reference::Change,
        original: &[u8],
    ) -> Result<Vec<Template>> {
        let mut assignments = change.assignments.iter();
        let mut items = Vec::new();
        for group in groups {
            let t = &group.target;
            let version = group.identity.version;
            let item = read_template(cli, t, group.id, &group.identity)?;
            if group.fields.len() == 1 {
                item.index(t, group.id, version)?;
            } else {
                let scope = fields::Scope::comparison(self.config, t, self.env, &[])?;
                let (_, count) = scope.inspect(&item, t, group.id, version)?;
                ensure!(count == group.fields.len(), INVALID);
            }
            // Reject undeclared sections, unselected fields and duplicate labels.
            // Match by label, never by the order in a 1Password response.
            for &name in group.fields {
                let assignment = assignments.next().context(INVALID)?;
                let secret = item
                    .fields
                    .iter()
                    .find(|f| f.kind == "CONCEALED" && f.label == name)
                    .and_then(|f| f.value.as_ref())
                    .context(INVALID)?;
                ensure!(
                    secret.0.as_bytes() == &original[assignment.literal.clone()],
                    INVALID
                );
            }
            items.push(item);
        }
        ensure!(assignments.next().is_none(), INVALID);
        Ok(items)
    }

    fn execute(
        &self,
        cli: &impl Editor,
        unchanged: impl Fn() -> bool,
        mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<Value> {
        let p = &self.paths;
        let undo = self.undo;
        reference::scoped(self.env, p.file)?;
        p.contents(undo)?;
        let original = if undo {
            read(&p.recovery, COPY)?
        } else {
            read(&p.project, p.file)?
        };
        let change = reference::prepare_groups(self.config, self.env, self.groups, &original)?;
        let (local, backup) = if undo {
            (&change.output, &original)
        } else {
            (&original, &change.output)
        };
        let current = || -> Result<()> {
            p.contents(undo)?;
            ensure!(unchanged() && read(&p.project, p.file)? == *local, INVALID);
            if undo {
                ensure!(read(&p.recovery, COPY)? == *backup, INVALID);
            }
            Ok(())
        };
        current()?;
        let groups = self.identify(cli)?;
        let first = groups.first().context(INVALID)?;
        let t = &first.target;
        let selected = first.fields;
        let id = first.id;
        let version = first.identity.version;
        let many = groups.len() > 1;
        // Keep the exact old v1 single-item encodings for existing backups.
        // This local integrity marker cannot protect against same-user tampering.
        let (domain, binding) = if many {
            let ordered = groups
                .iter()
                .map(|g| json!([g.id, g.target.item, g.fields, g.identity.version]))
                .collect::<Vec<_>>();
            ("devkey.reference.items.v1", json!(ordered))
        } else if selected.len() == 1 {
            ("devkey.reference.v1", json!(t.field))
        } else {
            ("devkey.reference.batch.v1", json!(selected))
        };
        let mut h = Sha256::new();
        h.update(serde_json::to_vec(&json!([
            domain,
            inode(&p.project)?,
            inode(&p.recovery)?,
            p.file,
            self.env,
            binding,
            t.account,
            t.vault_id,
            id,
            first.identity.user,
            version,
            self.config
        ]))?);
        h.update(Sha256::digest(original.as_slice()));
        h.update(Sha256::digest(change.output.as_slice()));
        let seal = h.finalize();
        if undo {
            p.verify(local, backup, &seal)?;
        }
        let action = if undo { "RESTORE" } else { "REFERENCE" };
        let suffixes = groups
            .iter()
            .map(|g| format!("{} {}", &g.id[20..], g.identity.version))
            .collect::<Vec<_>>()
            .join(" ");
        let mut lines = change.assignments.iter();
        let mut details = String::new();
        for group in &groups {
            let fields = group
                .fields
                .iter()
                .zip(&mut lines)
                .map(|(field, a)| format!("{field} line {}", a.line))
                .collect::<Vec<_>>()
                .join(", ");
            details.push_str(&format!(
                "API Credential {} ({}), version {}\nSection {} / {fields}\n",
                group.target.item, group.id, group.identity.version, group.target.section
            ));
        }
        let review = if many {
            format!("REVIEW {} ITEMS {suffixes}", groups.len())
        } else {
            format!("REVIEW {suffixes}")
        };
        let answer = prompt(&format!(
            "1Password account {}\nVault {} ({})\n{details}{action} {}. Recovery directory {}\nRead each WHOLE dedicated item twice for local equality checks. No vault edits. Type {review} (hidden): ",
            t.account,
            t.vault,
            t.vault_id,
            p.file,
            p.recovery_path.display()
        ))?;
        ensure!(answer.as_slice() == review.as_bytes(), INVALID);
        current()?;
        let items = self.verify_values(cli, &groups, &change, &original)?;
        let subject = if many {
            format!("{} ITEMS {} FIELDS", groups.len(), change.assignments.len())
        } else if selected.len() == 1 {
            t.field.to_owned()
        } else {
            format!("{} FIELDS", selected.len())
        };
        let token = format!("{action} {subject} {suffixes}");
        let warning = if undo {
            "Restore the original plaintext file to the project."
        } else {
            "Move the entire plaintext original to DevKey.swap and put the reference file in the project."
        };
        let answer = prompt(&format!(
            "{warning} Other literals: {}. Stop other writers. Type {token} (hidden): ",
            change.other_literals
        ))?;
        ensure!(answer.as_slice() == token.as_bytes(), INVALID);
        p.project.try_lock()?;
        p.recovery.try_lock()?;
        current()?;
        let last = self.verify_values(cli, &groups, &change, &original)?;
        ensure!(last == items, INVALID);
        // An earlier item could change while a later one is being read.
        if many {
            for group in &groups {
                ensure!(
                    locate(cli, &group.target, group.id)? == group.identity,
                    INVALID
                );
            }
        }
        current()?;
        p.exchange(undo, local, backup, &seal, unchanged)?;
        let mut result = json!({"localFileChanged":true,"restored":undo,
            "vaultChanged":false,"valueMatched":true});
        if many {
            result["versions"] = json!(
                groups
                    .iter()
                    .map(|g| g.identity.version)
                    .collect::<Vec<_>>()
            );
        } else {
            result["version"] = json!(version);
        }
        Ok(change.report(result))
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(
    undo: bool,
    args: [&str; 5],
    groups: Vec<reference::Group<'_>>,
) -> Result<()> {
    let [env, file, account, vault, recovery] = args;
    let perform = || -> Result<Value> {
        let (config, _) = active()?;
        reference::scoped(env, file)?;
        let paths = Locations::open(Path::new("."), Path::new(recovery), file)?;
        let op = Operation {
            undo,
            env,
            account,
            vault,
            groups: &groups,
            config: &config,
            paths,
        };
        let cli = client::Op::local(account)?;
        op.execute(
            &cli,
            || active().ok().is_some_and(|v| v.0 == config),
            crate::model_key::hidden_prompt,
        )
    };
    let result = perform().map_err(|_| anyhow::anyhow!(FAILED))?;
    println!("{result}");
    Ok(())
}

#[cfg(test)]
mod checks {
    mod many_tests;
    use super::super::tests::{Fake, ID, target};
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, symlink};

    const SOURCE: &str = ".env.development.local";
    const ORIGINAL: &[u8] =
        b"# comment\r\nexport KEY_NAME = 'SYNTHETIC_OLD_42'  # keep\r\nREST=unchanged";
    const MODIFIED:&[u8]=b"# comment\r\nexport KEY_NAME = \"op://Demo Vault/Test Provider/demo-dev/KEY_NAME\"  # keep\r\nREST=unchanged";
    const ANSWERS: [&str; 2] = ["REVIEW dddddd 7", "REFERENCE KEY_NAME dddddd 7"];
    const BACK: [&str; 2] = ["REVIEW dddddd 7", "RESTORE KEY_NAME dddddd 7"];
    struct Lab {
        path: PathBuf,
        project: PathBuf,
        recovery: PathBuf,
        config: Value,
        selected: Vec<&'static str>,
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
    impl Lab {
        fn new() -> Self {
            let path = std::env::temp_dir().join(devkey::random());
            let project = path.join("project");
            let recovery = path.join("recovery");
            for p in [&path, &project, &recovery] {
                fs::DirBuilder::new().mode(0o700).create(p).unwrap();
            }
            create(&directory(&project).unwrap(), SOURCE, ORIGINAL).unwrap();
            Self {
                path,
                project,
                recovery,
                selected: vec!["KEY_NAME"],
                config: json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]}}}),
            }
        }
        fn perform(
            &self,
            fake: &Fake,
            answers: [&str; 2],
            undo: bool,
            mut on_prompt: impl FnMut(usize),
        ) -> Result<Value> {
            let paths = Locations::open(&self.project, &self.recovery, SOURCE)?;
            let t = target();
            let op = Operation {
                undo,
                env: "dev",
                account: t.account,
                vault: t.vault_id,
                groups: &[reference::Group {
                    id: Some(ID),
                    fields: self.selected.clone(),
                }],
                config: &self.config,
                paths,
            };
            let mut n = 0;
            let result = op.execute(
                fake,
                || true,
                |s| {
                    assert!(!s.contains("SYNTHETIC"));
                    if n == 0 && self.selected.len() == 3 {
                        assert!(s.contains("KEY_NAME line 2, THIRD line 3, PEER line 1"));
                    }
                    on_prompt(n);
                    let answer = answers[n];
                    n += 1;
                    Ok(Zeroizing::new(answer.as_bytes().to_vec()))
                },
            );
            assert_eq!(fake.edits.get(), 0);
            result
        }
        fn untouched(&self) {
            assert_eq!(fs::read(self.project.join(SOURCE)).unwrap(), ORIGINAL);
            assert_eq!(fs::read_dir(&self.recovery).unwrap().count(), 0);
        }
    }

    const BATCH: &[u8] = b"\xef\xbb\xbfPEER=\"SYNTHETIC_PEER\" # kept\r\nexport KEY_NAME='SYNTHETIC_OLD_42'\r\nTHIRD=SYNTHETIC_THIRD\r\nREST=local";
    const FORWARD: [&str; 2] = ["REVIEW dddddd 7", "REFERENCE 3 FIELDS dddddd 7"];
    const UNDO: [&str; 2] = ["REVIEW dddddd 7", "RESTORE 3 FIELDS dddddd 7"];

    fn batch() -> Lab {
        let mut lab = Lab::new();
        lab.selected.extend(["THIRD", "PEER"]);
        lab.config["providers"]["Test Provider"]["fields"] =
            json!(["KEY_NAME", "PEER", "THIRD", "UNSELECTED"]);
        fs::write(lab.project.join(SOURCE), BATCH).unwrap();
        lab
    }

    #[test]
    fn op_reference_batch_one_exchange_rechecks_all_fields_and_binds_undo_order() {
        let mut lab = batch();
        let fake = Fake {
            mode: "reference-all",
            ..Default::default()
        };
        let file = lab.project.join(SOURCE);
        let inode = fs::metadata(&file).unwrap().ino();
        let result = lab.perform(&fake, FORWARD, false, |_| {}).unwrap();
        assert_eq!(
            result,
            json!({"selected":3,"lines":[2,3,1],"otherLiterals":1,"localFileChanged":true,
            "restored":false,"version":7,"vaultChanged":false,"valueMatched":true})
        );
        let rewritten = b"\xef\xbb\xbfPEER=\"op://Demo Vault/Test Provider/demo-dev/PEER\" # kept\r\nexport KEY_NAME=\"op://Demo Vault/Test Provider/demo-dev/KEY_NAME\"\r\nTHIRD=\"op://Demo Vault/Test Provider/demo-dev/THIRD\"\r\nREST=local";
        assert_eq!(fs::read(&file).unwrap(), rewritten);
        assert_eq!(fs::read(lab.recovery.join(COPY)).unwrap(), BATCH);
        assert_eq!(fake.reads.get(), 2);
        lab.selected.swap(1, 2);
        assert!(lab.perform(&fake, UNDO, true, |_| panic!()).is_err());
        lab.selected.swap(1, 2);
        let stale = Fake {
            mode: "reference-stale",
            ..Default::default()
        };
        assert!(lab.perform(&stale, UNDO, true, |_| {}).is_err());
        assert_eq!(fs::read(&file).unwrap(), rewritten);
        assert_eq!(fs::read(lab.recovery.join(COPY)).unwrap(), BATCH);
        assert_eq!(
            lab.perform(&fake, UNDO, true, |_| {}).unwrap()["restored"],
            true
        );
        assert_eq!(fs::read(&file).unwrap(), BATCH);
        assert_eq!(fs::metadata(&file).unwrap().ino(), inode);
        assert_eq!(fs::read(lab.recovery.join(COPY)).unwrap(), rewritten);
        assert_eq!(fake.reads.get(), 4);
    }

    #[test]
    fn op_reference_batch_rejects_partial_matches_extras_stale_or_wrong_consent() {
        let mut lab = batch();
        for (mode, answers, reads) in [
            ("reference-wrong", FORWARD, 1),
            ("reference-stale", FORWARD, 2),
            ("reference-missing", FORWARD, 1),
            ("reference-other", FORWARD, 1),
            ("reference-duplicate", FORWARD, 1),
            ("reference-peer", FORWARD, 1),
            ("reference-all", ANSWERS, 1),
            ("reference-all", UNDO, 1),
        ] {
            let fake = Fake {
                mode,
                ..Default::default()
            };
            assert!(lab.perform(&fake, answers, false, |_| {}).is_err());
            assert_eq!(fake.reads.get(), reads);
            assert_eq!(fs::read(lab.project.join(SOURCE)).unwrap(), BATCH);
            assert_eq!(fs::read_dir(&lab.recovery).unwrap().count(), 0);
        }
        lab.selected.pop();
        let fake = Fake {
            mode: "reference-all",
            ..Default::default()
        };
        assert!(
            lab.perform(
                &fake,
                ["REVIEW dddddd 7", "REFERENCE 2 FIELDS dddddd 7"],
                false,
                |n| assert_eq!(n, 0)
            )
            .is_err()
        );
        assert_eq!(fake.reads.get(), 1);
        assert_eq!(fs::read(lab.project.join(SOURCE)).unwrap(), BATCH);
        assert_eq!(fs::read_dir(&lab.recovery).unwrap().count(), 0);
    }

    #[test]
    fn op_reference_exact_swap_and_undo_preserve_original_inode_without_vault_writes() {
        let lab = Lab::new();
        let path = lab.project.join(SOURCE);
        let before = fs::metadata(&path).unwrap().ino();
        let fake = Fake::default();
        let report = lab.perform(&fake, ANSWERS, false, |_| {}).unwrap();
        assert_eq!(
            report,
            json!({"localFileChanged":true,"restored":false,"line":2,"otherLiterals":1,"version":7,"vaultChanged":false,"valueMatched":true})
        );
        assert_eq!(fake.reads.get(), 2);
        assert_eq!(fs::read(&path).unwrap(), MODIFIED);
        assert_eq!(fs::read(lab.recovery.join(COPY)).unwrap(), ORIGINAL);
        assert_eq!(fs::metadata(lab.recovery.join(COPY)).unwrap().ino(), before);
        for p in [&path, &lab.recovery.join(COPY), &lab.recovery.join(SEAL)] {
            assert_eq!(fs::metadata(p).unwrap().mode() & 0o7777, 0o600);
        }
        assert!(lab.perform(&fake, ANSWERS, false, |_| panic!()).is_err());
        let result = lab.perform(&fake, BACK, true, |_| {}).unwrap();
        assert_eq!(result["restored"], true);
        assert_eq!(fake.reads.get(), 4);
        assert_eq!(fs::metadata(&path).unwrap().ino(), before);
        assert_eq!(fs::read(&path).unwrap(), ORIGINAL);
        assert_eq!(fs::read(lab.recovery.join(COPY)).unwrap(), MODIFIED);
        assert!(lab.perform(&fake, BACK, true, |_| panic!()).is_err());
    }

    #[test]
    fn op_reference_refuses_stale_item_mismatched_secret_and_cancelled_confirmations() {
        let lab = Lab::new();
        for (mode, answers, reads) in [
            ("", ["", ""], 0),
            ("", [ANSWERS[0], ""], 1),
            ("archive", ANSWERS, 0),
            ("duplicate", ANSWERS, 0),
            ("stale", ANSWERS, 2),
            ("version", ANSWERS, 1),
            ("user", ANSWERS, 1),
            ("passkey", ANSWERS, 1),
        ] {
            let fake = Fake {
                mode,
                ..Fake::default()
            };
            assert!(lab.perform(&fake, answers, false, |_| {}).is_err());
            assert_eq!(fake.reads.get(), reads);
            lab.untouched();
        }
        let path = lab.project.join(SOURCE);
        fs::write(&path, b"KEY_NAME=DIFFERENT").unwrap();
        let fake = Fake::default();
        assert!(
            lab.perform(&fake, ANSWERS, false, |i| assert_eq!(i, 0))
                .is_err()
        );
        assert_eq!(fake.reads.get(), 1);
        assert_eq!(fs::read(&path).unwrap(), b"KEY_NAME=DIFFERENT");
        assert_eq!(fs::read_dir(&lab.recovery).unwrap().count(), 0);
    }

    #[test]
    fn op_reference_refuses_changes_during_confirmation_and_after_migration() {
        let lab = Lab::new();
        let path = lab.project.join(SOURCE);
        assert!(
            lab.perform(&Fake::default(), ANSWERS, false, |i| {
                if i == 1 {
                    fs::write(&path, b"KEY_NAME=NEW").unwrap();
                }
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"KEY_NAME=NEW");
        assert_eq!(fs::read_dir(&lab.recovery).unwrap().count(), 0);
        for i in 0..3 {
            let lab = Lab::new();
            lab.perform(&Fake::default(), ANSWERS, false, |_| {})
                .unwrap();
            let mut paths = [
                lab.project.join(SOURCE),
                lab.recovery.join(COPY),
                lab.recovery.join(SEAL),
            ];
            let changed = &mut paths[i];
            fs::write(&*changed, b"KEY_NAME=EDIT").unwrap();
            assert!(
                lab.perform(&Fake::default(), BACK, true, |_| panic!())
                    .is_err()
            );
            assert_eq!(fs::read(changed).unwrap(), b"KEY_NAME=EDIT");
        }
    }

    #[test]
    fn op_reference_rejects_unsafe_paths_busy_lock_existing_output_and_linked_input() {
        let lab = Lab::new();
        assert!(Locations::open(&lab.project, &lab.project, SOURCE).is_err());
        let nested = lab.project.join("nested");
        fs::DirBuilder::new().mode(0o700).create(&nested).unwrap();
        assert!(Locations::open(&lab.project, &nested, SOURCE).is_err());
        let link = lab.path.join("link");
        symlink(&lab.recovery, &link).unwrap();
        assert!(Locations::open(&lab.project, &link, SOURCE).is_err());
        let lock = directory(&lab.project).unwrap();
        lock.try_lock().unwrap();
        assert!(
            lab.perform(&Fake::default(), ANSWERS, false, |_| {})
                .is_err()
        );
        drop(lock);
        lab.untouched();
        let other = lab.path.join("hardlink");
        fs::hard_link(lab.project.join(SOURCE), &other).unwrap();
        assert!(
            lab.perform(&Fake::default(), ANSWERS, false, |_| panic!())
                .is_err()
        );
        fs::remove_file(other).unwrap();
        fs::write(lab.recovery.join(COPY), b"preexisting").unwrap();
        assert!(
            lab.perform(&Fake::default(), ANSWERS, false, |_| panic!())
                .is_err()
        );
        assert_eq!(fs::read(lab.recovery.join(COPY)).unwrap(), b"preexisting");
    }
}
