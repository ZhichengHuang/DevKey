//! The interactive trial accepts neither input data nor a signing target.
//! The only input is this disposable, non-executable plain text file.
use super::{Keychain, Task, failure, poll};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::CStr,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const CONTENT: &[u8] = b"DevKey private key access check. No application content.\n";
const LIMIT: Duration = Duration::from_secs(30);

struct Marker {
    path: PathBuf,
    id: (u64, u64),
}

impl Marker {
    fn new() -> Result<Self> {
        #[cfg(target_os = "macos")]
        let mut template = *b"/private/tmp/devkey-trial.XXXXXXXX\0";
        #[cfg(not(target_os = "macos"))]
        let mut template = *b"/tmp/devkey-trial.XXXXXXXX\0";
        // SAFETY: writable NUL-terminated template ending in Xs. mkdtemp
        // atomically creates an owner-only directory or returns null.
        let dir = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        ensure!(!dir.is_null(), "trial directory unavailable");
        let dir = PathBuf::from(CStr::from_bytes_with_nul(&template)?.to_str()?);
        let path = dir.join("trial.txt");
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .inspect_err(|_| {
                let _ = fs::remove_dir(&dir);
            })?;
        let m = f.metadata()?;
        let marker = Self {
            path,
            id: (m.dev(), m.ino()),
        };
        f.write_all(CONTENT)?;
        Ok(marker)
    }

    fn same(&self) -> bool {
        self.path.symlink_metadata().is_ok_and(|m| {
            m.is_file() && (m.dev(), m.ino()) == self.id && m.nlink() == 1 && m.mode() & 0o177 == 0
        })
    }

    fn verify(&self) -> Result<()> {
        ensure!(
            self.same()
                && self.path.metadata()?.len() == CONTENT.len() as u64
                && fs::read(&self.path)? == CONTENT,
            "trial marker changed"
        );
        Ok(())
    }

    fn command(&self, mut cmd: Command) -> Command {
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .args([
                "--dryrun",
                "--timestamp=none",
                "--identifier",
                "dev.devkey.signing-trial",
            ])
            .arg(&self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        cmd
    }
}

impl Drop for Marker {
    fn drop(&mut self) {
        if self.same() {
            let _ = fs::remove_file(&self.path);
        }
        if let Some(dir) = self.path.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}

pub(crate) fn run(
    chain: &Keychain,
    hash: &str,
    started: &mut bool,
    guard: impl FnMut() -> Result<()>,
) -> Result<Option<failure::Diagnostic>> {
    ensure!(chain.0.is_some(), "explicit keychain required");
    // command() enforces an exact certificate selector for a pinned file.
    let marker = Marker::new()?;
    let cmd = marker.command(chain.command(hash)?);
    marker.verify()?;
    chain.ready()?;
    let result = supervise(cmd, started, guard)?;
    marker.verify()?;
    Ok(result)
}

fn supervise(
    mut cmd: Command,
    started: &mut bool,
    mut guard: impl FnMut() -> Result<()>,
) -> Result<Option<failure::Diagnostic>> {
    guard()?;
    let start = Instant::now();
    let mut child = cmd.spawn().context("cannot start trial")?;
    *started = true;
    let result = poll(&mut child, Task::Sign, start, LIMIT, &mut None, guard);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let (status, stderr, _) = result?;
    Ok((!status.success()).then(|| failure::classify(&stderr)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trial_target_is_private_fixed_and_disposable() -> Result<()> {
        let marker = Marker::new()?;
        let path = marker.path.clone();
        marker.verify()?;
        let cmd = marker.command(Command::new("/usr/bin/codesign"));
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args.len(), 5);
        assert_eq!(
            args[..4],
            [
                "--dryrun",
                "--timestamp=none",
                "--identifier",
                "dev.devkey.signing-trial"
            ]
        );
        assert_eq!(args[4], path.as_os_str());
        fs::write(&path, b"different")?;
        assert!(marker.verify().is_err());
        drop(marker);
        assert!(!path.parent().unwrap().exists());
        let mut started = false;
        assert!(run(&Keychain::default(), "-", &mut started, || Ok(())).is_err());
        assert!(!started);
        Ok(())
    }

    #[test]
    fn trial_guard_cancels_before_spawn_or_reaps_during_wait() -> Result<()> {
        let marker = Marker::new()?;
        let mock = || {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "exec /bin/sleep 10"]);
            marker.command(cmd)
        };
        let mut started = false;
        assert!(supervise(mock(), &mut started, || anyhow::bail!("lost")).is_err());
        assert!(!started);
        let mut samples = 0;
        let start = Instant::now();
        assert!(
            supervise(mock(), &mut started, || {
                samples += 1;
                ensure!(samples < 3, "lost");
                Ok(())
            })
            .is_err()
        );
        assert!(started && samples == 3 && start.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    #[test]
    fn failed_trial_redacts_diagnostics() -> Result<()> {
        let marker = Marker::new()?;
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo 'PRIVATE: errSecInternalComponent' >&2; exit 1"]);
        let mut started = false;
        assert_eq!(
            supervise(marker.command(cmd), &mut started, || Ok(()))?,
            Some(failure::Diagnostic::InternalComponent)
        );
        assert!(started);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apple_adhoc_trial_does_not_persist_a_signature() -> Result<()> {
        let marker = Marker::new()?;
        let mut cmd = Command::new("/usr/bin/codesign");
        cmd.args(["--force", "--sign", "-"]);
        assert!(marker.command(cmd).output()?.status.success());
        marker.verify()?;
        assert!(
            !Command::new("/usr/bin/codesign")
                .arg("--display")
                .arg(&marker.path)
                .output()?
                .status
                .success()
        );
        Ok(())
    }
}
