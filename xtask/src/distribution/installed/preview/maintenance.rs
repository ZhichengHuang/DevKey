//! Reversible relocation of one verified, user-owned ad hoc preview. Never
//! execute the installed helper, remove a bundle, or write any policy file.
use super::{
    NAME, absent, account, directory, publish, same_directory, signatures, valid_pin, verify,
};
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File},
    io::ErrorKind,
    net::{Ipv4Addr, SocketAddr, TcpStream},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const BACKUPS: &str = ".devkey-preview-backups";
const JOBS: [&str; 3] = [
    "dev.devkey.preview",
    "dev.devkey.preview-bridge",
    "dev.devkey.tunnel.preview",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Retire,
    Restore,
}

fn missing(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

// If the service has ever created a lock, take that exact lock and keep it
// across the rename and final verification. Do not initialize unused homes.
struct Offline {
    config: Option<File>,
    lock: Option<File>,
}

impl Offline {
    fn acquire(home: &Path, uid: u32) -> Result<Self> {
        let path = home.join(".devkey");
        if missing(&path)? {
            return Ok(Self {
                config: None,
                lock: None,
            });
        }
        let config = directory(&path, uid)?;
        let file = path.join("server.lock");
        let lock = if missing(&file)? {
            None
        } else {
            let meta = file.symlink_metadata()?;
            ensure!(
                meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o7777 == 0o600,
                "unsafe service lock"
            );
            let guard = super::owned(&file, &meta, uid)?;
            guard
                .try_lock()
                .context("service or maintenance is active")?;
            Some(guard)
        };
        let offline = Self {
            config: Some(config),
            lock,
        };
        offline.check(home, uid)?;
        Ok(offline)
    }

    fn check(&self, home: &Path, uid: u32) -> Result<()> {
        let path = home.join(".devkey");
        let Some(dir) = &self.config else {
            ensure!(missing(&path)?, "preview state appeared during maintenance");
            return Ok(());
        };
        same_directory(&path, dir, uid)?;
        ensure!(
            dir.metadata()?.mode() & 0o7777 == 0o700,
            "expected private preview home"
        );
        ensure!(
            missing(&path.join("pending-network.json"))?,
            "complete network recovery before maintenance"
        );
        ensure!(
            missing(&path.join("control.sock"))?,
            "stop the preview authority cleanly first"
        );
        let file = path.join("server.lock");
        if let Some(guard) = &self.lock {
            let current = file.symlink_metadata()?;
            let held = guard.metadata()?;
            ensure!(
                current.is_file()
                    && current.uid() == uid
                    && current.nlink() == 1
                    && current.mode() & 0o7777 == 0o600
                    && (current.dev(), current.ino()) == (held.dev(), held.ino()),
                "service lock changed"
            );
        } else {
            ensure!(missing(&file)?, "service lock appeared during maintenance");
        }
        Ok(())
    }
}

// Fixed, bounded probes. Query only this account and discard all command
// output. An unavailable GUI domain is not evidence of an unloaded job.
fn status(program: &str, args: &[&str]) -> Result<i32> {
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    for _ in 0..80 {
        match child.try_wait() {
            Ok(Some(s)) => return s.code().context("status probe was interrupted"),
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    anyhow::bail!("could not confirm preview shutdown")
}

fn services_stopped(
    home: &Path,
    uid: u32,
    probe: impl Fn(&str, &[&str]) -> Result<i32>,
) -> Result<()> {
    let mut folder = home.to_owned();
    for part in ["Library", "LaunchAgents"] {
        folder.push(part);
        if missing(&folder)? {
            break;
        }
        ensure!(
            folder.symlink_metadata()?.is_dir(),
            "check login item directory"
        );
        if part == "LaunchAgents" {
            for job in JOBS {
                ensure!(
                    missing(&folder.join(format!("{job}.plist")))?,
                    "check preview login items before maintenance"
                );
            }
        }
    }
    let domain = format!("gui/{uid}");
    for job in JOBS {
        ensure!(
            probe("/bin/launchctl", &["print", &format!("{domain}/{job}")])? == 113,
            "disable preview services and tunnel login item first or check GUI login"
        );
    }
    ensure!(
        probe("/bin/launchctl", &["print", &domain])? == 0,
        "cannot verify GUI login domain"
    );
    for name in ["DevKey", "devkey", "devkey-tunnel"] {
        ensure!(
            probe("/usr/bin/pgrep", &["-x", "-U", &uid.to_string(), name])? == 1,
            "quit DevKey, helper, MCP and tunnel processes first or check process visibility"
        );
    }
    Ok(())
}

fn idle(home: &Path, uid: u32) -> Result<()> {
    absent(Path::new("/Applications/DevKey.app"))?;
    services_stopped(home, uid, status)?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 8791));
    ensure!(
        matches!(TcpStream::connect_timeout(&addr,Duration::from_millis(500)),Err(e) if e.kind()==ErrorKind::ConnectionRefused),
        "could not confirm preview bridge port is idle"
    );
    Ok(())
}

fn private_dir(path: &Path, uid: u32, create: bool) -> Result<File> {
    if create && missing(path)? {
        fs::DirBuilder::new().mode(0o700).create(path)?;
    }
    let dir = directory(path, uid)?;
    ensure!(
        dir.metadata()?.mode() & 0o7777 == 0o700,
        "expected private backup directory"
    );
    Ok(dir)
}

fn relocate(
    home: &Path,
    uid: u32,
    action: Action,
    pin: &str,
    idle: impl Fn() -> Result<()>,
    assess: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    // The pin also names a path component. Validate before any path use.
    valid_pin(pin)?;
    let account = directory(home, uid)?;
    let installed = home.join("Applications");
    let apps = directory(&installed, uid)?;
    let backups = home.join(BACKUPS);
    let saved = backups.join(pin);
    let retire = action == Action::Retire;
    let (from, to) = if retire {
        (&installed, &saved)
    } else {
        (&saved, &installed)
    };
    let source = from.join(NAME);
    let dest = to.join(NAME);
    let offline = Offline::acquire(home, uid)?;
    idle()?;
    if retire {
        verify(&source, uid, Some(pin), || assess(&source))?;
    }
    let base = private_dir(&backups, uid, retire)?;
    let slot = private_dir(&saved, uid, retire)?;
    absent(&dest)?;
    let stable = || -> Result<()> {
        same_directory(home, &account, uid)?;
        same_directory(&installed, &apps, uid)?;
        same_directory(&backups, &base, uid)?;
        same_directory(&saved, &slot, uid)?;
        ensure!(
            base.metadata()?.mode() & 0o7777 == 0o700 && slot.metadata()?.mode() & 0o7777 == 0o700,
            "backup permissions changed"
        );
        offline.check(home, uid)
    };
    stable()?;
    let selected = directory(&source, uid)?;
    verify(&source, uid, Some(pin), || assess(&source))?;
    idle()?;
    stable()?;
    same_directory(&source, &selected, uid)?;
    if retire {
        publish(&apps, &slot)
    } else {
        publish(&slot, &apps)
    }
    .context("cannot move preview without replacing an existing item")?;
    // No automatic rollback. A changed destination might now belong to a
    // different installation. Report which path was published on error.
    (|| -> Result<()> {
        stable()?;
        same_directory(&dest, &selected, uid)?;
        verify(&dest, uid, Some(pin), || assess(&dest))?;
        idle()?;
        stable()?;
        same_directory(&dest, &selected, uid)?;
        ensure!(missing(&source)?, "source reappeared");
        Ok(())
    })()
    .with_context(|| {
        format!(
            "moved preview to {} but final checks failed; do not launch or retry",
            dest.display()
        )
    })
}

pub fn run(action: Action, pin: &str) -> Result<()> {
    valid_pin(pin)?;
    let (home, uid) = account()?;
    ensure!(
        env::var_os("DEVKEY_HOME").is_none(),
        "unset DEVKEY_HOME before preview maintenance"
    );
    relocate(
        &home,
        uid,
        action,
        pin,
        || idle(&home, uid),
        |app| signatures(app, None, false),
    )?;
    match action {
        Action::Retire => println!("Retired preview to ~/{BACKUPS}/{pin}/{NAME}"),
        Action::Restore => println!("Restored preview to ~/Applications/{NAME}"),
    }
    println!("preview-sha256 {pin}\nConfiguration untouched. No services started.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{first_install, tests::bundle};
    use super::*;
    use crate::prebuild::staging::temporary;
    use std::{
        cell::Cell,
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn fixture(test: impl FnOnce(&Path, u32, &str) -> Result<()>) -> Result<()> {
        temporary(|home| {
            let uid = unsafe { libc::geteuid() };
            let pin = first_install(home, uid, bundle, |_| Ok(()))?;
            test(home, uid, &pin)
        })
    }

    fn state(home: &Path) -> Result<std::path::PathBuf> {
        let dir = home.join(".devkey");
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        for name in ["config.json", "network.json", "bridge.key", "server.lock"] {
            let path = dir.join(name);
            fs::write(&path, format!("opaque-{name}"))?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
        Ok(dir)
    }

    #[test]
    fn retirement_round_trip_preserves_the_original_app_and_offline_config() -> Result<()> {
        fixture(|home, uid, pin| {
            let dir = state(home)?;
            let app = home.join("Applications").join(NAME);
            let backup = home.join(BACKUPS).join(pin).join(NAME);
            let ino = app.metadata()?.ino();
            let attempt = |action| {
                relocate(
                    home,
                    uid,
                    action,
                    pin,
                    || Ok(()),
                    |_| {
                        // The authority cannot start while either copy is checked.
                        assert!(File::open(dir.join("server.lock"))?.try_lock().is_err());
                        Ok(())
                    },
                )
            };
            attempt(Action::Retire)?;
            assert!(missing(&app)?);
            assert_eq!(backup.metadata()?.ino(), ino);
            assert!(attempt(Action::Retire).is_err());
            fs::create_dir(&app)?;
            assert!(attempt(Action::Restore).is_err());
            assert_eq!(fs::read_dir(&app)?.count(), 0);
            fs::remove_dir(&app)?;
            attempt(Action::Restore)?;
            assert!(missing(&backup)?);
            assert_eq!(app.metadata()?.ino(), ino);
            assert!(attempt(Action::Restore).is_err());
            for name in ["config.json", "network.json", "bridge.key", "server.lock"] {
                assert_eq!(
                    fs::read_to_string(dir.join(name))?,
                    format!("opaque-{name}")
                );
            }
            assert_eq!(fs::read_dir(&dir)?.count(), 4);
            File::open(dir.join("server.lock"))?.try_lock()?;
            Ok(())
        })
    }

    #[test]
    fn retirement_rejects_active_server_recovery_and_untrusted_backups() -> Result<()> {
        fixture(|home, uid, pin| {
            let root = home.join(BACKUPS);
            let app = home.join("Applications").join(NAME);
            let dir = state(home)?;
            let attempt =
                |key: &str| relocate(home, uid, Action::Retire, key, || Ok(()), |_| Ok(()));
            let lock = File::open(dir.join("server.lock"))?;
            lock.try_lock()?;
            assert!(attempt(pin).is_err());
            drop(lock);
            for flag in ["control.sock", "pending-network.json"] {
                symlink("missing", dir.join(flag))?;
                assert!(attempt(pin).is_err());
                assert!(dir.join(flag).is_symlink());
                fs::remove_file(dir.join(flag))?;
            }
            assert!(attempt(&"0".repeat(64)).is_err());
            assert!(attempt("../bad").is_err());
            assert!(missing(&root)?);
            symlink(&dir, &root)?;
            assert!(attempt(pin).is_err());
            assert!(missing(&dir.join(pin))?);
            fs::remove_file(&root)?;
            fs::DirBuilder::new().mode(0o700).create(&root)?;
            symlink(&dir, root.join(pin))?;
            assert!(attempt(pin).is_err());
            assert!(missing(&dir.join(NAME))?);
            assert!(app.is_dir());
            Ok(())
        })
    }

    #[test]
    fn retirement_rechecks_after_late_starts_and_does_not_retry_after_publication() -> Result<()> {
        for case in ["appeared", "socket", "replace", "duplicate", "after"] {
            fixture(|home, uid, pin| {
                let config = home.join(".devkey");
                if case != "appeared" {
                    state(home)?;
                }
                let tick = Cell::new(0);
                let app = home.join("Applications").join(NAME);
                let backup = home.join(BACKUPS).join(pin).join(NAME);
                let ino = app.metadata()?.ino();
                let r = relocate(
                    home,
                    uid,
                    Action::Retire,
                    pin,
                    || {
                        tick.set(tick.get() + 1);
                        match (case, tick.get()) {
                            ("appeared", 2) => {
                                state(home)?;
                            }
                            ("socket", 2) => fs::write(config.join("control.sock"), "changed")?,
                            ("replace", 2) => {
                                fs::rename(config.join("server.lock"), config.join("old"))?;
                                fs::write(config.join("server.lock"), "new")?;
                                fs::set_permissions(
                                    config.join("server.lock"),
                                    fs::Permissions::from_mode(0o600),
                                )?;
                            }
                            ("duplicate", 2) => fs::create_dir(&backup)?,
                            ("after", 3) => anyhow::bail!("unexpected restart"),
                            _ => (),
                        }
                        Ok(())
                    },
                    |_| Ok(()),
                );
                assert!(r.is_err(), "{case}");
                if case == "after" {
                    assert!(
                        r.unwrap_err()
                            .to_string()
                            .contains("do not launch or retry")
                    );
                    assert!(missing(&app)?);
                    assert_eq!(backup.metadata()?.ino(), ino);
                } else {
                    assert_eq!(app.metadata()?.ino(), ino);
                    if case == "duplicate" {
                        assert_eq!(fs::read_dir(&backup)?.count(), 0);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn retirement_requires_absent_login_items_and_verified_gui_domain() -> Result<()> {
        temporary(|home| {
            let probe = |fail_at: usize, code: i32| {
                let calls = Cell::new(0);
                services_stopped(home, 501, |bin, args| {
                    let at = calls.get();
                    calls.set(at + 1);
                    let expected = match bin {
                        "/bin/launchctl" => {
                            assert_eq!(args[0], "print");
                            if args[1] == "gui/501" {
                                0
                            } else {
                                assert!(args[1].starts_with("gui/501/dev.devkey."));
                                113
                            }
                        }
                        "/usr/bin/pgrep" => {
                            assert_eq!(&args[..3], &["-x", "-U", "501"]);
                            1
                        }
                        _ => panic!("unexpected probe"),
                    };
                    Ok(if at == fail_at { code } else { expected })
                })
            };
            probe(99, 0)?;
            for i in [0, 1, 2, 4, 5, 6] {
                assert!(probe(i, 0).is_err());
                assert!(probe(i, 2).is_err());
            }
            assert!(probe(3, 113).is_err());
            let jobs = home.join("Library/LaunchAgents");
            fs::create_dir_all(&jobs)?;
            symlink("missing", jobs.join("dev.devkey.tunnel.preview.plist"))?;
            assert!(probe(99, 0).is_err());
            Ok(())
        })
    }
}
