//! Foreground CLI for trusted Xcode projects. No helper privilege or MCP.
//! Build phases and packages can run arbitrary code as the caller.
#[path = "../src/prebuild/staging.rs"]
mod staging;
#[path = "support/test_manifest.rs"]
mod test_manifest;

use anyhow::{Result, bail, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

const USAGE: &str =
    "devkey-xcode-check mac|iphone PROJECT.xcodeproj|WORKSPACE.xcworkspace SCHEME [--build-tests] [--show-log]
仅在已审查的工程中使用。会运行 Xcode 构建脚本。仅检查 Debug 编译，不安装或发布。
--build-tests 预编译测试目标，检查测试清单，不运行测试。
默认隐藏构建输出。--show-log 仅供本人在私有终端排错。";
const TIMEOUT: Duration = Duration::from_secs(1800);

struct Plan<'a> {
    project: PathBuf,
    kind: &'static str,
    destination: &'static str,
    scheme: &'a str,
    build_tests: bool,
    logs: bool,
}

impl<'a> Plan<'a> {
    fn parse(args: &'a [String]) -> Result<Self> {
        let [target, path, scheme, rest @ ..] = args else {
            bail!(USAGE)
        };
        let (build_tests, rest) = match rest {
            [flag, other @ ..] if flag == "--build-tests" => (true, other),
            _ => (false, rest),
        };
        let logs = match rest {
            [] => false,
            [flag] if flag == "--show-log" => true,
            _ => bail!(USAGE),
        };
        let destination = match target.as_str() {
            "mac" => "generic/platform=macOS",
            "iphone" => "generic/platform=iOS",
            _ => bail!(USAGE),
        };
        ensure!(
            !scheme.is_empty()
                && scheme.trim() == scheme
                && !scheme.starts_with('-')
                && !scheme.contains(['=', '/', '\\'])
                && !scheme.chars().any(char::is_control),
            "Invalid scheme."
        );
        let project = Path::new(path).canonicalize()?;
        let (kind, marker) = match project.extension().and_then(|s| s.to_str()) {
            Some("xcodeproj") => ("-project", "project.pbxproj"),
            Some("xcworkspace") => ("-workspace", "contents.xcworkspacedata"),
            _ => bail!(USAGE),
        };
        ensure!(
            project.is_dir() && fs::symlink_metadata(project.join(marker))?.is_file(),
            "Invalid project or workspace."
        );
        Ok(Self {
            project,
            kind,
            destination,
            scheme,
            build_tests,
            logs,
        })
    }

    fn command(&self, dir: &Path) -> Command {
        let mut cmd = Command::new("/usr/bin/xcodebuild");
        cmd.current_dir(self.project.parent().expect("canonical bundle path"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        // Do not propagate XCODE_XCCONFIG_FILE, DEVKEY_* or caller tokens.
        for key in ["HOME", "USER", "LOGNAME", "TMPDIR"] {
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        if !self.logs {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
        cmd.arg(self.kind)
            .arg(&self.project)
            .args([
                "-scheme",
                self.scheme,
                "-configuration",
                "Debug",
                "-destination",
                self.destination,
                "-derivedDataPath",
            ])
            .arg(dir.join("DerivedData"))
            .args([
                "-disableAutomaticPackageResolution",
                "-skipPackageUpdates",
                "ARCHS=arm64",
                "ONLY_ACTIVE_ARCH=NO",
                "CODE_SIGNING_ALLOWED=NO",
            ])
            .arg(if self.build_tests {
                "build-for-testing"
            } else {
                "build"
            });
        cmd
    }

    fn build(&self, dir: &Path) -> Result<Outcome> {
        let result = execute(self.command(dir), TIMEOUT)?;
        if self.build_tests && result == Outcome::Passed && !test_manifest::confirmed(dir) {
            return Ok(Outcome::MissingTests);
        }
        Ok(result)
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Passed,
    Failed,
    TimedOut,
    MissingTests,
}

fn execute(mut cmd: Command, timeout: Duration) -> Result<Outcome> {
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(if status.success() {
                Outcome::Passed
            } else {
                Outcome::Failed
            });
        }
        if start.elapsed() >= timeout {
            child.kill()?;
            child.wait()?;
            return Ok(Outcome::TimedOut);
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn main() -> ExitCode {
    let Some(args) = env::args_os()
        .skip(1)
        .map(|s| s.into_string().ok())
        .collect::<Option<Vec<_>>>()
    else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    if args == ["--help"] {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        eprintln!("Requires Apple Silicon macOS with Xcode.");
        return ExitCode::FAILURE;
    }
    // SAFETY: these process identity calls have no arguments or side effects.
    if unsafe { libc::geteuid() == 0 || libc::geteuid() != libc::getuid() } {
        eprintln!("Run as the ordinary build user.");
        return ExitCode::FAILURE;
    }
    let Ok(plan) = Plan::parse(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    match staging::temporary(|dir| plan.build(dir)) {
        Ok(Outcome::Passed) if plan.build_tests => {
            println!(
                "{} Debug build-for-testing passed (CODE_SIGNING_ALLOWED=NO). Test target listed. Tests not run. Signing and UI untested.",
                args[0]
            );
            ExitCode::SUCCESS
        }
        Ok(Outcome::MissingTests) => {
            eprintln!(
                "Could not confirm a test target in the generated .xctestrun. Check the scheme, test plan and build locations."
            );
            ExitCode::from(5)
        }
        Ok(Outcome::Passed) => {
            println!(
                "{} Debug build passed (CODE_SIGNING_ALLOWED=NO). Signing and UI untested.",
                args[0]
            );
            ExitCode::SUCCESS
        }
        Ok(Outcome::Failed) => {
            eprintln!(
                "Xcode build failed. Inspect the project in Xcode or use --show-log in a private terminal."
            );
            ExitCode::from(2)
        }
        Ok(Outcome::TimedOut) => {
            eprintln!(
                "Timed out after 30 minutes. Check for remaining build tasks before retrying."
            );
            ExitCode::from(3)
        }
        Err(_) => {
            eprintln!(
                "Could not run Xcode or manage temporary files. Check the toolchain and temporary directory."
            );
            ExitCode::from(4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_and_workspace_use_fixed_unsigned_build_arguments() -> Result<()> {
        staging::temporary(|dir| {
            for (bundle, marker, option, platform, destination) in [
                (
                    "Demo App.xcodeproj",
                    "project.pbxproj",
                    "-project",
                    "mac",
                    "generic/platform=macOS",
                ),
                (
                    "示例.xcworkspace",
                    "contents.xcworkspacedata",
                    "-workspace",
                    "iphone",
                    "generic/platform=iOS",
                ),
            ] {
                let path = dir.join(bundle);
                fs::create_dir(&path)?;
                let args = [
                    platform.to_owned(),
                    path.to_str().unwrap().to_owned(),
                    "My App".into(),
                ];
                assert!(Plan::parse(&args).is_err());
                fs::write(path.join(marker), "")?;
                let plan = Plan::parse(&args)?;
                assert!(!plan.logs);
                let cmd = plan.command(dir);
                assert_eq!(cmd.get_program(), "/usr/bin/xcodebuild");
                assert_eq!(cmd.get_current_dir(), Some(dir));
                let derived = dir.join("DerivedData");
                assert_eq!(
                    cmd.get_args().collect::<Vec<_>>(),
                    [
                        option,
                        path.to_str().unwrap(),
                        "-scheme",
                        "My App",
                        "-configuration",
                        "Debug",
                        "-destination",
                        destination,
                        "-derivedDataPath",
                        derived.to_str().unwrap(),
                        "-disableAutomaticPackageResolution",
                        "-skipPackageUpdates",
                        "ARCHS=arm64",
                        "ONLY_ACTIVE_ARCH=NO",
                        "CODE_SIGNING_ALLOWED=NO",
                        "build"
                    ]
                );
                assert!(cmd.get_envs().all(|(k, _)| matches!(
                    k.to_str().unwrap(),
                    "HOME" | "USER" | "LOGNAME" | "TMPDIR" | "PATH" | "GIT_TERMINAL_PROMPT"
                )));
            }
            Ok(())
        })
    }

    #[test]
    fn build_tests_only_changes_the_requested_action_and_never_runs_tests() -> Result<()> {
        staging::temporary(|dir| {
            for (platform, bundle, marker) in [
                ("mac", "Example.xcodeproj", "project.pbxproj"),
                ("iphone", "Example.xcworkspace", "contents.xcworkspacedata"),
            ] {
                let path = dir.join(bundle);
                fs::create_dir(&path)?;
                fs::write(path.join(marker), "")?;
                let mut args = vec![
                    platform.to_owned(),
                    path.to_str().unwrap().to_owned(),
                    "Example".into(),
                ];
                let ordinary = Plan::parse(&args)?.command(dir);
                let mut expected = ordinary.get_args().collect::<Vec<_>>();
                assert_eq!(expected.pop().unwrap(), "build");
                expected.push(std::ffi::OsStr::new("build-for-testing"));
                args.push("--build-tests".into());
                for extra in [
                    "test",
                    "test-without-building",
                    "build-for-testing",
                    "--build-tests",
                    "-only-testing:App",
                    "-resultBundlePath",
                    "CODE_SIGNING_ALLOWED=YES",
                ] {
                    args.push(extra.into());
                    assert!(Plan::parse(&args).is_err());
                    args.pop();
                }
                for logs in [false, true] {
                    if logs {
                        args.push("--show-log".into());
                    }
                    let plan = Plan::parse(&args)?;
                    assert!(plan.build_tests);
                    assert_eq!(plan.logs, logs);
                    let cmd = plan.command(dir);
                    assert_eq!(cmd.get_program(), ordinary.get_program());
                    assert!(cmd.get_envs().eq(ordinary.get_envs()));
                    assert_eq!(cmd.get_args().collect::<Vec<_>>(), expected);
                }
            }
            Ok(())
        })
    }

    #[test]
    fn rejects_overrides_actions_and_indirect_project_files() -> Result<()> {
        staging::temporary(|dir| {
            let path = dir.join("App.xcodeproj");
            fs::create_dir(&path)?;
            let marker = path.join("project.pbxproj");
            let mut args = vec![
                "mac".into(),
                path.to_str().unwrap().to_owned(),
                "App".into(),
            ];
            fs::write(dir.join("other"), "")?;
            std::os::unix::fs::symlink(dir.join("other"), &marker)?;
            assert!(Plan::parse(&args).is_err());
            fs::remove_file(marker.clone())?;
            fs::write(marker, "")?;
            for scheme in [
                "",
                " ",
                "-allowProvisioningUpdates",
                " CODE_SIGNING_ALLOWED=YES",
                "CODE_SIGNING_ALLOWED=YES",
                "-xcconfig",
                "App\narchive",
                "App/Build",
            ] {
                args[2] = scheme.into();
                assert!(Plan::parse(&args).is_err());
            }
            args[2] = "App".into();
            for extra in [
                "archive",
                "install",
                "-allowProvisioningUpdates",
                "OTHER_CODE_SIGN_FLAGS=--foo",
            ] {
                args.push(extra.into());
                assert!(Plan::parse(&args).is_err());
                args.pop();
            }
            args.push("--show-log".into());
            assert!(Plan::parse(&args)?.logs);
            args[0] = "release".into();
            assert!(Plan::parse(&args).is_err());
            Ok(())
        })
    }

    #[test]
    fn timeout_and_command_failure_cannot_report_a_pass() -> Result<()> {
        let mut slow = Command::new("/bin/sleep");
        slow.arg("10");
        assert_eq!(execute(slow, Duration::ZERO)?, Outcome::TimedOut);
        assert_eq!(
            execute(Command::new("/usr/bin/false"), TIMEOUT)?,
            Outcome::Failed
        );
        assert!(execute(Command::new("/no-such-program/devkey"), TIMEOUT).is_err());
        Ok(())
    }
}
