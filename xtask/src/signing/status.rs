//! A metadata-only check on an explicitly selected file keychain.
//! Never consult the default keychain or attempt an unlock.
use super::File;

#[cfg(not(target_os = "macos"))]
pub(super) fn unlocked(_: &File) -> Option<bool> {
    None
}

#[cfg(target_os = "macos")]
pub(super) fn unlocked(file: &File) -> Option<bool> {
    with_verified(file, |_, unlocked| unlocked)
}

/// Scope a metadata read to the same verified Security.framework object,
/// while interactive prompts are disabled. The caller also pins the file
/// before and after the read with Keychain::state.
#[cfg(target_os = "macos")]
pub(crate) fn with_verified<T>(
    file: &File,
    read: impl FnOnce(&security_framework::os::macos::keychain::SecKeychain, bool) -> T,
) -> Option<T> {
    use core_foundation::base::TCFType;
    use security_framework::os::macos::keychain::SecKeychain;
    use std::{
        ffi::{OsStr, c_char, c_void},
        os::unix::{ffi::OsStrExt, fs::MetadataExt},
        path::Path,
    };

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainGetStatus(chain: *const c_void, status: *mut u32) -> i32;
        fn SecKeychainGetPath(chain: *const c_void, length: *mut u32, path: *mut c_char) -> i32;
    }
    // The guard restores interaction when dropped. Leave a process with
    // interaction already disabled alone. xtask runs signing serially.
    let _lock = super::INTERACTION.lock().ok()?;
    let _guard = if SecKeychain::user_interaction_allowed().ok()? {
        Some(SecKeychain::disable_user_interaction().ok()?)
    } else {
        None
    };
    let chain = SecKeychain::open(&file.path).ok()?;
    let raw = chain.as_CFTypeRef();
    if raw.is_null() {
        return None;
    }
    let mut buf = [0u8; libc::PATH_MAX as usize + 1];
    let mut length = buf.len() as u32;
    let mut status = 0u32;
    // SAFETY: chain owns the reference across both calls. The byte buffer
    // has length bytes available and both output words are writable.
    unsafe {
        if SecKeychainGetPath(raw, &mut length, buf.as_mut_ptr().cast()) != 0
            || SecKeychainGetStatus(raw, &mut status) != 0
        {
            return None;
        }
    }
    // Security can resolve legacy filenames to another database. Check
    // the file actually reported by Security as well as the caller's path.
    let path = buf.get(..length as usize)?;
    let path = path.strip_suffix(&[0]).unwrap_or(path);
    let actual = super::metadata(Path::new(OsStr::from_bytes(path))).ok()?;
    if (actual.dev(), actual.ino()) != (file.dev, file.ino) {
        return None;
    }
    const UNLOCKED: u32 = 1; // kSecUnlockStateStatus
    Some(read(&chain, status & UNLOCKED != 0))
}
