//! A login-user connector for one locally managed DevKey phone bridge.
//! No registration, DNS writes, Cloudflare admin credentials or shell.
use devkey_site::site::{Bridge, verify_bridge};
use serde::Deserialize;
use std::{
    env,
    ffi::OsString,
    fs,
    io::{Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};
use zeroize::Zeroizing;

mod agent;
mod app;
mod pair;
mod verify;
type Result<T> = std::result::Result<T, &'static str>;
const USAGE: &str = "devkey-tunnel app [--json|--qr]\ndevkey-tunnel check|probe|verify-https|pair|wait-inbox|run|agent PLIST|check-agent PLIST ZONE PLAN --preview|--system MAC TUNNEL_UUID CREDENTIALS_DIRECTORY [--subdomain LABEL] --private-home HOME";
const UNSAFE: &str =
    "Use absolute, unlinked paths with private files and trusted parent directories.";
const CREDENTIAL: &str = "Expected a private local tunnel credential for the selected UUID.";
const BRIDGE: &str =
    "Local encrypted bridge check failed. Check the selected DevKey service and phone bridge.";
const HELPER: &str = "Applications/DevKey.app/Contents/Helpers/devkey";
const CONNECTOR: &str = "/opt/homebrew/bin/cloudflared";

fn user() -> Result<u32> {
    // SAFETY: neither call takes pointers or has preconditions.
    let (uid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
    if uid == 0 || uid != euid {
        return Err("Use your regular login account, without sudo.");
    }
    Ok(uid)
}

// Check every existing parent, including any directory outside HOME. A
// root-owned sticky temporary directory may contain a private test directory.
fn trusted(path: &Path, uid: u32) -> Result<fs::Metadata> {
    if !path.is_absolute()
        || path.canonicalize().map_err(|_| UNSAFE)?.as_os_str() != path.as_os_str()
        || path
            .to_str()
            .is_none_or(|s| s.chars().any(char::is_control))
    {
        return Err(UNSAFE);
    }
    for parent in path.ancestors().skip(1) {
        let meta = fs::symlink_metadata(parent).map_err(|_| UNSAFE)?;
        // Homebrew and /Applications normally grant write access to the
        // local macOS admin group (gid 80). Do not generalize to other groups.
        let admin_dir = cfg!(target_os = "macos")
            && meta.gid() == 80
            && meta.mode() & 0o002 == 0
            && (parent.starts_with("/Applications") || parent.starts_with("/opt/homebrew"));
        let sticky = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
        if !meta.is_dir()
            || (meta.uid() != 0 && meta.uid() != uid)
            || (meta.mode() & 0o022 != 0 && !(sticky || admin_dir))
        {
            return Err(UNSAFE);
        }
    }
    fs::symlink_metadata(path).map_err(|_| UNSAFE)
}

fn private_file(path: &Path, uid: u32, max: u64) -> Result<Zeroizing<Vec<u8>>> {
    let m = trusted(path, uid)?;
    if !m.is_file()
        || m.uid() != uid
        || m.nlink() != 1
        || m.mode() & 0o7777 != 0o600
        || m.len() == 0
        || m.len() > max
    {
        return Err(UNSAFE);
    }
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| UNSAFE)?;
    let opened = f.metadata().map_err(|_| UNSAFE)?;
    if m.dev() != opened.dev() || m.ino() != opened.ino() {
        return Err(UNSAFE);
    }
    let mut bytes = Zeroizing::new(Vec::with_capacity(max as usize + 1));
    f.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNSAFE)?;
    if bytes.len() as u64 != m.len() {
        return Err(UNSAFE);
    }
    Ok(bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials<'a> {
    #[serde(rename = "TunnelID")]
    id: &'a str,
    #[serde(rename = "TunnelSecret")]
    secret: &'a str,
    #[serde(rename = "AccountTag")]
    account: &'a str,
    #[serde(rename = "TunnelName")]
    _name: Option<&'a str>,
}

fn check(args: &[OsString]) -> Result<Bridge> {
    let uid = user()?;
    let plan = args.get(1).ok_or(USAGE)?;
    if trusted(Path::new(plan), uid)?.uid() != uid {
        return Err(UNSAFE);
    }
    let bridge = verify_bridge(args)?;
    let home = PathBuf::from(env::var_os("HOME").ok_or(UNSAFE)?);
    let expected = home.join(".devkey-bridge").join(if bridge.system {
        "system.sock"
    } else {
        "preview.sock"
    });
    if bridge.socket.as_ref() != Some(&expected) {
        return Err(
            "Rebuild a dedicated plan with --private-home set to your login home. TCP plans are not supported by this connector.",
        );
    }
    let dir = trusted(bridge.credentials.parent().ok_or(UNSAFE)?, uid)?;
    if !dir.is_dir() || dir.uid() != uid || dir.mode() & 0o7777 != 0o700 {
        return Err(UNSAFE);
    }
    let data = private_file(&bridge.credentials, uid, 16384).map_err(|_| CREDENTIAL)?;
    let c: Credentials<'_> = serde_json::from_slice(&data).map_err(|_| CREDENTIAL)?;
    if !c.id.eq_ignore_ascii_case(&bridge.uuid) || c.secret.is_empty() || c.account.is_empty() {
        return Err(CREDENTIAL);
    }
    Ok(bridge)
}

fn executable(path: &Path, uid: u32) -> Result<()> {
    let meta = trusted(path, uid)?;
    if !meta.is_file()
        || (meta.uid() != uid && meta.uid() != 0)
        || meta.mode() & 0o6022 != 0
        || meta.mode() & 0o111 == 0
    {
        return Err(UNSAFE);
    }
    Ok(())
}

fn command(program: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

fn connector(program: &Path, home: &Path, bridge: &Bridge) -> Command {
    let mut cmd = command(program, home);
    cmd.args([
        "tunnel",
        "--no-autoupdate",
        "--metrics",
        "127.0.0.1:0",
        "--config",
    ])
    .arg(&bridge.config)
    .stdout(Stdio::null());
    cmd
}

fn run(action: &str, args: &[OsString]) -> Result<()> {
    if action == "app" {
        return app::show(args);
    }
    if action == "agent" || action == "check-agent" {
        let (file, rest) = args.split_first().ok_or(USAGE)?;
        return agent::file(Path::new(file), rest, action == "agent");
    }
    if !matches!(
        action,
        "check" | "probe" | "pair" | "verify-https" | "wait-inbox" | "run"
    ) {
        return Err(USAGE);
    }
    let bridge = check(args)?;
    if action == "check" {
        println!("Verified private plan and local tunnel credential ID offline.");
        return Ok(());
    }
    if action == "pair" {
        pair::terminal()?;
    }
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        return Err("Live checks and run require Apple Silicon macOS.");
    }
    let uid = user()?;
    let home = PathBuf::from(env::var_os("HOME").ok_or(UNSAFE)?);
    if trusted(&home, uid)?.uid() != uid {
        return Err(UNSAFE);
    }
    let path = if bridge.system { Path::new("/") } else { &home }.join(HELPER);
    let helper = path.as_path();
    executable(helper, if bridge.system { 0 } else { uid })?;
    let mut verify = command(helper, &home);
    if bridge.system {
        verify.arg("--system");
    }
    const INSTALL: &str = "Verify the selected DevKey installation and check for pending recovery.";
    let out = verify.arg("check-install").output().map_err(|_| INSTALL)?;
    let info: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|_| INSTALL)?;
    if !out.status.success()
        || info["metadataOnly"] != true
        || info["preview"] != !bridge.system
        || info["recoveryRecord"] != false
        || (bridge.system && info["systemJobs"] != true)
    {
        return Err(INSTALL);
    }
    // Homebrew exposes a symlink to its versioned installation.
    let bin = Path::new(CONNECTOR)
        .canonicalize()
        .map_err(|_| "Install cloudflared with Homebrew.")?;
    if !bin.starts_with("/opt/homebrew/Cellar/cloudflared") || !bin.ends_with("bin/cloudflared") {
        return Err("Expected the Homebrew cloudflared executable.");
    }
    executable(&bin, uid)?;
    if !connector(&bin, &home, &bridge)
        .args(["ingress", "validate"])
        .status()
        .is_ok_and(|s| s.success())
    {
        return Err("Cloudflared could not validate local routing.");
    }
    let probe = verify::Probe::new(helper, &home, &bridge);
    let recheck = || {
        if check(args)? != bridge {
            return Err("The verified bridge plan changed.");
        }
        Ok(())
    };
    if action == "pair" {
        let hint = pair::verified(
            || pair::read(helper, &home, &bridge),
            || probe.online(false, recheck).map(|_| ()),
        )?;
        recheck()?;
        return pair::display(&hint);
    }
    if matches!(action, "verify-https" | "wait-inbox") {
        // Contact only the host from the revalidated plan. An online check
        // must never fall through to connector startup, even on failure.
        let result = probe.online(action == "wait-inbox", recheck)?;
        println!("{result}");
        return Ok(());
    }
    probe.private()?;
    recheck()?;
    if action == "probe" {
        println!("Private Unix routing and encrypted bridge verified. No tunnel started.");
        return Ok(());
    }
    let _ = connector(&bin, &home, &bridge)
        .arg("run")
        .arg(&bridge.uuid)
        .exec();
    Err("Could not start the connector.")
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1);
    let action = args.next().unwrap_or_default();
    match run(
        action.to_str().unwrap_or_default(),
        &args.collect::<Vec<_>>(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
