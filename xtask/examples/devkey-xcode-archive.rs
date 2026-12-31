//! Local foreground action only. Xcode and reviewed build phases run as the caller.
//! Does not install, export, unlock, publish, modify signing settings or expose MCP.
#[path = "support/archive.rs"]
mod archive;
#[path = "../../devkey/src/clock.rs"]
mod clock;
#[path = "../../devkey/console.rs"]
mod console;
#[path = "../src/signing/package.rs"]
mod package;
#[allow(dead_code)]
#[path = "../src/signing.rs"]
mod signing;
#[allow(dead_code)]
#[path = "../src/prebuild/staging.rs"]
mod staging;
#[path = "support/xcode.rs"]
mod xcode;

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use signing::{Keychain, State};
use std::{
    env, fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    time::Duration,
};

const HELP: &str = "devkey-xcode-archive mac|iphone PROJECT.xcodeproj|WORKSPACE.xcworkspace SCHEME BUNDLE_ID /absolute/NEW.xcarchive --wait-desktop|--wait-default-desktop
在 Apple Silicon Mac 上运行。启动即同意按已审查工程的 Release 配置构建和签名一次。
先设 DEVKEY_MAC_IDENTITY 或 DEVKEY_IOS_IDENTITY。
--wait-desktop 需设置 DEVKEY_SIGNING_KEYCHAIN。
--wait-default-desktop 只使用当前默认文件做身份检查，需取消设置 DEVKEY_SIGNING_KEYCHAIN。
等待原桌面和指定文件最多 120 秒。请在原会话完成认证并保持连接。
会执行工程脚本。请独占源码与输出目录。不会导出、安装或上传。";

#[derive(PartialEq)]
struct Pin(u64, u64);
fn directory(path: &Path) -> Result<Pin> {
    let m = path.symlink_metadata()?;
    ensure!(m.is_dir() && path.canonicalize()? == path, "目录已改变。");
    Ok(Pin(m.dev(), m.ino()))
}

struct Plan<'a> {
    project: xcode::Project,
    scheme: &'a str,
    mac: bool,
    default_desktop: bool,
    bundle: &'a str,
    output: PathBuf,
    parent: Pin,
    source: (Pin, Pin, [u8; 32]),
}
fn snapshot(project: &xcode::Project) -> Result<(Pin, Pin, [u8; 32])> {
    let dir = directory(&project.path)?;
    let path = project.path.join(project.marker);
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 32 * 1024 * 1024,
        "工程文件无效。"
    );
    Ok((
        dir,
        Pin(meta.dev(), meta.ino()),
        Sha256::digest(fs::read(path)?).into(),
    ))
}

impl<'a> Plan<'a> {
    fn parse(args: &'a [String]) -> Result<Self> {
        let [target, path, scheme, bundle, out, flag] = args else {
            bail!(HELP)
        };
        ensure!(
            matches!(flag.as_str(), "--wait-desktop" | "--wait-default-desktop")
                && bundle.len() <= 255
                && bundle.contains('.')
                && bundle
                    .split('.')
                    .all(|s| !s.is_empty()
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
            HELP
        );
        let project = xcode::Project::parse(target, path, scheme)?;
        let source = snapshot(&project)?;
        let output = Path::new(out);
        ensure!(
            output.is_absolute()
                && !out.chars().any(char::is_control)
                && out.ends_with(".xcarchive")
                && output.extension().is_some_and(|s| s == "xcarchive"),
            HELP
        );
        let parent = output.parent().context(HELP)?.canonicalize()?;
        let meta = parent.symlink_metadata()?;
        // SAFETY: geteuid has no preconditions.
        ensure!(
            meta.uid() == unsafe { libc::geteuid() }
                && meta.mode() & 0o022 == 0
                && !parent.starts_with(&project.path),
            "请选择本人拥有、其他用户不可写的独立输出目录。"
        );
        let plan = Self {
            project,
            scheme,
            mac: target == "mac",
            default_desktop: flag == "--wait-default-desktop",
            bundle,
            output: parent.join(output.file_name().context(HELP)?),
            parent: directory(&parent)?,
            source,
        };
        plan.recheck()?;
        Ok(plan)
    }
    fn recheck(&self) -> Result<()> {
        let parent = self.output.parent().unwrap();
        ensure!(
            directory(parent)? == self.parent
                && parent.symlink_metadata()?.mode() & 0o022 == 0
                && snapshot(&self.project)? == self.source,
            "工程入口或输出目录已变化。"
        );
        ensure!(
            matches!(self.output.symlink_metadata(),Err(e) if e.kind()==io::ErrorKind::NotFound),
            "输出路径已存在或无法核对。"
        );
        Ok(())
    }
    fn command(&self, dir: &Path, candidate: &Path) -> Command {
        let mut cmd = self.project.command(self.scheme, "Release", dir);
        cmd.arg("-archivePath").arg(candidate).arg("archive");
        cmd
    }
    fn run(&self) -> Result<()> {
        let (key, target) = if self.mac {
            ("DEVKEY_MAC_IDENTITY", "mac")
        } else {
            ("DEVKEY_IOS_IDENTITY", "ios")
        };
        let label = env::var(key).context("请配置完整的预期签名身份。")?;
        ensure!(signing::valid_label(target, &label), "签名身份名称无效。");
        let root = self.project.path.parent().context(HELP)?;
        let chain = if self.default_desktop {
            Keychain::default_desktop(root)?
        } else {
            let mut selected = Keychain::configured(root)?;
            selected.pin_desktop()?;
            selected
        };
        package::wait_for_package(&chain, true)?;
        self.recheck()?;
        let identity = chain
            .identity(&label)
            .context("无法确认指定文件中的唯一签名身份。")?;
        staging::temporary_in(self.output.parent().unwrap(), |dir| {
            let candidate = dir.join("Build.xcarchive");
            self.recheck()?;
            eprintln!("将按工程配置执行一次 Release 归档，请保持原会话并核对系统签名提示。");
            let mut guard = Monitor::new(&chain)?;
            guard.execute(self.command(dir, &candidate), Duration::from_secs(1800))?;
            self.recheck()?;
            archive::verify(&candidate, self.mac, self.bundle, &identity, |cmd| {
                guard.execute(cmd, Duration::from_secs(60))
            })?;
            self.recheck()?;
            fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700))?;
            guard.sample()?;
            archive::publish(&candidate, &self.output)
        })
    }
}

// A relock invalidates the whole attempt. Do not reenter the wait or launch
// another phase. An already-running Xcode command might already have signed.
struct Monitor<'a> {
    chain: &'a Keychain,
    last: Duration,
}
impl<'a> Monitor<'a> {
    fn new(chain: &'a Keychain) -> Result<Self> {
        Ok(Self {
            chain,
            last: clock::continuous_time()?,
        })
    }
    fn sample(&mut self) -> Result<()> {
        let begin = clock::continuous_time()?;
        let (state, locked) = self.chain.package_sample()?;
        let now = clock::continuous_time()?;
        ensure!(
            state == State::Unlocked
                && !locked
                && begin >= self.last
                && now >= begin
                && now - self.last <= Duration::from_secs(2),
            "原桌面或签名钥匙串重锁，或连续检查已中断。"
        );
        self.last = begin;
        Ok(())
    }
    fn execute(&mut self, mut cmd: Command, limit: Duration) -> Result<()> {
        self.sample()?;
        let start = std::time::Instant::now();
        let mut child = cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        let result = (|| {
            loop {
                self.sample()?;
                ensure!(start.elapsed() < limit, "归档或验签工具超时。");
                if let Some(status) = child.try_wait()? {
                    ensure!(
                        status.success(),
                        "Xcode 归档或签名验证失败。请在原会话检查工程配置。"
                    );
                    return self.sample();
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        })();
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}
fn main() -> ExitCode {
    let Ok(args) = env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        return ExitCode::FAILURE;
    };
    if args == ["--help"] {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    // SAFETY: the UID getters take no pointers.
    if !cfg!(all(target_os = "macos", target_arch = "aarch64"))
        || unsafe { libc::geteuid() == 0 || libc::geteuid() != libc::getuid() }
    {
        eprintln!("请用 Apple Silicon Mac 的普通构建用户运行。");
        return ExitCode::FAILURE;
    }
    let Ok(plan) = Plan::parse(&args) else {
        eprintln!("请核对参数、工程和未占用的输出路径。\n{HELP}");
        return ExitCode::FAILURE;
    };
    match plan.run() {
        Ok(()) => {
            println!("已保存归档。主应用标识、签名和预期证书匹配。未导出或安装。");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}\n操作未确认成功。请核对残留构建进程与文件，勿自动重试。");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_request_is_explicit_and_does_not_accept_xcode_options() -> Result<()> {
        staging::temporary(|dir| {
            let path = dir.join("测试.xcworkspace");
            fs::create_dir(&path)?;
            let marker = path.join("contents.xcworkspacedata");
            fs::write(&marker, b"workspace")?;
            let out = dir.join("New.xcarchive");
            let args = vec![
                "iphone".into(),
                path.to_str().unwrap().into(),
                "Sample App".into(),
                "dev.example.test".into(),
                out.to_str().unwrap().into(),
                "--wait-desktop".into(),
            ];
            let plan = Plan::parse(&args)?;
            assert!(!plan.default_desktop);
            let mut default = args.clone();
            default[5] = "--wait-default-desktop".into();
            assert!(Plan::parse(&default)?.default_desktop);
            default.push("--wait-desktop".into());
            assert!(Plan::parse(&default).is_err());
            let candidate = dir.join("Build.xcarchive");
            let derived = dir.join("DerivedData");
            let cmd = plan.command(dir, &candidate);
            assert_eq!(cmd.get_program(), "/usr/bin/xcodebuild");
            assert_eq!(
                cmd.get_args().collect::<Vec<_>>(),
                [
                    "-workspace",
                    args[1].as_str(),
                    "-scheme",
                    "Sample App",
                    "-configuration",
                    "Release",
                    "-destination",
                    "generic/platform=iOS",
                    "-derivedDataPath",
                    derived.to_str().unwrap(),
                    "-disableAutomaticPackageResolution",
                    "-skipPackageUpdates",
                    "-archivePath",
                    candidate.to_str().unwrap(),
                    "archive"
                ]
            );
            assert!(Plan::parse(&args[..5]).is_err());
            for (pos, value) in [
                (0, "ios"),
                (2, "-allowProvisioningUpdates"),
                (2, "CODE_SIGN_IDENTITY=-"),
                (3, "dev..test"),
                (4, "relative.xcarchive"),
                (5, "--wait-keychain"),
            ] {
                let mut bad = args.clone();
                bad[pos] = value.into();
                assert!(Plan::parse(&bad).is_err());
            }
            fs::write(marker, b"changed")?;
            assert!(plan.recheck().is_err());
            let mut extra = args;
            extra.push("install".into());
            assert!(Plan::parse(&extra).is_err());
            Ok(())
        })
    }
    #[test]
    fn never_replace_an_existing_archive_or_a_dangling_link() -> Result<()> {
        staging::temporary(|dir| {
            let from = dir.join("new");
            let dest = dir.join("existing");
            fs::create_dir(&from)?;
            fs::create_dir(&dest)?;
            assert!(archive::publish(&from, &dest).is_err());
            assert!(dest.is_dir() && from.is_dir());
            let link = dir.join("link");
            std::os::unix::fs::symlink(dir.join("missing"), &link)?;
            assert!(archive::publish(&from, &link).is_err());
            assert!(link.is_symlink());
            let out = dir.join("accepted");
            archive::publish(&from, &out)?;
            assert!(out.is_dir() && !from.exists());
            Ok(())
        })
    }
}
