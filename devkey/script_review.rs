//! Shared, bounded line inspection. No path, script value or command
//! argument can be returned as a finding.
use devkey_protocol::{Network, pairing::system_service};
use serde::Serialize;
use std::io::Read;
use zeroize::Zeroizing;

pub const MAX_BYTES: usize = 256 * 1024;
const MAX_FINDINGS: usize = 256;

pub struct Review {
    pub limited: bool,
    pub findings: Vec<Finding>,
}

#[derive(Serialize)]
pub struct Finding {
    pub line: usize,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sudo: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comparison: Option<&'static str>,
}

pub struct Policy {
    pub restart: Option<String>,
    pub targets: Vec<Network>,
}

impl Policy {
    // A proxy state switch names only the network service. It provides no
    // evidence that the proxy endpoint, port or authentication is correct.
    fn compare(&self, op: &str, name: &str) -> &'static str {
        if op == "service.restart" && self.restart.as_deref() == Some(name) {
            return "sameTarget";
        }
        for target in self.targets.iter().filter(|t| t.operation() == op) {
            match target {
                Network::Dns { service } if service == name => return "sameTarget",
                Network::Vpn { uuid } if uuid == name => return "sameTarget",
                Network::Socks { service, .. }
                | Network::Http { service, .. }
                | Network::Https { service, .. }
                    if service == name =>
                {
                    return "serviceOnly";
                }
                _ => {}
            }
        }
        "noMatch"
    }
}

// Deliberately small grammar: separate literal words and whole quoted
// arguments. Never expand shell syntax or try to evaluate a conditional.
fn literals(mut text: &str) -> Option<Vec<&str>> {
    let mut words = Vec::new();
    loop {
        text = text.trim_start_matches([' ', '\t']);
        let Some(&first) = text.as_bytes().first() else {
            break;
        };
        if first == b'#' {
            break;
        }
        if words.len() >= 12 {
            return None;
        }
        let (word, rest) = if matches!(first, b'\'' | b'"') {
            let (word, rest) = text[1..].split_once(char::from(first))?;
            if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
                return None;
            }
            (word, rest)
        } else {
            text.split_at(text.find([' ', '\t']).unwrap_or(text.len()))
        };
        if !word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ./_-".contains(&b))
        {
            return None;
        }
        words.push(word);
        text = rest;
    }
    Some(words)
}

fn operation<'a>(words: &[&'a str]) -> Option<(&'static str, &'a str, bool)> {
    let valid_service = |s: &str| {
        Network::Dns {
            service: s.to_owned(),
        }
        .valid()
    };
    match *words {
        ["launchctl" | "/bin/launchctl", "kickstart", "-k", target] => {
            let label = target.strip_prefix("system/")?;
            (label != "network-only" && system_service(label) == Some(true)).then_some((
                "service.restart",
                label,
                false,
            ))
        }
        [
            "scutil" | "/usr/sbin/scutil",
            "--nc",
            action @ ("start" | "stop"),
            uuid,
        ] if (Network::Vpn {
            uuid: uuid.to_owned(),
        })
        .valid() =>
        {
            Some(("network.vpn", uuid, action == "stop"))
        }
        [
            "networksetup" | "/usr/sbin/networksetup",
            "-setdnsservers",
            service,
            value @ ("127.0.0.1" | "Empty"),
        ] if valid_service(service) => Some(("network.dns", service, value == "Empty")),
        [
            "networksetup" | "/usr/sbin/networksetup",
            flag,
            service,
            value @ ("on" | "off"),
        ] if valid_service(service) => {
            let op = match flag {
                "-setwebproxystate" => "network.http",
                "-setsecurewebproxystate" => "network.https",
                "-setsocksfirewallproxystate" => "network.socks",
                _ => return None,
            };
            Some((op, service, value == "off"))
        }
        _ => None,
    }
}

fn finding(line: usize, text: &str, policy: Option<&Policy>, uncertain: bool) -> Option<Finding> {
    let note = |kind| Finding {
        line,
        kind,
        operation: None,
        sudo: None,
        comparison: None,
    };
    let marker = |name: &str| {
        text.split(|c: char| c.is_ascii_whitespace() || "/;|&()@\u{22}'`".contains(c))
            .any(|word| word == name)
    };
    let sudo = marker("sudo");
    if marker("osascript") && text.contains("with administrator privileges") {
        return Some(note("administratorDialog"));
    }
    let system_tool = ["launchctl", "scutil", "networksetup"]
        .into_iter()
        .any(marker);
    let signing = ["codesign", "security", "xcodebuild", "productsign"]
        .into_iter()
        .any(marker);
    if !sudo && !system_tool && !signing {
        return None;
    }
    // A build commonly supplies the identity through a variable. Label
    // the leading tool for manual inspection without interpreting arguments.
    if !sudo
        && !system_tool
        && !uncertain
        && matches!(
            text.split_ascii_whitespace().next(),
            Some(
                "codesign"
                    | "/usr/bin/codesign"
                    | "xcodebuild"
                    | "/usr/bin/xcodebuild"
                    | "security"
                    | "/usr/bin/security"
                    | "productsign"
                    | "/usr/bin/productsign"
            )
        )
    {
        return Some(note("signingReview"));
    }
    if !uncertain && let Some(words) = literals(text) {
        let (elevated, args) = match words.as_slice() {
            ["sudo" | "/usr/bin/sudo", tail @ ..] => {
                let tail = tail.strip_prefix(&["-n"]).unwrap_or(tail);
                (true, tail.strip_prefix(&["--"]).unwrap_or(tail))
            }
            other => (false, other),
        };
        if let Some((op, name, restore)) = operation(args) {
            let comparison = policy.map_or("notChecked", |p| p.compare(op, name));
            return Some(Finding {
                line,
                kind: if restore { "restoreOnly" } else { "candidate" },
                sudo: Some(elevated),
                operation: Some(op),
                comparison: Some(comparison),
            });
        }
        // Do not flag literal mentions in ordinary comments or messages.
        match args.first().copied() {
            Some("echo" | "printf" | "true" | ":") if !elevated => return None,
            Some(
                "networksetup"
                | "/usr/sbin/networksetup"
                | "launchctl"
                | "/bin/launchctl"
                | "scutil"
                | "/usr/sbin/scutil",
            ) => return Some(note("systemToolReview")),
            _ => {}
        }
    }
    Some(note(if sudo { "sudoReview" } else { "manualReview" }))
}

pub fn read_script(reader: impl Read) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let mut data = Zeroizing::new(Vec::with_capacity(MAX_BYTES + 1));
    reader
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| "cannot read script")?;
    if data.is_empty() || data.len() > MAX_BYTES {
        return Err("expected 1..=262144 bytes");
    }
    Ok(data)
}

pub fn inspect(reader: impl Read, policy: Option<&Policy>) -> Result<Review, &'static str> {
    analyze(&read_script(reader)?, policy)
}

pub fn analyze(data: &[u8], policy: Option<&Policy>) -> Result<Review, &'static str> {
    let text = std::str::from_utf8(data).map_err(|_| "expected UTF-8 script")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut findings = Vec::new();
    let mut uncertain = false;
    for (index, line) in text.lines().enumerate() {
        if line.len() > 8192 || line.chars().any(|c| c.is_control() && c != '\t') {
            return Err("invalid control character or line over 8192 bytes");
        }
        let code = line.trim_start_matches([' ', '\t']);
        if code.is_empty() || code.starts_with('#') {
            continue;
        }
        // Once shell text may span lines, do not infer more literal targets.
        uncertain |= code.contains("<<")
            || code.ends_with('\\')
            || code.contains('`')
            || code.matches('\'').count() % 2 != 0
            || code.matches('"').count() % 2 != 0;
        if let Some(item) = finding(index + 1, code, policy, uncertain) {
            if findings.len() >= MAX_FINDINGS {
                return Err("too many findings; review a smaller input");
            }
            findings.push(item);
        }
    }
    Ok(Review {
        limited: uncertain,
        findings,
    })
}

// Both the CLI and the desktop reconstruct groups from individual findings.
// A restore line can accompany a candidate, never create a group on its own.
pub struct Group {
    pub operation: &'static str,
    pub comparison: &'static str,
    pub candidates: Vec<usize>,
    pub restores: Vec<usize>,
}

pub fn groups(review: &Review) -> Vec<Group> {
    let mut groups = std::collections::BTreeMap::new();
    for finding in &review.findings {
        let (Some(operation), Some(comparison @ ("sameTarget" | "serviceOnly"))) =
            (finding.operation, finding.comparison)
        else {
            continue;
        };
        let group = groups.entry(operation).or_insert_with(|| Group {
            operation,
            comparison,
            candidates: Vec::new(),
            restores: Vec::new(),
        });
        match finding.kind {
            "candidate" => group.candidates.push(finding.line),
            "restoreOnly" => group.restores.push(finding.line),
            _ => (),
        }
    }
    let mut active: Vec<_> = groups
        .into_values()
        .filter(|g| !g.candidates.is_empty())
        .collect();
    active.sort_by_key(|g| g.candidates[0]);
    active
}

impl Group {
    pub fn report(
        &self,
        limits: serde_json::Value,
        readiness: serde_json::Value,
    ) -> Option<serde_json::Value> {
        let suggestion = match readiness.as_str() {
            Some("ready") if self.comparison == "serviceOnly" => "verifyProxy",
            Some("ready") => "verifyTarget",
            Some("already_active" | "unknown" | "busy" | "recovery_required" | "stopped") => {
                "stopAndReview"
            }
            Some(_) => return None,
            None if !readiness.is_null() => return None,
            None if self.operation.starts_with("network.") => "checkNetworkFirst",
            None => "verifyService",
        };
        let max = limits["options"]
            .as_array()?
            .iter()
            .filter_map(|v| v["maxUses"].as_u64())
            .max()?;
        Some(
            serde_json::json!({"operation":self.operation,"candidateLines":self.candidates,
            "restoreLines":self.restores,"comparison":self.comparison,"readiness":readiness,
            "next":suggestion,"policy":limits,"lineCountExceedsMaxUses":self.candidates.len() as u64 > max}),
        )
    }
}
