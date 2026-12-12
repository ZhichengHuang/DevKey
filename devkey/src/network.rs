//! Bounded changes with a single, durable undo record. No command strings.
use anyhow::{Context, Result, bail, ensure};
use devkey_protocol::Network;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

pub trait Platform: Send {
    /// Return an error on any state other than the baseline or the exact test setting.
    fn active(&mut self, target: &Network) -> Result<bool>;
    fn set(&mut self, target: &Network, on: bool) -> Result<()>;
}

#[derive(Default)]
pub struct Preview(bool);
impl Platform for Preview {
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
    let mut child = Command::new(tool)
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("macOS operation timed out");
        }
        sleep(Duration::from_millis(40));
    }
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "macOS operation failed");
    let text = String::from_utf8(output.stdout)?;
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
        Network::Socks { port, .. } => {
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
impl Platform for Mac {
    fn active(&mut self, target: &Network) -> Result<bool> {
        ensure!(target.valid(), "bad target");
        let body = match target {
            Network::Dns { service } => run(SETUP, &["-getdnsservers", service])?,
            Network::Socks { service, .. } => run(SETUP, &["-getsocksfirewallproxy", service])?,
            Network::Vpn { uuid } => run(SCUTIL, &["--nc", "status", uuid])?,
        };
        parse_state(target, &body)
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
            Network::Socks { service, .. } => run(
                SETUP,
                &[
                    "-setsocksfirewallproxystate",
                    service,
                    if on { "on" } else { "off" },
                ],
            )?,
            Network::Vpn { uuid } => {
                run(SCUTIL, &["--nc", if on { "start" } else { "stop" }, uuid])?
            }
        };
        // scutil returns before the VPN finishes connecting.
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

pub struct Controller {
    dir: PathBuf,
    driver: Box<dyn Platform>,
    targets: Vec<Network>,
    pending: Option<Network>,
}
impl Controller {
    pub fn open(dir: &Path, targets: Vec<Network>, driver: Box<dyn Platform>) -> Result<Self> {
        ensure!(
            targets.len() <= 3
                && targets.iter().enumerate().all(|(i, t)| t.valid()
                    && targets[..i].iter().all(|p| p.operation() != t.operation())),
            "invalid or duplicate network target"
        );
        let path = dir.join("pending-network.json");
        let pending = match fs::read(&path) {
            Ok(bytes) => {
                let item: Network = serde_json::from_slice(&bytes)?;
                ensure!(item.valid(), "invalid recovery journal");
                Some(item)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            dir: dir.into(),
            targets,
            driver,
            pending,
        })
    }
    pub fn targets(&self) -> &[Network] {
        &self.targets
    }
    pub fn pending(&self) -> Option<&Network> {
        self.pending.as_ref()
    }
    pub fn apply(&mut self, target: &Network) -> Result<()> {
        ensure!(
            self.pending.is_none() && self.targets.contains(target),
            "unavailable target"
        );
        ensure!(!self.driver.active(target)?, "already enabled");
        let path = self.dir.join("pending-network.json");
        let tmp = self.dir.join(format!("{}.tmp", crate::random()));
        let mut file = OpenOptions::new()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&serde_json::to_vec(target)?)?;
        file.sync_all()?;
        fs::rename(tmp, path)?;
        self.pending = Some(target.clone());
        File::open(&self.dir)?.sync_all()?;
        // Check again after the durable write. Never take ownership of someone else's change.
        if !matches!(self.driver.active(target), Ok(false)) {
            self.clear()?;
            bail!("state changed during preparation")
        }
        self.driver.set(target, true)?;
        ensure!(self.driver.active(target)?, "activation not verified");
        Ok(())
    }
    fn clear(&mut self) -> Result<()> {
        let path = self.dir.join("pending-network.json");
        match fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => (),
        }
        File::open(&self.dir)?.sync_all()?;
        self.pending = None;
        Ok(())
    }
    pub fn restore(&mut self) -> Result<()> {
        let Some(target) = self.pending.as_ref() else {
            return Ok(());
        };
        // Do not overwrite changes made by the user or another configuration tool.
        if self
            .driver
            .active(target)
            .context("check current setting")?
        {
            self.driver.set(target, false)?;
            ensure!(!self.driver.active(target)?, "restoration not verified");
        }
        self.clear()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
