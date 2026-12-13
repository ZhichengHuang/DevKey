//! Compare one dedicated item with an existing literal. Exchange the original
//! and the replacement on one volume. Never edit the vault or reconstruct a
//! secret from a vault response. Undo exchanges the exact original back.
use super::*;
use rustix::fs::{RenameFlags, renameat_with};
use sha2::{Digest, Sha256};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
const FAILED: &str = "Reference migration stopped. Check the private files, recovery directory, account, single-field item and confirmations. Inspect both files before retrying.";
const INVALID: &str = "Reference migration not verified.";
const COPY: &str = "DevKey.swap";
const SEAL: &str = "DevKey.check";

struct Locations<'a> {
    project: File,
    recovery: File,
    project_path: PathBuf,
    recovery_path: PathBuf,
    file: &'a str,
}
fn directory(path: &Path) -> Result<File> {
    Ok(File::from(openat(
        rustix::fs::CWD,
        path,
        FLAGS | OFlags::DIRECTORY,
        Mode::empty(),
    )?))
}
fn inode(file: &File) -> Result<(u64, u64)> {
    let m = file.metadata()?;
    Ok((m.dev(), m.ino()))
}
fn read(dir: &File, name: &str) -> Result<Zeroizing<Vec<u8>>> {
    let f = File::from(openat(dir, name, FLAGS, Mode::empty())?);
    let check = |file: &File| -> Result<_> {
        let m = file.metadata()?;
        ensure!(
            m.is_file()
                && m.uid() == crate::uid()
                && m.nlink() == 1
                && m.mode() & 0o7777 == 0o600
                && m.len() <= LIMIT as u64,
            INVALID
        );
        Ok((
            m.dev(),
            m.ino(),
            m.len(),
            m.ctime(),
            m.ctime_nsec(),
            m.mtime(),
            m.mtime_nsec(),
        ))
    };
    let start = check(&f)?;
    let mut data = Zeroizing::new(Vec::with_capacity(start.2 as usize + 1));
    (&f).take(start.2 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 == start.2
            && check(&f)? == start
            && check(&File::from(openat(dir, name, FLAGS, Mode::empty())?))? == start,
        INVALID
    );
    Ok(data)
}
fn create(dir: &File, name: &str, data: &[u8]) -> Result<()> {
    let mut f = File::from(openat(
        dir,
        name,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )?);
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    f.write_all(data)?;
    f.sync_all()?;
    ensure!(read(dir, name)?.as_slice() == data, INVALID);
    Ok(())
}

impl<'a> Locations<'a> {
    fn open(project: &Path, recovery: &Path, file: &'a str) -> Result<Self> {
        let project_path = project.canonicalize()?;
        let recovery_path = recovery.canonicalize()?;
        ensure!(
            recovery.is_absolute()
                && !recovery_path.starts_with(&project_path)
                && !project_path.starts_with(&recovery_path)
                && recovery_path
                    .to_str()
                    .is_some_and(|s| s.bytes().all(|b| matches!(b, 0x20..=0x7e))),
            INVALID
        );
        let s = Self {
            project: directory(project)?,
            recovery: directory(recovery)?,
            project_path,
            recovery_path,
            file,
        };
        s.validate()?;
        Ok(s)
    }

    fn validate(&self) -> Result<()> {
        let a = self.project.metadata()?;
        let b = self.recovery.metadata()?;
        ensure!(
            a.uid() == crate::uid()
                && a.mode() & 0o022 == 0
                && b.uid() == crate::uid()
                && b.mode() & 0o7777 == 0o700
                && a.dev() == b.dev()
                && a.ino() != b.ino()
                && inode(&directory(&self.project_path)?)? == inode(&self.project)?
                && inode(&directory(&self.recovery_path)?)? == inode(&self.recovery)?,
            INVALID
        );
        Ok(())
    }

    fn contents(&self, full: bool) -> Result<()> {
        self.validate()?;
        let mut count = 0;
        for entry in Dir::read_from(&self.recovery)? {
            let entry = entry?;
            match entry.file_name().to_str()? {
                "." | ".." => (),
                COPY | SEAL if full => count += 1,
                _ => bail!(INVALID),
            }
        }
        ensure!(count == if full { 2 } else { 0 }, INVALID);
        Ok(())
    }

    fn verify(&self, local: &[u8], backup: &[u8], seal: &[u8]) -> Result<()> {
        self.contents(true)?;
        ensure!(
            read(&self.project, self.file)?.as_slice() == local
                && read(&self.recovery, COPY)?.as_slice() == backup
                && read(&self.recovery, SEAL)?.as_slice() == seal,
            INVALID
        );
        Ok(())
    }
}

struct Operation<'a> {
    undo: bool,
    env: &'a str,
    target: &'a Target<'a>,
    id: &'a str,
    config: &'a Value,
    paths: Locations<'a>,
}

impl Operation<'_> {
    fn execute(
        &self,
        cli: &impl Editor,
        unchanged: impl Fn() -> bool,
        mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
    ) -> Result<Value> {
        let p = &self.paths;
        let t = self.target;
        let id = self.id;
        let undo = self.undo;
        reference::scoped(self.env, p.file)?;
        p.contents(undo)?;
        let original = if undo {
            read(&p.recovery, COPY)?
        } else {
            read(&p.project, p.file)?
        };
        let change = reference::prepare(self.config, self.env, t.field, &original)?;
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
        let identity = locate(cli, t, id)?;
        let version = identity.version;
        let suffix = &id[20..];
        // This private integrity marker is not a signature or protection from
        // another process running as the same user. Never print it.
        let mut h = Sha256::new();
        h.update(serde_json::to_vec(&json!([
            "devkey.reference.v1",
            inode(&p.project)?,
            inode(&p.recovery)?,
            p.file,
            self.env,
            t.field,
            t.account,
            t.vault_id,
            id,
            identity.user,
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
        let review = format!("REVIEW {suffix} {version}");
        let answer = prompt(&format!(
            "1Password account {}\nVault {} ({})\nAPI Credential {} ({id}), version {version}\nSection {} / field {}\n{action} {} line {}. Recovery directory {}\nRead this WHOLE dedicated item twice for local equality checks. No vault edits. Type {review} (hidden): ",
            t.account,
            t.vault,
            t.vault_id,
            t.item,
            t.section,
            t.field,
            p.file,
            change.line,
            p.recovery_path.display()
        ))?;
        ensure!(answer.as_slice() == review.as_bytes(), INVALID);
        current()?;
        let (item, index) = snapshot(cli, t, id, &identity)?;
        ensure!(
            item.fields[index]
                .value
                .as_ref()
                .context(INVALID)?
                .0
                .as_bytes()
                == &original[change.literal.clone()],
            INVALID
        );
        let token = format!("{action} {} {suffix} {version}", t.field);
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
        let (last, _) = snapshot(cli, t, id, &identity)?;
        ensure!(last == item, INVALID);
        current()?;
        if !undo {
            create(&p.recovery, COPY, backup)?;
            create(&p.recovery, SEAL, &seal)?;
            p.recovery.sync_all()?;
        }
        ensure!(unchanged(), INVALID);
        p.verify(local, backup, &seal)?;
        renameat_with(&p.project, p.file, &p.recovery, COPY, RenameFlags::EXCHANGE)?;
        p.project.sync_all()?;
        p.recovery.sync_all()?;
        p.verify(backup, local, &seal)?;
        ensure!(unchanged(), INVALID);
        Ok(
            json!({"localFileChanged":true,"restored":undo,"line":change.line,"otherLiterals":change.other_literals,
            "version":version,"vaultChanged":false,"valueMatched":true}),
        )
    }
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(undo: bool, args: [&str; 7]) -> Result<()> {
    let [env, field, file, account, vault, id, recovery] = args;
    let perform = || -> Result<Value> {
        let (config, backend) = active()?;
        let target = Target::from_config(&config, backend, env, field, account, vault)?;
        ensure!(valid_id(id), INVALID);
        reference::scoped(env, file)?;
        let paths = Locations::open(Path::new("."), Path::new(recovery), file)?;
        let op = Operation {
            undo,
            env,
            target: &target,
            id,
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
    use super::super::tests::{Fake, ID, OLD, target};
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
                target: &t,
                id: ID,
                config: &self.config,
                paths,
            };
            let mut n = 0;
            let result = op.execute(
                fake,
                || true,
                |s| {
                    assert!(!s.contains(OLD));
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
