//! Read-only check for the two optional devkey-tunnel login items. System
//! mode also runs in the *login user's* GUI domain. Never read the plist,
//! enumerate other services or capture launchctl's potentially private output.
use std::{
    ffi::{CStr, OsStr},
    fs,
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Login {
    pub file: Option<bool>,
    pub loaded: Option<bool>,
}

impl Login {
    pub fn clear(self) -> bool {
        self.file == Some(false) && self.loaded == Some(false)
    }
}

fn label(system: bool) -> &'static str {
    if system {
        "dev.devkey.tunnel.system"
    } else {
        "dev.devkey.tunnel.preview"
    }
}

// Use the account directory, independent of HOME and DEVKEY_HOME. Neither
// a private test directory nor a system policy directory is the login home.
fn account_home(uid: u32) -> Option<PathBuf> {
    let mut data = vec![0u8; 65536];
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    // SAFETY: both output pointers are valid, the buffer stays alive until
    // pw_dir is copied, and the initialized record is used only on success.
    unsafe {
        if libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            data.as_mut_ptr().cast(),
            data.len(),
            &mut found,
        ) != 0
            || found != entry.as_mut_ptr()
        {
            return None;
        }
        let record = entry.assume_init();
        if record.pw_uid != uid || record.pw_dir.is_null() {
            return None;
        }
        Some(PathBuf::from(OsStr::from_bytes(
            CStr::from_ptr(record.pw_dir).to_bytes(),
        )))
    }
}

fn file(home: &Path, system: bool) -> Option<bool> {
    if !home.is_absolute()
        || home.parent().is_none()
        || home.canonicalize().ok()?.as_os_str() != home.as_os_str()
        || !fs::symlink_metadata(home).ok()?.is_dir()
    {
        return None;
    }
    let mut path = home.to_owned();
    for dir in ["Library", "LaunchAgents"] {
        path.push(dir);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => (),
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(false),
            _ => return None,
        }
    }
    // Any entry, even a dangling symlink, requires inspection.
    match fs::symlink_metadata(path.join(format!("{}.plist", label(system)))) {
        Ok(_) => Some(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Some(false),
        _ => None,
    }
}

fn command(target: &str) -> Command {
    let mut cmd = Command::new("/bin/launchctl");
    cmd.env_clear()
        .current_dir("/")
        .args(["print", target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

fn print_status(target: &str) -> Option<i32> {
    let mut child = command(target).spawn().ok()?;
    for _ in 0..40 {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

fn loaded(uid: u32, system: bool, mut print: impl FnMut(&str) -> Option<i32>) -> Option<bool> {
    let domain = format!("gui/{uid}");
    match print(&format!("{domain}/{}", label(system))) {
        Some(0) => Some(true),
        // launchctl's "Could not find service" is useful only in a GUI
        // domain we can independently query. Other exits stay inconclusive.
        Some(113) if print(&domain) == Some(0) => Some(false),
        _ => None,
    }
}

pub fn inspect(system: bool) -> Login {
    // SAFETY: the uid getters have no arguments or preconditions.
    let (uid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
    if !cfg!(target_os = "macos") || uid == 0 || uid != euid {
        return Login::default();
    }
    Login {
        file: account_home(uid).and_then(|home| file(&home, system)),
        loaded: loaded(uid, system, print_status),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn only_confirmed_absence_in_the_login_domain_counts() {
        for system in [true, false] {
            for (exit, domain, result) in [
                (Some(0), None, Some(true)),
                (Some(113), Some(0), Some(false)),
                (Some(113), Some(113), None),
                (Some(113), None, None),
                (Some(125), Some(0), None),
                (Some(1), Some(0), None),
                (None, Some(0), None),
            ] {
                let mut calls = Vec::new();
                let actual = loaded(501, system, |target| {
                    calls.push(target.to_owned());
                    let cmd = command(target);
                    assert_eq!(cmd.get_program(), "/bin/launchctl");
                    assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["print", target]);
                    assert_eq!(cmd.get_current_dir(), Some(Path::new("/")));
                    if calls.len() == 1 { exit } else { domain }
                });
                assert_eq!(result, actual);
                let mode = if system { "system" } else { "preview" };
                let mut expected = vec![format!("gui/501/dev.devkey.tunnel.{mode}")];
                if exit == Some(113) {
                    expected.push("gui/501".into());
                }
                assert_eq!(calls, expected);
            }
        }
        for file in [None, Some(true), Some(false)] {
            for loaded in [None, Some(true), Some(false)] {
                assert_eq!(
                    Login { file, loaded }.clear(),
                    (file, loaded) == (Some(false), Some(false))
                );
            }
        }
    }

    #[test]
    fn file_check_is_mode_specific_and_never_follows_links() {
        struct Lab(PathBuf);
        impl Drop for Lab {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let path = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("dk-login-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let _lab = Lab(path.clone());
        assert_eq!(file(Path::new("relative"), false), None);
        assert_eq!(file(&path, false), Some(false));
        let library = path.join("Library");
        let jobs = library.join("LaunchAgents");
        fs::create_dir(&library).unwrap();
        symlink(&path, &jobs).unwrap();
        assert_eq!(file(&path, true), None);
        fs::remove_file(&jobs).unwrap();
        fs::create_dir(&jobs).unwrap();
        let preview = jobs.join("dev.devkey.tunnel.preview.plist");
        symlink("missing", &preview).unwrap();
        assert_eq!(file(&path, false), Some(true));
        assert_eq!(file(&path, true), Some(false));
        let system = jobs.join("dev.devkey.tunnel.system.plist");
        fs::write(&system, [0xff, 0x00]).unwrap();
        assert_eq!(file(&path, true), Some(true));
        assert_eq!(fs::read(system).unwrap(), [0xff, 0x00]);
        assert_eq!(fs::read_link(preview).unwrap(), Path::new("missing"));
    }
}
