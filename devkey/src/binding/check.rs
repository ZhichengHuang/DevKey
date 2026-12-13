//! Compare the selected Codex entry with this executable and this socket.
//! Never launch a command, open a path from the entry, or echo raw input.
use super::*;
use serde::Deserialize;
use std::io::{IsTerminal, Read};

const INPUT: &str = "Expected one supported 'codex mcp get devkey --json' entry on stdin. Check the Codex version and profile. Do not paste configuration or secrets.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    enabled: bool,
    disabled_reason: Value,
    transport: Transport,
    enabled_tools: Value,
    disabled_tools: Value,
    startup_timeout_sec: f64,
    tool_timeout_sec: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transport {
    #[serde(rename = "type")]
    kind: String,
    command: String,
    args: Vec<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    env: Option<Environment>,
    env_vars: Vec<String>,
    cwd: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Environment {
    #[serde(rename = "DEVKEY_HOME")]
    home: String,
}

fn read_pin(input: impl Read, binary: &Path, system: bool, home: Option<&Path>) -> Result<String> {
    let mut buf = Vec::new();
    input
        .take(MAX + 1)
        .read_to_end(&mut buf)
        .map_err(|_| anyhow::anyhow!(INPUT))?;
    ensure!(buf.len() as u64 <= MAX, INPUT);
    // TOML-derived JSON can contain unrelated private values. Even parse
    // errors (including unknown/duplicate fields) must stay off stderr.
    // Struct deserializers can also accept positional arrays. Only objects
    // are part of the CLI contract. Typed parsing below rejects duplicate keys.
    let raw: Value = serde_json::from_slice(&buf).map_err(|_| anyhow::anyhow!(INPUT))?;
    let transport = &raw["transport"];
    ensure!(
        transport.is_object() && (transport["env"].is_null() || transport["env"].is_object()),
        INPUT
    );
    let entry: Entry = serde_json::from_slice(&buf).map_err(|_| anyhow::anyhow!(INPUT))?;
    ensure!(
        entry.name == "devkey" && entry.enabled && entry.disabled_reason.is_null(),
        "Expected the enabled devkey MCP entry."
    );
    let t = entry.transport;
    ensure!(
        t.kind == "stdio" && binary.to_str() == Some(&t.command),
        "Codex must use this exact trusted helper over stdio. Check the command path."
    );
    let (mode, pin) = match t.args.as_slice() {
        [cmd, pin] if cmd == "mcp-bound" => (false, pin),
        [mode, cmd, pin] if mode == "--system" && cmd == "mcp-bound" => (true, pin),
        _ => bail!("Expected mcp-bound. Generate a bound profile with codex-config on the Mac."),
    };
    ensure!(
        mode == system,
        "Codex mode differs from the selected service. Check preview versus system."
    );
    let expected = if system { None } else { home };
    ensure!(
        t.env_vars.is_empty()
            && t.cwd.is_null()
            && t.env.as_ref().map(|env| env.home.as_str()) == expected.and_then(Path::to_str),
        "Codex environment or working directory differs. Check DEVKEY_HOME and remove unexpected overrides."
    );
    ensure!(
        codex_config::render(binary, system, pin, home).is_some(),
        "Invalid helper path, preview directory or binding."
    );
    ensure!(
        entry.enabled_tools.is_null() && entry.disabled_tools.is_null(),
        "Custom tool filters present. Review policy manually before using DevKey."
    );
    ensure!(
        entry.startup_timeout_sec == 10. && entry.tool_timeout_sec == 60.,
        "Expected startup_timeout_sec = 10 and tool_timeout_sec = 60."
    );
    Ok(pin.clone())
}

pub async fn run(sock: &Path, system: bool) -> Result<()> {
    let input = std::io::stdin();
    ensure!(!input.is_terminal(), INPUT);
    let binary = env::current_exe()?;
    let home = env::var_os("DEVKEY_HOME").map(PathBuf::from);
    let pin = read_pin(input.lock(), &binary, system, home.as_deref())?;
    let mut peer = connect(sock, system).await?;
    ensure!(
        inspect(&mut peer, system).await? == pin,
        "Codex binding differs from the running service. Verify the project, pairing, policy and version on the Mac before updating the profile."
    );
    let d = health(&mut peer, system).await?;
    let blocked =
        d["stopped"] == true || d["phoneRevoked"] == true || d["recoveryRequired"] == true;
    println!(
        "{}",
        json!({"profileMatched":true,"preview":!system,"stopped":d["stopped"],
        "phoneRevoked":d["phoneRevoked"],"recoveryRequired":d["recoveryRequired"]})
    );
    ensure!(
        !blocked,
        "Profile matches, but DevKey is blocked. Verify the Mac before continuing."
    );
    Ok(())
}

pub(super) async fn health(peer: &mut BufReader<UnixStream>, system: bool) -> Result<Value> {
    let reply = timeout(
        Duration::from_secs(6),
        exchange(
            peer,
            json!({"kind":"tool","name":"get_deployment","args":{}}),
        ),
    )
    .await
    .context("DevKey diagnostics timed out")??;
    let d = &reply["result"];
    ensure!(
        reply.get("error").is_none()
            && d["scope"] == "macConnection"
            && d["preview"] == !system
            && ["stopped", "phoneRevoked", "recoveryRequired"]
                .iter()
                .all(|k| d[k].is_boolean()),
        MISMATCH
    );
    Ok(reply["result"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    const HELPER: &str = "/Applications/DevKey.app/Contents/Helpers/devkey";
    const HOME: &str = "/Users/测试/Preview One";
    fn entry(system: bool, home: Option<&str>) -> Value {
        let pin = "b".repeat(64);
        let args = if system {
            json!(["--system", "mcp-bound", pin])
        } else {
            json!(["mcp-bound", pin])
        };
        json!({"name":"devkey","enabled":true,"disabled_reason":null,
            "transport":{"type":"stdio","command":HELPER,"args":args,
                "env":home.map(|h| json!({"DEVKEY_HOME":h})), "env_vars":[],"cwd":null},
            "enabled_tools":null,"disabled_tools":null,"startup_timeout_sec":10.0,"tool_timeout_sec":60.0})
    }

    #[test]
    fn profile_checks_mode_helper_home_filters_and_wait_time() {
        for (system, home) in [(false, None), (false, Some(HOME)), (true, None)] {
            let input = entry(system, home);
            let check = |v: &Value| {
                read_pin(
                    v.to_string().as_bytes(),
                    Path::new(HELPER),
                    system,
                    home.map(Path::new),
                )
            };
            assert_eq!(check(&input).unwrap(), "b".repeat(64));
            assert!(check(&entry(!system, home)).is_err());
            for (field, value) in [
                ("/enabled", json!(false)),
                ("/name", json!("devkey_grants")),
                ("/disabled_reason", json!("hidden")),
                ("/disabled_tools", json!(["mac_finish"])),
                ("/enabled_tools", json!([])),
                ("/tool_timeout_sec", json!(25)),
                ("/startup_timeout_sec", json!(2)),
                ("/transport/command", json!("/other")),
                ("/transport/args", json!(["mcp"])),
                ("/transport/type", json!("http")),
                ("/transport/cwd", json!("/other")),
                ("/transport/env_vars", json!(["PATH"])),
                ("/transport/env", json!({"DEVKEY_HOME":"/other"})),
                ("/transport/env", json!([HOME])),
            ] {
                let mut bad = input.clone();
                *bad.pointer_mut(field).unwrap() = value;
                assert!(check(&bad).is_err(), "{field}");
            }
        }
    }

    #[test]
    fn profile_rejects_ambiguous_large_or_private_input_without_echo() {
        let s = entry(false, Some(HOME)).to_string();
        for text in [
            s.replacen('{', r#"{"enabled":false,"#, 1),
            s.replace(r#""command":"#, r#""command":"hidden","command":"#),
            s.replace(
                r#""DEVKEY_HOME":"#,
                r#""DEVKEY_HOME":"hidden","DEVKEY_HOME":"#,
            ),
            s.replacen('{', r#"{"hidden":true,"#, 1),
            s.replace(r#""env_vars":[],"#, ""),
            format!("{s}hidden"),
            format!("{s}{}", " ".repeat(MAX as usize)),
            String::new(),
        ] {
            assert_ne!(text, s);
            let err = read_pin(
                text.as_bytes(),
                Path::new(HELPER),
                false,
                Some(Path::new(HOME)),
            )
            .unwrap_err();
            assert_eq!(format!("{err:#}"), INPUT);
        }
    }
}
