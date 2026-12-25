//! Project a validated snapshot onto just the recognized literal operations.
//! Only render locally derived messages after validating the full response.
#[path = "../../../approval_policy.rs"]
mod approval;
use super::{
    LIMIT,
    shared::{self, Review},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) const FAILED: &str =
    "无法核对已登记目标。请先运行「Codex 接入自检」，检查模式和应用版本。";
const OUTPUT_LIMIT: u64 = 128 * 1024;

pub(super) fn project(bytes: &[u8], review: &Review) -> Option<Zeroizing<Vec<u8>>> {
    let mut input = Zeroizing::new(Vec::new());
    let mut lines = review
        .findings
        .iter()
        .filter(|f| f.operation.is_some())
        .peekable();
    // Preserve physical line numbers, including skipped comments and blank
    // lines. The literal grammar never accepts '#' inside a word.
    for (i, line) in std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
    {
        let Some(next) = lines.peek() else { break };
        if i != 0 {
            input.push(b'\n');
        }
        if next.line == i + 1 {
            let command = line.split_once('#').map_or(line, |(s, _)| s);
            input.extend_from_slice(command.trim_matches([' ', '\t']).as_bytes());
            lines.next();
        }
    }
    lines.next().is_none().then_some(input)
}

pub(super) fn run(
    mut cmd: Command,
    system: bool,
    probe: bool,
    review: &mut Review,
    input: Zeroizing<Vec<u8>>,
) -> Option<Vec<String>> {
    cmd.arg("plan-script");
    if probe {
        cmd.arg("--check-network");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let io = thread::Builder::new().spawn(move || {
        stdin?.write_all(&input).ok()?;
        drop(input);
        let mut bytes = Zeroizing::new(Vec::new());
        stdout?
            .take(OUTPUT_LIMIT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        (bytes.len() as u64 <= OUTPUT_LIMIT).then_some(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(40);
    while io.is_ok() && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(exit)) => {
                let bytes = io.ok()?.join().ok()??;
                if !exit.success() {
                    return None;
                }
                return describe(system, probe, review, &bytes);
            }
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

fn describe(system: bool, probe: bool, review: &mut Review, bytes: &[u8]) -> Option<Vec<String>> {
    let report: Value = serde_json::from_slice(bytes).ok()?;
    let mut expected = Vec::new();
    let mut received = report["findings"].as_array()?.iter();
    for item in &mut review.findings {
        let Some(op) = item.operation else { continue };
        let row = received.next()?;
        let proxy = matches!(op, "network.http" | "network.https" | "network.socks");
        item.comparison = Some(match row["comparison"].as_str()? {
            "noMatch" => "noMatch",
            "sameTarget" if !proxy && (system || op != "service.restart") => "sameTarget",
            "serviceOnly" if proxy => "serviceOnly",
            _ => return None,
        });
        expected.push(json!(item));
    }
    let mut steps = Vec::new();
    let groups = shared::groups(review);
    for (index, group) in groups.iter().enumerate() {
        let state = report["groups"][index].get("readiness")?;
        if state.is_string() != (probe && group.operation.starts_with("network.")) {
            return None;
        }
        // A script group can only name a local network or restart operation.
        // Neither policy depends on the private resource string.
        let limits = approval::operation_policy(group.operation, "", !system);
        steps.push(group.report(limits, state.clone())?);
    }
    if report
        != json!({"version":1,"scope":"scriptPlan","source":"userToml","preview":!system,
        "bindingChecked":true,"networkCheckRequested":probe,"decisionSeconds":approval::DECISION_SECONDS,
        "approvalGranted":false,"executionAllowed":false,"literalAnalysisLimited":false,
        "findings":expected,"groups":steps})
    {
        return None;
    }
    let mode = if system { "系统" } else { "预览" };
    let mut rows = vec![format!(
        "{mode} · 对照到 {} 组候选操作 · 未申请权限，未执行脚本",
        groups.len()
    )];
    for (group, step) in groups.iter().zip(steps) {
        let op = group.operation;
        let uses = group.candidates.len();
        let restores = group.restores.len();
        let max = step["policy"]["options"]
            .as_array()?
            .iter()
            .filter_map(|option| option["maxUses"].as_u64())
            .max()?;
        let line = group.candidates[0];
        let note = match step["readiness"].as_str() {
            Some("ready") if system => "基线符合，仍需核对授权",
            Some("ready") => "模拟检查符合，仍需核对授权",
            Some("busy") => "网络任务占用中，暂停申请",
            Some("already_active") => "设置已启用，先核对原任务",
            Some("unknown") => "无法确认设置，暂停申请",
            Some("recovery_required") => "需要恢复，暂停申请",
            Some("stopped") => "服务已停止，暂停申请",
            None if op == "service.restart" => "核对服务和重启影响",
            None => "尚未核对网络基线",
            _ => return None,
        };
        rows.push(format!(
            "{op} · 首见第 {line} 行 · 候选 {uses} 行 · 恢复 {restores} 行"
        ));
        rows.push(format!("{note} · 每次批准最多 {max} 次"));
        if group.comparison == "serviceOnly" {
            rows.push("只匹配代理类型与服务名，请核对地址、端口和认证。".into());
        }
        if step["lineCountExceedsMaxUses"] == true {
            rows.push("候选行数超过单次批准上限，请核对循环和条件。".into());
        }
    }
    let unmatched = review
        .findings
        .iter()
        .filter(|f| f.comparison == Some("noMatch"))
        .count();
    if unmatched > 0 {
        rows.push(format!("{unmatched} 处目标不匹配，请逐行核对。"));
    }
    for item in review.findings.iter().take(LIMIT) {
        let Some(op) = item.operation else {
            rows.push(super::line_note(item));
            continue;
        };
        let action = if item.kind == "restoreOnly" {
            "恢复，核对原任务"
        } else {
            "候选操作"
        };
        let target = match item.comparison? {
            "noMatch" => "目标不匹配",
            "serviceOnly" => "仅服务名匹配",
            "sameTarget" => "目标匹配",
            _ => return None,
        };
        rows.push(format!("第 {} 行 · {op} · {action} · {target}", item.line));
    }
    if review.limited {
        rows.push("包含可能跨行的语法，后续行仅供人工核对。".into());
    }
    if review.findings.len() > LIMIT {
        rows.push("仅显示前 12 处。用 plan-script 查看完整清单。".into());
    }
    rows.push("仅反映检查时的状态。请在原 Codex 会话核对任务和恢复记录。".into());
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_reject_mixed_modes_mismatched_lines_limits_and_injected_fields() {
        let script=b"sudo networksetup -setwebproxystate Wi-Fi on\nnetworksetup -setwebproxystate Wi-Fi off\nsudo launchctl kickstart -k system/devkey.test.worker";
        let report = json!({
            "version":1,"scope":"scriptPlan","source":"userToml","preview":false,
            "bindingChecked":true,"networkCheckRequested":true,"decisionSeconds":120,
            "approvalGranted":false,"executionAllowed":false,"literalAnalysisLimited":false,
            "findings":[
                {"kind":"candidate","operation":"network.http","sudo":true,"line":1,"comparison":"serviceOnly"},
                {"kind":"restoreOnly","operation":"network.http","sudo":false,"line":2,"comparison":"serviceOnly"},
                {"kind":"candidate","operation":"service.restart","sudo":true,"line":3,"comparison":"sameTarget"}
            ],
            "groups":[
                {"operation":"network.http","candidateLines":[1],"restoreLines":[2],"comparison":"serviceOnly","readiness":"ready","next":"verifyProxy","policy":approval::operation_policy("network.http","",false),"lineCountExceedsMaxUses":false},
                {"operation":"service.restart","candidateLines":[3],"restoreLines":[],"comparison":"sameTarget","readiness":null,"next":"verifyService","policy":approval::operation_policy("service.restart","",false),"lineCountExceedsMaxUses":false}
            ]
        });
        let display = |r: &Value| {
            let mut review = shared::analyze(script, None).unwrap();
            describe(true, true, &mut review, r.to_string().as_bytes()).map(|rows| rows.join("\n"))
        };
        let rows = display(&report).unwrap();
        assert!(rows.contains("基线符合") && rows.contains("每次批准最多 10 次"));
        assert!(!rows.contains("Wi-Fi") && !rows.contains("worker"));
        for (pointer, bad) in [
            ("/preview", json!(true)),
            ("/networkCheckRequested", json!(false)),
            ("/bindingChecked", json!(false)),
            ("/approvalGranted", json!(true)),
            ("/executionAllowed", json!(true)),
            ("/decisionSeconds", json!(200)),
            ("/findings/0/comparison", json!("sameTarget")),
            ("/findings/1/line", json!(3)),
            ("/findings/1/kind", json!("candidate")),
            ("/findings/2/operation", json!("CANARY")),
            ("/groups/0/candidateLines", json!([1, 2])),
            ("/groups/0/restoreLines", json!([])),
            ("/groups/0/policy/effect", json!("simulation")),
            ("/groups/0/next", json!("verifyTarget")),
            ("/groups/0/readiness", json!("CANARY")),
            ("/groups/0/readiness", Value::Null),
            ("/groups/1/policy/options/1/maxUses", json!(11)),
            ("/groups/1/readiness", json!("ready")),
            ("/groups/1/lineCountExceedsMaxUses", json!(true)),
        ] {
            let mut bad_report = report.clone();
            *bad_report.pointer_mut(pointer).unwrap() = bad;
            assert!(display(&bad_report).is_none(), "{pointer}");
        }
        let mut extra = report.clone();
        extra["message"] = json!("CANARY");
        assert!(display(&extra).is_none());
        for state in [
            "already_active",
            "unknown",
            "busy",
            "recovery_required",
            "stopped",
        ] {
            let mut changed = report.clone();
            changed["groups"][0]["next"] = json!("stopAndReview");
            changed["groups"][0]["readiness"] = json!(state);
            let output = display(&changed).unwrap();
            assert!(!output.contains("基线符合"));
            assert!(output.contains("暂停申请") || output.contains("先核对原任务"));
        }
    }
}
