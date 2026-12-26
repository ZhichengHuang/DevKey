//! Terminate the test's own child at a precise boundary without running Drop.
//! A file-backed fake setting survives independently of the real undo journal.
//! Never invoke networksetup, scutil or the installed service.
use anyhow::{Result, ensure};
use devkey::network::{Controller, Platform};
use devkey_protocol::Network;
use std::{
    fs,
    os::unix::{fs::DirBuilderExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::Command,
};
const JOURNAL: &str = "pending-network.json";
const CHILD: &str = "DEVKEY_TEST_CRASH_FIXTURE";

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("devkey-interrupted-{}", devkey::random()));
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let fixture = Self(path);
        fs::write(fixture.0.join("setting"), "0")?;
        fs::write(fixture.0.join("changes"), "")?;
        Ok(fixture)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Disk {
    dir: PathBuf,
    target: Network,
    cut: String,
    reads: usize,
}
impl Disk {
    fn interrupt(&self, point: &str) -> Result<()> {
        if self.cut == point {
            if matches!(
                point,
                "verify" | "before-off" | "after-off" | "armed" | "activation-verify"
            ) {
                let value: serde_json::Value =
                    serde_json::from_slice(&fs::read(self.dir.join(JOURNAL))?)?;
                assert_eq!(value, serde_json::json!({"verifyOnly":self.target}));
            } else if point != "preflight" {
                let t: Network = serde_json::from_slice(&fs::read(self.dir.join(JOURNAL))?)?;
                assert_eq!(t, self.target);
            }
            fs::write(self.dir.join("cut"), point)?;
            // SAFETY: raise signals only the isolated child that calls it.
            unsafe {
                libc::raise(libc::SIGKILL);
            }
            panic!("survived test interruption")
        }
        Ok(())
    }
}
impl Platform for Disk {
    fn active(&mut self, t: &Network) -> Result<bool> {
        ensure!(t == &self.target);
        self.reads += 1;
        if self.cut == "preflight" && self.reads == 2 {
            // An unrelated application enables the same setting while
            // DevKey is still observing. No setter has been called yet.
            fs::write(self.dir.join("setting"), "1")?;
            self.interrupt("preflight")?;
        }
        let v = fs::read_to_string(self.dir.join("setting"))?;
        if matches!(self.cut.as_str(), "armed" | "verify")
            && let Ok(record) = fs::read(self.dir.join(JOURNAL))
            && serde_json::from_slice::<serde_json::Value>(&record)?
                .get("verifyOnly")
                .is_some()
        {
            self.interrupt(if v == "1" { "armed" } else { "verify" })?;
        }
        ensure!(v == "0" || v == "1", "another app changed the setting");
        Ok(v == "1")
    }
    fn wait_for_change(&mut self, t: &Network, on: bool) -> Result<()> {
        ensure!(t == &self.target);
        if on && self.cut == "activation-verify" {
            // The platform reported success but a separate actor returned
            // the target to baseline before the independent readback.
            fs::write(self.dir.join("setting"), "0")?;
        }
        Ok(())
    }
    fn set(&mut self, t: &Network, on: bool) -> Result<()> {
        ensure!(self.active(t)? != on);
        self.interrupt(if on { "before-on" } else { "before-off" })?;
        let n = if on { "1" } else { "0" };
        fs::write(self.dir.join("setting"), n)?;
        let history = self.dir.join("changes");
        fs::write(&history, fs::read_to_string(&history)? + n)?;
        self.interrupt(if on { "after-on" } else { "after-off" })
    }
}

fn targets() -> [Network; 5] {
    let s = "Lab".to_owned();
    [
        Network::Dns { service: s.clone() },
        Network::Http {
            service: s.clone(),
            port: 8800,
        },
        Network::Https {
            service: s.clone(),
            port: 8800,
        },
        Network::Socks {
            service: s,
            port: 8801,
        },
        Network::Vpn {
            uuid: "00000000-0000-4000-8000-000000000001".into(),
        },
    ]
}

fn child(dir: &Path) -> Result<()> {
    ensure!(dir.parent() == Some(std::env::temp_dir().as_path()));
    let nonce = dir
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_prefix("devkey-interrupted-")
        .unwrap();
    ensure!(uuid::Uuid::parse_str(nonce)?.to_string() == nonce);
    let t = targets()[std::env::var("DEVKEY_TEST_NETWORK_INDEX")?.parse::<usize>()?].clone();
    let cut = std::env::var("DEVKEY_TEST_INTERRUPT_AT")?;
    let fake = || Disk {
        dir: dir.into(),
        target: t.clone(),
        cut: cut.clone(),
        reads: 0,
    };
    let retry = dir.join(JOURNAL).try_exists()?;
    let mut c = Controller::recover(dir, Box::new(fake()))?.configure(vec![t.clone()])?;
    assert!(!retry, "missed interruption during recovery");
    if cut == "activation-verify" {
        assert!(c.apply(&t).is_err());
        fake().interrupt("activation-verify")?;
        panic!("missed interruption after failed activation check");
    }
    c.apply(&t)?;
    fake().interrupt("active")?;
    c.restore()?;
    panic!("missed interruption point")
}

fn interrupt_at(dir: &Path, i: usize, point: &str) -> Result<()> {
    let result = Command::new(std::env::current_exe()?)
        .args(["--exact", "interrupted_network_recovery"])
        .env(CHILD, dir)
        .env("DEVKEY_TEST_NETWORK_INDEX", i.to_string())
        .env("DEVKEY_TEST_INTERRUPT_AT", point)
        .output()?;
    assert_eq!(
        result.status.signal(),
        Some(libc::SIGKILL),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(fs::read_to_string(dir.join("cut"))?, point);
    fs::remove_file(dir.join("cut"))?;
    Ok(())
}

#[test]
fn interrupted_network_recovery() -> Result<()> {
    if let Some(dir) = std::env::var_os(CHILD) {
        return child(Path::new(&dir));
    }
    for (i, t) in targets().iter().enumerate() {
        for point in [
            "preflight",
            "before-on",
            "after-on",
            "activation-verify",
            "active",
            "before-off",
            "after-off",
            "conflict",
            "retry-before-off",
            "retry-after-off",
            "verify",
            "retry-verify",
            "baseline-verify",
            "armed",
            "retry-armed",
            "reopened",
            "retry-reopened",
        ] {
            let fixture = Fixture::new()?;
            let dir = &fixture.0;
            let state = dir.join("setting");
            let changes = dir.join("changes");
            let journal = dir.join(JOURNAL);
            let cut = if point == "baseline-verify" {
                "before-on"
            } else if point == "reopened" {
                "after-off"
            } else if point == "conflict" || point.starts_with("retry-") {
                "active"
            } else {
                point
            };
            let restart = || {
                Controller::recover(
                    dir,
                    Box::new(Disk {
                        dir: dir.clone(),
                        target: t.clone(),
                        cut: String::new(),
                        reads: 0,
                    }),
                )
            };
            interrupt_at(dir, i, cut)?;
            if point == "preflight" {
                let restarted = restart()?;
                assert_eq!(
                    fs::read_to_string(&state)?,
                    "1",
                    "external setting was disabled"
                );
                assert_eq!(fs::read_to_string(&changes)?, "");
                assert!(restarted.startup_recovery().is_none());
                assert!(restarted.pending().is_none());
                assert!(!journal.try_exists()?);
                println!("{} at {point}: verified", t.operation());
                continue;
            }
            if let Some(second) = point.strip_prefix("retry-") {
                // The first crash left a valid undo. Interrupt the startup
                // recovery separately and check consumption at the exact cut.
                assert_eq!(serde_json::from_slice::<Network>(&fs::read(&journal)?)?, *t);
                interrupt_at(
                    dir,
                    i,
                    if second == "reopened" {
                        "after-off"
                    } else {
                        second
                    },
                )?;
            } else if point == "baseline-verify" {
                interrupt_at(dir, i, "verify")?;
            }
            let before_off = point.ends_with("before-off") || point.ends_with("armed");
            if before_off || point.ends_with("verify") || point.ends_with("reopened") {
                let record = fs::read(&journal)?;
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&record)?,
                    serde_json::json!({"verifyOnly":t})
                );
                // Older versions must fail closed, never replay this record.
                assert!(serde_json::from_slice::<Network>(&record).is_err());
                let history = if point == "baseline-verify" {
                    ""
                } else if before_off || point == "activation-verify" {
                    "1"
                } else {
                    "10"
                };
                // A crash before the setter may leave the test setting on.
                // A crash after it may be followed by a user reactivation.
                assert_eq!(
                    fs::read_to_string(&state)?,
                    if before_off { "1" } else { "0" }
                );
                fs::write(&state, "1")?;
                for _ in 0..2 {
                    let mut fresh = restart()?;
                    assert_eq!(fresh.startup_event(), Some("recovery_required"));
                    assert_eq!(fresh.pending(), Some(t));
                    assert!(fresh.restore().is_err());
                    assert_eq!(fs::read_to_string(&state)?, "1");
                    assert_eq!(fs::read_to_string(&changes)?, history);
                    assert_eq!(fs::read(&journal)?, record);
                }
                // Only a manual return to baseline may retire the marker.
                fs::write(&state, "0")?;
                let settled = restart()?;
                assert_eq!(settled.startup_event(), Some("network_baseline_confirmed"));
                assert!(settled.pending().is_none());
                assert!(!journal.try_exists()?);
                assert_eq!(fs::read_to_string(&changes)?, history);
                println!("{} at {point}: verified", t.operation());
                continue;
            }
            let record = fs::read(&journal)?;
            if point.ends_with("after-off") {
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&record)?,
                    serde_json::json!({"verifyOnly":t})
                );
            } else {
                assert_eq!(serde_json::from_slice::<Network>(&record)?, *t);
            }
            if point == "conflict" {
                fs::write(&state, "other")?;
                for _ in 0..2 {
                    let c = restart()?;
                    assert_eq!(c.startup_event(), Some("recovery_required"));
                    assert_eq!(c.pending(), Some(t));
                    assert_eq!(fs::read(&journal)?, record);
                    assert_eq!(fs::read_to_string(&state)?, "other");
                    assert_eq!(fs::read_to_string(&changes)?, "1");
                }
                fs::write(&state, "1")?;
            }
            let c = restart()?;
            let observation = c.startup_recovery().unwrap();
            assert_eq!(observation.operation, t.operation());
            assert_eq!(
                observation.event,
                match point {
                    "before-on" | "after-off" | "retry-after-off" => "network_baseline_confirmed",
                    _ => "network_restored",
                }
            );
            assert_eq!(c.pending(), None);
            drop(c);
            assert!(!journal.try_exists()?);
            assert_eq!(restart()?.startup_recovery(), None);
            assert_eq!(fs::read_to_string(&state)?, "0");
            assert_eq!(
                fs::read_to_string(&changes)?,
                if point == "before-on" { "" } else { "10" }
            );
            println!("{} at {point}: verified", t.operation());
        }
    }
    Ok(())
}
