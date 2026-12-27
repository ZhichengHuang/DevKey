//! First install and reversible preview maintenance. No prebuilt input, privileged jobs, service registration,
//! automatic launch, or replacement of a previous application.
pub mod maintenance;
use super::{bundle_snapshot, open_checked, signatures};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    ffi::{CStr, OsStr},
    fs::{self, File, Metadata},
    io::{self, ErrorKind},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
};

const NAME: &str = "DevKey.app";

fn account() -> Result<(PathBuf, u32)> {
    // Use the account directory, never a caller-supplied install destination.
    let uid = unsafe { libc::getuid() };
    ensure!(
        uid != 0 && uid == unsafe { libc::geteuid() },
        "run as your normal login user without sudo"
    );
    let mut data = vec![0u8; 65536];
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    // SAFETY: all buffers remain live until pw_dir has been copied. Read the
    // record only on success and when the pointer matches the provided storage.
    let home = unsafe {
        let rc = libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            data.as_mut_ptr().cast(),
            data.len(),
            &mut found,
        );
        ensure!(
            rc == 0 && found == entry.as_mut_ptr(),
            "cannot resolve login account"
        );
        let user = entry.assume_init();
        ensure!(
            user.pw_uid == uid && !user.pw_dir.is_null(),
            "invalid login account"
        );
        PathBuf::from(OsStr::from_bytes(CStr::from_ptr(user.pw_dir).to_bytes()))
    };
    ensure!(
        env::var_os("HOME").as_deref() == Some(home.as_os_str()),
        "HOME does not match your login account"
    );
    Ok((home, uid))
}

fn owned(path: &Path, meta: &Metadata, uid: u32) -> Result<File> {
    ensure!(
        meta.uid() == uid && meta.mode() & 0o6022 == 0,
        "unexpected owner or writable permissions"
    );
    let f = open_checked(path, meta, false)?;
    #[cfg(target_os = "macos")]
    super::check_acl(&f)?;
    Ok(f)
}

fn directory(path: &Path, uid: u32) -> Result<File> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_dir()
            && path.is_absolute()
            && path.parent().is_some()
            && path.canonicalize()?.as_os_str() == path.as_os_str(),
        "expected a real account directory without links"
    );
    owned(path, &m, uid)
}

fn same_directory(path: &Path, original: &File, uid: u32) -> Result<()> {
    let a = original.metadata()?;
    let b = directory(path, uid)?.metadata()?;
    ensure!(
        (a.dev(), a.ino()) == (b.dev(), b.ino()),
        "installation directory changed"
    );
    Ok(())
}

fn absent(path: &Path) -> Result<()> {
    match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => anyhow::bail!("{} exists; no replacement performed", path.display()),
    }
}

fn verify(
    app: &Path,
    uid: u32,
    expected: Option<&str>,
    assess: impl FnOnce() -> Result<()>,
) -> Result<String> {
    let snapshot = || bundle_snapshot(app, false, Vec::new(), |path, meta| owned(path, meta, uid));
    let before = snapshot()?;
    if let Some(expected) = expected {
        ensure!(
            before.fingerprint == expected,
            "preview differs from installation receipt"
        );
    }
    assess()?;
    ensure!(snapshot()? == before, "preview changed during verification");
    Ok(before.fingerprint)
}

// Both descriptors are held open. Do not emulate exclusive rename with a
// check followed by ordinary rename: an empty directory could be replaced.
fn publish(source: &File, destination: &File) -> io::Result<()> {
    let name = c"DevKey.app".as_ptr();
    #[cfg(target_os = "macos")]
    let rc = unsafe {
        libc::renameatx_np(
            source.as_raw_fd(),
            name,
            destination.as_raw_fd(),
            name,
            libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::renameat2(
            source.as_raw_fd(),
            name,
            destination.as_raw_fd(),
            name,
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let rc: i32 = return Err(io::ErrorKind::Unsupported.into());
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn first_install(
    home: &Path,
    uid: u32,
    build: impl FnOnce(&Path) -> Result<()>,
    assess: impl Fn(&Path) -> Result<()>,
) -> Result<String> {
    let account = directory(home, uid).context("check your login home directory")?;
    let path = home.join("Applications");
    match fs::DirBuilder::new().mode(0o700).create(&path) {
        Ok(()) => (),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    let apps =
        directory(&path, uid).context("check ~/Applications ownership, permissions and ACL")?;
    let dest = path.join(NAME);
    absent(&dest)?;
    let unchanged = || -> Result<()> {
        same_directory(home, &account, uid)?;
        same_directory(&path, &apps, uid)
    };
    crate::prebuild::staging::temporary_in(&path, |dir| {
        let staging = directory(dir, uid)?;
        build(dir)?;
        unchanged()?;
        same_directory(dir, &staging, uid)?;
        let source = dir.join(NAME);
        let pin = verify(&source, uid, None, || assess(&source))?;
        unchanged()?;
        same_directory(dir, &staging, uid)?;
        publish(&staging, &apps)
            .context("cannot install preview without replacing an existing item")?;
        // Leave an unexpected destination alone. Never retry, replace or
        // remove a published app if the last check fails.
        (|| {
            unchanged()?;
            let digest = verify(&dest, uid, Some(&pin), || assess(&dest))?;
            unchanged()?;
            Ok::<_, anyhow::Error>(digest)
        })()
        .context("preview was moved but could not be verified; do not open it")
    })
}

pub fn install(root: &Path) -> Result<()> {
    let (home, uid) = account()?;
    ensure!(
        env::var_os("DEVKEY_HOME").is_none(),
        "unset DEVKEY_HOME before installing"
    );
    absent(Path::new("/Applications/DevKey.app"))?;
    ensure!(
        crate::preflight::check("preview")?["passed"] == true,
        "run preflight preview to check this Mac"
    );
    let pin = first_install(
        &home,
        uid,
        |dir| {
            crate::signed_mac(root, dir, false)?;
            absent(Path::new("/Applications/DevKey.app"))
        },
        |app| signatures(app, None, false),
    )?;
    println!(
        "Installed local ad hoc preview at ~/Applications/DevKey.app\npreview-sha256 {pin}\nNot launched. No services registered."
    );
    Ok(())
}

fn valid_pin(pin: &str) -> Result<()> {
    ensure!(
        pin.len() == 64
            && pin
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "expected 64 lowercase hex characters from preview-sha256"
    );
    Ok(())
}

pub fn check(pin: &str) -> Result<()> {
    valid_pin(pin)?;
    let (home, uid) = account()?;
    directory(&home, uid)?;
    let path = home.join("Applications");
    let apps = directory(&path, uid)?;
    let app = path.join(NAME);
    verify(&app, uid, Some(pin), || signatures(&app, None, false))?;
    same_directory(&path, &apps, uid)?;
    println!(
        "mac-preview-installed-check passed for ~/Applications/DevKey.app\npreview-sha256 {pin}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::distribution::{HELPER, tests::fixture};
    use crate::prebuild::staging::temporary;
    use std::{
        cell::Cell,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn uid() -> u32 {
        unsafe { libc::geteuid() }
    }

    pub(super) fn bundle(dir: &Path) -> Result<()> {
        fixture(false, |app| {
            fs::rename(app, dir.join(NAME))?;
            Ok(())
        })
    }

    #[test]
    fn preview_installs_once_checks_both_locations_and_detects_drift() -> Result<()> {
        temporary(|home| {
            let apps = home.join("Applications");
            let dest = apps.join(NAME);
            let count = Cell::new(0);
            let pin = first_install(home, uid(), bundle, |app| {
                count.set(count.get() + 1);
                assert_eq!(app == dest, count.get() == 2);
                assert!(!app.join("Contents/Library/LaunchDaemons").exists());
                Ok(())
            })?;
            assert_eq!(count.get(), 2);
            assert_eq!(pin.len(), 64);
            assert_eq!(fs::read_dir(&apps)?.count(), 1);
            assert_eq!(verify(&dest, uid(), Some(&pin), || Ok(()))?, pin);
            assert!(
                first_install(
                    home,
                    uid(),
                    |_| panic!("duplicate build"),
                    |_| unreachable!()
                )
                .is_err()
            );
            let helper = dest.join(HELPER);
            let mut changed = fs::read(&helper)?;
            changed.push(1);
            fs::write(&helper, changed)?;
            assert!(verify(&dest, uid(), Some(&pin), || unreachable!()).is_err());
            assert!(!home.join(".devkey").exists());
            Ok(())
        })
    }

    #[test]
    fn preview_never_overwrites_late_targets_or_follows_links() -> Result<()> {
        temporary(|home| {
            let apps = home.join("Applications");
            let elsewhere = home.join("other");
            fs::create_dir(&elsewhere)?;
            symlink(&elsewhere, &apps)?;
            assert!(first_install(home, uid(), |_| unreachable!(), |_| unreachable!()).is_err());
            assert_eq!(fs::read_dir(&elsewhere)?.count(), 0);
            fs::remove_file(&apps)?;
            fs::create_dir(&apps)?;
            let dest = apps.join(NAME);
            symlink("missing", &dest)?;
            assert!(first_install(home, uid(), |_| unreachable!(), |_| unreachable!()).is_err());
            assert!(dest.is_symlink());
            fs::remove_file(&dest)?;
            // An empty directory is replaceable by ordinary Unix rename.
            let inode = Cell::new(None);
            let r = first_install(home, uid(), bundle, |_| {
                fs::create_dir(&dest)?;
                inode.set(Some(dest.metadata()?.ino()));
                Ok(())
            });
            assert!(r.is_err());
            assert_eq!(inode.get(), Some(dest.metadata()?.ino()));
            assert_eq!(fs::read_dir(&dest)?.count(), 0);
            assert_eq!(fs::read_dir(&apps)?.count(), 1);
            Ok(())
        })
    }

    #[test]
    fn preview_rejects_unsafe_parents_build_errors_and_signature_changes() -> Result<()> {
        temporary(|home| {
            let apps = home.join("Applications");
            fs::create_dir(&apps)?;
            fs::set_permissions(&apps, fs::Permissions::from_mode(0o777))?;
            assert!(first_install(home, uid(), |_| unreachable!(), |_| unreachable!()).is_err());
            fs::set_permissions(&apps, fs::Permissions::from_mode(0o700))?;
            assert!(
                first_install(
                    home,
                    uid(),
                    |dir| {
                        fs::create_dir(dir.join(NAME))?;
                        anyhow::bail!("incomplete build")
                    },
                    |_| unreachable!()
                )
                .is_err()
            );
            assert!(
                first_install(home, uid(), bundle, |_| anyhow::bail!("bad signature")).is_err()
            );
            assert!(
                first_install(home, uid(), bundle, |app| {
                    fs::write(
                        app.join("Contents/_CodeSignature/CodeResources"),
                        b"changed",
                    )?;
                    Ok(())
                })
                .is_err()
            );
            assert!(
                first_install(
                    home,
                    uid(),
                    |dir| {
                        fixture(true, |app| {
                            fs::rename(app, dir.join(NAME))?;
                            Ok(())
                        })
                    },
                    |_| unreachable!()
                )
                .is_err()
            );
            assert_eq!(fs::read_dir(&apps)?.count(), 0);
            Ok(())
        })
    }

    #[test]
    fn preview_post_install_error_never_deletes_published_app() -> Result<()> {
        temporary(|home| {
            let dest = home.join("Applications").join(NAME);
            let result = first_install(home, uid(), bundle, |app| {
                ensure!(app != dest, "verification failed after rename");
                Ok(())
            });
            assert!(result.unwrap_err().to_string().contains("do not open"));
            assert!(dest.join(HELPER).is_file());
            Ok(())
        })
    }
}
