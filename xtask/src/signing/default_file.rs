//! Resolve the default file for an explicitly selected observer. Never
//! derive its name from HOME or substitute the keychain search list.
use super::Keychain;

impl Keychain {
    #[cfg(target_os = "macos")]
    #[allow(dead_code)]
    pub(crate) fn current_default() -> Option<Keychain> {
        use core_foundation::base::TCFType;
        use security_framework::os::macos::keychain::SecKeychain;
        use std::{
            ffi::{OsStr, c_char, c_void},
            os::unix::ffi::OsStrExt,
            path::Path,
        };

        #[link(name = "Security", kind = "framework")]
        unsafe extern "C" {
            fn SecKeychainGetPath(chain: *const c_void, length: *mut u32, path: *mut c_char)
            -> i32;
        }
        let _lock = super::INTERACTION.lock().ok()?;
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
    #[allow(dead_code)]
    pub(crate) fn current_default() -> Option<Keychain> {
        None
    }
}
