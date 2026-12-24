//! Read one file's automatic locking settings only on explicit request.
//! Never infer a cause from the desktop lock signal or from missing metadata.
use super::{
    SigningProbe,
    keychain::{self, State},
};
use serde_json::{Value, json};

struct Policy {
    sleep: bool,
    seconds: Option<u32>,
}

#[cfg(any(target_os = "macos", test))]
fn decode(version: u32, sleep: u8, seconds: u32) -> Option<Policy> {
    // Apple's SecKeychainCopySettings writes lockOnSleep and lockInterval,
    // leaving useLockInterval untouched. Follow SecurityTool/macOS/
    // keychain_show_info.c, where INT_MAX represents "no-timeout".
    const NO_TIMEOUT: u32 = i32::MAX as u32;
    if version != 1 || sleep > 1 || seconds > NO_TIMEOUT {
        return None;
    }
    Some(Policy {
        sleep: sleep == 1,
        seconds: (seconds != NO_TIMEOUT).then_some(seconds),
    })
}

#[cfg(target_os = "macos")]
fn settings(chain: &security_framework::os::macos::keychain::SecKeychain) -> Option<Policy> {
    use core_foundation::base::TCFType;
    use security_framework_sys::keychain::{SEC_KEYCHAIN_SETTINGS_VERS1, SecKeychainSettings};
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainCopySettings(
            chain: *const std::ffi::c_void,
            output: *mut SecKeychainSettings,
        ) -> i32;
    }
    let mut value = SecKeychainSettings {
        version: SEC_KEYCHAIN_SETTINGS_VERS1,
        // Reject incomplete output even if the API reports success.
        lockOnSleep: u8::MAX,
        useLockInterval: 0,
        lockInterval: u32::MAX,
    };
    // SAFETY: with_verified keeps the non-null keychain alive throughout
    // the call. The writable version-1 structure uses the system ABI.
    if unsafe { SecKeychainCopySettings(chain.as_CFTypeRef(), &mut value) } != 0 {
        return None;
    }
    decode(value.version, value.lockOnSleep, value.lockInterval)
}

fn snapshot(file: &keychain::File) -> Option<(bool, Option<Policy>)> {
    #[cfg(target_os = "macos")]
    {
        keychain::status::with_verified(file, |chain, unlocked| {
            (unlocked, if unlocked { settings(chain) } else { None })
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        None
    }
}

fn report(state: State, policy: Option<Policy>) -> Value {
    let known = policy.filter(|_| state == State::Unlocked);
    json!({
        "signingKeychain":state,
        "policyChecked":known.is_some(),
        "lockOnSleep":known.as_ref().map(|p| p.sleep),
        "idleLockEnabled":known.as_ref().map(|p| p.seconds.is_some()),
        "idleLockSeconds":known.and_then(|p| p.seconds),
        "signingTested":false,
        "resumeAllowed":false,
    })
}

impl SigningProbe {
    pub(super) fn policy(&mut self) -> Value {
        let mut policy = None;
        let initial = self.0.as_ref().and_then(|k| {
            k.state(|file| {
                let (unlocked, value) = snapshot(file)?;
                policy = value;
                Some(unlocked)
            })
            .ok()
        });
        let state = match initial {
            // Discard even successful settings if the file relocked,
            // changed identity, or became unavailable during the call.
            Some(State::Unlocked) => self.read(),
            Some(other) => other,
            None => {
                self.0 = None;
                State::Invalid
            }
        };
        report(state, policy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_sleep_timeout_and_unknown_without_assuming_signing_access() {
        for (sleep, timed, seconds) in [
            (0, 0, 2147483647),
            (1, 0, 2147483647),
            (0, 1, 0),
            (1, 1, 3671),
            (0, 1, 2147483646),
        ] {
            let v = report(State::Unlocked, decode(1, sleep, seconds));
            assert_eq!(
                v,
                json!({
                    "signingKeychain":"unlocked","policyChecked":true,"lockOnSleep":sleep == 1,
                    "idleLockEnabled":timed == 1,"idleLockSeconds":(timed == 1).then_some(seconds),
                    "signingTested":false,"resumeAllowed":false,
                })
            );
        }
        for raw in [
            (2, 0, 0),
            (0, 1, 1),
            (1, 2, 0),
            (1, 1, u32::MAX),
            (1, 1, 2147483648),
        ] {
            let p = decode(raw.0, raw.1, raw.2);
            assert!(p.is_none());
            assert_eq!(report(State::Unlocked, p)["policyChecked"], false);
        }
        for state in [
            State::Locked,
            State::Unavailable,
            State::Invalid,
            State::NotSelected,
        ] {
            assert_eq!(
                report(state, decode(1, 1, 3671)),
                json!({
                    "signingKeychain":state,"policyChecked":false,"lockOnSleep":null,
                    "idleLockEnabled":null,"idleLockSeconds":null,
                    "signingTested":false,"resumeAllowed":false
                })
            );
        }
    }
}
