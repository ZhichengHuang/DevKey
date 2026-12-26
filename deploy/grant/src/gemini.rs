//! Dedicated Gemini CLI stdio settings. Generate and compare only after the
//! original device identity is verified. Never launch Gemini or edit its files.
use super::*;

const MISMATCH: &str = "Gemini CLI settings do not match the dedicated DevKey profile. Check the executable, original device, paths and explicit tools.";
const UNSAFE: &str = "Use canonical absolute paths without environment expansion or special characters for Gemini CLI.";

// Typed decoding rejects duplicate keys and extra fields at every level.
// In particular, never accept a URL, an env override, or additional servers.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Settings {
    mcp_servers: Servers,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Servers {
    devkey_cloud: Server,
}
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Server {
    command: String,
    args: Vec<String>,
    trust: bool,
    include_tools: Vec<String>,
}

fn literal(path: &Path) -> Result<String> {
    let raw = path.to_str().ok_or(UNSAFE)?;
    if !path.is_absolute()
        || raw.len() > 1024
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/ ._-".contains(&b))
        || raw[1..]
            .split('/')
            .any(|s| s.is_empty() || matches!(s, "." | "..") || s.trim() != s)
    {
        return Err(UNSAFE);
    }
    Ok(raw.into())
}

impl Settings {
    fn new(
        exe: &Path,
        dir: &Path,
        pin: &str,
        keys: Option<&Path>,
        flags: &[String],
    ) -> Result<Self> {
        let mut args = vec!["cloud-client".into(), literal(dir)?, pin.into()];
        if let Some(keys) = keys {
            args.extend(["--key-dir".into(), literal(keys)?]);
        }
        args.push("mcp".into());
        let mut tools = vec![
            "get_deployment".into(),
            "list_capabilities".into(),
            "get_status".into(),
        ];
        // Keep a small positive list independent of new MCP capabilities.
        let mut request = false;
        let mut watch = false;
        for flag in flags {
            match flag.as_str() {
                "--allow-request" if !request => request = true,
                "--allow-watch" if !watch => watch = true,
                _ => return Err(USAGE),
            }
        }
        if request {
            args.push("--allow-request".into());
            tools.push("request_grant".into());
        }
        if watch {
            args.push("--allow-watch".into());
            tools.push("wait_for_approval".into());
        }
        Ok(Self {
            mcp_servers: Servers {
                devkey_cloud: Server {
                    command: literal(exe)?,
                    args,
                    trust: false,
                    include_tools: tools,
                },
            },
        })
    }

    fn check(&self, bytes: &[u8]) -> Result<String> {
        // JSON key order and whitespace are immaterial. All values and the
        // order of arguments and tool names must match the generated profile.
        // Serde can also deserialize a struct from a positional array.
        // Require actual JSON objects as well as strict field decoding.
        if serde_json::from_slice::<Self>(bytes).as_ref().ok() != Some(self)
            || serde_json::from_slice::<serde_json::Value>(bytes).map_err(|_| MISMATCH)?
                != serde_json::to_value(self).map_err(|_| MISMATCH)?
        {
            return Err(MISMATCH);
        }
        Ok(serde_json::json!({"localOnly":true, "identityMatched":true,
            "settingsMatched":true,"runtimeChecked":false,"enrollmentChecked":false,
            "tools":self.mcp_servers.devkey_cloud.include_tools})
        .to_string())
    }
}

pub(super) fn profile(
    dir: &Path,
    pin: &str,
    keys: Option<&Path>,
    flags: &[String],
    check: bool,
) -> Result<String> {
    let exe = env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| UNSAFE)?;
    let expected = Settings::new(&exe, dir, pin, keys, flags)?;
    if check {
        expected.check(&bounded(io::stdin().lock()).map_err(|_| MISMATCH)?)
    } else {
        serde_json::to_string_pretty(&expected).map_err(|_| INVALID)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn settings(flags: &[&str]) -> Result<Settings> {
        Settings::new(
            Path::new("/opt/tools/devkey-grant"),
            Path::new("/private/agent state"),
            "demo-pin",
            Some(Path::new("/private/key volume")),
            &flags.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn gemini_requires_exact_literal_paths_and_explicit_tool_sets() {
        for bad in [
            "",
            "/",
            "relative",
            "/foo//bar",
            "/tmp/",
            "/var/../etc",
            "/x/./y",
            "/dir/ space",
            "/$HOME",
            "/a/${USER}",
            "/b/%PATH%",
            "/a/\n",
            "/tmp/~",
            "/tmp/;cmd",
        ] {
            assert!(literal(Path::new(bad)).is_err());
        }
        for bad in [
            vec!["--allow-model-read"],
            vec!["--allow-watch", "--allow-watch"],
            vec!["--allow-request", "--allow-request"],
            vec!["--allow-window-status"],
            vec!["--gateway"],
            vec!["--require-wag"],
            vec!["--key-dir"],
            vec!["--allow-request", "--allow-window-read"],
        ] {
            assert!(settings(&bad).is_err());
        }
        for flags in [
            vec![],
            vec!["--allow-request"],
            vec!["--allow-watch"],
            vec!["--allow-watch", "--allow-request"],
        ] {
            let expected = settings(&flags).unwrap();
            let server = &expected.mcp_servers.devkey_cloud;
            assert!(!server.trust);
            assert_eq!(server.command, "/opt/tools/devkey-grant");
            assert_eq!(
                server.args[..6],
                [
                    "cloud-client",
                    "/private/agent state",
                    "demo-pin",
                    "--key-dir",
                    "/private/key volume",
                    "mcp"
                ]
            );
            assert_eq!(server.args.len(), 6 + flags.len());
            assert_eq!(server.include_tools.len(), 3 + flags.len());
            assert_eq!(
                server.include_tools.iter().any(|s| s == "request_grant"),
                flags.contains(&"--allow-request")
            );
            assert_eq!(
                server
                    .include_tools
                    .iter()
                    .any(|s| s == "wait_for_approval"),
                flags.contains(&"--allow-watch")
            );
            let report = expected
                .check(&serde_json::to_vec_pretty(&expected).unwrap())
                .unwrap();
            assert!(!report.contains("demo-pin") && !report.contains("/private/"));
        }
    }

    #[test]
    fn gemini_refuses_config_drift_duplicates_and_hidden_authority() {
        let expected = settings(&[]).unwrap();
        let as_text = serde_json::to_string(&expected).unwrap();
        let doc: Value = serde_json::from_str(&as_text).unwrap();
        for (field, value) in [
            ("trust", json!(true)),
            ("url", json!("https://example.org")),
            ("command", json!("/bin/echo")),
            ("args", json!([])),
            ("includeTools", json!(["get_status"])),
            ("env", json!({"HOME":"/tmp"})),
            ("cwd", json!("/tmp")),
        ] {
            let mut changed = doc.clone();
            changed["mcpServers"]["devkey_cloud"][field] = value;
            assert_eq!(
                expected.check(&serde_json::to_vec(&changed).unwrap()),
                Err(MISMATCH)
            );
        }
        let server = &doc["mcpServers"]["devkey_cloud"];
        for bad in [
            as_text.replace("demo-pin", "other"),
            as_text.replace("\"trust\":false", "\"trust\":true,\"trust\":false"),
            as_text.replace("\"mcpServers\":", "\"mcpServers\":{},\"mcpServers\":"),
            as_text.replace("\"devkey_cloud\":", "\"devkey_cloud\":{},\"devkey_cloud\":"),
            json!({"mcpServers":[server]}).to_string(),
            json!({"mcpServers":{"devkey_cloud":server,"extra":server}}).to_string(),
            serde_json::to_string(&settings(&["--allow-watch"]).unwrap()).unwrap(),
        ] {
            assert_eq!(expected.check(bad.as_bytes()), Err(MISMATCH));
        }
    }
}
