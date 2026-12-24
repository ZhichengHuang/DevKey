//! One redacted check in a local process. An MCP client can neither choose
//! a keychain nor turn a stale result into a signing or unlock operation.
use super::Report;
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

const TOOL: &str = "get_build_signing_status";
const LIMIT: u64 = 16 * 1024;

pub(super) fn snapshot(
    target: &str,
    mut console: impl FnMut() -> Option<(u32, bool)>,
    check: impl FnOnce() -> Report,
) -> Value {
    let before = console();
    let report = check();
    let after = console();
    // The file belongs to the build user, independently of whoever owns
    // the console. Never use the lock state from another login session.
    let screen = match before.filter(|_| before == after) {
        Some((_, true)) => "locked",
        Some((_, false)) => "noLockSignal",
        None => "unknown",
    };
    json!({
        "target":target,"screen":screen,"signingKeychain":report.signing_keychain,
        "identity":report.identity,"signingTested":false,"uiTested":false,"resumeAllowed":false
    })
}

fn tools(target: &str) -> Value {
    json!({"tools":[{
        "name":TOOL,
        "description":format!("Check the operator-selected {target} build once per process. Read the Mac lock signal and one file keychain. Look up one exact identity only when that file is unlocked. A system prompt is possible. Never authenticate, sign or resume work from this result."),
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false,"idempotentHint":false},
        "inputSchema":{"type":"object","properties":{},"additionalProperties":false}
    }]})
}

fn error(note: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":note}]})
}

pub(super) fn serve(
    mut input: impl BufRead,
    mut out: impl Write,
    target: &str,
    check: impl FnOnce() -> Value,
) -> io::Result<()> {
    let mut check = Some(check);
    let mut initialized = false;
    let mut frame = Vec::new();
    loop {
        frame.clear();
        if (&mut input).take(LIMIT).read_until(b'\n', &mut frame)? == 0 {
            return Ok(());
        }
        if frame.last() != Some(&b'\n') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let request: Value =
            serde_json::from_slice(&frame).map_err(|_| io::ErrorKind::InvalidData)?;
        let Some(id) = request.get("id") else {
            continue;
        };
        if request["jsonrpc"] != "2.0" || !(id.is_i64() || id.is_u64() || id.is_string()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") if !initialized => {
                initialized = true;
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|s| {
                        matches!(
                            *s,
                            "2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05"
                        )
                    })
                    .unwrap_or("2025-06-18");
                json!({"protocolVersion":version,"capabilities":{"tools":{}},
                    "serverInfo":{"name":"devkey-signing-check","version":env!("CARGO_PKG_VERSION")}})
            }
            Some("ping") => json!({}),
            Some("tools/list") if initialized => tools(target),
            Some("tools/call") if initialized => {
                if params["name"] != TOOL
                    || !params.get("arguments").is_none_or(|v| v == &json!({}))
                    || !params.as_object().is_some_and(|p| {
                        p.keys()
                            .all(|k| matches!(k.as_str(), "name" | "arguments" | "_meta"))
                    })
                {
                    error("工具或参数无效。")
                } else if let Some(run) = check.take() {
                    let v = run();
                    json!({"isError":false,"content":[{"type":"text","text":v.to_string()}],"structuredContent":v})
                } else {
                    error("本连接已经检查过一次。不要自动重试打包或签名。")
                }
            }
            _ => {
                writeln!(
                    out,
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
                )?;
                out.flush()?;
                continue;
            }
        };
        writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}))?;
        out.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{State, Visibility};

    #[test]
    fn console_changes_never_imply_visibility_or_resume_permission() {
        let clear = Some((4731, false));
        let locked = Some((4731, true));
        for (before, after, screen) in [
            (clear, clear, "noLockSignal"),
            (locked, locked, "locked"),
            (locked, clear, "unknown"),
            (clear, locked, "unknown"),
            (clear, Some((4732, false)), "unknown"),
            (None, None, "unknown"),
            (clear, None, "unknown"),
        ] {
            for (state, identity, name) in [
                (State::Unlocked, Visibility::Visible, "visible"),
                (State::Unlocked, Visibility::Missing, "missing"),
                (State::Locked, Visibility::NotChecked, "notChecked"),
            ] {
                let mut readings = [before, after].into_iter();
                let report = snapshot(
                    "ios",
                    || readings.next().unwrap(),
                    || Report::new(state, identity),
                );
                assert_eq!(
                    report,
                    json!({"target":"ios","screen":screen,"identity":name,
                    "signingKeychain":state,"uiTested":false,"signingTested":false,"resumeAllowed":false})
                );
                assert!(readings.next().is_none());
            }
        }
    }

    #[test]
    fn only_one_explicit_empty_call_can_run_the_probe() {
        let call = |id, args: Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":TOOL,"arguments":args}});
        let input=[
            call(0,json!({})),
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":TOOL,"arguments":{}}}),
            call(3,json!({"path":"PRIVATE"})),
            call(4,json!({"target":"ios"})),
            call(5,Value::Null),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"sign","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":TOOL,"path":"PRIVATE"}}),
            call(8,json!({})),call(9,json!({}))
        ].iter().map(|v|format!("{v}\n")).collect::<String>();
        let mut reply = vec![];
        serve(
            input.as_bytes(),
            &mut reply,
            "mac",
            || json!({"identity":"missing"}),
        )
        .unwrap();
        let text = String::from_utf8(reply).unwrap();
        assert!(!text.contains("PRIVATE"));
        let entries: Vec<Value> = text
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(entries.len(), 10);
        assert_eq!(entries[0]["error"]["code"], -32601);
        assert_eq!(entries[2]["result"], tools("mac"));
        for index in [3, 4, 5, 6, 7, 9] {
            assert_eq!(entries[index]["result"]["isError"], true);
        }
        assert_eq!(
            entries[8]["result"]["structuredContent"]["identity"],
            "missing"
        );
    }

    #[test]
    fn discovery_and_invalid_frames_never_touch_the_keychain() {
        for wire in [
            String::new(),
            "malformed\n".into(),
            "{}".into(),
            " ".repeat(LIMIT as usize) + "\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"tools/call\",\"id\":null}\n".into(),
        ] {
            let result = serve(wire.as_bytes(), Vec::new(), "ios", || {
                panic!("unexpected check")
            });
            assert_eq!(result.is_ok(), wire.is_empty());
        }
    }
}
