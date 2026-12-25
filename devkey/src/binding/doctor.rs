//! Read just the user-level Codex configuration, never execute commands from
//! it. Keep effective-profile checks in codex-check: CLI overrides and project
//! settings can differ from the TOML file the desktop app can see.
use super::*;
use std::io::{ErrorKind, Read};
use zeroize::Zeroizing;

const LIMIT: u64 = 256 * 1024;
type Issue = &'static str;
type Check<T> = std::result::Result<T, Issue>;

fn read(dir: &Path) -> Check<Zeroizing<Vec<u8>>> {
    let error = |e: std::io::Error| {
        if e.kind() == ErrorKind::NotFound {
            "missing"
        } else {
            "unreadable"
        }
    };
    if !dir.is_absolute() {
        return Err("unreadable");
    }
    let meta = fs::symlink_metadata(dir).map_err(error)?;
    if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o022 != 0 {
        return Err("unsafe");
    }
    let path = dir.join("config.toml");
    let stamp = |m: fs::Metadata| -> Check<_> {
        if !m.is_file()
            || m.uid() != uid()
            || m.nlink() != 1
            || m.mode() & 0o6022 != 0
            || m.len() > LIMIT
        {
            return Err("unsafe");
        }
        Ok((
            m.dev(),
            m.ino(),
            m.len(),
            m.ctime(),
            m.ctime_nsec(),
            m.mtime(),
            m.mtime_nsec(),
        ))
    };
    let before = stamp(fs::symlink_metadata(&path).map_err(error)?)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(&path)
        .map_err(error)?;
    if stamp(file.metadata().map_err(error)?)? != before {
        return Err("changed");
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(before.2 as usize + 1));
    Read::take(&file, before.2 + 1)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() as u64 != before.2
        || stamp(file.metadata().map_err(error)?)? != before
        || stamp(fs::symlink_metadata(path).map_err(error)?)? != before
    {
        return Err("changed");
    }
    Ok(bytes)
}

fn entry(bytes: &[u8], binary: &Path, system: bool, home: Option<&Path>) -> Check<String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "invalidToml")?;
    let config: toml::Table = toml::from_str(text).map_err(|_| "invalidToml")?;
    let servers = config
        .get("mcp_servers")
        .ok_or("missing")?
        .as_table()
        .ok_or("optionsMismatch")?;
    let mut table = servers
        .get("devkey")
        .ok_or("missing")?
        .as_table()
        .ok_or("optionsMismatch")?
        .clone();
    if let Some(enabled) = table.remove("enabled") {
        match enabled.as_bool() {
            Some(false) => return Err("disabled"),
            Some(true) => (),
            None => return Err("optionsMismatch"),
        }
    }
    if table.get("command").and_then(toml::Value::as_str)
        != Some(binary.to_str().ok_or("helperMismatch")?)
    {
        return Err("helperMismatch");
    }
    let args = table
        .get("args")
        .and_then(toml::Value::as_array)
        .ok_or("unbound")?;
    let (mode, pin) = match args.as_slice() {
        [cmd, pin] if cmd.as_str() == Some("mcp-bound") => (false, pin),
        [flag, cmd, pin]
            if flag.as_str() == Some("--system") && cmd.as_str() == Some("mcp-bound") =>
        {
            (true, pin)
        }
        _ => return Err("unbound"),
    };
    if mode != system {
        return Err("modeMismatch");
    }
    let pin = pin
        .as_str()
        .filter(|v| codex_config::valid(v))
        .ok_or("unbound")?;
    let expected = codex_config::render(binary, system, pin, home).ok_or("optionsMismatch")?;
    let reference: toml::Table = toml::from_str(&expected).map_err(|_| "optionsMismatch")?;
    if reference["mcp_servers"]["devkey"].as_table() != Some(&table) {
        return Err("optionsMismatch");
    }
    Ok(pin.to_owned())
}

pub(super) struct Bound {
    pub peer: BufReader<UnixStream>,
    pub deployment: Value,
    pin: String,
    system: bool,
    directory: PathBuf,
    profile: Zeroizing<Vec<u8>>,
}

impl Bound {
    pub async fn recheck(&mut self) -> Result<()> {
        ensure!(
            inspect(&mut self.peer, self.system).await? == self.pin,
            MISMATCH
        );
        ensure!(
            check::health(&mut self.peer, self.system).await? == self.deployment,
            MISMATCH
        );
        ensure!(
            read(&self.directory).is_ok_and(|current| current == self.profile),
            MISMATCH
        );
        Ok(())
    }
}

pub(super) async fn diagnose(sock: &Path, system: bool) -> Check<Bound> {
    let dir = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|v| PathBuf::from(v).join(".codex")))
        .ok_or("unreadable")?;
    let home = env::var_os("DEVKEY_HOME").map(PathBuf::from);
    let binary = env::current_exe().map_err(|_| "helperMismatch")?;
    let bytes = read(&dir)?;
    let pin = entry(&bytes, &binary, system, home.as_deref())?;
    let mut peer = timeout(Duration::from_secs(4), connect(sock, system))
        .await
        .map_err(|_| "serviceUnavailable")?
        .map_err(|_| "serviceUnavailable")?;
    let running = inspect(&mut peer, system)
        .await
        .map_err(|_| "serviceMismatch")?;
    let d = check::health(&mut peer, system)
        .await
        .map_err(|_| "serviceMismatch")?;
    if d["recoveryRequired"] == true {
        return Err("recoveryRequired");
    }
    if d["phoneRevoked"] == true {
        return Err("phoneRevoked");
    }
    if d["stopped"] == true {
        return Err("stopped");
    }
    if running != pin {
        return Err("bindingChanged");
    }
    if read(&dir)? != bytes {
        return Err("changed");
    }
    Ok(Bound {
        peer,
        deployment: d,
        pin,
        system,
        directory: dir,
        profile: bytes,
    })
}

pub async fn run(sock: &Path, system: bool) -> Result<()> {
    let outcome = diagnose(sock, system).await.map(drop);
    println!(
        "{}",
        json!({"version":1,"preview":!system,"source":"userToml",
        "status":outcome.err().unwrap_or("matched")})
    );
    ensure!(
        outcome.is_ok(),
        "Codex user profile or service needs attention. No configuration was changed."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn doctor_requires_the_exact_bound_entry_ignoring_other_user_tables() {
        let binary = Path::new("/Applications/DevKey.app/Contents/Helpers/devkey");
        let home = Path::new("/Users/Example/Preview Home");
        let pin = "ab".repeat(32);
        for system in [false, true] {
            let text = codex_config::render(binary, system, &pin, Some(home)).unwrap();
            let check = |s: &str| entry(s.as_bytes(), binary, system, Some(home));
            assert_eq!(check(&text).unwrap(), pin);
            let profile = format!(
                "[unrelated]\nprivate='PRIVATE_CANARY'\n{text}enabled=true\n[mcp_servers.other]\ncommand='other'\n"
            );
            assert_eq!(check(&profile).unwrap(), pin);
            assert_eq!(check(&text.replace("devkey]", "other]")), Err("missing"));
            assert_eq!(
                check(&text.replace("DevKey.app", "Other.app")),
                Err("helperMismatch")
            );
            assert_eq!(check(&format!("{text}enabled=false")), Err("disabled"));
            assert_eq!(check(&format!("{text}enabled=1")), Err("optionsMismatch"));
            assert_eq!(check(&text.replace("mcp-bound", "mcp")), Err("unbound"));
            assert_eq!(check(&text.replace(&pin, "PRIVATE_CANARY")), Err("unbound"));
            assert_eq!(
                check(&format!("{text}cwd='PRIVATE_CANARY'")),
                Err("optionsMismatch")
            );
            assert_eq!(check(&text.replace("60", "45")), Err("optionsMismatch"));
            assert_eq!(
                check(&format!("{text}command='PRIVATE_CANARY'")),
                Err("invalidToml")
            );
            assert_eq!(
                check(&codex_config::render(binary, !system, &pin, Some(home)).unwrap()),
                Err("modeMismatch")
            );
            if !system {
                assert_eq!(
                    check(&text.replace("Preview Home", "Other")),
                    Err("optionsMismatch")
                );
            }
        }
    }

    #[test]
    fn doctor_skips_unsafe_config_files_and_never_follows_links() {
        let dir = env::temp_dir().join(random());
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let file = dir.join("config.toml");
        let alt = dir.join("other");
        let check = || read(&dir).map(|v| v.len());
        assert_eq!(check(), Err("missing"));
        fs::write(&file, b"example").unwrap();
        assert_eq!(check(), Ok(7));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(check(), Err("unsafe"));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(check(), Err("unsafe"));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&file, &alt).unwrap();
        assert_eq!(check(), Err("unsafe"));
        fs::remove_file(&file).unwrap();
        symlink(&alt, &file).unwrap();
        assert_eq!(check(), Err("unsafe"));
        fs::remove_file(&file).unwrap();
        fs::write(&file, vec![b' '; LIMIT as usize + 1]).unwrap();
        assert_eq!(check(), Err("unsafe"));
        assert_eq!(fs::read(&alt).unwrap(), b"example");
        fs::remove_dir_all(&dir).unwrap();
    }
}
