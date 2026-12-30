//! Bounded changes with a single, durable undo record. No command strings.
mod companion;
mod draft;
use anyhow::{Context, Result, bail, ensure};
pub use companion::ProxyBaseline;
use devkey_protocol::Network;
pub use draft::draft_macos;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::fd::AsRawFd,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

pub fn validate_targets(targets: &[Network]) -> Result<()> {
    ensure!(
        targets.len() <= 5
            && targets
                .iter()
                .enumerate()
                .all(|(i, t)| t.valid()
                    && targets[..i].iter().all(|p| p.operation() != t.operation())),
        "invalid or duplicate network target"
    );
    Ok(())
}

pub trait Platform: Send {
    /// Return an error on any state other than the baseline or the exact test setting.
    fn active(&mut self, target: &Network) -> Result<bool>;
    /// Issue the command only. An undo must be consumed before entering this method.
    fn set(&mut self, target: &Network, on: bool) -> Result<()>;
    fn wait_for_change(&mut self, _target: &Network, _on: bool) -> Result<()> {
        Ok(())
    }
    /// Discard a simulation after a blocked recovery. A real driver must
    /// leave this as a no-op. No platform setter is allowed on this path.
    fn discard_preview(&mut self) {}
    fn active_for_restore(&mut self, target: &Network) -> Result<bool> {
        self.active(target)
    }
}

#[derive(Default)]
pub struct Preview(bool);
impl Platform for Preview {
    fn discard_preview(&mut self) {
        // The owner cannot manually reset this process-local flag in Settings.
        self.0 = false;
    }
    fn active(&mut self, _: &Network) -> Result<bool> {
        Ok(self.0)
    }
    fn set(&mut self, _: &Network, on: bool) -> Result<()> {
        self.0 = on;
        Ok(())
    }
}

pub struct Mac;
const SETUP: &str = "/usr/sbin/networksetup";
const SCUTIL: &str = "/usr/sbin/scutil";
fn run(tool: &str, args: &[&str]) -> Result<String> {
    ensure!(
        cfg!(target_os = "macos") && unsafe { libc::geteuid() } == 0,
        "system mode required"
    );
    invoke(tool, args)
}
fn invoke(tool: &str, args: &[&str]) -> Result<String> {
    let mut child = Command::new(tool)
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = collect_output(&mut child, Duration::from_secs(3));
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

// Drain during execution to avoid filling the pipe. Never switch back to a
// blocking read after exit: another process may still own the write end.
fn collect_output(child: &mut Child, timeout: Duration) -> Result<String> {
    const MAX: usize = 64 * 1024;
    let start = Instant::now();
    let stdout = child.stdout.as_mut().context("missing output pipe")?;
    let fd = stdout.as_raw_fd();
    // SAFETY: fd belongs to this child stdout and remains open for both calls.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        "cannot configure output pipe"
    );
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    let mut eof = false;
    loop {
        ensure!(start.elapsed() < timeout, "macOS operation timed out");
        if !eof {
            match child.stdout.as_mut().unwrap().read(&mut buf) {
                Ok(0) => eof = true,
                Ok(count) => {
                    ensure!(bytes.len() + count <= MAX, "excessive macOS output");
                    bytes.extend_from_slice(&buf[..count]);
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "macOS operation failed");
            if eof {
                break;
            }
        }
        sleep(Duration::from_millis(20));
    }
    let text = String::from_utf8(bytes)?;
    ensure!(!text.contains("** Error:"), "macOS rejected the setting");
    Ok(text.trim().to_owned())
}
fn parse_state(target: &Network, body: &str) -> Result<bool> {
    match target {
        Network::Dns { service } => {
            if body == format!("There aren't any DNS Servers set on {service}.") {
                return Ok(false);
            }
            if body == "127.0.0.1" {
                return Ok(true);
            }
        }
        Network::Socks { port, .. } | Network::Http { port, .. } | Network::Https { port, .. } => {
            // Keep the existing server, port and authentication settings intact.
            for (on, flag) in [(true, "Yes"), (false, "No")] {
                if body
                    == format!(
                        "Enabled: {flag}\nServer: 127.0.0.1\nPort: {port}\nAuthenticated Proxy Enabled: 0"
                    )
                {
                    return Ok(on);
                }
            }
        }
        Network::Vpn { .. } => match body.lines().next() {
            Some("Connected") => return Ok(true),
            Some("Disconnected") => return Ok(false),
            _ => (),
        },
    }
    bail!("unexpected network state")
}
// Only recovery may wait for an in-flight VPN operation. The initial baseline
// check still rejects a VPN which was connecting before the user approved.
fn settled_vpn(
    mut read: impl FnMut() -> Result<String>,
    mut wait: impl FnMut() -> bool,
) -> Result<bool> {
    loop {
        match read()?.lines().next() {
            Some("Disconnected") => return Ok(false),
            Some("Connected") => return Ok(true),
            Some("Connecting" | "Disconnecting") if wait() => (),
            _ => bail!("VPN state not confirmed"),
        }
    }
}
// The proxy endpoints are preconfigured by the operator. Only inspect or
// toggle one switch. Never pass server, port, credentials or PAC settings
// to a setter, even when HTTP and HTTPS share the same endpoint.
fn proxy_args(target: &Network, change: Option<bool>) -> Result<Vec<&str>> {
    ensure!(target.valid(), "bad proxy target");
    let (service, get, set) = match target {
        Network::Socks { service, .. } => (
            service,
            "-getsocksfirewallproxy",
            "-setsocksfirewallproxystate",
        ),
        Network::Http { service, .. } => (service, "-getwebproxy", "-setwebproxystate"),
        Network::Https { service, .. } => {
            (service, "-getsecurewebproxy", "-setsecurewebproxystate")
        }
        _ => bail!("not a proxy"),
    };
    Ok(match change {
        None => vec![get, service],
        Some(on) => vec![set, service, if on { "on" } else { "off" }],
    })
}

/// Independently read the registered setting, including from the ordinary
/// operator account in an installed-system test. No general command interface.
pub fn observe_macos(target: &Network) -> Result<bool> {
    ensure!(
        cfg!(target_os = "macos") && target.valid(),
        "expected a valid macOS target"
    );
    parse_state(target, &read_setting(target, invoke)?)
}

// Both observers share the exact same read-only tool and argument allowlist.
fn read_setting(
    target: &Network,
    mut read: impl FnMut(&str, &[&str]) -> Result<String>,
) -> Result<String> {
    ensure!(target.valid(), "bad network target");
    match target {
        Network::Dns { service } => read(SETUP, &["-getdnsservers", service]),
        Network::Socks { .. } | Network::Http { .. } | Network::Https { .. } => {
            read(SETUP, &proxy_args(target, None)?)
        }
        Network::Vpn { uuid } => read(SCUTIL, &["--nc", "status", uuid]),
    }
}

impl Platform for Mac {
    fn active(&mut self, target: &Network) -> Result<bool> {
        ensure!(unsafe { libc::geteuid() } == 0, "system mode required");
        observe_macos(target)
    }
    fn active_for_restore(&mut self, target: &Network) -> Result<bool> {
        let Network::Vpn { uuid } = target else {
            return self.active(target);
        };
        ensure!(target.valid(), "bad target");
        let deadline = Instant::now() + Duration::from_secs(4);
        settled_vpn(
            || run(SCUTIL, &["--nc", "status", uuid]),
            || {
                sleep(Duration::from_millis(250));
                Instant::now() < deadline
            },
        )
    }
    fn set(&mut self, target: &Network, on: bool) -> Result<()> {
        ensure!(target.valid(), "bad target");
        match target {
            Network::Dns { service } => run(
                SETUP,
                &[
                    "-setdnsservers",
                    service,
                    if on { "127.0.0.1" } else { "Empty" },
                ],
            )?,
            Network::Socks { .. } | Network::Http { .. } | Network::Https { .. } => {
                run(SETUP, &proxy_args(target, Some(on))?)?
            }
            Network::Vpn { uuid } => {
                run(SCUTIL, &["--nc", if on { "start" } else { "stop" }, uuid])?
            }
        };
        Ok(())
    }
    fn wait_for_change(&mut self, target: &Network, on: bool) -> Result<()> {
        // scutil returns before the VPN finishes connecting or disconnecting.
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let actual = self.active(target);
            if matches!(actual,Ok(state) if state==on) {
                return Ok(());
            }
            if !matches!(target, Network::Vpn { .. }) || Instant::now() >= deadline {
                bail!("state change unconfirmed")
            }
            sleep(Duration::from_millis(250));
        }
    }
}

const JOURNAL: &str = "pending-network.json";

// Keep the original bare Network while an undo may be needed. The
// verify-only envelope deliberately fails decoding as an old undo record.
#[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
enum Journal {
    Undo(Network),
    Verify {
        #[serde(rename = "verifyOnly")]
        target: Network,
    },
}

impl Journal {
    fn target(&self) -> &Network {
        match self {
            Self::Undo(t) | Self::Verify { target: t } => t,
        }
    }
}

fn read_bytes(dir: &Path) -> Result<Option<Vec<u8>>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(JOURNAL))
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0,
        "unsafe recovery journal"
    );
    let mut bytes = Vec::new();
    file.take(1025).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1024, "oversized recovery journal");
    Ok(Some(bytes))
}

fn read_journal(dir: &Path) -> Result<Option<Journal>> {
    let Some(bytes) = read_bytes(dir)? else {
        return Ok(None);
    };
    Ok(Some(decode_journal(&bytes)?))
}
fn decode_journal(bytes: &[u8]) -> Result<Journal> {
    let record: Journal = serde_json::from_slice(bytes)?;
    ensure!(record.target().valid(), "invalid recovery journal");
    Ok(record)
}

// The exclusive service lock serializes journal writers. Publish only
// complete private files and leave the existing record intact on failure.
fn staged_record(dir: &Path, data: &[u8], publish: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let tmp = dir.join(format!("{}.tmp", crate::random()));
    let mut file = OpenOptions::new()
        .write(true)
        .mode(0o600)
        .create_new(true)
        .open(&tmp)?;
    let result = (|| {
        file.write_all(data)?;
        file.sync_all()?;
        publish(&tmp)
    })();
    let _ = fs::remove_file(tmp);
    result
}

// Only a newly consumed undo may issue a command. Keep the exact snapshot
// for a final check after the potentially slow platform getter.
enum Undo {
    AlreadyConsumed,
    Published(Vec<u8>),
    Lost(Option<Vec<u8>>),
}

fn mark_verification(dir: &Path, target: &Network) -> Result<Undo> {
    let original = read_bytes(dir)?;
    let record = original
        .as_deref()
        .and_then(|bytes| serde_json::from_slice::<Journal>(bytes).ok());
    let permit = match record {
        Some(Journal::Verify { target: disk }) if disk == *target => Undo::AlreadyConsumed,
        Some(Journal::Undo(disk)) if disk == *target => {
            let next = serde_json::to_vec(&Journal::Verify {
                target: target.clone(),
            })?;
            staged_record(dir, &next, |tmp| {
                ensure!(read_bytes(dir)? == original, "journal changed");
                fs::rename(tmp, dir.join(JOURNAL))?;
                Ok(())
            })?;
            Undo::Published(next)
        }
        // A lost or conflicting live record cannot replay this target.
        // Keep the existing best-effort cleanup for the in-memory target.
        // Never use a conflicting file as instructions or overwrite it.
        // Startup always requires strict decoding in read_journal first.
        _ => Undo::Lost(original),
    };
    File::open(dir)?.sync_all()?;
    Ok(permit)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    Ready,
    AlreadyActive,
    Unknown,
    Busy,
    RecoveryRequired,
    Stopped,
}

/// One startup observation, never a grant or a statement about current state.
/// Keep the operation kind only. The old target may belong to another policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartupRecovery {
    pub operation: &'static str,
    pub event: &'static str,
}

#[derive(PartialEq, Eq)]
enum Phase {
    // Only the publishing process can know the setter was never called.
    Preparing,
    Undo,
    // Never send another off command, even if the same value reappears.
    Verify { synced: bool },
}

struct Pending {
    target: Network,
    phase: Phase,
}

impl Pending {
    // Do not re-arm an undo in this process, even if the durable marker
    // cannot be written. A later retry may repair it, never run the setter.
    fn consume_undo(&mut self, dir: &Path) -> Result<Undo> {
        self.phase = Phase::Verify { synced: false };
        let permit = mark_verification(dir, &self.target)?;
        self.phase = Phase::Verify {
            synced: !matches!(permit, Undo::Lost(_)),
        };
        Ok(permit)
    }
}

// A verified baseline is enough to finish cleanup. Only a tracked undo
// can also support the next round of an existing approval.
pub(crate) enum Restoration {
    VerifiedOnly,
    TrackedUndo,
    UntrackedUndo,
}

pub struct Controller {
    dir: PathBuf,
    driver: Box<dyn Platform>,
    targets: Vec<Network>,
    pending: Option<Pending>,
    startup: Option<StartupRecovery>,
    // Kept private until policy load. Drop stale targets rather than
    // matching just the operation name after a service restart.
    startup_target: Option<Network>,
}
impl Controller {
    /// Called by the exclusive lock holder, before opening any new policy or keys.
    /// A failed restore leaves the controller available only for inspection and retry.
    pub fn recover(dir: &Path, driver: Box<dyn Platform>) -> Result<Self> {
        let mut controller = Self {
            dir: dir.into(),
            targets: Vec::new(),
            driver,
            pending: read_journal(dir)?.map(|record| match record {
                Journal::Undo(target) => Pending {
                    target,
                    phase: Phase::Undo,
                },
                Journal::Verify { target } => Pending {
                    target,
                    phase: Phase::Verify { synced: false },
                },
            }),
            startup: None,
            startup_target: None,
        };
        if let Some(target) = controller.pending() {
            let operation = target.operation();
            controller.startup_target = Some(target.clone());
            let event = match controller.restore_pending() {
                Ok(Restoration::VerifiedOnly) => "network_baseline_confirmed",
                Ok(Restoration::TrackedUndo | Restoration::UntrackedUndo) => "network_restored",
                Err(_) => "recovery_required",
            };
            controller.startup = Some(StartupRecovery { operation, event });
        }
        Ok(controller)
    }
    pub fn startup_recovery(&self) -> Option<StartupRecovery> {
        self.startup
    }
    pub fn startup_event(&self) -> Option<&'static str> {
        self.startup.map(|r| r.event)
    }
    pub fn configure(mut self, targets: Vec<Network>) -> Result<Self> {
        validate_targets(&targets)?;
        self.startup_target = self
            .startup_target
            .filter(|target| targets.contains(target));
        self.targets = targets;
        Ok(self)
    }
    pub(super) fn startup_target(&self) -> Option<&Network> {
        self.startup_target
            .as_ref()
            .filter(|t| self.targets.contains(t))
    }
    pub fn targets(&self) -> &[Network] {
        &self.targets
    }
    pub fn pending(&self) -> Option<&Network> {
        self.pending.as_ref().map(|p| &p.target)
    }
    pub(crate) fn activation_attempted(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| p.phase != Phase::Preparing)
    }

    pub(crate) fn verification_only(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|p| matches!(p.phase, Phase::Verify { .. }))
    }

    // Only the local operator may request this observation. A successful
    // directory sync alone cannot attest to the current journal contents.
    pub(crate) fn verification_recorded(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            matches!(p.phase, Phase::Verify { synced: true })
            && matches!(read_journal(&self.dir), Ok(Some(Journal::Verify { target })) if target == p.target)
        })
    }

    /// Only inspect an administrator-selected target. Unknown output and failures
    /// are deliberately indistinguishable to the client. Never leak command output.
    pub(crate) fn check(&mut self, target: &Network) -> Readiness {
        if self.pending.is_some() {
            return Readiness::Busy;
        }
        if !self.targets.contains(target) || !matches!(read_journal(&self.dir), Ok(None)) {
            return Readiness::Unknown;
        }
        let observation = self.driver.active(target);
        // A system getter can block. Never report a clean baseline when a
        // recovery file appeared during the read, even before requesting.
        if !matches!(read_journal(&self.dir), Ok(None)) {
            return Readiness::Unknown;
        }
        match observation {
            Ok(false) => Readiness::Ready,
            Ok(true) => Readiness::AlreadyActive,
            Err(_) => Readiness::Unknown,
        }
    }
    pub(crate) fn confirm_baseline(&mut self, target: &Network) -> bool {
        self.check(target) == Readiness::Ready
    }

    // A historical receipt is not a live observation. Check the approved
    // target and undo record both before and after the bounded OS getter.
    pub(crate) fn confirm_applied(&mut self, target: &Network) -> bool {
        let recorded = || matches!(read_journal(&self.dir), Ok(Some(Journal::Undo(ref disk))) if disk == target);
        let Some(pending) = self.pending.as_mut() else {
            return false;
        };
        if pending.phase != Phase::Undo
            || &pending.target != target
            || !self.targets.contains(target)
            || !recorded()
        {
            return false;
        }
        match self.driver.active(target) {
            Ok(true) => recorded(),
            // An exact baseline ends our ownership. If another program
            // enables the same target later, cleanup may only verify it.
            // Persist this before the caller checks expiry or wake, either
            // of which can immediately trigger restoration.
            Ok(false) => {
                let _ = pending.consume_undo(&self.dir);
                false
            }
            // Unknown is not evidence that our change has gone away.
            Err(_) => false,
        }
    }

    pub fn apply(&mut self, target: &Network) -> Result<()> {
        self.apply_checked(target, || true)
    }
    pub(crate) fn apply_checked(
        &mut self,
        target: &Network,
        allowed: impl FnOnce() -> bool,
    ) -> Result<()> {
        ensure!(
            self.pending.is_none() && self.targets.contains(target),
            "unavailable target"
        );
        ensure!(!self.driver.active(target)?, "already enabled");
        let path = self.dir.join(JOURNAL);
        staged_record(&self.dir, &serde_json::to_vec(target)?, |tmp| {
            // A state query can block. A crash during this last observation
            // must not leave an undo record for an unrelated activation.
            ensure!(
                !self.driver.active(target)?,
                "state changed during preparation"
            );
            fs::hard_link(tmp, path)?;
            Ok(())
        })
        .context("publish recovery journal")?;
        self.pending = Some(Pending {
            target: target.clone(),
            phase: Phase::Preparing,
        });
        File::open(&self.dir)?.sync_all()?;
        ensure!(
            matches!(read_journal(&self.dir)?, Some(Journal::Undo(ref disk)) if disk == target),
            "journal changed"
        );
        if !allowed() {
            self.clear()?;
            bail!("approval no longer current")
        }
        // Even a failed setter can have partially applied a change.
        self.pending
            .as_mut()
            .context("missing recovery state")?
            .phase = Phase::Undo;
        self.driver.set(target, true)?;
        self.driver.wait_for_change(target, true)?;
        ensure!(self.confirm_applied(target), "activation not verified");
        Ok(())
    }
    fn clear(&mut self) -> Result<Option<Vec<u8>>> {
        let path = self.dir.join(JOURNAL);
        let removed = read_bytes(&self.dir)?;
        if let Some(bytes) = &removed {
            let disk = decode_journal(bytes)?;
            ensure!(
                Some(disk.target()) == self.pending()
                    && matches!(disk, Journal::Verify { .. }) == self.verification_only(),
                "journal changed"
            );
            fs::remove_file(path)?;
        }
        File::open(&self.dir)?.sync_all()?;
        self.pending = None;
        Ok(removed)
    }
    pub fn restore(&mut self) -> Result<()> {
        self.restore_pending().map(|_| ())
    }
    pub(crate) fn restore_pending(&mut self) -> Result<Restoration> {
        let Some(pending) = self.pending.as_mut() else {
            return Ok(Restoration::VerifiedOnly);
        };
        if pending.phase == Phase::Preparing {
            // Publication, sync or the last approval check failed. Only
            // clean up our journal, never change someone else's setting.
            self.clear()?;
            return Ok(Restoration::VerifiedOnly);
        }
        let target = &pending.target;
        let verifying = matches!(pending.phase, Phase::Verify { .. });
        let needs_undo = pending.phase == Phase::Undo
            && self
                .driver
                .active_for_restore(target)
                .context("check current setting")?;
        // Both an error and a crash inside set() can follow a successful
        // change. Consume the undo in memory and on disk BEFORE that call.
        // In the resulting crash window the operator may need to restore
        // the baseline manually. Never replay a potentially completed undo.
        let permit = pending.consume_undo(&self.dir)?;
        let target = &pending.target;
        // When a write failure prevented the first undo, a preview would
        // otherwise stay active forever. Only discard the in-memory mock
        // after confirming a matching marker. Still require normal readback.
        if verifying && !matches!(permit, Undo::Lost(_)) {
            self.driver.discard_preview();
        }
        // Do not act on the pre-journal observation across fsync.
        let changed =
            needs_undo && !matches!(permit, Undo::AlreadyConsumed) && self.driver.active(target)?;
        if changed {
            let current = read_bytes(&self.dir)?;
            ensure!(
                match &permit {
                    Undo::Published(bytes) => current.as_ref() == Some(bytes),
                    Undo::Lost(before) => &current == before,
                    Undo::AlreadyConsumed => false,
                },
                "journal changed"
            );
            self.driver.set(target, false)?;
            self.driver.wait_for_change(target, false)?;
        }
        ensure!(!self.driver.active(target)?, "restoration not verified");
        let removed = self.clear()?;
        Ok(match permit {
            _ if !changed => Restoration::VerifiedOnly,
            Undo::Published(bytes) if removed.as_ref() == Some(&bytes) => Restoration::TrackedUndo,
            _ => Restoration::UntrackedUndo,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_is_drained_bounded_and_checked() {
        for (script, expected) in [
            ("printf 'Disconnected\n'", Some("Disconnected")),
            ("printf 'Connected'; exit 1", None),
            ("printf '** Error: denied'", None),
            ("head -c 65537 /dev/zero", None),
        ] {
            let mut child = Command::new("/bin/sh")
                .args(["-c", script])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let result = collect_output(&mut child, Duration::from_secs(3));
            let _ = child.kill();
            child.wait().unwrap();
            assert_eq!(result.ok().as_deref(), expected);
        }
    }

    #[test]
    fn inherited_stdout_does_not_freeze_recovery_after_tool_exit() {
        // The direct child exits successfully while a second writer is open.
        let (reader, writer) = std::io::pipe().unwrap();
        let mut child = Command::new("/usr/bin/true")
            .stdout(writer.try_clone().unwrap())
            .spawn()
            .unwrap();
        child.stdout = Some(std::os::fd::OwnedFd::from(reader).into());
        assert!(child.wait().unwrap().success());
        let result = collect_output(&mut child, Duration::from_millis(100));
        drop(writer);
        assert_eq!(result.unwrap_err().to_string(), "macOS operation timed out");
    }

    #[test]
    fn only_exact_baselines_are_accepted() {
        let dns = Network::Dns {
            service: "Wi-Fi".into(),
        };
        assert!(!parse_state(&dns, "There aren't any DNS Servers set on Wi-Fi.").unwrap());
        assert!(parse_state(&dns, "127.0.0.1").unwrap());
        for other in [
            "",
            "10.0.0.1",
            "127.0.0.1\n::1",
            "There aren't any DNS Servers set on LAN.",
        ] {
            assert!(parse_state(&dns, other).is_err());
        }
        let proxy = Network::Socks {
            service: "Wi-Fi".into(),
            port: 1080,
        };
        let text = "Enabled: No\nServer: 127.0.0.1\nPort: 1080\nAuthenticated Proxy Enabled: 0";
        assert!(!parse_state(&proxy, text).unwrap());
        assert!(parse_state(&proxy, &text.replace("No", "Yes")).unwrap());
        for edited in [
            text.replace("1080", "1081"),
            text.replace("127.0.0.1", "proxy.example"),
            text.replace(": 0", ": 1"),
        ] {
            assert!(parse_state(&proxy, &edited).is_err());
        }
        let vpn = Network::Vpn {
            uuid: crate::random(),
        };
        assert!(parse_state(&vpn, "Connected\nExtended Status").unwrap());
        assert!(!parse_state(&vpn, "Disconnected").unwrap());
        assert!(parse_state(&vpn, "Connecting").is_err());
    }
    #[test]
    fn recovery_waits_only_for_known_vpn_transitions() {
        for (states, result) in [
            (vec!["Connecting", "Connected\nExtended Status"], true),
            (vec!["Disconnecting", "Disconnected"], false),
            (vec!["Connecting", "Disconnecting", "Disconnected"], false),
        ] {
            let mut states = states.into_iter();
            assert_eq!(
                settled_vpn(|| Ok(states.next().unwrap().into()), || true).unwrap(),
                result
            );
        }
        assert!(settled_vpn(|| Ok("Connecting".into()), || false).is_err());
        assert!(settled_vpn(|| Ok("Invalid".into()), || panic!("unexpected wait")).is_err());
        assert!(settled_vpn(|| bail!("cannot read"), || panic!("unexpected wait")).is_err());
    }
    #[test]
    fn proxy_controls_only_toggle_the_matching_switch() {
        for (kind, read, toggle) in [
            ("http", "-getwebproxy", "-setwebproxystate"),
            ("https", "-getsecurewebproxy", "-setsecurewebproxystate"),
            (
                "socks",
                "-getsocksfirewallproxy",
                "-setsocksfirewallproxystate",
            ),
        ] {
            let op = format!("network.{kind}");
            let (p, preview) = Network::parse(&op, "system|USB LAN|127.0.0.1:8080|300s").unwrap();
            assert!(!preview);
            assert_eq!(proxy_args(&p, None).unwrap(), [read, "USB LAN"]);
            for (on, flag, value) in [(true, "Yes", "on"), (false, "No", "off")] {
                assert_eq!(
                    proxy_args(&p, Some(on)).unwrap(),
                    [toggle, "USB LAN", value]
                );
                let exact = format!(
                    "Enabled: {flag}\nServer: 127.0.0.1\nPort: 8080\nAuthenticated Proxy Enabled: 0"
                );
                assert_eq!(parse_state(&p, &exact).unwrap(), on);
                for bad in [
                    exact.replace("8080", "8081"),
                    exact.replace(": 0", ": 1"),
                    exact.replace("127.0.0.1", "localhost"),
                    format!("{exact}\nUnexpected"),
                ] {
                    assert!(parse_state(&p, &bad).is_err());
                }
            }
            for addr in [
                "localhost:8080",
                "127.0.0.1:08080",
                "127.0.0.1:80",
                "127.0.0.1:65536",
                "127.0.0.2:8080",
                "user@127.0.0.1:8080",
                "127.0.0.1:8080|extra",
            ] {
                assert!(Network::parse(&op, &format!("system|USB LAN|{addr}|300s")).is_none());
            }
            let mut input = serde_json::to_value(p).unwrap();
            input["server"] = serde_json::json!("127.0.0.1");
            assert!(serde_json::from_value::<Network>(input).is_err());
        }
        assert!(
            proxy_args(
                &Network::Dns {
                    service: "LAN".into()
                },
                Some(true)
            )
            .is_err()
        );
    }

    #[test]
    fn profiles_are_exact_and_canonical() {
        let profiles: Vec<Network> =
            serde_json::from_str(include_str!("../macos/network.example.json")).unwrap();
        for p in profiles {
            for preview in [true, false] {
                assert_eq!(
                    Network::parse(p.operation(), &p.resource(preview)),
                    Some((p.clone(), preview))
                );
                assert!(
                    Network::parse(p.operation(), &p.resource(preview).replace("300s", "600s"))
                        .is_none()
                );
            }
        }
        for bad in [
            "system|-x|127.0.0.1|300s",
            "system|Wi-Fi|10.0.0.1|300s",
            "system|A\nB|127.0.0.1|300s",
        ] {
            assert!(Network::parse("network.dns", bad).is_none());
        }
    }
}
