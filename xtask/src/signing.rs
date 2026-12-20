//! The optional file keychain is a selector, never an unlock request.
//! Leave the caller's default keychain, search list and ACLs alone.
mod status;
use crate::ios::select_identity;
use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    io::{ErrorKind, Read},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const SETTING: &str = "DEVKEY_SIGNING_KEYCHAIN";
const INVALID: &str = "DEVKEY_SIGNING_KEYCHAIN must name an existing, private, user-owned keychain file outside the checkout (absolute path, no file links)";
const CHANGED: &str = "signing keychain changed, stop and repeat preflight";
const TIMEOUT: &str = "codesign timed out. Check the original Mac for a pending keychain prompt and verify timestamp service connectivity before rebuilding. Discard this build.";
const WAITING: &str = "Still waiting for codesign. Check the original Mac session for a private key prompt. Do not send passwords to the build or agent.";

#[derive(PartialEq)]
struct File {
    path: PathBuf,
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
pub(crate) struct Keychain(Option<File>);

impl Keychain {
    pub(crate) fn configured(root: &Path) -> Result<Self> {
        Self::resolve(root, env::var_os(SETTING).as_deref().map(Path::new))
    }

    fn resolve(root: &Path, supplied: Option<&Path>) -> Result<Self> {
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
        let m = metadata(path)?;
        let path = path.canonicalize().ok().context(INVALID)?;
        ensure!(
            !path.starts_with(root.canonicalize().ok().context(INVALID)?),
            INVALID
        );
        let result = Self(Some(File {
            path,
            dev: m.dev(),
            ino: m.ino(),
        }));
        result.check()?;
        Ok(result)
    }

    fn check(&self) -> Result<()> {
        if let Some(file) = &self.0 {
            let m = metadata(&file.path)?;
            ensure!(m.dev() == file.dev && m.ino() == file.ino, CHANGED);
        }
        Ok(())
    }

    fn state(&self, read: impl FnOnce(&File) -> Option<bool>) -> Result<State> {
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

    fn ready(&self) -> Result<()> {
        match self.state(status::unlocked)? {
            State::NotSelected | State::Unlocked => Ok(()),
            State::Locked => bail!(
                "selected signing keychain is locked. Unlock it in Keychain Access as the build user, then repeat preflight."
            ),
            State::Invalid | State::Unavailable => bail!(
                "cannot verify selected signing keychain status. Check the file and build user in Keychain Access, then repeat preflight."
            ),
        }
    }

    fn lookup(&self) -> Command {
        let mut cmd = Command::new("/usr/bin/security");
        cmd.args(["find-identity", "-v", "-p", "codesigning"]);
        if let Some(file) = &self.0 {
            cmd.arg(&file.path);
        }
        cmd
    }

    pub(crate) fn identity(&self, label: &str) -> Result<String> {
        self.ready()?;
        let out = clean(&mut self.lookup())
            .output()
            .context("cannot query signing identities")?;
        ensure!(
            out.status.success(),
            "cannot query signing identities. Check the selected keychain in the original build session."
        );
        self.check()?;
        select_identity(
            std::str::from_utf8(&out.stdout)
                .ok()
                .context("invalid identity listing")?,
            label,
        )
    }

    fn command(&self, identity: &str) -> Result<Command> {
        self.check()?;
        let mut cmd = Command::new("/usr/bin/codesign");
        cmd.args(["--force", "--sign", identity]);
        if let Some(file) = &self.0 {
            ensure!(
                identity.len() == 40 && identity.bytes().all(|b| b.is_ascii_hexdigit()),
                "use an exact certificate identity with a selected keychain"
            );
            cmd.arg("--keychain").arg(&file.path);
        }
        Ok(cmd)
    }

    pub(crate) fn sign(&self, identity: &str, options: impl FnOnce(&mut Command)) -> Result<()> {
        let mut cmd = self.command(identity)?;
        options(&mut cmd);
        self.ready()?;
        execute(&mut cmd, Duration::from_secs(300))?;
        self.check()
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

pub(crate) fn selected(root: &Path) -> State {
    Keychain::configured(root)
        .and_then(|keychain| keychain.state(status::unlocked))
        .unwrap_or(State::Invalid)
}

fn clean(cmd: &mut Command) -> &mut Command {
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"DEVKEY_") {
            cmd.env_remove(name);
        }
    }
    cmd.env("LC_ALL", "C").stdin(Stdio::null())
}

// Accept only known diagnostic categories. Tool output can contain
// personal labels, certificate data, filenames and untrusted text.
fn diagnostic(raw: &[u8]) -> &'static str {
    let lower = String::from_utf8_lossy(raw).to_ascii_lowercase();
    let has = |patterns: &[&str]| patterns.iter().any(|s| lower.contains(s));
    if has(&[
        "errsecinteractionnotallowed",
        "user interaction is not allowed",
        "user interaction is not permitted",
        "cssmerr_csp_no_user_interaction",
    ]) {
        "codesign requires user interaction or could not display it. Check the build user's keychain and private key access from the original Mac session."
    } else if has(&["errsecusercanceled", "user canceled", "user cancelled"]) {
        "codesign was cancelled. No automatic retry."
    } else if has(&[
        "no identity found",
        "errsecitemnotfound",
        "the specified item could not be found in the keychain",
    ]) {
        "codesign cannot locate the identity. Verify the selected keychain, certificate and private key."
    } else if has(&[
        "unable to build chain",
        "cssmerr_tp_cert_expired",
        "cssmerr_tp_not_trusted",
    ]) {
        "codesign reported certificate trust or validity problems. Check the certificate chain, expiry and clock."
    } else if has(&[
        "timestamp service is not available",
        "timestamp service is unavailable",
    ]) {
        "codesign could not reach the timestamp service. Check network and proxy settings."
    } else if has(&["errsecinternalcomponent"]) {
        "codesign returned errSecInternalComponent. Check certificate trust and private key access. This alone does not establish a locked keychain."
    } else {
        "codesign failed. Verify signing settings and the original Mac session."
    }
}

fn execute(cmd: &mut Command, limit: Duration) -> Result<()> {
    let start = Instant::now();
    let mut child = clean(cmd)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("start codesign")?;
    let mut message = Vec::new();
    let result = poll(&mut child, start, limit, &mut message);
    if result.is_err() {
        // Never retry a signing operation or leave it running after timeout.
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = result?;
    ensure!(status.success(), "{} ({status})", diagnostic(&message));
    Ok(())
}

fn poll(
    child: &mut Child,
    start: Instant,
    limit: Duration,
    message: &mut Vec<u8>,
) -> Result<ExitStatus> {
    let mut pipe = child
        .stderr
        .take()
        .context("missing codesign diagnostics")?;
    let fd = pipe.as_raw_fd();
    // SAFETY: the pipe is owned here for the entire call. Only the read
    // end is changed. Never wait for EOF from a lingering descendant.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } != -1,
        "cannot monitor codesign"
    );
    let mut warned = false;
    loop {
        let status = child.try_wait().context("check codesign")?;
        // A bounded batch keeps timeouts effective even with a noisy child.
        let mut buffer = [0; 4096];
        for _ in 0..16 {
            match pipe.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => message.extend_from_slice(&buffer[..n.min(65536 - message.len())]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => bail!("cannot read codesign diagnostics"),
            }
        }
        if let Some(status) = status {
            return Ok(status);
        }
        let elapsed = start.elapsed();
        ensure!(elapsed < limit, TIMEOUT);
        if !warned && elapsed >= Duration::from_secs(15) {
            warned = true;
            eprintln!("{WAITING}");
        }
        thread::sleep(Duration::from_millis(50).min(limit - elapsed));
    }
}

#[cfg(test)]
mod tests;
