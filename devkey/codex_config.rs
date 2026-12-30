//! Shared by the desktop clipboard and CLI. The binding is a public
//! configuration checksum. Never interpolate service-provided TOML.
use serde_json::{Value, json};
use std::path::Path;

pub fn valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub fn read(reply: &Value, system: bool, uid: u32) -> Option<&str> {
    let pin = reply["binding"].as_str()?;
    let contract = reply["contract"].as_str()?;
    (uid != 0
        && valid(pin)
        && valid(contract)
        && reply
            == &json!({"version":1,"uid":uid,"preview":!system,"binding":pin,"contract":contract}))
        .then_some(pin)
}

fn absolute(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    (path.is_absolute() && !text.chars().any(char::is_control)).then_some(text)
}

pub fn render(binary: &Path, system: bool, pin: &str, home: Option<&Path>) -> Option<String> {
    render_profile(binary, system, pin, home, "codex-config")
}

pub fn render_profile(
    binary: &Path,
    system: bool,
    pin: &str,
    home: Option<&Path>,
    profile: &str,
) -> Option<String> {
    if !valid(pin) {
        return None;
    }
    let command = json!(absolute(binary)?);
    let mode = if system { r#""--system", "# } else { "" };
    let (server, command_mode) = match profile {
        "codex-config" => ("devkey", "mcp-bound"),
        "codex-recovery-config" => ("devkey_recovery", "mcp-recovery"),
        "codex-startup-config" => ("devkey_startup", "mcp-startup"),
        "codex-baseline-config" => ("devkey_baseline", "mcp-baseline"),
        _ => return None,
    };
    let mut text = format!(
        "[mcp_servers.{server}]\ncommand = {command}\nargs = [{mode}\"{command_mode}\", \"{pin}\"]\nstartup_timeout_sec = 10\ntool_timeout_sec = 60\n"
    );
    if !system && let Some(path) = home {
        let path = json!(absolute(path)?);
        text.push_str(&format!("env = {{ DEVKEY_HOME = {path} }}\n"));
    }
    Some(text)
}
