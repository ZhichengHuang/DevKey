//! Opt-in observation of the default *file* keychain. Pin the actual
//! Security.framework selection, never guess a path from HOME or a label.
use super::{
    SigningProbe,
    keychain::{Keychain, State},
};

#[cfg(target_os = "macos")]
fn current() -> Option<Keychain> {
    use core_foundation::base::TCFType;
    use security_framework::os::macos::keychain::SecKeychain;
    use std::{
        ffi::{OsStr, c_char, c_void},
        os::unix::ffi::OsStrExt,
        path::Path,
    };

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainGetPath(chain: *const c_void, length: *mut u32, path: *mut c_char) -> i32;
    }
    let _guard = if SecKeychain::user_interaction_allowed().ok()? {
        Some(SecKeychain::disable_user_interaction().ok()?)
    } else {
        None
    };
    let chain = SecKeychain::default().ok()?;
    let raw = chain.as_CFTypeRef();
    if raw.is_null() {
        return None;
    }
    let mut buf = [0u8; libc::PATH_MAX as usize + 1];
    let mut len = buf.len() as u32;
    // SAFETY: chain owns the reference, buf has len writable bytes and
    // len stays alive across the call. The path never leaves the process.
    if unsafe { SecKeychainGetPath(raw, &mut len, buf.as_mut_ptr().cast()) } != 0 {
        return None;
    }
    let bytes = buf.get(..len as usize)?;
    let path = Path::new(OsStr::from_bytes(bytes.strip_suffix(&[0]).unwrap_or(bytes)));
    Keychain::resolve(None, Some(path)).ok()
}

#[cfg(not(target_os = "macos"))]
fn current() -> Option<Keychain> {
    None
}

pub(super) fn pin() -> SigningProbe {
    SigningProbe(current())
}

pub(super) fn read(probe: &mut SigningProbe) -> State {
    observe(probe, current, SigningProbe::read)
}

// Both lookups must still select the original, private, user-owned file.
// A changed or missing selection terminates observation, even if restored.
fn observe(
    probe: &mut SigningProbe,
    mut selected: impl FnMut() -> Option<Keychain>,
    inspect: impl FnOnce(&mut SigningProbe) -> State,
) -> State {
    if probe.0.as_ref().is_some_and(|k| k.0.is_some()) && selected() == probe.0 {
        let state = inspect(probe);
        if matches!(state, State::Locked | State::Unlocked) && selected() == probe.0 {
            return state;
        }
    }
    probe.0 = None;
    State::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn changed_default_before_or_after_sampling_never_rebinds() {
        let dir = std::env::temp_dir().join(format!("default-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        for name in ["original", "other"] {
            let file = dir.join(name);
            fs::write(&file, b"").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let resolve = |name| Keychain::resolve(None, Some(&dir.join(name))).ok();
        let original = || resolve("original");
        let mut probe = SigningProbe(original());
        assert!(probe.0.is_some());
        for state in [State::Locked, State::Unlocked] {
            assert_eq!(observe(&mut probe, original, |_| state), state);
        }
        for replacement in [None, resolve("other")] {
            let mut probe = SigningProbe(original());
            let mut selection = [original(), replacement].into_iter();
            assert_eq!(
                observe(
                    &mut probe,
                    || selection.next().unwrap(),
                    |_| State::Unlocked
                ),
                State::Unavailable
            );
            assert_eq!(
                observe(&mut probe, original, |_| panic!("rebound")),
                State::Unavailable
            );
        }
        assert_eq!(
            observe(&mut probe, || resolve("other"), |_| panic!("wrong file")),
            State::Unavailable
        );
        let mut probe = SigningProbe(original());
        fs::rename(dir.join("other"), dir.join("original")).unwrap();
        assert_eq!(
            observe(&mut probe, original, |_| panic!("replaced")),
            State::Unavailable
        );
        let mut probe = SigningProbe(original());
        fs::set_permissions(dir.join("original"), fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            observe(&mut probe, original, |_| panic!("permissions")),
            State::Unavailable
        );
        fs::remove_file(dir.join("original")).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
