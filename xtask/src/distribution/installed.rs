//! Compare content across copies. System releases and user previews have
//! separate custody checks. Never execute the application under review.
pub mod preview;
use super::{inspect, signatures};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

const APP: &str = "/Applications/DevKey.app";
const ADMIN: u32 = 80;

#[derive(Debug, PartialEq)]
struct Stamp {
    device: u64,
    inode: u64,
    user: u32,
    group: u32,
    mode: u32,
    len: u64,
    links: u64,
    change: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            user: meta.uid(),
            group: meta.gid(),
            mode: meta.mode(),
            len: meta.len(),
            links: meta.nlink(),
            change: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

fn custody(m: &Stamp, applications: bool) -> Result<()> {
    ensure!(m.user == 0, "expected root ownership");
    // /Applications is normally writable by the system admin group. The
    // app itself and every item it contains must be writable only by root.
    ensure!(
        m.mode & 0o6002 == 0 && (m.mode & 0o020 == 0 || (applications && m.group == ADMIN)),
        "unexpected write or special permissions"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn check_acl(file: &File) -> Result<()> {
    use std::{ffi::c_void, os::fd::AsRawFd, ptr};
    // Darwin <sys/acl.h>. acl_get_fd reads the extended ACL on this open
    // descriptor. With no ACL, FILESEC_ACL returns ENOENT, not an empty ACL.
    unsafe extern "C" {
        fn acl_get_fd(fd: libc::c_int) -> *mut c_void;
        fn acl_get_entry(
            acl: *mut c_void,
            index: libc::c_int,
            entry: *mut *mut c_void,
        ) -> libc::c_int;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut libc::c_int) -> libc::c_int;
        fn acl_free(acl: *mut c_void) -> libc::c_int;
    }
    struct Acl(*mut c_void);
    impl Drop for Acl {
        fn drop(&mut self) {
            // SAFETY: sole owner of a non-null result of acl_get_fd.
            unsafe {
                acl_free(self.0);
            }
        }
    }
    // SAFETY: file remains borrowed for the entire inspection.
    let raw = unsafe { acl_get_fd(file.as_raw_fd()) };
    if raw.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOENT) {
            return Ok(());
        }
        return Err(error).context("cannot read extended ACL");
    }
    let acl = Acl(raw);
    const ACL_EXTENDED_DENY: libc::c_int = 2;
    // Darwin uses zero-based entry indices and EINVAL at end of list.
    // Reject all allow entries rather than guessing effective group membership.
    for index in 0..=256 {
        let mut entry = ptr::null_mut();
        // SAFETY: the ACL is live, entry points to a writable pointer.
        if unsafe { acl_get_entry(acl.0, index, &mut entry) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EINVAL) {
                return Ok(());
            }
            return Err(error).context("cannot enumerate extended ACL");
        }
        let mut tag = 0;
        // SAFETY: a successful lookup returned an entry owned by this ACL.
        ensure!(
            !entry.is_null() && unsafe { acl_get_tag_type(entry, &mut tag) } == 0,
            "cannot inspect extended ACL entry"
        );
        ensure!(
            tag == ACL_EXTENDED_DENY,
            "extended ACL grants access or has an unknown entry"
        );
    }
    anyhow::bail!("unexpected extended ACL length")
}

#[cfg(not(target_os = "macos"))]
fn check_acl(_: &File) -> Result<()> {
    anyhow::bail!("installed ACL checks require macOS")
}

fn open_checked(path: &Path, meta: &Metadata, installed: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let stamp = Stamp::from(meta);
    ensure!(
        stamp == Stamp::from(&file.metadata()?),
        "item changed while opening"
    );
    if installed {
        custody(&stamp, path == Path::new("/Applications"))?;
        check_acl(&file)?;
    }
    Ok(file)
}

#[derive(PartialEq)]
struct Snapshot {
    installed_parents: Vec<(u64, u64)>,
    items: BTreeMap<PathBuf, Stamp>,
    fingerprint: String,
    without_ticket: String,
}

fn snapshot(app: &Path, installed: bool) -> Result<Snapshot> {
    let mut installed_parents = Vec::new();
    if installed {
        ensure!(app == Path::new(APP), "unexpected installation path");
        for path in [Path::new("/"), Path::new("/Applications")] {
            let meta = fs::symlink_metadata(path)?;
            ensure!(meta.is_dir(), "expected real directory {}", path.display());
            open_checked(path, &meta, true).with_context(|| format!("check {}", path.display()))?;
            installed_parents.push((meta.dev(), meta.ino()));
        }
    }
    bundle_snapshot(app, true, installed_parents, |path, meta| {
        open_checked(path, meta, installed)
    })
}

fn bundle_snapshot(
    app: &Path,
    release: bool,
    installed_parents: Vec<(u64, u64)>,
    open: impl Fn(&Path, &Metadata) -> Result<File>,
) -> Result<Snapshot> {
    let mut items = BTreeMap::new();
    let mut hashes = BTreeMap::new();
    inspect(app, release, release, |relative, path, meta| {
        let mut file = open(path, meta).with_context(|| format!("check {}", path.display()))?;
        if meta.is_file() {
            let mut digest = Sha256::new();
            ensure!(
                io::copy(&mut file, &mut digest)? == meta.len(),
                "file length changed"
            );
            hashes.insert(relative.to_owned(), digest.finalize());
        }
        let stamp = Stamp::from(meta);
        ensure!(
            stamp == Stamp::from(&file.metadata()?),
            "item changed during inspection"
        );
        ensure!(
            items.insert(relative.to_owned(), stamp).is_none(),
            "duplicate item"
        );
        Ok(())
    })?;
    // Only the sorted, length-prefixed relative paths and file digests travel
    // across copies. Ownership, identity and ctime are checked per location.
    // The stapler can add a ticket, but cannot replace the reviewed code.
    let fingerprint = |with_ticket: bool| {
        let mut digest = Sha256::new();
        if release {
            digest.update(b"DevKey release bundle v1\0");
        } else {
            digest.update(b"DevKey local preview v1\0");
        }
        for (path, hash) in &hashes {
            if !with_ticket && path == Path::new(super::TICKET) {
                continue;
            }
            let raw = path.as_os_str().as_bytes();
            digest.update((raw.len() as u64).to_be_bytes());
            digest.update(raw);
            digest.update(hash);
        }
        format!("{:x}", digest.finalize())
    };
    Ok(Snapshot {
        installed_parents,
        items,
        fingerprint: fingerprint(true),
        without_ticket: fingerprint(false),
    })
}

fn verify(
    app: &Path,
    installed: bool,
    expected: Option<&str>,
    assess: impl FnOnce() -> Result<()>,
) -> Result<String> {
    Ok(verify_snapshot(app, installed, expected, assess)?.fingerprint)
}

fn verify_snapshot(
    app: &Path,
    installed: bool,
    expected: Option<&str>,
    assess: impl FnOnce() -> Result<()>,
) -> Result<Snapshot> {
    let before = snapshot(app, installed)?;
    if let Some(pin) = expected {
        ensure!(
            pin == before.fingerprint,
            "installed application differs from the reviewed bundle"
        );
    }
    assess()?;
    ensure!(
        snapshot(app, installed)? == before,
        "application changed during signature verification"
    );
    Ok(before)
}

pub(super) fn after_stapling(app: &Path, team: &str, candidate: &str) -> Result<String> {
    let checked = verify_snapshot(app, false, None, || signatures(app, Some(team), true))?;
    ensure!(
        checked.without_ticket == candidate,
        "stapled content differs from reviewed candidate"
    );
    Ok(checked.fingerprint)
}

pub fn candidate(app: &Path, team: &str) -> Result<String> {
    verify(app, false, None, || super::check(app, Some(team), false))
}

pub fn downloaded(app: &Path, team: &str) -> Result<String> {
    verify(app, false, None, || signatures(app, Some(team), true))
}

pub fn check(team: &str) -> Result<()> {
    let expected = env::var_os("DEVKEY_BUNDLE_SHA256")
        .map(|v| {
            v.into_string()
                .map_err(|_| anyhow::anyhow!("invalid bundle digest"))
        })
        .transpose()?;
    if let Some(v) = &expected {
        ensure!(
            v.len() == 64
                && v.bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "expected DEVKEY_BUNDLE_SHA256 in lowercase hex"
        );
    }
    let app = Path::new(APP);
    let digest = verify(app, true, expected.as_deref(), || {
        signatures(app, Some(team), true)
    })?;
    println!(
        "mac-installed-check passed for {APP}\nbundle-sha256 {digest}\nreviewed-digest {}",
        if expected.is_some() {
            "matched"
        } else {
            "not supplied"
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{HELPER, TICKET, tests::fixture};
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn installed_custody_requires_root_and_limits_admin_writes_to_applications() {
        let mut m = Stamp::from(&fs::metadata(".").unwrap());
        for user in [0, 501] {
            for group in [0, 20, ADMIN] {
                for applications in [false, true] {
                    for bits in 0..=0o7777 {
                        m.user = user;
                        m.group = group;
                        m.mode = bits;
                        let expected = user == 0
                            && bits & 0o6000 == 0
                            && bits & 2 == 0
                            && (bits & 0o020 == 0 || applications && group == 80);
                        assert_eq!(custody(&m, applications).is_ok(), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn bundle_digest_pins_exact_release_bytes_and_ignores_copy_metadata() -> Result<()> {
        fixture(true, |app| {
            let helper = app.join(HELPER);
            let digest = verify(app, false, None, || Ok(()))?;
            assert_eq!(digest.len(), 64);
            let old = fs::read(&helper)?;
            fs::remove_file(&helper)?;
            fs::write(&helper, &old)?;
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o555))?;
            assert_eq!(verify(app, false, Some(&digest), || Ok(()))?, digest);
            fs::write(app.join(TICKET), b"dummy ticket")?;
            let stapled = verify(app, false, None, || Ok(()))?;
            assert_ne!(stapled, digest);
            assert_eq!(snapshot(app, false)?.without_ticket, digest);
            assert!(
                verify(app, false, Some(&digest), || panic!(
                    "assessment ran despite wrong fingerprint"
                ))
                .is_err()
            );
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o755))?;
            let mut changed = old;
            changed[8] ^= 1;
            fs::write(&helper, changed)?;
            assert_ne!(snapshot(app, false)?.without_ticket, digest);
            assert!(verify(app, false, Some(&stapled), || panic!("wrong helper")).is_err());
            assert!(verify(app, false, None, || anyhow::bail!("rejected by platform")).is_err());
            Ok(())
        })
    }

    #[test]
    fn verification_rejects_replacement_during_assessment_and_other_install_paths() -> Result<()> {
        fixture(true, |app| {
            assert!(verify(app, true, None, || panic!("untrusted installation path")).is_err());
            let helper = app.join(HELPER);
            for case in ["replaced", "permissions", "extra", "ticket"] {
                let new = app.with_file_name("next");
                let err = verify(app, false, None, || {
                    match case {
                        "replaced" => {
                            fs::copy(&helper, &new)?;
                            fs::rename(&new, &helper)?;
                        }
                        "permissions" => {
                            fs::set_permissions(&helper, fs::Permissions::from_mode(0o555))?
                        }
                        "extra" => fs::write(app.join("added"), b"extra")?,
                        "ticket" => fs::write(app.join(TICKET), b"different ticket")?,
                        _ => unreachable!(),
                    };
                    Ok(())
                })
                .unwrap_err();
                if case == "extra" {
                    fs::remove_file(app.join("added"))?;
                } else {
                    assert!(
                        err.to_string().contains("changed during signature"),
                        "{err}"
                    );
                }
            }
            Ok(())
        })?;
        fixture(false, |app| {
            assert!(
                verify(app, false, None, || panic!(
                    "preview must fail before verification"
                ))
                .is_err()
            );
            Ok(())
        })
    }

    #[test]
    fn no_follow_open_rejects_stale_file_identity_and_links() -> Result<()> {
        fixture(true, |app| {
            let helper = app.join(HELPER);
            let original = fs::symlink_metadata(&helper)?;
            let other = app.join("other");
            fs::copy(&helper, &other)?;
            assert!(open_checked(&other, &original, false).is_err());
            fs::remove_file(&other)?;
            std::os::unix::fs::symlink(&helper, &other)?;
            assert!(open_checked(&other, &original, false).is_err());
            Ok(())
        })
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn darwin_descriptor_acl_checks_absent_deny_and_later_allow() -> Result<()> {
        // Alter ACLs only on a new inert file under the test fixture.
        fixture(true, |app| {
            let path = app.join("acl-test");
            let file = File::create_new(&path)?;
            check_acl(&file)?;
            let add = |rule: &str| {
                crate::run(
                    std::process::Command::new("/bin/chmod")
                        .args(["+a", rule])
                        .arg(&path),
                )
            };
            add("everyone deny execute")?;
            check_acl(&file)?;
            add("everyone allow read")?;
            assert!(
                check_acl(&file)
                    .unwrap_err()
                    .to_string()
                    .contains("grants access")
            );
            Ok(())
        })
    }
}
