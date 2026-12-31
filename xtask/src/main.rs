//! Apple builds. Only mac-notarize submits to Apple. Only ios-install and ios-upgrade write to a phone. No key export or root operations.
#[allow(dead_code)]
#[path = "../../devkey/src/clock.rs"]
mod clock;
#[path = "../../devkey/console.rs"]
mod console;
mod distribution;
mod ios;
mod prebuild;
mod preflight;
mod signing;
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
// Shared by prebuild and the normal build. No identity, signing or archive
// operation is reachable from this stage.
fn build_mac(root: &Path, dir: &Path, release: bool) -> Result<PathBuf> {
    let target = root.join("target/apple");
    for manifest in ["devkey/Cargo.toml", "devkey/desktop/Cargo.toml"] {
        let mut cmd = preflight::tool("cargo");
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
    run(preflight::tool("/usr/bin/plutil")
        .arg("-lint")
        .arg(contents.join("Info.plist")))?;
    for (name, _) in services(release) {
        run(preflight::tool("/usr/bin/plutil")
            .arg("-lint")
            .arg(contents.join("Library").join(name)))?;
    }
    for file in ["Helpers/devkey", "MacOS/DevKey"] {
        run(preflight::tool("/usr/bin/lipo")
            .arg(contents.join(file))
            .args(["-verify_arch", "arm64"]))?;
    }
    Ok(app)
}

fn signed_mac(root: &Path, dir: &Path, selected: Option<signing::Keychain>) -> Result<PathBuf> {
    let release = selected.is_some();
    let team = release.then(distribution::expected_team).transpose()?;
    let keychain = selected.unwrap_or_default();
    let identity = match team.as_deref() {
        Some(team) => keychain.identity(&distribution::identity(team)?)?,
        None => "-".to_owned(),
    };
    let app = build_mac(root, dir, release)?;
    distribution::sign_bundle(&app, &keychain, &identity, release)?;
    distribution::check(&app, team.as_deref(), false)?;
    Ok(app)
}

fn mac(root: &Path, dir: &Path, selected: Option<signing::Keychain>) -> Result<()> {
    let release = selected.is_some();
    let app = signed_mac(root, dir, selected)?;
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
fn package_wait(
    mode: &str,
    input: Option<&Path>,
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> Result<prebuild::Wait> {
    let wait = match (mode, args.next()) {
        (_, None) => prebuild::Wait::Off,
        ("mac-release" | "ios", Some(flag)) if flag == "--wait-keychain" => prebuild::Wait::File,
        ("mac-release" | "ios", Some(flag)) if flag == "--wait-desktop" => prebuild::Wait::Desktop,
        ("mac-release" | "ios", Some(flag)) if flag == "--wait-default-desktop" => {
            prebuild::Wait::DefaultDesktop
        }
        _ => bail!("unexpected arguments"),
    };
    ensure!(
        args.next().is_none()
            && !input.is_some_and(|p| p == Path::new("--wait-keychain")
                || p == Path::new("--wait-desktop")
                || p == Path::new("--wait-default-desktop")),
        "unexpected arguments"
    );
    Ok(wait)
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let mode = args.next().unwrap_or_default();
    let mode = mode.to_str().context("invalid mode")?;
    if mode == "preflight" {
        let target = args
            .next()
            .context("expected preview, simulator, iphone or release")?;
        ensure!(args.next().is_none(), "unexpected arguments");
        let report = preflight::check(target.to_str().context("invalid target")?)?;
        println!("{}", serde_json::to_string_pretty(&report)?);
        if report["passed"] != true {
            std::process::exit(2);
        }
        return Ok(());
    }
    if mode == "prebuild" {
        let target = args.next().context("expected mac or iphone")?;
        ensure!(args.next().is_none(), "unexpected arguments");
        let target = prebuild::Target::parse(target.to_str().context("invalid target")?)?;
        ensure!(
            cfg!(all(target_os = "macos", target_arch = "aarch64")),
            "prebuild requires an Apple Silicon Mac with Xcode"
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .canonicalize()?;
        return prebuild::run(&root, target);
    }
    if matches!(
        mode,
        "mac-preview-install"
            | "mac-preview-installed-check"
            | "mac-preview-retire"
            | "mac-preview-restore"
    ) {
        use distribution::installed::preview::{self, maintenance::Action};
        let pin = if mode != "mac-preview-install" {
            Some(
                args.next()
                    .context("provide the preview SHA-256 from installation")?,
            )
        } else {
            None
        };
        ensure!(args.next().is_none(), "unexpected arguments");
        ensure!(
            cfg!(all(target_os = "macos", target_arch = "aarch64")),
            "requires an Apple Silicon Mac"
        );
        if let Some(pin) = pin {
            let pin = pin.to_str().context("invalid preview SHA-256")?;
            return match mode {
                "mac-preview-retire" => preview::maintenance::run(Action::Retire, pin),
                "mac-preview-restore" => preview::maintenance::run(Action::Restore, pin),
                "mac-preview-installed-check" => preview::check(pin),
                _ => unreachable!(),
            };
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .canonicalize()?;
        return preview::install(&root);
    }
    let input = match mode {
        "mac"
        | "signing-status"
        | "mac-release"
        | "mac-installed-check"
        | "ios"
        | "ios-check"
        | "ios-install"
        | "ios-simulator" => None,
        "ios-upgrade" => Some(PathBuf::from(
            args.next()
                .context("provide the private previous development build directory")?,
        )),
        "mac-preview-check"
        | "mac-candidate-check"
        | "mac-verify"
        | "mac-notarize"
        | "mac-notary-status"
        | "mac-finalize" => Some(PathBuf::from(
            args.next().context("provide the path to DevKey.app")?,
        )),
        _ => bail!(
            "expected prebuild mac|iphone, preflight TARGET, signing-status, mac, mac-preview-install, mac-preview-installed-check|mac-preview-retire|mac-preview-restore SHA256, mac-release [--wait-keychain|--wait-desktop|--wait-default-desktop], mac-installed-check, ios-check, ios [--wait-keychain|--wait-desktop|--wait-default-desktop], ios-install, ios-upgrade PREVIOUS_BUILD_DIR, ios-simulator or mac-preview-check|mac-candidate-check|mac-verify|mac-notarize|mac-notary-status|mac-finalize APP"
        ),
    };
    let wait = package_wait(mode, input.as_deref(), args)?;
    ensure!(
        cfg!(target_os = "macos"),
        "Apple builds require a Mac with Xcode"
    );
    ensure!(
        wait == prebuild::Wait::Off || cfg!(target_arch = "aarch64"),
        "packaging wait requires Apple Silicon"
    );
    if mode == "mac-installed-check" {
        return distribution::installed::check(&distribution::expected_team()?);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .canonicalize()?;
    if mode == "signing-status" {
        let state = signing::selected(&root);
        println!("{}", state.report());
        if state != signing::State::Unlocked {
            std::process::exit(2);
        }
        return Ok(());
    }
    if let Some(app) = input.as_deref() {
        match mode {
            "mac-verify" => {
                let digest =
                    distribution::installed::downloaded(app, &distribution::expected_team()?)?;
                println!(
                    "{mode} passed for {}\nbundle-sha256 {digest}",
                    app.display()
                );
                return Ok(());
            }
            "mac-notary-status" => {
                return distribution::notary::status(
                    app,
                    &root.join("dist"),
                    &distribution::expected_team()?,
                );
            }
            "mac-candidate-check" => {
                let digest =
                    distribution::installed::candidate(app, &distribution::expected_team()?)?;
                println!(
                    "{mode} passed for {}\ncandidate-sha256 {digest}",
                    app.display()
                );
                return Ok(());
            }
            "mac-preview-check" => {
                distribution::check(app, None, false)?;
                println!("{mode} passed for {}", app.display());
                return Ok(());
            }
            "mac-notarize" | "mac-finalize" | "ios-upgrade" => (),
            _ => unreachable!(),
        }
    }
    if matches!(mode, "ios-install" | "ios-upgrade") {
        ios::install::ready()?;
    }
    let device = matches!(mode, "ios" | "ios-check" | "ios-install" | "ios-upgrade")
        .then(|| {
            ios::Device::check(
                &root,
                prebuild::package_keychain(&root, prebuild::Target::Iphone, wait)?,
            )
        })
        .transpose()?;
    if mode == "ios-check" {
        return Ok(());
    }
    let mac_keychain = (mode == "mac-release")
        .then(|| prebuild::package_keychain(&root, prebuild::Target::Mac, wait))
        .transpose()?;
    let dist = root.join("dist");
    fs::create_dir_all(&dist)?;
    let dir = dist.join(format!(
        "{}-{}",
        mode,
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis()
    ));
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    match mode {
        "mac" | "mac-release" => mac(&root, &dir, mac_keychain),
        "mac-notarize" | "mac-finalize" => {
            distribution::finalize(input.as_deref().unwrap(), &dir, mode == "mac-notarize")
        }
        "ios-install" | "ios-upgrade" => ios::install::build_and_install(
            &root,
            &dir,
            device.context("missing development signing")?,
            input.as_deref(),
        ),
        _ => ios::package(&root, &dir, device.as_ref()).map(|_| ()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_desktop_requires_an_explicit_packaging_mode_and_single_flag() -> Result<()> {
        use prebuild::Wait;
        const FLAG: &str = "--wait-default-desktop";
        let flags = || [FLAG.into()].into_iter();
        for mode in ["ios", "mac-release"] {
            assert!(package_wait(mode, None, flags())? == Wait::DefaultDesktop);
            assert!(package_wait(mode, None, std::iter::empty())? == Wait::Off);
            for extra in [FLAG, "--wait-keychain", "--wait-desktop", "install"] {
                assert!(package_wait(mode, None, [FLAG.into(), extra.into()].into_iter()).is_err());
                assert!(package_wait(mode, None, [extra.into(), FLAG.into()].into_iter()).is_err());
            }
        }
        for mode in [
            "ios-install",
            "ios-upgrade",
            "mac-notarize",
            "mac-finalize",
            "mac",
            "ios-check",
            "ios-simulator",
            "signing-status",
        ] {
            assert!(package_wait(mode, None, flags()).is_err());
            assert!(package_wait(mode, Some(Path::new(FLAG)), std::iter::empty()).is_err());
        }
        Ok(())
    }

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
