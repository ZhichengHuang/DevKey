//! Local generation and verification of one Codex stdio profile. The selected
//! entry is untrusted. Never open a path from it, run it or echo any of it.
use super::*;
use std::io::IsTerminal;

const MISMATCH: &str = "Cannot confirm the enabled devkey_cloud entry. Check the Codex version, original device, paths, flags and tool list. Do not submit.";
const PATH_ERROR: &str = "Use canonical absolute paths with letters, numbers, spaces, dots, hyphens or underscores for the Codex profile.";

fn literal(path: &Path) -> Result<&str> {
    let raw = path.to_str().ok_or(PATH_ERROR)?;
    if !path.is_absolute()
        || raw.len() > 1024
        || !raw
            .chars()
            .all(|c| c.is_alphanumeric() || "/ ._-".contains(c))
        || raw[1..]
            .split('/')
            .any(|s| s.is_empty() || matches!(s, "." | "..") || s.trim() != s)
    {
        return Err(PATH_ERROR);
    }
    Ok(raw)
}

struct Entry {
    executable: String,
    args: Vec<String>,
    names: Vec<String>,
}

impl Entry {
    fn new(exe: &Path, session: &Session<'_>, flags: &[String]) -> Result<Self> {
        let mut args = vec![
            "cloud-client".into(),
            literal(session.dir)?.into(),
            session.pin.into(),
        ];
        if let Some(keys) = &session.mount {
            args.extend(["--key-dir".into(), literal(keys.path())?.into()]);
        }
        args.push("mcp".into());
        args.extend_from_slice(flags);
        let manifest = session.catalog_tools();
        let names = manifest["tools"]
            .as_array()
            .ok_or(INVALID)?
            .iter()
            .map(|tool| tool["name"].as_str().map(str::to_owned).ok_or(INVALID))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            executable: literal(exe)?.into(),
            args,
            names,
        })
    }

    fn render(&self) -> String {
        // All strings are restricted paths, a verified dc1- pin, known flags
        // or tool names. Their JSON string literals are valid TOML here.
        format!(
            "[mcp_servers.devkey_cloud]\ncommand = {}\nargs = {}\nenabled_tools = {}\nstartup_timeout_sec = 10\ntool_timeout_sec = 60",
            json!(self.executable),
            json!(self.args),
            json!(self.names)
        )
    }

    fn expected(&self) -> Value {
        json!({
            "name":"devkey_cloud","enabled":true,"disabled_reason":null,
            "transport":{"type":"stdio","command":self.executable,"args":self.args,
                "env":null,"env_vars":[],"cwd":null},
            "enabled_tools":self.names,"disabled_tools":null,
            "startup_timeout_sec":10.0,"tool_timeout_sec":60.0
        })
    }

    fn verify(&self, bytes: &[u8]) -> Result<()> {
        let supplied: Value = serde_json::from_slice(bytes).map_err(|_| MISMATCH)?;
        if members(&supplied) != count_keys(bytes) || supplied != self.expected() {
            return Err(MISMATCH);
        }
        Ok(())
    }
}

pub(crate) fn profile(
    dir: &Path,
    pin: &str,
    mount: Option<mount::Mount<'_>>,
    flags: &[String],
    check: bool,
) -> Result<String> {
    // The CLI has already verified the pin against the private directory.
    let session = catalog_session(dir, pin, mount, flags)?;
    let exe = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| PATH_ERROR)?;
    let entry = Entry::new(&exe, &session, flags)?;
    if !check {
        return Ok(entry.render());
    }
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err(MISMATCH);
    }
    let bytes = read_limit(stdin.lock(), LIMIT).map_err(|_| MISMATCH)?;
    entry.verify(&bytes)?;
    // A writer could have delayed input while the device was replaced.
    // Re-open the trusted binding, never a directory from the JSON.
    session.identity()?;
    Ok(json!({
        "profileMatched":true,"identityMatched":true,"localOnly":true,
        "runtimeChecked":false,"enrollmentChecked":false,"permissionChecked":false,
        "tools":entry.names,"capabilities":session.capabilities()
    })
    .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(flags: &[&str]) -> Result<Entry> {
        let flags = flags.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let session = catalog_session(
            Path::new("/home/test/两台 Mac/私有目录"),
            "dc1-example",
            None,
            &flags,
        )?;
        Entry::new(
            Path::new("/opt/DevKey Tools/devkey-grant"),
            &session,
            &flags,
        )
    }

    #[test]
    fn codex_profile_tracks_explicit_stdio_scope_without_starting_a_client() {
        let read_only = entry(&[]).unwrap();
        assert_eq!(
            read_only.names,
            ["get_deployment", "list_capabilities", "get_status"]
        );
        assert_eq!(
            read_only.args,
            [
                "cloud-client",
                "/home/test/两台 Mac/私有目录",
                "dc1-example",
                "mcp"
            ]
        );
        assert!(
            read_only
                .render()
                .starts_with("[mcp_servers.devkey_cloud]\n")
        );
        let request = entry(&[
            "--require-probe",
            "--allow-request",
            "--exchange-wag",
            "--allow-watch",
        ])
        .unwrap();
        for name in ["check_enrollment", "request_grant", "wait_for_approval"] {
            assert!(request.names.iter().any(|n| n == name));
        }
        assert!(!request.names.iter().any(|n| n.starts_with("read_")));
        assert!(
            entry(&["--allow-window-status", "--allow-window-read"])
                .unwrap()
                .names
                .contains(&"read_window_models".into())
        );
        for invalid in [
            vec!["--gateway"],
            vec!["--require-wag"],
            vec!["--allow-watch", "--allow-watch"],
            vec!["--allow-request", "--allow-model-read"],
            vec!["--allow-window-read"],
            vec!["--allow-window-status", "--require-probe"],
            vec!["--allow-request", "--require-wag", "--exchange-wag"],
            vec!["--allow-watch\ncommand = 'other'"],
        ] {
            assert!(entry(&invalid).is_err());
        }
        for p in [
            "dir", "/", "/tmp//a", "/tmp/a/", "/a/../b", "/a/./b", "/a/ b", "/a/b ", "/a/$VAR",
            "/a/#b", "/a/\"b", "/a/\nb", "/a/\\b",
        ] {
            assert!(literal(Path::new(p)).is_err());
        }
    }

    #[test]
    fn codex_check_rejects_drift_and_duplicate_keys_even_if_the_last_value_matches() {
        let entry = entry(&["--allow-request", "--allow-watch"]).unwrap();
        let original = entry.expected();
        let raw = serde_json::to_string_pretty(&original).unwrap();
        entry.verify(raw.as_bytes()).unwrap();
        for (path, change) in [
            ("/name", json!("devkey_remote")),
            ("/enabled", json!(false)),
            ("/disabled_reason", json!("disabled")),
            ("/transport/type", json!("http")),
            ("/transport/command", json!("/untrusted/other")),
            ("/transport/args/1", json!("/untrusted/other")),
            ("/transport/args/2", json!("dc1-other")),
            ("/transport/args/4", json!("--allow-model-read")),
            ("/transport/env", json!({"INJECT":"private"})),
            ("/transport/env_vars", json!(["HOME"])),
            ("/transport/cwd", json!("/tmp")),
            ("/disabled_tools", json!([])),
            ("/enabled_tools", Value::Null),
            ("/enabled_tools/1", json!("read_window_models")),
            ("/startup_timeout_sec", json!(90.0)),
            ("/tool_timeout_sec", json!(1.0)),
        ] {
            let mut altered = original.clone();
            *altered.pointer_mut(path).unwrap() = change;
            assert_eq!(entry.verify(altered.to_string().as_bytes()), Err(MISMATCH));
        }
        for altered in [
            raw.replacen('{', r#"{"extra":"private","#, 1),
            raw.replacen('{', r#"{"enabled":false,"#, 1),
            raw.replace(r#""command":"#, r#""co\u006dmand":"private","command":"#),
            raw.replace(r#""env":"#, r#""url":"private","env":"#),
            raw.clone() + &raw,
            original["transport"].to_string(),
        ] {
            assert_eq!(entry.verify(altered.as_bytes()), Err(MISMATCH));
        }
    }
}
