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

// Keep just the selected keychain across the pause. Never leave an app
// sitting around to be signed after the operator returns. The final build
// must run the standard profile, identity, packaging and signature checks.
pub(super) fn package_keychain(root: &Path, target: Target, wait: bool) -> Result<Keychain> {
    let keychain = Keychain::configured(root)?;
    if !wait {
        return Ok(keychain);
    }
    ensure!(
        keychain != Keychain::default(),
        "--wait-keychain requires an explicit DEVKEY_SIGNING_KEYCHAIN file"
    );
    run(root, target)?;
    eprintln!(
        "Waiting up to 120s for the selected signing keychain. Unlock it in the original build account if needed. Packaging will continue automatically."
    );
    wait_for_file(
        || crate::clock::continuous_time().ok(),
        || keychain.inspect().unwrap_or(State::Invalid),
        std::thread::sleep,
    )?;
    eprintln!(
        "Signing keychain reported unlocked. Checking the signing configuration before packaging."
    );
    Ok(keychain)
}

fn wait_for_file(
    mut clock: impl FnMut() -> Option<std::time::Duration>,
    mut read: impl FnMut() -> State,
    mut sleep: impl FnMut(std::time::Duration),
) -> Result<()> {
    let mut window = stability::SigningWait::new(120, clock()).map_err(anyhow::Error::msg)?;
    while let Some(delay) = window
        .step(&mut clock, &mut read)
        .map_err(anyhow::Error::msg)?
    {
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
