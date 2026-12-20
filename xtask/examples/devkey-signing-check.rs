//! Standalone, opt-in visibility check for one build identity. No IPC, codesign,
//! profile, default search list, password input or commands supplied by callers.
#[allow(dead_code)]
#[path = "../src/signing.rs"]
mod signing;

use anyhow::Result;
use serde::Serialize;
use signing::{IdentityIssue, Keychain, QueryIssue, State};
use std::{env, process::ExitCode};

const HELP: &str = "DevKey · 检查指定钥匙串中的签名身份
./devkey-signing-check mac  使用 DEVKEY_MAC_IDENTITY
./devkey-signing-check ios  使用 DEVKEY_IOS_IDENTITY
请在构建账户中指定 DEVKEY_SIGNING_KEYCHAIN 的绝对路径和完整身份名称。
只检查有效身份是否唯一匹配，不执行签名或解锁。不会输出名称、证书指纹或文件路径。";

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Visibility {
    NotChecked,
    InvalidLabel,
    Unavailable,
    TimedOut,
    Missing,
    Ambiguous,
    Visible,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    signing_keychain: State,
    identity: Visibility,
    signing_tested: bool,
}

impl Report {
    fn new(signing_keychain: State, identity: Visibility) -> Self {
        Self {
            signing_keychain,
            identity,
            signing_tested: false,
        }
    }

    fn success(&self) -> bool {
        self.signing_keychain == State::Unlocked && self.identity == Visibility::Visible
    }
}

// The same label must be used by the build. Do not accept a partial name,
// hash, pattern or path in place of an Apple code signing identity.
fn valid_label(target: &str, name: &str) -> bool {
    let prefixes: &[&str] = match target {
        "mac" => &[
            "Developer ID Application: ",
            "Apple Development: ",
            "Apple Distribution: ",
        ],
        "ios" => &["Apple Development: ", "Apple Distribution: "],
        _ => return false,
    };
    name.len() <= 1024
        && !name.contains('"')
        && !name.chars().any(char::is_control)
        && prefixes.iter().any(|prefix| {
            name.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest == rest.trim())
        })
}

fn probe(
    target: &str,
    name: &str,
    mut inspect: impl FnMut() -> State,
    query: impl FnOnce(&str) -> Result<String>,
) -> Report {
    let before = inspect();
    if before != State::Unlocked {
        return Report::new(before, Visibility::NotChecked);
    }
    if !valid_label(target, name) {
        return Report::new(before, Visibility::InvalidLabel);
    }
    let result = query(name);
    // Also inspect after a failed lookup. Do not classify a lock or file
    // replacement as a missing certificate, or return a stale success.
    let after = inspect();
    if after != State::Unlocked {
        return Report::new(after, Visibility::NotChecked);
    }
    let visibility = match result {
        Ok(_) => Visibility::Visible,
        Err(e) => match e.downcast_ref::<IdentityIssue>() {
            Some(IdentityIssue::Missing) => Visibility::Missing,
            Some(IdentityIssue::Ambiguous) => Visibility::Ambiguous,
            None => match e.downcast_ref::<QueryIssue>() {
                Some(QueryIssue::IdentityTimeout) => Visibility::TimedOut,
                _ => Visibility::Unavailable,
            },
        },
    };
    Report::new(after, visibility)
}

fn check(target: &str, variable: &str) -> Report {
    let Ok(chain) = Keychain::from_env(None) else {
        return Report::new(State::Invalid, Visibility::NotChecked);
    };
    let label = env::var(variable).unwrap_or_default();
    probe(
        target,
        &label,
        || chain.inspect().unwrap_or(State::Invalid),
        |name| chain.identity(name),
    )
}

fn main() -> ExitCode {
    let args = env::args_os().skip(1).take(2).collect::<Vec<_>>();
    let target = match args.as_slice() {
        [arg] => arg.to_str(),
        _ => None,
    };
    let (target, variable) = match target {
        Some("--help") => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Some("mac") => ("mac", "DEVKEY_MAC_IDENTITY"),
        Some("ios") => ("ios", "DEVKEY_IOS_IDENTITY"),
        _ => {
            eprintln!("请运行 ./devkey-signing-check --help 查看用法。");
            return ExitCode::FAILURE;
        }
    };
    let uid = unsafe { libc::getuid() };
    if !cfg!(all(target_os = "macos", target_arch = "aarch64"))
        || uid == 0
        || uid != unsafe { libc::geteuid() }
    {
        eprintln!("请使用 Apple Silicon Mac 的普通构建账户运行，不要使用 sudo。");
        return ExitCode::FAILURE;
    }
    let report = check(target, variable);
    println!(
        "{}",
        serde_json::to_value(&report).expect("fixed signing report")
    );
    if report.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LABEL: &str = "Apple Development: PRIVATE_CANARY";
    const HASH: &str = "0123456789012345678901234567890123456789";

    #[test]
    fn exact_visibility_is_redacted_and_never_claims_signing() {
        let line = format!(" 1) {HASH} \"{LABEL}\"\n");
        for (list, expected) in [
            (line.clone(), "visible"),
            (line.repeat(2), "ambiguous"),
            (line.replace("CANARY", "CANARY2"), "missing"),
            (line.replace(HASH, "ABCD"), "missing"),
            (line.replace("1)", "diagnostic"), "missing"),
            (" 0 valid identities found\n".into(), "missing"),
        ] {
            let report = probe(
                "ios",
                LABEL,
                || State::Unlocked,
                |name| signing::select_identity(&list, name),
            );
            assert_eq!(report.success(), expected == "visible");
            assert_eq!(
                serde_json::to_value(report).unwrap(),
                json!({
                    "signingKeychain":"unlocked", "identity":expected, "signingTested":false
                })
            );
        }
    }

    #[test]
    fn skip_lookup_on_unsafe_files_or_bad_labels_and_discard_stale_results() {
        for state in [
            State::Invalid,
            State::NotSelected,
            State::Locked,
            State::Unavailable,
        ] {
            let report = probe("mac", LABEL, || state, |_| panic!("must not search"));
            assert!(!report.success());
            assert_eq!(report.identity, Visibility::NotChecked);
            for lookup in [Ok(HASH.to_owned()), Err(IdentityIssue::Missing.into())] {
                let mut samples = [State::Unlocked, state].into_iter();
                let report = probe("mac", LABEL, || samples.next().unwrap(), |_| lookup);
                assert!(!report.success());
                assert_eq!(report.signing_keychain, state);
                assert_eq!(report.identity, Visibility::NotChecked);
            }
        }
        for name in [
            "",
            HASH,
            "Apple Development: ",
            "Apple Distribution:  X",
            "Developer ID Application: test",
            "Apple Development: X\nY",
            "Apple Development: \"name\"",
            "Apple Development: Test ",
        ] {
            let report = probe("ios", name, || State::Unlocked, |_| panic!("invalid label"));
            assert_eq!(report.identity, Visibility::InvalidLabel);
        }
        assert!(valid_label(
            "mac",
            "Developer ID Application: Example (TESTTEAM01)"
        ));
        assert!(valid_label(
            "ios",
            "Apple Distribution: Example (TESTTEAM01)"
        ));
    }

    #[test]
    fn only_typed_failures_explain_lookup_errors() {
        for (error, outcome) in [
            (QueryIssue::IdentityTimeout.into(), Visibility::TimedOut),
            (QueryIssue::Locked.into(), Visibility::Unavailable),
            (QueryIssue::Oversize.into(), Visibility::Unavailable),
            (QueryIssue::Incomplete.into(), Visibility::Unavailable),
            (
                anyhow::anyhow!("PRIVATE_CANARY no matching valid signing identity"),
                Visibility::Unavailable,
            ),
        ] {
            let report = probe("mac", LABEL, || State::Unlocked, |_| Err(error));
            assert_eq!(report.identity, outcome);
            assert!(!report.success());
            assert!(
                !serde_json::to_string(&report)
                    .unwrap()
                    .contains("PRIVATE_CANARY")
            );
        }
    }
}
