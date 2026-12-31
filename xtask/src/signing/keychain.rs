//! Shared metadata reader for the build coordinator and standalone observer.
//! No command execution, identity lookup, password input or signing.
#[path = "default_file.rs"]
mod default_file;
#[path = "status.rs"]
pub(super) mod status;
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

// The wait observer and the identity worker can inspect the same file.
// Serialize Security.framework interaction guards so one reader cannot
// restore prompts while another is still reading metadata.
#[cfg(target_os = "macos")]
static INTERACTION: std::sync::Mutex<()> = std::sync::Mutex::new(());

const SETTING: &str = "DEVKEY_SIGNING_KEYCHAIN";
const INVALID: &str = "DEVKEY_SIGNING_KEYCHAIN must name an existing, private, user-owned keychain file outside the checkout (absolute path, no file links)";
pub(super) const CHANGED: &str = "signing keychain changed, stop and repeat preflight";
// Set only by an explicit packaging request. This pin never leaves the process.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Desktop {
    pub(super) uid: u32,
    pub(super) session: u32,
    pub(super) suspended: std::time::Duration,
}

#[derive(PartialEq)]
pub(super) struct File {
    pub(super) path: PathBuf,
    original: PathBuf,
    pub(super) desktop: Option<Desktop>,
    pub(super) track_default: bool,
    dev: u64,
    ino: u64,
}

fn metadata(path: &Path) -> Result<fs::Metadata> {
    let m = path.symlink_metadata().ok().context(INVALID)?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o077 == 0
            && m.mode() & 0o400 != 0,
        INVALID
    );
    Ok(m)
}

#[derive(Default, PartialEq)]
pub(crate) struct Keychain(pub(super) Option<File>);

impl Keychain {
    pub(crate) fn from_env(root: Option<&Path>) -> Result<Self> {
        Self::resolve(root, env::var_os(SETTING).as_deref().map(Path::new))
    }

    pub(super) fn resolve(root: Option<&Path>, supplied: Option<&Path>) -> Result<Self> {
        let Some(path) = supplied else {
            return Ok(Self::default());
        };
        ensure!(
            path.is_absolute()
                && path
                    .to_str()
                    .is_some_and(|s| !s.chars().any(char::is_control)),
            INVALID
        );
        let original = path.to_path_buf();
        let m = metadata(path)?;
        let path = path.canonicalize().ok().context(INVALID)?;
        if let Some(root) = root {
            ensure!(
                !path.starts_with(root.canonicalize().ok().context(INVALID)?),
                INVALID
            );
        }
        let result = Self(Some(File {
            path,
            original,
            desktop: None,
            track_default: false,
            dev: m.dev(),
            ino: m.ino(),
        }));
        result.check()?;
        Ok(result)
    }

    pub(super) fn check(&self) -> Result<()> {
        if let Some(file) = &self.0 {
            let m = metadata(&file.original)?;
            ensure!(
                file.original.canonicalize().ok().as_ref() == Some(&file.path),
                CHANGED
            );
            ensure!(m.dev() == file.dev && m.ino() == file.ino, CHANGED);
            if file.track_default {
                // current_default resolves an untracked snapshot. Never
                // switch the selected path to follow a new system default.
                let current = Self::current_default().and_then(|chain| chain.0);
                ensure!(
                    current.is_some_and(|other| other.dev == file.dev
                        && other.ino == file.ino
                        && other.original == file.original
                        && other.path == file.path),
                    "默认文件钥匙串已切换或无法核实，请停止并重新核对。"
                );
            }
        }
        Ok(())
    }

    pub(super) fn state(&self, read: impl FnOnce(&File) -> Option<bool>) -> Result<State> {
        let Some(file) = &self.0 else {
            // The search list can contain several keychains. The default
            // file's status alone cannot determine signing readiness.
            return Ok(State::NotSelected);
        };
        self.check()?;
        let unlocked = read(file);
        self.check()?;
        Ok(match unlocked {
            Some(true) => State::Unlocked,
            Some(false) => State::Locked,
            None => State::Unavailable,
        })
    }

    pub(crate) fn inspect(&self) -> Result<State> {
        self.state(status::unlocked)
    }
}

/// No file paths, identity labels or raw Security errors enter the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum State {
    NotSelected,
    Invalid,
    Unavailable,
    Locked,
    Unlocked,
}

impl State {
    pub(crate) fn report(self) -> serde_json::Value {
        serde_json::json!({"signingKeychain":self, "signingTested":false})
    }
}
