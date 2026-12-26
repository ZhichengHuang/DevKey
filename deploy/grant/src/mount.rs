//! A separate private device-key volume for a pinned cloud client.
//! Keep both directories open so replacement between MCP calls fails closed.
//! Requires trusted, exclusive storage. POSIX modes do not isolate same-UID code.
use super::*;
use std::{
    fs::File,
    os::fd::{AsRawFd, FromRawFd},
};

pub(super) struct Mount<'a> {
    path: &'a Path,
    state: File,
    keys: File,
}

fn open_dir(path: &Path) -> Result<File> {
    directory(path, false)?;
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| INVALID)
}

fn check_dir(path: &Path, held: &File, mode: u32) -> Result<()> {
    let actual = open_dir(path)?.metadata().map_err(|_| INVALID)?;
    let expected = held.metadata().map_err(|_| INVALID)?;
    if (actual.dev(), actual.ino()) != (expected.dev(), expected.ino())
        || actual.mode() & 0o7777 != mode
        || actual.uid() != unsafe { libc::geteuid() }
    {
        return Err(INVALID);
    }
    Ok(())
}

impl<'a> Mount<'a> {
    pub(super) fn new(dir: &Path, path: &'a Path) -> Result<Self> {
        if path.starts_with(dir) || dir.starts_with(path) {
            return Err(INVALID);
        }
        Ok(Self {
            path,
            state: open_dir(dir)?,
            keys: open_dir(path)?,
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.path
    }

    fn key(&self, dir: &Path) -> Result<Zeroizing<Vec<u8>>> {
        check_dir(dir, &self.state, 0o700)?;
        check_dir(self.path, &self.keys, 0o500)?;
        // Even dangling links and unreadable entries are conflicting sources.
        if !matches!(dir.join("client.key").symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
        {
            return Err(INVALID);
        }
        let mut entries = fs::read_dir(self.path).map_err(|_| INVALID)?;
        if entries
            .next()
            .and_then(|entry| entry.ok())
            .is_none_or(|e| e.file_name() != "client.key")
            || entries.next().is_some()
        {
            return Err(INVALID);
        }
        // SAFETY: the directory descriptor stays live throughout openat and
        // the fixed filename is NUL terminated. Never create or modify files.
        let fd = unsafe {
            libc::openat(
                self.keys.as_raw_fd(),
                c"client.key".as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(INVALID);
        }
        // SAFETY: the successful openat returned a new owned descriptor.
        let input = unsafe { File::from_raw_fd(fd) };
        let meta = input.metadata().map_err(|_| INVALID)?;
        if meta.mode() & 0o7777 != 0o400 || meta.len() != 32 {
            return Err(INVALID);
        }
        private_bytes(input)
    }
}

pub(super) fn identity(
    dir: &Path,
    mount: Option<&Mount<'_>>,
    pin: &str,
) -> Result<(Profile, SigningKey)> {
    let (profile, key) = match mount {
        Some(m) => m.key(dir).and_then(|bytes| profile_and_key(dir, &bytes)),
        None => existing(dir),
    }
    .map_err(|_| cloud_setup::CHANGED)?;
    cloud_setup::verify(&profile, &key, pin).map_err(|_| cloud_setup::CHANGED)?;
    // A damaged or foreign journal must fail before even a health probe,
    // regardless of which directory holds the device key.
    read::catalog::verify_record(dir, &profile, &key)?;
    Ok((profile, key))
}
