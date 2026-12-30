//! Offline review of one xcodebuild text log. No input-derived strings
//! (including unrecognized diagnostics) belong in the public report.
use super::signing::failure::{self, Diagnostic};
use serde::Serialize;
use std::io::{IsTerminal, Read};
use std::process::ExitCode;

const MAX_LOG: usize = 16 * 1024 * 1024;
const FAILED: &str = "Command CodeSign failed with a nonzero exit code";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Issue {
    DevelopmentTeam,
    ProvisioningProfile,
    SigningCertificate,
    Entitlements,
    CodeSignFailed,
    #[serde(untagged)]
    Signer(Diagnostic),
}

impl Issue {
    fn message(self) -> &'static str {
        match self {
            Self::DevelopmentTeam => "Check the target's development team and build configuration.",
            Self::ProvisioningProfile => {
                "Check the profile, bundle identifier, capabilities, device and expiry for the selected target."
            }
            Self::SigningCertificate => {
                "Check the certificate, matching private key, team and profile for this build configuration."
            }
            Self::Entitlements => {
                "Compare the target's signed entitlements and capabilities with its provisioning profile."
            }
            Self::CodeSignFailed => {
                "CodeSign failed without a conclusive diagnostic in this block. Inspect the original build log locally."
            }
            Self::Signer(diagnostic) => diagnostic.message(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Finding {
    diagnostic: Issue,
    message: &'static str,
    first_line: usize,
    occurrences: usize,
}

fn project(line: &str) -> Option<Issue> {
    let message = if let Some(message) = line.strip_prefix("error: ") {
        message.strip_prefix("exportArchive ").unwrap_or(message)
    } else {
        let (file, message) = line.split_once(": error: ")?;
        if !(file.ends_with(".xcodeproj") || file.ends_with(".xcworkspace")) {
            return None;
        }
        message
    };
    let message = message
        .split_once(" (in target '")
        .map_or(message, |(m, _)| m);
    if message.starts_with("Signing for \"") && message.contains("\" requires a development team.")
    {
        return Some(Issue::DevelopmentTeam);
    }
    if message.starts_with("No profiles for '") && message.contains("' were found")
        || message.starts_with("No profile for team '") && message.contains("' matching ")
        || message.starts_with("No provisioning profile") && message.contains(" matching ")
        || message.starts_with("\"") && message.contains("\" requires a provisioning profile")
    {
        return Some(Issue::ProvisioningProfile);
    }
    if message.starts_with("No signing certificate \"") && message.contains("\" found") {
        return Some(Issue::SigningCertificate);
    }
    if let Some(profile) = message.strip_prefix("Provisioning profile \"") {
        let (_, reason) = profile.split_once("\" ")?;
        if reason.starts_with("doesn't include signing certificate ") {
            return Some(Issue::SigningCertificate);
        }
        if reason.starts_with("doesn't support the ") && reason.contains(" capability")
            || reason.starts_with("doesn't include the ") && reason.contains(" entitlement")
            || reason.starts_with("doesn't match the entitlements file's value for the ")
        {
            return Some(Issue::Entitlements);
        }
        if reason.starts_with("expired on ")
            || reason.starts_with("doesn't include the currently selected device ")
            || reason.starts_with("has app ID ")
                && reason.contains("which does not match the bundle ID ")
        {
            return Some(Issue::ProvisioningProfile);
        }
    }
    None
}

fn analyze(raw: &[u8]) -> Option<Vec<Finding>> {
    if raw.len() > MAX_LOG {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    let mut findings = Vec::<Finding>::new();
    let mut block = None;
    let mut offset = 0;
    let mut nonempty = false;
    for (index, original) in text.split_inclusive('\n').enumerate() {
        let line = original
            .strip_suffix("\r\n")
            .or_else(|| original.strip_suffix('\n'))
            .unwrap_or(original);
        if line.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        let line = line.trim();
        nonempty |= !line.is_empty();
        // Never attribute earlier diagnostics to a new invocation. Require
        // an actual tool line and contiguous, recognized codesign output.
        let issue = if line.starts_with("/usr/bin/codesign --") {
            block = Some(offset + original.len());
            None
        } else if line == FAILED {
            let diagnostic = block
                .take()
                .map(|start| failure::classify(&raw[start..offset]));
            Some(match diagnostic {
                None | Some(Diagnostic::Unknown) => Issue::CodeSignFailed,
                Some(d) => Issue::Signer(d),
            })
        } else {
            if let Some(start) = block
                && (offset + original.len() - start > failure::LIMIT
                    || (!line.is_empty()
                        && !line.ends_with(": replacing existing signature")
                        && failure::classify(line.as_bytes()) == Diagnostic::Unknown))
            {
                block = None;
            }
            project(line)
        };
        offset += original.len();
        if let Some(diagnostic) = issue {
            if let Some(found) = findings.iter_mut().find(|v| v.diagnostic == diagnostic) {
                found.occurrences += 1;
            } else {
                findings.push(Finding {
                    diagnostic,
                    message: diagnostic.message(),
                    first_line: index + 1,
                    occurrences: 1,
                });
            }
        }
    }
    nonempty.then_some(findings)
}

pub(super) fn run() -> ExitCode {
    let input = std::io::stdin();
    let mut bytes = Vec::new();
    let findings = if input.is_terminal()
        || input
            .lock()
            .take((MAX_LOG + 1) as u64)
            .read_to_end(&mut bytes)
            .is_err()
    {
        None
    } else {
        analyze(&bytes)
    };
    let Some(findings) = findings else {
        eprintln!(
            "请通过标准输入提供一次 xcodebuild 的纯文本日志，最多 16 MiB，使用 UTF-8 且不含终端控制序列。"
        );
        return ExitCode::FAILURE;
    };
    println!(
        "{}",
        serde_json::json!({
            "findings":findings,
            "screenChecked":false, "keychainChecked":false, "signingTested":false,
            "retryAllowed":false, "resumeAllowed":false
        })
    );
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD: &str = "    /usr/bin/codesign --force --sign PRIVATE /Users/PRIVATE/App.app";
    fn summary(log: &str) -> Vec<(String, usize, usize)> {
        let findings = analyze(log.as_bytes()).unwrap();
        let redacted = serde_json::to_string(&findings).unwrap();
        assert!(!redacted.contains("PRIVATE"));
        findings
            .iter()
            .map(|item| {
                (
                    serde_json::to_value(item.diagnostic)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    item.first_line,
                    item.occurrences,
                )
            })
            .collect()
    }

    #[test]
    fn xcode_keeps_distinct_failures_and_only_reports_known_categories() {
        let log = format!(
            "CodeSign /Users/PRIVATE/App.app (in target 'PRIVATE' from project 'PRIVATE')\n\
             {CMD}\nPRIVATE: replacing existing signature\nPRIVATE: User interaction is not allowed.\n{FAILED}\n\
             PRIVATE.xcodeproj: error: No profiles for 'PRIVATE' were found: Xcode couldn't find a profile (in target 'PRIVATE' from project 'PRIVATE')\n\
             {CMD}\nPRIVATE: errSecInternalComponent\n{FAILED}\n\
             {CMD}\nPRIVATE: errSecInteractionNotAllowed\n{FAILED}\n\
             {CMD}\nWarning: unable to build chain to self-signed root for signer \"Apple Development: PRIVATE\"\nPRIVATE: errSecInternalComponent\n{FAILED}"
        );
        for input in [log.clone(), log.replace('\n', "\r\n")] {
            assert_eq!(
                summary(&input),
                [
                    ("interactionBlocked".into(), 5, 2),
                    ("provisioningProfile".into(), 6, 1),
                    ("internalComponent".into(), 9, 1),
                    ("certificateTrust".into(), 16, 1),
                ]
            );
        }
    }

    #[test]
    fn only_contiguous_failed_invocations_can_supply_a_signer_diagnostic() {
        for log in [
            format!("{CMD}\nPRIVATE: errSecUserCanceled\n** BUILD SUCCEEDED **"),
            format!("{CMD}\nPRIVATE: errSecAuthFailed"),
            "echo PRIVATE: errSecAuthFailed\nPRIVATE.swift: error: No signing certificate \"PRIVATE\" found".into(),
        ] {
            assert!(summary(&log).is_empty());
        }
        for log in [
            format!("PRIVATE: errSecInteractionNotAllowed\n{FAILED}"),
            format!("{CMD}\nPRIVATE: errSecAuthFailed\nCompileC PRIVATE\n{FAILED}"),
            format!("{CMD}\nPRIVATE: errSecAuthFailed\n{CMD}\n{FAILED}"),
            format!(
                "{CMD}\n{}: errSecAuthFailed\n{FAILED}",
                "x".repeat(failure::LIMIT)
            ),
        ] {
            assert_eq!(
                summary(&log),
                [("codeSignFailed".into(), log.lines().count(), 1)]
            );
        }
        assert_eq!(
            summary(&format!(
                "{CMD}\nPRIVATE: errSecAuthFailed\nPRIVATE: errSecUserCanceled\n{FAILED}"
            )),
            [("conflicting".into(), 4, 1)]
        );
    }

    #[test]
    fn project_errors_do_not_infer_a_locked_screen_or_keychain() {
        for (message, expected) in [
            (
                "Signing for \"PRIVATE\" requires a development team. Select a team.",
                "developmentTeam",
            ),
            (
                "No signing certificate \"Apple Distribution\" found: PRIVATE",
                "signingCertificate",
            ),
            (
                "No profile for team 'PRIVATE' matching 'PRIVATE' found",
                "provisioningProfile",
            ),
            (
                "\"PRIVATE.app\" requires a provisioning profile.",
                "provisioningProfile",
            ),
            (
                "Provisioning profile \"PRIVATE\" expired on Jan 1.",
                "provisioningProfile",
            ),
            (
                "Provisioning profile \"PRIVATE\" doesn't include signing certificate \"PRIVATE\".",
                "signingCertificate",
            ),
            (
                "Provisioning profile \"PRIVATE\" doesn't support the Network Extensions capability.",
                "entitlements",
            ),
            (
                "Provisioning profile \"PRIVATE\" doesn't include the PRIVATE entitlement.",
                "entitlements",
            ),
            (
                "Provisioning profile \"PRIVATE\" doesn't match the entitlements file's value for the PRIVATE entitlement.",
                "entitlements",
            ),
        ] {
            for prefix in [
                "error: ",
                "error: exportArchive ",
                "/PRIVATE/App.xcodeproj: error: ",
            ] {
                assert_eq!(
                    summary(&format!("{prefix}{message}")),
                    [(expected.into(), 1, 1)]
                );
            }
        }
    }

    #[test]
    fn refuse_even_a_late_binary_or_terminal_sequence_in_the_log() {
        for suffix in [&b"\xFF"[..], b"\0", b"\x1b[0m", b"\r"] {
            let mut log = format!("{CMD}\nPRIVATE: errSecUserCanceled\n{FAILED}\n").into_bytes();
            log.extend_from_slice(suffix);
            assert!(analyze(&log).is_none());
        }
    }
}
