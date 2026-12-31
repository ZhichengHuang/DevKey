//! Shared wait for a preselected signing file, optionally tied to its original desktop.
use crate::signing::{Keychain, State};
use anyhow::{Result, bail};
#[path = "stability.rs"]
pub(super) mod stability;

pub(super) fn wait_for_package(keychain: &Keychain, desktop: bool) -> Result<()> {
    if desktop {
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
                if desktop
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
    if desktop && result == Err(stability::TIMEOUT) {
        bail!("等待原桌面和独立签名钥匙串超时。请核对构建会话，勿自动重试签名。");
    }
    result.map_err(anyhow::Error::msg)?;
    eprintln!(
        "Signing keychain reported unlocked. Checking the signing configuration before packaging."
    );
    Ok(())
}

pub(super) fn joint_state(state: State, locked: bool) -> State {
    match state {
        State::Unlocked if locked => State::Locked,
        other => other,
    }
}

pub(super) fn wait_for_file(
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
