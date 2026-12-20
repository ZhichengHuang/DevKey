//! The optional file keychain is a selector, never an unlock request.
//! Leave the caller's default keychain, search list and ACLs alone.
#[path = "signing/keychain.rs"]
mod keychain;
use anyhow::{Context, Result, bail, ensure};
pub(crate) use keychain::{Keychain, State};
use std::{
    env,
    io::{ErrorKind, Read},
    os::fd::AsRawFd,
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: &str = "codesign timed out. Check the original Mac for a pending keychain prompt and verify timestamp service connectivity before rebuilding. Discard this build.";
const WAITING: &str = "Still waiting for codesign. Check the original Mac session for a private key prompt. Do not send passwords to the build or agent.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdentityIssue {
    Missing,
    Ambiguous,
}

impl std::fmt::Display for IdentityIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "no matching valid signing identity with private key in Keychain",
            Self::Ambiguous => "ambiguous signing identity in Keychain",
        })
    }
}
impl std::error::Error for IdentityIssue {}

// Apple's security find-identity and codesign use SHA-1 as an identity
// selector. Trust and validity are checked by the platform. After signing
// we also compare the complete DER leaf with the profile certificate.
pub(crate) fn select_identity(list: &str, label: &str) -> Result<String> {
    let mut matches = list.lines().filter_map(|line| {
        let (before, name) = line.trim().split_once('"')?;
        let mut columns = before.split_whitespace();
        let index = columns.next()?.strip_suffix(')')?;
        let hash = columns.next()?;
        if columns.next().is_some()
            || index.is_empty()
            || !index.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        (name.strip_suffix('"') == Some(label)
            && hash.len() == 40
            && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_uppercase())
    });
    let hash = matches.next().ok_or(IdentityIssue::Missing)?;
    ensure!(matches.next().is_none(), IdentityIssue::Ambiguous);
    Ok(hash)
}

impl Keychain {
    pub(crate) fn configured(root: &Path) -> Result<Self> {
        Self::from_env(Some(root))
    }

    fn ready(&self) -> Result<()> {
        match self.inspect()? {
            State::NotSelected | State::Unlocked => Ok(()),
            State::Locked => bail!(QueryIssue::Locked),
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
        let out = capture(&mut self.lookup(), Task::Identities, QUERY_LIMIT)?;
        // File identity alone cannot detect a relock during the query.
        self.ready()?;
        select_identity(
            std::str::from_utf8(&out)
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

pub(crate) fn selected(root: &Path) -> State {
    Keychain::configured(root)
        .and_then(|keychain| keychain.inspect())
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

const QUERY_LIMIT: Duration = Duration::from_secs(30);
const IDENTITY_BYTES: usize = 1024 * 1024;
const PROFILE_BYTES: usize = 32 * 1024 * 1024;

// Only these typed failures can specialize a public preflight action.
// Never classify by searching a path, certificate label or subprocess log.
#[derive(Debug, Clone, Copy)]
pub(crate) enum QueryIssue {
    Locked,
    IdentityTimeout,
    ProfileTimeout,
    Oversize,
    Incomplete,
}

impl std::fmt::Display for QueryIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Locked => "selected signing keychain is locked. Unlock it in Keychain Access as the build user, then repeat preflight.",
            Self::IdentityTimeout => "signing identity lookup timed out. Check the original build user's keychain session before repeating preflight.",
            Self::ProfileTimeout => "provisioning profile decoding timed out. Check the local profile and Apple security tools before repeating preflight.",
            Self::Oversize => "Apple signing query exceeded output limit",
            Self::Incomplete => "incomplete Apple signing query output",
        })
    }
}
impl std::error::Error for QueryIssue {}

#[derive(Clone, Copy, PartialEq)]
enum Task {
    Identities,
    Profile,
    Sign,
}

impl Task {
    fn maximum(self) -> usize {
        match self {
            Self::Identities => IDENTITY_BYTES,
            Self::Profile => PROFILE_BYTES,
            Self::Sign => 65536,
        }
    }

    fn timeout(self) -> anyhow::Error {
        match self {
            Self::Identities => QueryIssue::IdentityTimeout.into(),
            Self::Profile => QueryIssue::ProfileTimeout.into(),
            Self::Sign => anyhow::anyhow!(TIMEOUT),
        }
    }
}

pub(crate) fn decode_profile(path: &Path) -> Result<Vec<u8>> {
    capture(
        Command::new("/usr/bin/security")
            .args(["cms", "-D", "-i"])
            .arg(path),
        Task::Profile,
        QUERY_LIMIT,
    )
}

fn execute(cmd: &mut Command, limit: Duration) -> Result<()> {
    capture(cmd, Task::Sign, limit).map(|_| ())
}

// Each task needs exactly one stream. Do not let the other stream fill
// a pipe or inherit the terminal. Never parse a prefix of a lookup result:
// a second matching signing identity could follow it.
fn capture(cmd: &mut Command, task: Task, limit: Duration) -> Result<Vec<u8>> {
    let start = Instant::now();
    let cmd = clean(cmd);
    if task == Task::Sign {
        cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    }
    let mut child = cmd.spawn().context("cannot start Apple signing tool")?;
    let mut message = Vec::new();
    let result = if task == Task::Sign {
        child
            .stderr
            .take()
            .context("missing codesign diagnostics")
            .and_then(|pipe| poll(&mut child, pipe, task, start, limit, &mut message))
    } else {
        child
            .stdout
            .take()
            .context("missing Apple tool output")
            .and_then(|pipe| poll(&mut child, pipe, task, start, limit, &mut message))
    };
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let status = result?;
    if !status.success() {
        match task {
            Task::Identities => bail!(
                "cannot query signing identities. Check the selected keychain in the original build session."
            ),
            Task::Profile => bail!("cannot decode provisioning profile"),
            Task::Sign => bail!("{} ({status})", diagnostic(&message)),
        }
    }
    Ok(message)
}

fn poll(
    child: &mut Child,
    mut pipe: impl Read + AsRawFd,
    task: Task,
    start: Instant,
    limit: Duration,
    message: &mut Vec<u8>,
) -> Result<ExitStatus> {
    let fd = pipe.as_raw_fd();
    // SAFETY: the pipe is owned here for the entire call. Only the read
    // end is changed. Never wait for EOF from a lingering descendant.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } != -1,
        "cannot monitor Apple signing tool"
    );
    let mut warned = false;
    let mut buffer = [0; 4096];
    loop {
        let elapsed = start.elapsed();
        ensure!(elapsed < limit, task.timeout());
        if !warned && elapsed >= Duration::from_secs(15) {
            warned = true;
            eprintln!(
                "{}",
                match task {
                    Task::Sign => WAITING,
                    Task::Identities =>
                        "Still waiting for signing identity lookup. Check the original Mac session.",
                    Task::Profile => "Still waiting for provisioning profile decoding.",
                }
            );
        }
        let status = child.try_wait().context("check Apple signing tool")?;
        match pipe.read(&mut buffer) {
            Ok(0) => {
                if let Some(status) = status {
                    return Ok(status);
                }
            }
            Ok(n) => {
                let remaining = task.maximum() - message.len();
                ensure!(task == Task::Sign || n <= remaining, QueryIssue::Oversize);
                message.extend_from_slice(&buffer[..n.min(remaining)]);
                continue;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if let Some(status) = status {
                    ensure!(task == Task::Sign, QueryIssue::Incomplete);
                    return Ok(status);
                }
                // Wait for readable data without charging every pipe-sized
                // fragment a fixed sleep. Check the deadline again on wake.
                let mut descriptor = libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ms = (limit - elapsed).as_millis().min(50) as libc::c_int;
                // SAFETY: one initialized descriptor, owned pipe still open.
                if unsafe { libc::poll(&mut descriptor, 1, ms) } < 0
                    && std::io::Error::last_os_error().kind() != ErrorKind::Interrupted
                {
                    bail!("cannot wait for Apple signing tool");
                }
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => bail!("cannot read Apple signing tool output"),
        }
        thread::sleep(Duration::from_millis(10).min(limit - elapsed));
    }
}

#[cfg(test)]
#[path = "signing/tests.rs"]
mod tests;
