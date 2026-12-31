//! Fixed observers shared by the read-only review and script tools.
use devkey_ui_checkpoints::Observer;
use std::{env, io, process::Stdio};
use tokio::process::Command;
// The operator must verify this alias and restrict the server to the
// same command. Never construct a remote command from program arguments.
pub(super) fn second_mac() -> Command {
    let mut ssh = Command::new("/usr/bin/ssh");
    ssh.args([
        "-T",
        "-a",
        "-x",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oClearAllForwardings=yes",
        "-oPermitLocalCommand=no",
        "-oControlPath=none",
        "-oConnectTimeout=8",
        "devkey-ui-b",
        "/Users/tester/Tools/DevKey/devkey-lock-check",
        "mcp",
        "--screen-watch",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    ssh
}

#[cfg(target_os = "macos")]
fn pair_supported() -> bool {
    // SAFETY: both functions only read this process's numeric identity.
    let (real, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
    cfg!(target_arch = "aarch64") && real != 0 && real == effective
}
#[cfg(not(target_os = "macos"))]
fn pair_supported() -> bool {
    false
}

pub(super) fn connect(pair: bool) -> io::Result<(Observer, Option<Observer>)> {
    if pair && !pair_supported() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let local = Observer::local(&env::current_exe()?.with_file_name("devkey-lock-check"))?;
    let second = if pair {
        let mut command = second_mac();
        command.env_clear();
        if let Some(socket) = env::var_os("SSH_AUTH_SOCK") {
            command.env("SSH_AUTH_SOCK", socket);
        }
        Some(Observer::from_child(command.spawn()?)?)
    } else {
        None
    };
    Ok((local, second))
}
