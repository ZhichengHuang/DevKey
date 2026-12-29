//! Private, reversible file exchange shared by local reference operations.
use super::*;
use rustix::fs::{RenameFlags, renameat_with};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

const INVALID: &str = "Private exchange not verified.";
pub(super) const COPY: &str = "DevKey.swap";
pub(super) const SEAL: &str = "DevKey.check";

pub(super) struct Locations<'a> {
    pub(super) project: File,
    pub(super) recovery: File,
    project_path: PathBuf,
    pub(super) recovery_path: PathBuf,
    pub(super) file: &'a str,
}
pub(super) fn directory(path: &Path) -> Result<File> {
    Ok(File::from(openat(
        rustix::fs::CWD,
        path,
        FLAGS | OFlags::DIRECTORY,
        Mode::empty(),
    )?))
}
pub(super) fn inode(file: &File) -> Result<(u64, u64)> {
    let m = file.metadata()?;
    Ok((m.dev(), m.ino()))
}
pub(super) fn read(dir: &File, name: &str) -> Result<Zeroizing<Vec<u8>>> {
    Ok(identified(dir, name)?.0)
}

pub(super) type Identity = (u64, u64);
pub(super) fn identified(dir: &File, name: &str) -> Result<(Zeroizing<Vec<u8>>, Identity)> {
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
    Ok((data, (start.0, start.1)))
}
pub(super) fn create(dir: &File, name: &str, data: &[u8]) -> Result<()> {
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
    pub(super) fn open(project: &Path, recovery: &Path, file: &'a str) -> Result<Self> {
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

    pub(super) fn validate(&self) -> Result<()> {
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

    pub(super) fn contents(&self, full: bool) -> Result<()> {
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

    pub(super) fn verify(&self, local: &[u8], backup: &[u8], seal: &[u8]) -> Result<()> {
        self.contents(true)?;
        ensure!(
            read(&self.project, self.file)?.as_slice() == local
                && read(&self.recovery, COPY)?.as_slice() == backup
                && read(&self.recovery, SEAL)?.as_slice() == seal,
            INVALID
        );
        Ok(())
    }

    // Both directories must already be locked and their contents verified.
    pub(super) fn swap(&self, target: &str, staged: &str) -> Result<()> {
        self.validate()?;
        renameat_with(
            &self.project,
            target,
            &self.recovery,
            staged,
            RenameFlags::EXCHANGE,
        )?;
        self.project.sync_all()?;
        self.recovery.sync_all()?;
        Ok(())
    }

    // Caller holds both advisory locks and has verified the input. Recheck
    // both paths immediately before and after the same-volume exchange.
    pub(super) fn exchange(
        &self,
        undo: bool,
        local: &[u8],
        backup: &[u8],
        seal: &[u8],
        unchanged: impl Fn() -> bool,
    ) -> Result<()> {
        if !undo {
            create(&self.recovery, COPY, backup)?;
            create(&self.recovery, SEAL, seal)?;
            self.recovery.sync_all()?;
        }
        ensure!(unchanged(), INVALID);
        self.verify(local, backup, seal)?;
        self.swap(self.file, COPY)?;
        self.verify(backup, local, seal)?;
        ensure!(unchanged(), INVALID);
        Ok(())
    }
}
