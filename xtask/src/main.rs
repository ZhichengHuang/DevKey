//! Apple builds. Only mac-notarize submits to Apple. No installer, key export or root operations.
mod distribution;
use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

const TARGET: &str = "aarch64-apple-darwin";

fn run(cmd: &mut Command) -> Result<()> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd.status().with_context(|| format!("start {program}"))?;
    ensure!(status.success(), "{program} failed ({status})");
    Ok(())
}
const PREVIEW: &[(&str, &[u8])] = &[
    (
        "LaunchAgents/dev.devkey.preview.plist",
        include_bytes!("../../devkey/macos/dev.devkey.preview.plist"),
    ),
    (
        "LaunchAgents/dev.devkey.preview-bridge.plist",
        include_bytes!("../../devkey/macos/dev.devkey.preview-bridge.plist"),
    ),
];
const SYSTEM: &[(&str, &[u8])] = &[
    (
        "LaunchDaemons/dev.devkey.authority.plist",
        include_bytes!("../../devkey/macos/dev.devkey.authority.plist"),
    ),
    (
        "LaunchAgents/dev.devkey.bridge.plist",
        include_bytes!("../../devkey/macos/dev.devkey.bridge.plist"),
    ),
];
fn services(release: bool) -> impl Iterator<Item = &'static (&'static str, &'static [u8])> {
    PREVIEW.iter().chain(SYSTEM.iter().filter(move |_| release))
}
fn stage(bins: &Path, dir: &Path, release: bool) -> Result<PathBuf> {
    let app = dir.join("DevKey.app");
    fs::create_dir(&app)?;
    let contents = app.join("Contents");
    for name in ["Helpers", "MacOS", "Resources"] {
        fs::create_dir_all(contents.join(name))?;
    }
    for (name, bytes) in services(release) {
        let path = contents.join("Library").join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, bytes)?;
    }
    fs::write(contents.join("Info.plist"), include_bytes!("../Info.plist"))?;
    fs::write(
        contents.join("Resources/LICENSE"),
        include_bytes!("../../LICENSE"),
    )?;
    fs::copy(bins.join("devkey"), contents.join("Helpers/devkey"))?;
    fs::copy(bins.join("devkey-desktop"), contents.join("MacOS/DevKey"))?;
    Ok(app)
}
fn mac(root: &Path, dir: &Path, release: bool) -> Result<()> {
    let team = release.then(distribution::expected_team).transpose()?;
    let identity = match team.as_deref() {
        Some(team) => distribution::identity(team)?,
        None => "-".to_owned(),
    };
    let target = root.join("target/apple");
    for manifest in ["devkey/Cargo.toml", "devkey/desktop/Cargo.toml"] {
        let mut cmd = Command::new("cargo");
        cmd.current_dir(root)
            .env("MACOSX_DEPLOYMENT_TARGET", "14.0")
            .args([
                "build",
                "--locked",
                "--manifest-path",
                manifest,
                "--target",
                TARGET,
                "--target-dir",
            ])
            .arg(&target);
        if release {
            cmd.arg("--release");
        }
        run(&mut cmd)?;
    }
    let bins = target
        .join(TARGET)
        .join(if release { "release" } else { "debug" });
    let app = stage(&bins, dir, release)?;
    let contents = app.join("Contents");
    run(Command::new("/usr/bin/plutil")
        .arg("-lint")
        .arg(contents.join("Info.plist")))?;
    for (name, _) in services(release) {
        run(Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(contents.join("Library").join(name)))?;
    }
    for file in ["Helpers/devkey", "MacOS/DevKey"] {
        run(Command::new("/usr/bin/lipo")
            .arg(contents.join(file))
            .args(["-verify_arch", "arm64"]))?;
    }
    for file in [contents.join("Helpers/devkey"), app.clone()] {
        let mut sign = Command::new("/usr/bin/codesign");
        sign.args(["--force", "--sign", &identity]);
        if file != app {
            sign.args(["--identifier", distribution::HELPER_ID]);
        }
        if release {
            sign.args(["--options", "runtime", "--timestamp"]);
        } else {
            sign.arg("--timestamp=none");
        }
        run(sign.arg(&file))?;
    }
    distribution::check(&app, team.as_deref(), false)?;
    distribution::archive(
        &app,
        &dir.join(if release {
            "DevKey-candidate.zip"
        } else {
            "DevKey.zip"
        }),
    )?;
    println!("{} (not notarized)", app.display());
    Ok(())
}
fn ios(root: &Path, dir: &Path, device: bool) -> Result<()> {
    let mut cmd = Command::new("nsh");
    cmd.current_dir(root.join("phone"))
        .args([
            "package",
            "--target",
            if device { "ios" } else { "ios-simulator" },
            "--out",
        ])
        .arg(dir);
    if device {
        let profile =
            PathBuf::from(env::var_os("DEVKEY_IOS_PROFILE").context("set DEVKEY_IOS_PROFILE")?)
                .canonicalize()?;
        ensure!(
            profile.is_file() && !profile.starts_with(root),
            "store the profile outside the repo"
        );
        let id = env::var("DEVKEY_IOS_ID").context("set DEVKEY_IOS_ID")?;
        let identity = env::var("DEVKEY_IOS_IDENTITY").context("set DEVKEY_IOS_IDENTITY")?;
        ensure!(
            identity.starts_with("Apple Development: ")
                || identity.starts_with("Apple Distribution: "),
            "expected an Apple signing identity"
        );
        ensure!(
            id.contains('.')
                && id
                    .split('.')
                    .all(|v| !v.is_empty()
                        && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
            "invalid bundle id"
        );
        cmd.args(["--id", &id, "--sign", &identity, "--profile"])
            .arg(profile);
    }
    run(&mut cmd)?;
    let output = dir.join(if device { "DevKey.ipa" } else { "DevKey.app" });
    ensure!(output.exists(), "package missing");
    if device {
        run(Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(&output)
            .arg(dir.join("verify")))?;
        let app = dir.join("verify/Payload/DevKey.app");
        run(Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&app))?;
        run(Command::new("/usr/bin/plutil")
            .args(["-extract", "NSFaceIDUsageDescription", "raw"])
            .arg(app.join("Info.plist")))?;
    }
    println!("{}", output.display());
    Ok(())
}
fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().unwrap_or_default();
    let mode = mode.to_str().context("invalid mode")?;
    let input = match mode {
        "mac" | "mac-release" | "ios" | "ios-simulator" => None,
        "mac-preview-check"
        | "mac-candidate-check"
        | "mac-verify"
        | "mac-notarize"
        | "mac-finalize" => Some(PathBuf::from(
            args.next().context("provide the path to DevKey.app")?,
        )),
        _ => bail!(
            "expected mac, mac-release, ios, ios-simulator or mac-preview-check|mac-candidate-check|mac-verify|mac-notarize|mac-finalize APP"
        ),
    };
    ensure!(args.next().is_none(), "unexpected arguments");
    ensure!(
        cfg!(target_os = "macos"),
        "Apple builds require a Mac with Xcode"
    );
    if let Some(app) = input.as_deref() {
        match mode {
            "mac-preview-check" | "mac-candidate-check" | "mac-verify" => {
                let team = (mode != "mac-preview-check")
                    .then(distribution::expected_team)
                    .transpose()?;
                distribution::check(app, team.as_deref(), mode == "mac-verify")?;
                println!("{mode} passed for {}", app.display());
                return Ok(());
            }
            "mac-notarize" | "mac-finalize" => (),
            _ => unreachable!(),
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .canonicalize()?;
    let dist = root.join("dist");
    fs::create_dir_all(&dist)?;
    let dir = dist.join(format!(
        "{}-{}",
        mode,
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
    ));
    fs::create_dir(&dir)?;
    match mode {
        "mac" | "mac-release" => mac(&root, &dir, mode == "mac-release"),
        "mac-notarize" | "mac-finalize" => {
            distribution::finalize(input.as_deref().unwrap(), &dir, mode == "mac-notarize")
        }
        _ => ios(&root, &dir, mode == "ios"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundle_layout_is_complete_and_never_overwritten() -> Result<()> {
        let test = env::temp_dir().join(format!(
            "dk-stage-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        fs::create_dir(&test)?;
        fs::write(test.join("devkey"), b"authority")?;
        fs::write(test.join("devkey-desktop"), b"desktop")?;
        let app = stage(&test, &test, false)?;
        assert_eq!(fs::read(app.join("Contents/Helpers/devkey"))?, b"authority");
        assert_eq!(fs::read(app.join("Contents/MacOS/DevKey"))?, b"desktop");
        assert!(app.join("Contents/Info.plist").is_file());
        assert!(app.join("Contents/Resources/LICENSE").is_file());
        assert!(stage(&test, &test, false).is_err());
        assert!(!app.join("Contents/Library/LaunchDaemons").exists());
        for (name, _) in PREVIEW {
            assert!(app.join("Contents/Library").join(name).is_file());
        }
        let release = test.join("release");
        fs::create_dir(&release)?;
        let full = stage(&test, &release, true)?;
        for (name, _) in services(true) {
            let xml = fs::read_to_string(full.join("Contents/Library").join(name))?;
            assert!(
                xml.contains("<key>BundleProgram</key><string>Contents/Helpers/devkey</string>")
            );
            assert_eq!(
                xml.contains("<string>--system</string>") && xml.contains("<string>serve</string>"),
                name.starts_with("LaunchDaemons/")
            );
        }
        fs::remove_dir_all(test)?;
        Ok(())
    }
}
