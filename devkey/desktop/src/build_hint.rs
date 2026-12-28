//! Metadata only, in the ordinary-user desktop. Never use the signing
//! environment variable, search list, item API or an inferred file name.
#[allow(dead_code)]
#[path = "../../../xtask/src/signing/keychain.rs"]
mod keychain;
use keychain::{Keychain, State};
use std::{path::Path, sync::Mutex};

// Serialize Security.framework interaction guards even if an earlier worker
// is still returning from a read when the owner starts a new window.
static READING: Mutex<()> = Mutex::new(());

// Chosen locally in the macOS sheet. Keep the original private file
// identity pinned for the entire window, including the first sample.
// No fallback to Security.framework's default or an environment variable.
pub(super) struct Selected(Keychain);

impl Selected {
    pub(super) fn pin(path: &Path) -> Option<Self> {
        if path.extension()?.to_str()? != "keychain-db" {
            return None;
        }
        let file = Keychain::resolve(None, Some(path)).ok()?;
        file.check().ok()?;
        Some(Self(file))
    }

    pub(super) fn locked(&self) -> Option<bool> {
        let _guard = READING.try_lock().ok()?;
        match self.0.inspect().ok()? {
            State::Locked => Some(true),
            State::Unlocked => Some(false),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Probe(Option<Keychain>);

impl Probe {
    // Called only after a positive build-window acknowledgement. Any failure
    // ends the publisher, so no failed sample can rebind to a new file.
    pub(super) fn locked(&mut self) -> Option<bool> {
        let _guard = READING.try_lock().ok()?;
        self.sample(Keychain::current_default, |k| k.inspect().ok())
    }

    fn sample(
        &mut self,
        mut current: impl FnMut() -> Option<Keychain>,
        status: impl FnOnce(&Keychain) -> Option<State>,
    ) -> Option<bool> {
        let before = current()?;
        if before.0.is_none() || self.0.as_ref().is_some_and(|original| original != &before) {
            return None;
        }
        let original = self.0.get_or_insert(before);
        let locked = match status(original)? {
            State::Locked => true,
            State::Unlocked => false,
            _ => return None,
        };
        (current()?.eq(original)).then_some(locked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    // The CI driver supplies its own empty file and never changes which
    // keychain is the user's default. Exercise the production metadata API.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires disposable GitHub-hosted Mac keychain fixture"]
    fn hosted_empty_file_reports_real_lock_state() {
        use std::{env, path::PathBuf};
        assert_eq!(env::var("DEVKEY_CI_HOST").as_deref(), Ok("github-hosted"));
        assert_eq!(env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
        let path = PathBuf::from(env::var_os("DEVKEY_EMPTY_BUILD_FIXTURE").unwrap());
        let root = PathBuf::from(env::var_os("RUNNER_TEMP").unwrap())
            .canonicalize()
            .unwrap();
        assert!(path.starts_with(&root) && path.ends_with("Empty fixture.keychain-db"));
        let expected = match env::var("DEVKEY_EMPTY_BUILD_LOCK").as_deref() {
            Ok("locked") => true,
            Ok("unlocked") => false,
            _ => panic!("missing fixture state"),
        };
        let selected = Selected::pin(&path).unwrap();
        assert_eq!(selected.locked(), Some(expected));
        let mut probe = Probe::default();
        let resolve = || Keychain::resolve(None, Some(&path)).ok();
        for _ in 0..2 {
            assert_eq!(
                probe.sample(resolve, |key| key.inspect().ok()),
                Some(expected)
            );
        }
    }

    #[test]
    fn selected_file_requires_a_single_private_database_and_stops_on_replacement() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("selected-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("PRIVATE_CANARY.keychain-db");
        let link = dir.join("link.keychain-db");
        let make = |p: &Path| {
            fs::write(p, b"fixture").unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o600)).unwrap();
        };
        let wrong = dir.join("wrong.p12");
        make(&wrong);
        assert!(Selected::pin(&wrong).is_none());
        make(&path);
        symlink(&path, &link).unwrap();
        assert!(Selected::pin(&link).is_none());
        let selected = Selected::pin(&path).unwrap();
        fs::hard_link(&path, dir.join("alias")).unwrap();
        assert!(selected.0.check().is_err());
        assert!(Selected::pin(&path).is_none());
        fs::remove_file(dir.join("alias")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Selected::pin(&path).is_none());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let original = Selected::pin(&path).unwrap();
        fs::rename(&path, dir.join("before")).unwrap();
        make(&path);
        // inspect() must reject the changed inode before calling Security.
        assert_eq!(original.locked(), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn build_probe_requires_same_private_default_before_and_after_each_read() {
        let dir = std::env::temp_dir().join(format!("build-probe-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let make = |name: &str| {
            let path = dir.join(name);
            fs::write(&path, b"fixture").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            path
        };
        let a = make("a");
        let b = make("b");
        let original = || Keychain::resolve(None, Some(&a)).ok();
        let other = || Keychain::resolve(None, Some(&b)).ok();
        let mut probe = Probe::default();
        assert_eq!(probe.sample(original, |_| Some(State::Locked)), Some(true));
        assert_eq!(
            probe.sample(original, |_| Some(State::Unlocked)),
            Some(false)
        );
        assert_eq!(probe.sample(other, |_| unreachable!()), None);
        let mut selection = [original(), other()].into_iter();
        assert_eq!(
            probe.sample(|| selection.next().flatten(), |_| Some(State::Unlocked)),
            None
        );
        assert_eq!(probe.sample(original, |_| Some(State::Unavailable)), None);
        fs::set_permissions(&a, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(probe.sample(original, |_| unreachable!()), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
