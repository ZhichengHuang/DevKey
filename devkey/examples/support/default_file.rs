//! Opt-in observation of the default *file* keychain. Pin the actual
//! Security.framework selection, never guess a path from HOME or a label.
use super::{
    SigningProbe,
    keychain::{Keychain, State},
};

pub(super) fn pin() -> SigningProbe {
    SigningProbe(Keychain::current_default())
}

pub(super) fn read(probe: &mut SigningProbe) -> State {
    observe(probe, Keychain::current_default, SigningProbe::read)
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
