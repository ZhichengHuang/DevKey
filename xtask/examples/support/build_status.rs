//! One redacted check in a local process. An MCP client can neither choose
//! a keychain nor turn a stale result into a signing or unlock operation.
use super::{Report, Selection, build_review, identity_wait};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

const TOOL: &str = "get_build_signing_status";
const DEFAULT_TOOL: &str = "get_default_build_signing_status";
const DEFAULT_REVIEW: &str = "wait_for_default_build_review";
const DEFAULT_WAIT: &str = "wait_for_default_build_identity";
const WAIT: &str = "wait_for_build_identity";
const REVIEW: &str = "wait_for_build_review";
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

fn tools(target: &str, name: &str) -> Value {
    let description = if matches!(name, REVIEW | DEFAULT_REVIEW) {
        format!(
            "Once per connection, wait up to 120 seconds for two seconds of stable observations on the original Mac console and selected {target} signing keychain, then check one exact identity. The lookup can take 30 more seconds and may prompt. Discard the result if the file relocks or observation is interrupted. Only report observations. Never authenticate, sign or resume work automatically."
        )
    } else if matches!(name, WAIT | DEFAULT_WAIT) {
        format!(
            "Once per connection, wait up to 120 seconds for the operator-selected {target} signing keychain to be stable, then check one exact identity. The lookup can take 30 more seconds and may prompt. Discard the result if the file relocks or observation is interrupted. No screen check, authentication, signing or automatic resumption."
        )
    } else {
        format!(
            "Check the operator-selected {target} build once per process. Read the Mac lock signal and one file keychain. Look up one exact identity only when that file is unlocked. A system prompt is possible. Never authenticate, sign or resume work from this result."
        )
    };
    let scope = if matches!(name, DEFAULT_TOOL | DEFAULT_REVIEW | DEFAULT_WAIT) {
        " Only the default file keychain pinned at startup is checked, never the search list."
    } else {
        ""
    };
    let description = format!(
        "{description}{scope} The identity result interactionBlocked means the system disallowed interaction. It does not establish a pending prompt or a locked screen. Stop on cancelled and do not retry."
    );
    json!({"tools":[{
        "name":name,
        "description":description,
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false,"idempotentHint":false},
        "inputSchema":{"type":"object","properties":{},"additionalProperties":false}
    }]})
}

fn error(note: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":note}]})
}

fn read(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut frame = Vec::new();
    if input.take(LIMIT).read_until(b'\n', &mut frame)? == 0 {
        return Ok(None);
    }
    if frame.last() != Some(&b'\n') {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let request: Value = serde_json::from_slice(&frame).map_err(|_| io::ErrorKind::InvalidData)?;
    if request["jsonrpc"] != "2.0"
        || !request["method"].is_string()
        || request
            .get("id")
            .is_some_and(|id| !(id.is_i64() || id.is_u64() || id.is_string()))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(request))
}

pub(super) fn serve(
    mut input: impl BufRead,
    out: impl Write,
    target: &str,
    default_file: bool,
    check: impl FnOnce() -> Value,
) -> io::Result<()> {
    let name = if default_file { DEFAULT_TOOL } else { TOOL };
    protocol(|| read(&mut input), out, target, name, |_, _| Some(check()))
}

type Inbox = Receiver<io::Result<Value>>;

pub(super) enum Wait {
    Identity,
    Review(u32),
}

impl Wait {
    fn name(&self, default_file: bool) -> &'static str {
        match self {
            Self::Identity if default_file => DEFAULT_WAIT,
            Self::Identity => WAIT,
            Self::Review(_) if default_file => DEFAULT_REVIEW,
            Self::Review(_) => REVIEW,
        }
    }

    pub(super) fn run(
        &self,
        selected: &Selection,
        pause: impl FnMut(Duration) -> bool,
    ) -> Option<Value> {
        match self {
            Self::Identity => identity_wait::run(selected, pause),
            Self::Review(uid) => build_review::run(selected, *uid, pause),
        }
        .map(|report| selected.scoped_report(report))
    }
}

pub(super) fn serve_wait(selected: &Selection, wait: Wait) -> io::Result<()> {
    // Keep all Security.framework access on the main thread. Only framed,
    // bounded stdin is read in the background. EOF drops the sender.
    let (sender, incoming) = mpsc::sync_channel(1);
    std::thread::Builder::new().spawn(move || {
        let mut input = std::io::stdin().lock();
        while let Some(frame) = read(&mut input).transpose() {
            let failed = frame.is_err();
            if sender.send(frame).is_err() || failed {
                break;
            }
        }
    })?;
    protocol(
        || incoming.recv().ok().transpose(),
        std::io::stdout().lock(),
        selected.target,
        wait.name(selected.default_file),
        |id, out| wait.run(selected, |delay| while_waiting(&incoming, out, id, delay)),
    )
}

// Ping and cancellation must keep working during the metadata wait. An
// extra call never starts a second query. Stop on malformed input or EOF.
fn while_waiting(incoming: &Inbox, out: &mut impl Write, active: &Value, delay: Duration) -> bool {
    let start = Instant::now();
    // A flood of control frames must not prevent the deadline check.
    for _ in 0..32 {
        let request = match incoming.recv_timeout(delay.saturating_sub(start.elapsed())) {
            Ok(Ok(request)) => request,
            Err(RecvTimeoutError::Timeout) => return true,
            _ => return false,
        };
        let Some(id) = request.get("id") else {
            if request["method"] == "notifications/cancelled"
                && &request["params"]["requestId"] == active
            {
                return false;
            }
            continue;
        };
        if id == active {
            return false;
        }
        let result = match request["method"].as_str() {
            Some("ping") => json!({}),
            Some("tools/call") => error("本连接已开始检查。不会重复查询。"),
            _ => {
                if not_found(out, id).is_err() {
                    return false;
                }
                continue;
            }
        };
        if respond(out, id, result).is_err() {
            return false;
        }
    }
    false
}

fn not_found(out: &mut impl Write, id: &Value) -> io::Result<()> {
    let error = json!({"code":-32601,"message":"Method not found"});
    writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"error":error}))?;
    out.flush()
}

fn respond(out: &mut impl Write, id: &Value, result: Value) -> io::Result<()> {
    writeln!(out, "{}", json!({"jsonrpc":"2.0","id":id,"result":result}))?;
    out.flush()
}

fn protocol<W: Write>(
    mut next: impl FnMut() -> io::Result<Option<Value>>,
    mut out: W,
    target: &str,
    name: &str,
    check: impl FnOnce(&Value, &mut W) -> Option<Value>,
) -> io::Result<()> {
    let mut check = Some(check);
    let mut initialized = false;
    while let Some(request) = next()? {
        let Some(id) = request.get("id") else {
            continue;
        };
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
            Some("tools/list") if initialized => tools(target, name),
            Some("tools/call") if initialized => {
                if params["name"] != name
                    || !params.get("arguments").is_none_or(|v| v == &json!({}))
                    || !params.as_object().is_some_and(|p| {
                        p.keys()
                            .all(|k| matches!(k.as_str(), "name" | "arguments" | "_meta"))
                    })
                {
                    error("工具或参数无效。")
                } else if let Some(run) = check.take() {
                    let Some(v) = run(id, &mut out) else {
                        continue;
                    };
                    json!({"isError":false,"content":[{"type":"text","text":v.to_string()}],"structuredContent":v})
                } else {
                    error("本连接已经检查过一次。不要自动重试打包或签名。")
                }
            }
            _ => {
                not_found(&mut out, id)?;
                continue;
            }
        };
        respond(&mut out, id, result)?;
    }
    Ok(())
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
                (
                    State::Unlocked,
                    Visibility::InteractionBlocked,
                    "interactionBlocked",
                ),
                (State::Unlocked, Visibility::Cancelled, "cancelled"),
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
    fn default_file_mcp_names_are_isolated_and_never_accept_selectors() {
        assert_eq!(Wait::Review(501).name(true), DEFAULT_REVIEW);
        assert_eq!(Wait::Identity.name(true), "wait_for_default_build_identity");
        assert_eq!(Wait::Identity.name(false), WAIT);
        for name in [DEFAULT_TOOL, DEFAULT_REVIEW, DEFAULT_WAIT] {
            let call = |id, name, args| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
            let wire = [
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
                call(3, TOOL, json!({})),
                call(4, REVIEW, json!({})),
                call(9, WAIT, json!({})),
                call(
                    10,
                    if name == DEFAULT_REVIEW {
                        DEFAULT_WAIT
                    } else {
                        DEFAULT_REVIEW
                    },
                    json!({}),
                ),
                call(5, name, json!({"path":"PRIVATE_CANARY"})),
                call(6, name, json!({"identity":"PRIVATE_CANARY"})),
                call(7, name, json!({})),
                call(8, name, json!({})),
            ]
            .iter()
            .map(|v| format!("{v}\n"))
            .collect::<String>();
            let mut input = wire.as_bytes();
            let mut reply = Vec::new();
            protocol(
                || read(&mut input),
                &mut reply,
                "ios",
                name,
                |id, _| {
                    assert_eq!(*id, 7);
                    Some(json!({"keychainSource":"defaultFile"}))
                },
            )
            .unwrap();
            let text = String::from_utf8(reply).unwrap();
            assert!(!text.contains("PRIVATE"));
            let rows: Vec<Value> = text
                .lines()
                .map(|s| serde_json::from_str(s).unwrap())
                .collect();
            assert_eq!(rows.len(), 10);
            let tools = &rows[1]["result"]["tools"];
            assert_eq!(tools.as_array().unwrap().len(), 1);
            assert_eq!(tools[0]["name"], name);
            assert!(
                tools[0]["description"]
                    .as_str()
                    .unwrap()
                    .contains("default file")
            );
            if name == DEFAULT_WAIT {
                assert!(
                    tools[0]["description"]
                        .as_str()
                        .unwrap()
                        .contains("No screen check")
                );
            }
            for index in [2, 3, 4, 5, 6, 7, 9] {
                assert_eq!(rows[index]["result"]["isError"], true);
            }
            assert_eq!(
                rows[8]["result"]["structuredContent"]["keychainSource"],
                "defaultFile"
            );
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
            false,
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
        assert_eq!(entries[2]["result"], tools("mac", TOOL));
        for index in [3, 4, 5, 6, 7, 9] {
            assert_eq!(entries[index]["result"]["isError"], true);
        }
        assert_eq!(
            entries[8]["result"]["structuredContent"]["identity"],
            "missing"
        );
    }

    #[test]
    fn build_review_is_isolated_and_spent_after_cancel() {
        let call = |id, name, args| {
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":args}})
        };
        let mut frames = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            call(3, WAIT, json!({})),
            call(4, REVIEW, json!({"seconds":60})),
            call(5, REVIEW, json!({})),
            call(6, REVIEW, json!({})),
        ]
        .into_iter();
        let mut out = Vec::new();
        let mut invoked = false;
        protocol(
            || Ok(frames.next()),
            &mut out,
            "ios",
            Wait::Review(501).name(false),
            |id, _| {
                assert_eq!(id, 5);
                invoked = true;
                None
            },
        )
        .unwrap();
        assert!(invoked);
        let responses: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(responses.len(), 5);
        assert_eq!(responses[1]["result"], tools("ios", REVIEW));
        for (r, n) in responses[2..].iter().zip([3, 4, 6]) {
            assert_eq!(r["id"], n);
            assert_eq!(r["result"]["isError"], true);
        }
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
            let result = serve(wire.as_bytes(), Vec::new(), "ios", false, || {
                panic!("unexpected check")
            });
            assert_eq!(result.is_ok(), wire.is_empty());
        }
    }
}
