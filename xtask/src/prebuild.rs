//! Populate normal compiler caches with the production target and check
//! the staged layout. The temporary app is never an input to a later build.
pub(crate) mod staging;
use crate::signing::Keychain;
use anyhow::{Result, bail, ensure};
#[path = "signing/package.rs"]
mod package;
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
    DefaultDesktop,
}

// Keep only the file and optional desktop pins across the pause. Never leave an app
// sitting around to be signed after the operator returns. The final build
// must run the standard profile, identity, packaging and signature checks.
pub(super) fn package_keychain(root: &Path, target: Target, wait: Wait) -> Result<Keychain> {
    let mut keychain = if wait == Wait::DefaultDesktop {
        Keychain::default_desktop(root)?
    } else {
        Keychain::configured(root)?
    };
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
    package::wait_for_package(
        &keychain,
        matches!(wait, Wait::Desktop | Wait::DefaultDesktop),
    )?;
    Ok(keychain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing::State;
    use anyhow::ensure;
    use package::{joint_state, stability, wait_for_file};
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
