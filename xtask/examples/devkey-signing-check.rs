//! Standalone, opt-in visibility check for one build identity. No network, codesign,
//! profile, default search list, password input or commands supplied by callers.
#[allow(dead_code)]
#[path = "../src/signing.rs"]
mod signing;

#[path = "support/build_review.rs"]
mod build_review;
#[path = "support/build_status.rs"]
mod build_status;
#[allow(dead_code)]
#[path = "../../devkey/src/clock.rs"]
mod clock;
#[path = "../../devkey/console.rs"]
mod console;
#[path = "support/identity_wait.rs"]
mod identity_wait;
#[path = "../src/signing/stability.rs"]
mod stability;

use anyhow::Result;
use serde::Serialize;
use signing::{IdentityIssue, Keychain, QueryIssue, State};
use std::{env, process::ExitCode};

const HELP: &str = "DevKey · 检查指定钥匙串中的签名身份
./devkey-signing-check explain-failure < codesign.stderr  仅离线分析一次失败的 codesign 标准错误，最多 64 KiB，报告后退出码 2。无需配置钥匙串。
./devkey-signing-check mac  使用 DEVKEY_MAC_IDENTITY
./devkey-signing-check ios  使用 DEVKEY_IOS_IDENTITY
./devkey-signing-check wait mac  等候独立钥匙串稳定解锁后核对一次身份。iOS 请改用 wait ios。
./devkey-signing-check mcp-wait mac  为本机 Codex 单独启用一次等候和核对。iOS 请改用 mcp-wait ios。
等候最多 120 秒，随后查询身份最多 30 秒。查询期间继续检查文件，观察到重锁会丢弃结果。不检查桌面或自动继续打包。
./devkey-signing-check wait-review mac  同时等候原桌面和签名钥匙串稳定，再核对一次身份。iOS 请改用 wait-review ios。
./devkey-signing-check mcp-wait-review mac  仅提供一次 wait_for_build_review。等候最多 120 秒，随后查询身份最多 30 秒。
./devkey-signing-check diagnose mac  同一次检查桌面锁屏信号、独立钥匙串和签名身份。iOS 请改用 diagnose ios。
./devkey-signing-check mcp mac  为本机 Codex 提供一次独立检查。iOS 请改用 mcp ios。
默认要求在构建账户中指定 DEVKEY_SIGNING_KEYCHAIN 的绝对路径和完整身份名称。
只在明确使用默认文件签名时，可在 diagnose、wait、wait-review、mcp、mcp-wait 或 mcp-wait-review 的目标后加 --default-file。请先取消设置 DEVKEY_SIGNING_KEYCHAIN。
例如 ./devkey-signing-check diagnose mac --default-file。只核对启动时的默认文件，查询可能触发系统提示。
./devkey-signing-check wait mac --default-file  仅等候默认文件并核对身份，桌面可能仍锁屏。
默认文件模式根据启动参数仅提供 get_default_build_signing_status、wait_for_default_build_identity 或 wait_for_default_build_review 中的一项。
只检查有效身份是否唯一匹配，不执行签名或解锁。不会输出名称、证书指纹或文件路径。";

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Visibility {
    NotChecked,
    InvalidLabel,
    Unavailable,
    InteractionBlocked,
    Cancelled,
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
    // The identity worker also reads the file around security(1). It may
    // catch a lock too brief to appear in either surrounding observation.
    #[serde(skip)]
    relocked: bool,
}

impl Report {
    fn new(signing_keychain: State, identity: Visibility) -> Self {
        Self {
            signing_keychain,
            identity,
            signing_tested: false,
            relocked: false,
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
                Some(QueryIssue::Locked) => {
                    let mut report = Report::new(after, Visibility::Unavailable);
                    report.relocked = true;
                    return report;
                }
                Some(QueryIssue::InteractionBlocked) => Visibility::InteractionBlocked,
                Some(QueryIssue::Cancelled) => Visibility::Cancelled,
                Some(QueryIssue::IdentityTimeout) => Visibility::TimedOut,
                _ => Visibility::Unavailable,
            },
        },
    };
    Report::new(after, visibility)
}

// Pin the operator's selection before reading any input from an MCP client.
// Subsequent calls cannot resolve a replacement file or supply a new label.
struct Selection {
    target: &'static str,
    chain: Option<Keychain>,
    default_file: bool,
    label: String,
}

impl Selection {
    fn inspect(&self) -> State {
        self.sample(Keychain::current_default, Keychain::inspect)
    }

    fn sample(
        &self,
        mut current: impl FnMut() -> Option<Keychain>,
        inspect: impl FnOnce(&Keychain) -> Result<State>,
    ) -> State {
        let Some(chain) = &self.chain else {
            return State::Invalid;
        };
        let mut same = || !self.default_file || current().as_ref() == Some(chain);
        if !same() {
            return State::Invalid;
        }
        let state = inspect(chain).unwrap_or(State::Invalid);
        if same() { state } else { State::Invalid }
    }

    fn scoped_report(&self, mut report: serde_json::Value) -> serde_json::Value {
        if self.default_file {
            report["keychainSource"] = serde_json::json!("defaultFile");
        }
        report
    }

    fn check(&self) -> Report {
        let Some(chain) = &self.chain else {
            return Report::new(State::Invalid, Visibility::NotChecked);
        };
        probe(
            self.target,
            &self.label,
            || self.inspect(),
            |name| chain.identity(name),
        )
    }

    fn diagnose(&self, uid: u32) -> serde_json::Value {
        self.scoped_report(build_status::snapshot(
            self.target,
            || console::current(uid),
            || self.check(),
        ))
    }
}

// Keep raw stderr out of MCP, process arguments and the public result.
// A diagnostic must never make a failed build pipeline look successful.
fn explain_failure() -> ExitCode {
    use std::io::{IsTerminal, Read};
    let input = std::io::stdin();
    let mut bytes = Vec::new();
    let limit = signing::failure::LIMIT;
    if input.is_terminal()
        || input
            .lock()
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .is_err()
        || bytes.is_empty()
        || bytes.len() > limit
    {
        eprintln!("请通过标准输入提供一次失败的 codesign 标准错误，最多 64 KiB。");
        return ExitCode::FAILURE;
    }
    let category = signing::failure::classify(&bytes);
    println!(
        "{}",
        serde_json::json!({
            "diagnostic": category,
            "message": category.message(),
            "signingTested":false, "keychainChecked":false, "retryAllowed":false
        })
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args = env::args_os().skip(1).take(4).collect::<Vec<_>>();
    let (args, default_file) = match args.as_slice() {
        [mode, _, flag]
            if flag == "--default-file"
                && matches!(
                    mode.to_str(),
                    Some(
                        "diagnose"
                            | "wait"
                            | "wait-review"
                            | "mcp"
                            | "mcp-wait"
                            | "mcp-wait-review"
                    )
                ) =>
        {
            (&args[..2], true)
        }
        _ => (args.as_slice(), false),
    };
    let (mode, target) = match args {
        [arg] if arg == "--help" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        [arg] if arg == "explain-failure" => return explain_failure(),
        [arg] => ("check", arg.to_str()),
        [mode, arg] if mode == "diagnose" => ("diagnose", arg.to_str()),
        [mode, arg] if mode == "wait" => ("wait", arg.to_str()),
        [mode, arg] if mode == "wait-review" => ("wait-review", arg.to_str()),
        [mode, arg] if mode == "mcp-wait-review" => ("mcp-wait-review", arg.to_str()),
        [mode, arg] if mode == "mcp-wait" => ("mcp-wait", arg.to_str()),
        [mode, arg] if mode == "mcp" => ("mcp", arg.to_str()),
        _ => ("", None),
    };
    let (target, variable) = match target {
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
    if default_file && env::var_os("DEVKEY_SIGNING_KEYCHAIN").is_some() {
        eprintln!("默认文件检查不能同时指定 DEVKEY_SIGNING_KEYCHAIN。");
        return ExitCode::FAILURE;
    }
    let selected = Selection {
        target,
        default_file,
        chain: if default_file {
            Keychain::current_default()
        } else {
            Keychain::from_env(None).ok()
        },
        label: env::var(variable).unwrap_or_default(),
    };
    let wait = if matches!(mode, "wait-review" | "mcp-wait-review") {
        build_status::Wait::Review(uid)
    } else {
        build_status::Wait::Identity
    };
    let passed = if matches!(mode, "mcp-wait" | "mcp-wait-review") {
        return match build_status::serve_wait(&selected, wait) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    } else if matches!(mode, "wait" | "wait-review") {
        let Some(outcome) = wait.run(&selected, |delay| {
            std::thread::sleep(delay);
            true
        }) else {
            return ExitCode::FAILURE;
        };
        println!("{outcome}");
        outcome["wait"] == "stable" && outcome["identity"] == "visible"
    } else if mode == "mcp" {
        return match build_status::serve(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
            target,
            default_file,
            || selected.diagnose(uid),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    } else if mode == "diagnose" {
        let report = selected.diagnose(uid);
        println!("{report}");
        report["screen"] == "noLockSignal"
            && report["identity"] == "visible"
            && report["signingKeychain"] == "unlocked"
    } else {
        let report = selected.check();
        println!(
            "{}",
            serde_json::to_value(&report).expect("fixed signing report")
        );
        report.success()
    };
    if passed {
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
    fn default_selection_loss_on_either_side_discards_the_identity_result() {
        // Opaque stand-ins for a pinned handle. Only the injected status
        // reader and lookup run here, never Security.framework.
        let selected = Selection {
            target: "mac",
            chain: Some(Keychain::default()),
            label: LABEL.into(),
            default_file: true,
        };
        for lost in 1..=5 {
            let mut n = 0;
            let mut queries = 0;
            let report = probe(
                "mac",
                LABEL,
                || {
                    selected.sample(
                        || {
                            n += 1;
                            (n != lost).then(Keychain::default)
                        },
                        |_| Ok(State::Unlocked),
                    )
                },
                |_| {
                    queries += 1;
                    Ok(HASH.into())
                },
            );
            assert_eq!(queries, usize::from(lost > 2));
            if lost <= 4 {
                assert_eq!(report.signing_keychain, State::Invalid);
                assert_eq!(report.identity, Visibility::NotChecked);
            } else {
                assert_eq!(report.identity, Visibility::Visible);
            }
            assert!(!report.signing_tested);
        }
        let explicit = Selection {
            default_file: false,
            ..selected
        };
        assert_eq!(
            explicit.sample(|| panic!("read default"), |_| Ok(State::Locked)),
            State::Locked
        );
        assert_eq!(explicit.scoped_report(json!({})), json!({}));
    }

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
            (
                QueryIssue::InteractionBlocked.into(),
                Visibility::InteractionBlocked,
            ),
            (QueryIssue::Cancelled.into(), Visibility::Cancelled),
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
