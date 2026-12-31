//! Populate normal compiler caches with the production target and check
//! the staged layout. The temporary app is never an input to a later build.
pub(crate) mod staging;
use crate::signing::{Keychain, State};
use anyhow::{Result, bail, ensure};
#[path = "signing/stability.rs"]
mod stability;
use staging::temporary;
use std::path::Path;

#[derive(Clone, Copy)]
pub(super) enum Target {
    Mac,
    Iphone,
}

impl Target {
    pub(super) fn parse(name: &str) -> Result<Self> {
        match name {
            "mac" => Ok(Self::Mac),
            "iphone" => Ok(Self::Iphone),
            _ => bail!("expected mac or iphone"),
        }
    }
}

pub(super) fn run(root: &Path, target: Target) -> Result<()> {
    temporary(|dir| match target {
        Target::Mac => crate::build_mac(root, dir, true).map(|_| ()),
        Target::Iphone => crate::ios::prebuild(root, dir),
    })?;
    let name = match target {
        Target::Mac => "mac",
        Target::Iphone => "iphone",
    };
    println!(
        "prebuild {name} passed (temporary app removed, no developer signing or installation)"
    );
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Wait {
    Off,
    File,
    Desktop,
}

// Keep only the file and optional desktop pins across the pause. Never leave an app
// sitting around to be signed after the operator returns. The final build
// must run the standard profile, identity, packaging and signature checks.
pub(super) fn package_keychain(root: &Path, target: Target, wait: Wait) -> Result<Keychain> {
    let mut keychain = Keychain::configured(root)?;
    if wait == Wait::Off {
        return Ok(keychain);
    }
    ensure!(
        keychain != Keychain::default(),
        "packaging wait requires an explicit DEVKEY_SIGNING_KEYCHAIN file"
    );
    if wait == Wait::Desktop {
        keychain.pin_desktop()?;
    }
    run(root, target)?;
    if wait == Wait::Desktop {
        eprintln!(
            "Waiting up to 120s for the original desktop and selected signing keychain. Authenticate in the original Mac session if needed. Packaging will continue automatically."
        );
    } else {
        eprintln!(
            "Waiting up to 120s for the selected signing keychain. Unlock it in the original build account if needed. Packaging will continue automatically."
        );
    }
    let mut previous = None;
    let mut failure = None;
    let result = wait_for_file(
        || crate::clock::continuous_time().ok(),
        || match keychain.package_sample() {
            Ok((state, locked)) => {
                if wait == Wait::Desktop
                    && matches!(state, State::Locked | State::Unlocked)
                    && previous != Some((state, locked))
                {
                    let desktop = if locked { "locked" } else { "noLockSignal" };
                    let file = if state == State::Locked {
                        "locked"
                    } else {
                        "unlocked"
                    };
                    eprintln!("DevKey packaging wait: screen={desktop} signingKeychain={file}");
                    previous = Some((state, locked));
                }
                joint_state(state, locked)
            }
            Err(error) => {
                failure = Some(error);
                State::Invalid
            }
        },
        std::thread::sleep,
    );
    if let Some(error) = failure {
        return Err(error);
    }
    if wait == Wait::Desktop && result == Err(stability::TIMEOUT) {
        bail!("等待原桌面和独立签名钥匙串超时。请核对构建会话，勿自动重试签名。");
    }
    result.map_err(anyhow::Error::msg)?;
    eprintln!(
        "Signing keychain reported unlocked. Checking the signing configuration before packaging."
    );
    Ok(keychain)
}

fn joint_state(state: State, locked: bool) -> State {
    match state {
        State::Unlocked if locked => State::Locked,
        other => other,
    }
}

fn wait_for_file(
    mut clock: impl FnMut() -> Option<std::time::Duration>,
    mut read: impl FnMut() -> State,
    mut sleep: impl FnMut(std::time::Duration),
) -> std::result::Result<(), &'static str> {
    let mut window = stability::SigningWait::new(120, clock())?;
    while let Some(delay) = window.step(&mut clock, &mut read)? {
        sleep(delay);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::ensure;
    use std::{fs, os::unix::fs::MetadataExt};

    #[test]
    fn package_wait_requires_two_stable_seconds_after_the_last_lock() {
        use std::{cell::Cell, time::Duration};
        let time = Cell::new(Duration::ZERO);
        let now = || Some(time.get());
        let advance = |d| time.set(time.get() + d);
        wait_for_file(
            now,
            || match time.get().as_millis() {
                0 | 2000 => State::Locked,
                _ => State::Unlocked,
            },
            advance,
        )
        .unwrap();
        assert_eq!(time.get(), Duration::from_millis(4500));
        let start = time.get();
        let timeout = wait_for_file(now, || State::Locked, advance).unwrap_err();
        assert_eq!(timeout.to_string(), stability::TIMEOUT);
        assert_eq!(time.get() - start, Duration::from_secs(120));
        for state in [State::NotSelected, State::Invalid, State::Unavailable] {
            assert!(wait_for_file(now, || state, |_| panic!("must not retry")).is_err());
        }
        assert!(
            wait_for_file(now, || State::Unlocked, |_| advance(Duration::from_secs(3))).is_err()
        );
    }

    #[test]
    fn desktop_and_file_require_the_same_clear_window() {
        use std::{cell::Cell, time::Duration};
        let time = Cell::new(Duration::ZERO);
        wait_for_file(
            || Some(time.get()),
            || {
                let ms = time.get().as_millis();
                let file = if ms == 1500 {
                    State::Locked
                } else {
                    State::Unlocked
                };
                joint_state(file, ms == 0 || ms == 3500)
            },
            |d| time.set(time.get() + d),
        )
        .unwrap();
        assert_eq!(time.get(), Duration::from_secs(6));
        for state in [State::NotSelected, State::Invalid, State::Unavailable] {
            assert_eq!(joint_state(state, true), state);
        }
    }

    #[test]
    fn private_staging_is_fresh_and_cleaned_after_success_or_failure() -> Result<()> {
        let mut paths = Vec::new();
        for fail in [false, true] {
            let result = temporary(|dir| {
                paths.push(dir.to_owned());
                let m = dir.symlink_metadata()?;
                assert_eq!(m.mode() & 0o777, 0o700);
                assert_eq!(fs::read_dir(dir)?.count(), 0);
                fs::create_dir(dir.join("DevKey.app"))?;
                fs::write(dir.join("DevKey.app/Info.plist"), b"fixture")?;
                ensure!(!fail, "simulated build failure");
                Ok(())
            });
            assert_eq!(result.is_err(), fail);
            assert!(!paths.last().unwrap().try_exists()?);
        }
        assert_ne!(paths[0], paths[1]);
        Ok(())
    }
}
