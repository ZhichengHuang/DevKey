//! The optional file keychain is a selector, never an unlock request.
//! Leave the caller's default keychain, search list and ACLs alone.
#[path = "signing/failure.rs"]
pub(crate) mod failure;
#[path = "signing/keychain.rs"]
mod keychain;
#[path = "signing/screen.rs"]
mod screen;
#[allow(dead_code)]
#[path = "signing/trial.rs"]
pub(crate) mod trial;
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

// The same label must be used by the build. Do not accept a partial name,
// hash, pattern or path in place of an Apple code signing identity.
#[allow(dead_code)]
pub(crate) fn valid_label(target: &str, name: &str) -> bool {
    let prefixes: &[&str] = match target {
        "mac" => &[
            "Developer ID Application: ",
            "Apple Development: ",
            "Apple Distribution: ",
        ],
        "ios" => &["Apple Development: ", "Apple Distribution: "],
        _ => return false,
    };
    name.len() <= 1024
        && !name.contains('"')
        && !name.chars().any(char::is_control)
        && prefixes.iter().any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest == rest.trim())
        })
}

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

    // Only an explicit foreground packaging request may select the default
    // file. An absent configured path is never implicit consent.
    #[allow(dead_code)]
    pub(crate) fn default_desktop(root: &Path) -> Result<Self> {
        ensure!(
            env::var_os("DEVKEY_SIGNING_KEYCHAIN").is_none(),
            "--wait-default-desktop 与 DEVKEY_SIGNING_KEYCHAIN 不能同时使用。"
        );
        let desktop = keychain::Desktop::pin()?;
        let mut selected = Self::current_default()
            .context("无法确认 macOS 默认文件钥匙串。请检查构建用户和文件权限。")?;
        let file = selected.0.as_mut().context("缺少默认文件钥匙串。")?;
        let root = root.canonicalize().ok().context("无法核对工程目录。")?;
        ensure!(
            !file.path.starts_with(root),
            "默认文件钥匙串必须位于工程目录之外。"
        );
        file.desktop = Some(desktop);
        file.track_default = true;
        selected.check()?;
        desktop.locked()?;
        Ok(selected)
    }

    pub(crate) fn pin_desktop(&mut self) -> Result<()> {
        let file = self.0.as_mut().context("no selected signing file")?;
        ensure!(file.desktop.is_none(), "desktop already selected");
        file.desktop = Some(keychain::Desktop::pin()?);
        Ok(())
    }

    fn desktop(&self) -> Option<keychain::Desktop> {
        self.0.as_ref()?.desktop
    }

    // Neither a transition while reading the file nor a stalled sample
    // can count as a clear desktop, even if the last screen hint is clear.
    pub(crate) fn package_sample(&self) -> Result<(State, bool)> {
        let Some(pin) = self.desktop() else {
            return Ok((self.inspect()?, false));
        };
        let start = crate::clock::continuous_time()?;
        let before = pin.locked()?;
        let state = self.inspect()?;
        let after = pin.locked()?;
        let end = crate::clock::continuous_time()?;
        ensure!(
            end.checked_sub(start)
                .is_some_and(|d| d <= Duration::from_secs(2)),
            screen::LOST
        );
        Ok((state, before || after))
    }

    fn ready(&self) -> Result<()> {
        let (state, locked) = self.package_sample()?;
        ensure!(!locked, screen::RELOCK);
        match state {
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
        let lookup = guarded_capture(
            &mut self.lookup(),
            Task::Identities,
            QUERY_LIMIT,
            self.desktop(),
        );
        // A relock or file change takes precedence even on tool failure.
        self.ready()?;
        let out = lookup?;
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
        if let Err(error) = guarded_capture(
            &mut cmd,
            Task::Sign,
            Duration::from_secs(300),
            self.desktop(),
        ) {
            // Preserve the tool error separately from this later observation.
            // Only read the pinned file and never repeat a signing attempt.
            let note = match self.inspect() {
                Ok(State::NotSelected) => return Err(error),
                Ok(State::Locked) => {
                    "selected signing keychain was locked at the post-failure check. Inspect the original build session before repeating preflight."
                }
                Ok(State::Unlocked) => {
                    "selected signing keychain was unlocked at the post-failure check. This does not establish private key access."
                }
                Ok(State::Unavailable) => {
                    "selected signing keychain status was unavailable at the post-failure check."
                }
                Ok(State::Invalid) | Err(_) => {
                    "cannot verify the original signing keychain file after codesign failed. Check file ownership and selection before repeating preflight."
                }
            };
            return Err(error.context(note));
        }
        if self.desktop().is_some() {
            self.ready()?;
        }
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

fn diagnostic(raw: &[u8]) -> &'static str {
    failure::classify(raw).message()
}

const QUERY_LIMIT: Duration = Duration::from_secs(30);
const IDENTITY_BYTES: usize = 1024 * 1024;
const DIAGNOSTIC_BYTES: usize = 128 * 1024;
const PROFILE_BYTES: usize = 32 * 1024 * 1024;

// Only these typed failures can specialize a public preflight action.
// Never classify by searching a path, certificate label or formatted error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QueryIssue {
    Locked,
    InteractionBlocked,
    Cancelled,
    IdentityTimeout,
    ProfileTimeout,
    Oversize,
    Incomplete,
}

impl std::fmt::Display for QueryIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Locked => "selected signing keychain is locked. Unlock it in Keychain Access as the build user, then repeat preflight.",
            Self::InteractionBlocked => "signing identity lookup could not use user interaction. Check the original build session and keychain access. No automatic retry.",
            Self::Cancelled => "signing identity lookup was cancelled. No automatic retry.",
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
            Self::Sign => failure::LIMIT,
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

#[cfg(test)]
fn execute(cmd: &mut Command, limit: Duration) -> Result<()> {
    capture(cmd, Task::Sign, limit).map(|_| ())
}

// Only accept complete, known security(1) diagnostics on its own stderr.
// A name in a listing, a filename or an arbitrary error substring is not
// evidence of an interaction problem. Conflicting messages cannot pass.
fn identity_diagnostic(raw: &[u8]) -> Result<()> {
    let mut issue = None;
    for line in raw.split(|&b| b == b'\n') {
        let Ok(text) = std::str::from_utf8(line) else {
            continue;
        };
        let Some(text) = text.trim_end().strip_prefix("security: ") else {
            continue;
        };
        let message = match text.split_once(": ") {
            Some((
                "SecIdentitySearchCreate"
                | "SecIdentitySearchCreateWithPolicy"
                | "SecIdentitySearchCopyNext"
                | "SecIdentityCopyPrivateKey"
                | "SecItemCopyMatching"
                | "SecKeychainOpen"
                | "SecKeychainSearchCopyNext"
                | "SecKeychainCopySearchList"
                | "SecKeychainGetStatus",
                message,
            )) => message,
            Some(_) => continue,
            None => text,
        };
        let next = match message.strip_suffix('.').unwrap_or(message) {
            "User interaction is not allowed"
            | "User interaction is not permitted"
            | "errSecInteractionNotAllowed"
            | "CSSMERR_CSP_NO_USER_INTERACTION" => QueryIssue::InteractionBlocked,
            "User canceled the operation"
            | "User cancelled the operation"
            | "The operation was canceled by the user"
            | "errSecUserCanceled" => QueryIssue::Cancelled,
            _ => continue,
        };
        ensure!(
            issue.is_none_or(|prior| prior == next),
            "conflicting signing identity diagnostics"
        );
        issue = Some(next);
    }
    if let Some(issue) = issue {
        bail!(issue);
    }
    Ok(())
}

// Drain both identity streams under one deadline. A plausible identity
// printed before an interaction failure must never authorize a signing step.
fn capture(cmd: &mut Command, task: Task, limit: Duration) -> Result<Vec<u8>> {
    guarded_capture(cmd, task, limit, None)
}

fn log_screen(task: Task) -> bool {
    task == Task::Sign
        && env::var_os("DEVKEY_SIGNING_SCREEN").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn guarded_capture(
    cmd: &mut Command,
    task: Task,
    limit: Duration,
    desktop: Option<keychain::Desktop>,
) -> Result<Vec<u8>> {
    let start = Instant::now();
    let cmd = clean(cmd);
    match task {
        Task::Sign => cmd.stdout(Stdio::null()).stderr(Stdio::piped()),
        Task::Identities => cmd.stdout(Stdio::piped()).stderr(Stdio::piped()),
        Task::Profile => cmd.stdout(Stdio::piped()).stderr(Stdio::null()),
    };
    let observe = log_screen(task);
    let mut watch = None;
    if let Some(pin) = desktop {
        watch = screen::Watch::start();
        ensure!(!pin.locked()?, screen::RELOCK);
        screen::Watch::require_clear(&mut watch, pin)?;
    }
    let mut child = cmd.spawn().context("cannot start Apple signing tool")?;
    if observe && desktop.is_none() {
        watch = screen::Watch::start();
    }
    let result = poll(&mut child, task, start, limit, &mut watch, || Ok(()));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    if observe {
        screen::Watch::log(&watch, "end");
    }
    let (status, message, diagnostics) = result?;
    if task == Task::Identities {
        identity_diagnostic(&diagnostics)?;
    }
    if !status.success() {
        match task {
            Task::Identities => bail!(
                "cannot query signing identities. Check the selected keychain in the original build session."
            ),
            Task::Profile => bail!("cannot decode provisioning profile"),
            Task::Sign => bail!("{} ({status})", diagnostic(&message)),
        }
    }
    if let Some(pin) = desktop {
        screen::Watch::require_clear(&mut watch, pin)?;
    }
    Ok(message)
}

struct Pipe {
    file: std::fs::File,
    bytes: Vec<u8>,
    limit: usize,
    eof: bool,
    partial: bool,
    empty_after_exit: Option<Duration>,
}

impl Pipe {
    fn new(pipe: impl Into<std::os::fd::OwnedFd>, limit: usize) -> Result<Self> {
        let file = std::fs::File::from(pipe.into());
        let fd = file.as_raw_fd();
        // SAFETY: file owns this read end throughout both calls.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        ensure!(
            flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } != -1,
            "cannot monitor Apple signing tool"
        );
        Ok(Self {
            file,
            bytes: Vec::new(),
            limit,
            eof: false,
            partial: false,
            empty_after_exit: None,
        })
    }

    // One block per stream per pass prevents a busy writer on either
    // descriptor from starving the other stream or the deadline.
    fn drain(&mut self, exited: bool, allow_prefix: bool, elapsed: Duration) -> Result<bool> {
        if self.eof {
            return Ok(false);
        }
        // With concurrent spawns another process can briefly hold the
        // close-on-exec write end. After an empty read following child
        // exit allow only EOF, never bytes supplied later by another writer.
        if self
            .empty_after_exit
            .is_some_and(|at| elapsed.saturating_sub(at) >= Duration::from_millis(50))
        {
            return self.incomplete(allow_prefix);
        }
        let mut buffer = [0; 4096];
        match self.file.read(&mut buffer) {
            Ok(0) => self.eof = true,
            Ok(_) if self.empty_after_exit.is_some() => return self.incomplete(allow_prefix),
            Ok(n) => {
                let remaining = self.limit - self.bytes.len();
                ensure!(allow_prefix || n <= remaining, QueryIssue::Oversize);
                self.partial |= n > remaining;
                self.bytes.extend_from_slice(&buffer[..n.min(remaining)]);
                return Ok(true);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if exited {
                    self.empty_after_exit.get_or_insert(elapsed);
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => return Ok(true),
            Err(_) => bail!("cannot read Apple signing tool output"),
        }
        Ok(false)
    }

    fn incomplete(&mut self, allow_prefix: bool) -> Result<bool> {
        ensure!(allow_prefix, QueryIssue::Incomplete);
        self.partial = true;
        self.eof = true;
        Ok(false)
    }
}

fn poll(
    child: &mut Child,
    task: Task,
    start: Instant,
    limit: Duration,
    watch: &mut Option<screen::Watch>,
    mut guard: impl FnMut() -> Result<()>,
) -> Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
    let mut primary = if task == Task::Sign {
        Pipe::new(
            child
                .stderr
                .take()
                .context("missing codesign diagnostics")?,
            task.maximum(),
        )?
    } else {
        Pipe::new(
            child.stdout.take().context("missing Apple tool output")?,
            task.maximum(),
        )?
    };
    let mut diagnostics = if task == Task::Identities {
        Some(Pipe::new(
            child
                .stderr
                .take()
                .context("missing identity diagnostics")?,
            DIAGNOSTIC_BYTES,
        )?)
    } else {
        None
    };
    let mut warned = false;
    loop {
        guard()?;
        let elapsed = start.elapsed();
        ensure!(elapsed < limit, task.timeout());
        let status = child.try_wait().context("check Apple signing tool")?;
        if status.is_none() && watch.is_some() {
            screen::Watch::tick(watch);
        }
        if !warned && elapsed >= Duration::from_secs(15) {
            if watch.is_some() && log_screen(task) {
                screen::Watch::log(watch, "waiting");
            }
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
        let mut progress = primary.drain(status.is_some(), task == Task::Sign, elapsed)?;
        if let Some(extra) = &mut diagnostics {
            progress |= extra.drain(status.is_some(), false, elapsed)?;
        }
        if progress {
            continue;
        }
        let descriptor = |pipe: Option<&Pipe>| libc::pollfd {
            fd: pipe.filter(|p| !p.eof).map_or(-1, |p| p.file.as_raw_fd()),
            events: libc::POLLIN,
            revents: 0,
        };
        let mut fds = [descriptor(Some(&primary)), descriptor(diagnostics.as_ref())];
        if fds.iter().all(|p| p.fd < 0) {
            if let Some(status) = status {
                return Ok((
                    status,
                    // Do not classify a plausible prefix as a complete error.
                    if primary.partial {
                        Vec::new()
                    } else {
                        primary.bytes
                    },
                    diagnostics.map_or_else(Vec::new, |p| p.bytes),
                ));
            }
            thread::sleep(Duration::from_millis(10).min(limit - elapsed));
            continue;
        }
        let ms = (limit - elapsed).as_millis().min(50) as libc::c_int;
        // SAFETY: two initialized entries, each either ignored or owned above.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) } < 0
            && std::io::Error::last_os_error().kind() != ErrorKind::Interrupted
        {
            bail!("cannot wait for Apple signing tool");
        }
    }
}

#[cfg(test)]
#[path = "signing/tests.rs"]
mod tests;
