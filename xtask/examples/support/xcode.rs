//! Shared validation and isolated environment for both foreground Xcode tools.
use anyhow::{Result, bail, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub(super) struct Project {
    pub(super) path: PathBuf,
    kind: &'static str,
    destination: &'static str,
    #[allow(dead_code)] // Only the archive tool pins the file across a wait.
    pub(super) marker: &'static str,
}
impl Project {
    pub(super) fn parse(target: &str, path: &str, scheme: &str) -> Result<Self> {
        let destination = match target {
            "mac" => "generic/platform=macOS",
            "iphone" => "generic/platform=iOS",
            _ => bail!("Invalid target or project."),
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
            _ => bail!("Invalid target or project."),
        };
        ensure!(
            project.is_dir() && fs::symlink_metadata(project.join(marker))?.is_file(),
            "Invalid project or workspace."
        );

        Ok(Self {
            path: project,
            kind,
            destination,
            marker,
        })
    }
    pub(super) fn command(&self, scheme: &str, configuration: &str, dir: &Path) -> Command {
        let mut cmd = clean("/usr/bin/xcodebuild");
        cmd.current_dir(self.path.parent().expect("canonical bundle path"));
        cmd.arg(self.kind)
            .arg(&self.path)
            .args([
                "-scheme",
                scheme,
                "-configuration",
                configuration,
                "-destination",
                self.destination,
                "-derivedDataPath",
            ])
            .arg(dir.join("DerivedData"))
            .args(["-disableAutomaticPackageResolution", "-skipPackageUpdates"]);
        cmd
    }
}
pub(super) fn clean(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    // Do not propagate XCODE_XCCONFIG_FILE, DEVKEY_* or caller tokens.
    for key in ["HOME", "USER", "LOGNAME", "TMPDIR"] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    cmd
}
