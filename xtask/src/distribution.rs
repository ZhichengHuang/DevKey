//! Check the release input before using any Apple service. Only the explicit
//! mac-notarize command submits a fresh archive to the notary service.
pub mod installed;
use crate::{run, services};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeSet,
    env, fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

const APP_ID: &str = "dev.devkey.control";
pub const HELPER_ID: &str = "dev.devkey.helper";
const CODESIGN: &str = "/usr/bin/codesign";
const XCRUN: &str = "/usr/bin/xcrun";
const HELPER: &str = "Contents/Helpers/devkey";
const MAIN: &str = "Contents/MacOS/DevKey";
const TICKET: &str = "Contents/CodeResources";

pub(crate) fn valid_team(s: &str) -> bool {
    s.len() == 10
        && s.bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

pub fn expected_team() -> Result<String> {
    let team = env::var("DEVKEY_APPLE_TEAM_ID")
        .context("set DEVKEY_APPLE_TEAM_ID from your trusted Apple Developer team")?;
    ensure!(valid_team(&team), "expected a ten-character Apple team ID");
    Ok(team)
}

pub fn identity(team: &str) -> Result<String> {
    let name = env::var("DEVKEY_MAC_IDENTITY").context("set DEVKEY_MAC_IDENTITY")?;
    ensure!(
        name.starts_with("Developer ID Application: ")
            && name.ends_with(&format!(" ({team})"))
            && !name.chars().any(char::is_control),
        "expected a Developer ID Application identity for the configured team"
    );
    Ok(name)
}

// Only regular, private-to-the-publisher package contents. No arbitrary
// plugins, extra launch jobs, external links or leftover configuration.
fn inventory(
    root: &Path,
    relative: &Path,
    expected: &mut BTreeSet<PathBuf>,
    visit: &mut impl FnMut(&Path, &Path, &fs::Metadata) -> Result<()>,
) -> Result<()> {
    let path = if relative.as_os_str().is_empty() {
        root.to_owned()
    } else {
        root.join(relative)
    };
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.mode() & 0o6022 == 0,
        "unsafe permissions on {}",
        relative.display()
    );
    if meta.is_dir() {
        ensure!(
            relative.as_os_str().is_empty()
                || expected
                    .iter()
                    .any(|file| file != relative && file.starts_with(relative)),
            "unexpected directory {}",
            relative.display()
        );
        visit(relative, &path, &meta)?;
        for entry in fs::read_dir(path)? {
            inventory(root, &relative.join(entry?.file_name()), expected, visit)?;
        }
    } else {
        ensure!(
            meta.is_file() && meta.nlink() == 1 && meta.len() > 0 && expected.remove(relative),
            "unexpected, empty or linked file {}",
            relative.display()
        );
        visit(relative, &path, &meta)?;
        if relative == Path::new(HELPER) || relative == Path::new(MAIN) {
            ensure!(
                meta.mode() & 0o111 != 0,
                "not executable: {}",
                relative.display()
            );
            let mut header = [0u8; 16];
            fs::File::open(path)?.read_exact(&mut header)?;
            ensure!(
                header[..4] == 0xfeedfacfu32.to_le_bytes()
                    && header[4..8] == 0x0100000cu32.to_le_bytes()
                    && header[12..16] == 2u32.to_le_bytes(),
                "expected a thin ARM64 Mach-O executable: {}",
                relative.display()
            );
        }
    }
    Ok(())
}

pub fn layout(app: &Path, release: bool, stapled: bool) -> Result<()> {
    inspect(app, release, stapled, |_, _, _| Ok(()))
}

fn inspect(
    app: &Path,
    release: bool,
    stapled: bool,
    mut visit: impl FnMut(&Path, &Path, &fs::Metadata) -> Result<()>,
) -> Result<()> {
    ensure!(
        app.file_name().is_some_and(|s| s == "DevKey.app") && fs::symlink_metadata(app)?.is_dir(),
        "expected a DevKey.app directory, not a symlink"
    );
    let mut required = BTreeSet::<PathBuf>::from([
        MAIN.into(),
        HELPER.into(),
        "Contents/_CodeSignature/CodeResources".into(),
        "Contents/Info.plist".into(),
        "Contents/Resources/LICENSE".into(),
    ]);
    let mut fixed = vec![
        (
            PathBuf::from("Contents/Info.plist"),
            include_bytes!("../Info.plist").as_slice(),
        ),
        (
            PathBuf::from("Contents/Resources/LICENSE"),
            include_bytes!("../../LICENSE").as_slice(),
        ),
    ];
    for (file, bytes) in services(release) {
        let path = Path::new("Contents/Library").join(file);
        required.insert(path.clone());
        fixed.push((path, *bytes));
    }
    // stapler can add Contents/CodeResources. Its actual ticket must
    // independently pass stapler validate and Gatekeeper assessment.
    if stapled && release {
        required.insert(TICKET.into());
    }
    inventory(app, Path::new(""), &mut required, &mut visit)?;
    required.remove(Path::new(TICKET));
    ensure!(required.is_empty(), "missing bundle files: {required:?}");
    for (path, expected) in fixed {
        let file = app.join(&path);
        ensure!(
            fs::metadata(&file)?.len() == expected.len() as u64 && fs::read(file)? == expected,
            "packaged file differs from this checkout: {}",
            path.display()
        );
    }
    Ok(())
}

fn output(cmd: &mut Command) -> Result<std::process::Output> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.output().with_context(|| format!("start {name}"))?;
    ensure!(out.status.success(), "{name} failed ({})", out.status);
    Ok(out)
}

fn signature(info: &str, identifier: &str, team: Option<&str>) -> Result<()> {
    let field = |prefix: &str| {
        let mut values = info.lines().filter_map(|l| l.strip_prefix(prefix));
        values.next().filter(|_| values.next().is_none())
    };
    ensure!(
        field("Identifier=") == Some(identifier),
        "unexpected code identifier for {identifier}"
    );
    let Some(team) = team else {
        ensure!(
            field("Signature=") == Some("adhoc"),
            "expected an ad hoc preview"
        );
        return Ok(());
    };
    ensure!(
        valid_team(team) && field("TeamIdentifier=") == Some(team),
        "wrong signing team for {identifier}"
    );
    ensure!(
        info.lines()
            .find_map(|l| l.strip_prefix("Authority="))
            .is_some_and(|a| a.starts_with("Developer ID Application: ")
                && a.ends_with(&format!(" ({team})"))),
        "missing Developer ID Application signature for {identifier}"
    );
    ensure!(
        field("Timestamp=").is_some_and(|v| !v.is_empty() && v != "none"),
        "missing secure timestamp for {identifier}"
    );
    let runtime = info
        .lines()
        .filter(|l| l.starts_with("CodeDirectory "))
        .flat_map(str::split_ascii_whitespace)
        .filter_map(|v| v.strip_prefix("flags=0x"))
        .filter_map(|v| v.split_once('('))
        .filter_map(|(value, _)| u32::from_str_radix(value, 16).ok())
        .any(|flags| flags & 0x10000 != 0);
    ensure!(runtime, "Hardened Runtime missing for {identifier}");
    Ok(())
}

pub fn check(app: &Path, team: Option<&str>, stapled: bool) -> Result<()> {
    layout(app, team.is_some(), stapled)?;
    signatures(app, team, stapled)
}

fn signatures(app: &Path, team: Option<&str>, stapled: bool) -> Result<()> {
    // mac-installed-check emits a strict, machine-readable receipt. Capture
    // progress from every verifier (including stapler's success message)
    // without allowing any subprocess to append to that receipt.
    let app = app.canonicalize()?;
    for (target, identifier) in [(app.join(HELPER), HELPER_ID), (app.clone(), APP_ID)] {
        let mut cmd = Command::new(CODESIGN);
        cmd.args(["--verify", "--strict", "--verbose=2"]);
        if let Some(team) = team {
            ensure!(valid_team(team), "invalid team");
            // Developer ID intermediate and Developer ID Application leaf.
            cmd.arg(format!(r#"-R=anchor apple generic and identifier "{identifier}" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "{team}""#));
        }
        output(cmd.arg(&target))?;
        let info = output(
            Command::new(CODESIGN)
                .env("LC_ALL", "C")
                .args(["--display", "--verbose=4"])
                .arg(&target),
        )?;
        signature(std::str::from_utf8(&info.stderr)?, identifier, team)?;
        // This Mac target intentionally requests no entitlements.
        let ent = output(
            Command::new(CODESIGN)
                .args(["--display", "--entitlements", "-"])
                .arg(&target),
        )?;
        ensure!(
            ent.stdout.is_empty(),
            "unexpected entitlements for {identifier}"
        );
    }
    output(
        Command::new(CODESIGN)
            .args(["--verify", "--deep", "--strict"])
            .arg(&app),
    )?;
    if stapled {
        ensure!(team.is_some(), "preview is not a release");
        output(Command::new(XCRUN).args(["stapler", "validate"]).arg(&app))?;
        output(
            Command::new("/usr/sbin/spctl")
                .args(["--assess", "--type", "execute", "--verbose=4"])
                .arg(&app),
        )?;
    }
    Ok(())
}

pub fn archive(app: &Path, zip: &Path) -> Result<()> {
    ensure!(!zip.try_exists()?, "refusing to replace an archive");
    run(Command::new("/usr/bin/ditto")
        .args(["-c", "-k", "--keepParent"])
        .arg(app)
        .arg(zip))
}

fn accepted(success: bool, raw: &[u8]) -> Result<()> {
    let result: serde_json::Value =
        serde_json::from_slice(raw).context("invalid notarytool receipt")?;
    let id = result["id"].as_str().context("missing submission ID")?;
    ensure!(
        id.len() == 36
            && id
                .bytes()
                .enumerate()
                .all(|(n, c)| if [8, 13, 18, 23].contains(&n) {
                    c == b'-'
                } else {
                    c.is_ascii_hexdigit()
                }),
        "invalid submission ID"
    );
    eprintln!("Apple notary submission {id}");
    ensure!(
        success && result["status"] == "Accepted",
        "notary acceptance unconfirmed. Inspect the submission in notarytool before retrying"
    );
    Ok(())
}

fn submit(app: &Path, dir: &Path) -> Result<()> {
    let profile = env::var("DEVKEY_NOTARY_PROFILE")
        .context("set DEVKEY_NOTARY_PROFILE to a stored notarytool Keychain profile name")?;
    ensure!(
        !profile.trim().is_empty()
            && !profile.starts_with('-')
            && !profile.chars().any(char::is_control),
        "invalid profile name"
    );
    let zip = dir.join("submission.zip");
    archive(app, &zip)?;
    eprintln!("Submitting signed DevKey candidate to Apple for notarization");
    let out = Command::new(XCRUN)
        .args(["notarytool", "submit"])
        .arg(&zip)
        .arg("--keychain-profile")
        .arg(&profile)
        .args(["--wait", "--output-format", "json"])
        .output()?;
    if out.stdout.is_empty() {
        bail!(
            "no notary receipt. Check the Keychain profile and submission history before retrying"
        );
    }
    accepted(out.status.success(), &out.stdout)
}

pub fn finalize(source: &Path, dir: &Path, upload: bool) -> Result<()> {
    let team = expected_team()?;
    check(source, Some(&team), false)?;
    // Never modify the signed candidate in place. No account credentials
    // or provisioning material are included in the submission.
    let app = dir.join("DevKey.app");
    run(Command::new("/usr/bin/ditto")
        .args(["--noextattr", "--norsrc", "--noacl"])
        .arg(source.canonicalize()?)
        .arg(&app))?;
    check(&app, Some(&team), false)?;
    if upload {
        submit(&app, dir)?;
    }
    run(Command::new(XCRUN).args(["stapler", "staple"]).arg(&app))?;
    check(&app, Some(&team), true)?;
    let test_zip = dir.join("verify.zip");
    archive(&app, &test_zip)?;
    let verify = dir.join("verify");
    run(Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&test_zip)
        .arg(&verify))?;
    check(&verify.join("DevKey.app"), Some(&team), true)?;
    fs::rename(test_zip, dir.join("DevKey.zip"))?;
    let sum =
        output(
            Command::new("/usr/bin/shasum")
                .current_dir(dir)
                .args(["-a", "256", "DevKey.zip"]),
        )?;
    fs::write(dir.join("SHA256SUMS"), sum.stdout)?;
    println!(
        "Verified release archive: {}",
        dir.join("DevKey.zip").display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    pub(super) fn fixture(release: bool, test: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let dir = env::temp_dir().join(format!(
            "devkey-sign-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&dir)?;
        for name in ["devkey", "devkey-desktop"] {
            let bin = dir.join(name);
            let header = [0xfeedfacfu32, 0x100000c, 0, 2]
                .map(u32::to_le_bytes)
                .concat();
            fs::write(&bin, header)?;
            fs::set_permissions(bin, fs::Permissions::from_mode(0o755))?;
        }
        let app = crate::stage(&dir, &dir, release)?;
        fs::create_dir(app.join("Contents/_CodeSignature"))?;
        fs::write(
            app.join("Contents/_CodeSignature/CodeResources"),
            "test-only",
        )?;
        layout(&app, release, false)?;
        let result = test(&app);
        fs::remove_dir_all(dir)?;
        result
    }
    #[test]
    fn preview_can_never_be_a_release_candidate() -> Result<()> {
        fixture(false, |app| {
            assert!(layout(app, true, false).is_err());
            fs::create_dir(app.join("Contents/Library/LaunchDaemons"))?;
            assert!(layout(app, false, false).is_err());
            Ok(())
        })
    }
    #[test]
    fn exact_service_policy_and_no_extra_content() -> Result<()> {
        fixture(true, |app| {
            assert!(layout(app, false, false).is_err());
            let ticket = app.join(TICKET);
            fs::write(&ticket, "test-only")?;
            assert!(layout(app, true, false).is_err());
            layout(app, true, true)?;
            fs::remove_file(ticket)?;
            let authority = app.join("Contents/Library/LaunchDaemons/dev.devkey.authority.plist");
            let original = fs::read(&authority)?;
            let mut changed = original.clone();
            changed[0] ^= 1;
            fs::write(&authority, changed)?;
            assert!(layout(app, true, false).is_err());
            fs::write(&authority, original)?;
            let extra = app.join("Contents/Resources/config.json");
            fs::write(&extra, b"{}")?;
            assert!(layout(app, true, false).is_err());
            fs::remove_file(extra)?;
            layout(app, true, false)?;
            fs::remove_file(&authority)?;
            assert!(layout(app, true, false).is_err());
            Ok(())
        })
    }
    #[test]
    fn reject_links_and_unsafe_executables() -> Result<()> {
        fixture(true, |app| {
            let helper = app.join(HELPER);
            let other = app.parent().unwrap().join("other");
            fs::hard_link(&helper, &other)?;
            assert!(layout(app, true, false).is_err());
            fs::remove_file(&other)?;
            fs::rename(&helper, &other)?;
            symlink(&other, &helper)?;
            assert!(layout(app, true, false).is_err());
            fs::remove_file(&helper)?;
            fs::rename(&other, &helper)?;
            for mode in [0o777, 0o4755, 0o2755, 0o644] {
                fs::set_permissions(&helper, fs::Permissions::from_mode(mode))?;
                assert!(layout(app, true, false).is_err(), "mode {mode:o}");
            }
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o755))?;
            layout(app, true, false)?;
            fs::write(
                &helper,
                [0xfeedfacfu32, 0x1000007, 0, 2]
                    .map(u32::to_le_bytes)
                    .concat(),
            )?;
            assert!(layout(app, true, false).is_err());
            fs::write(&helper, "not a Mach-O file")?;
            assert!(layout(app, true, false).is_err());
            Ok(())
        })
    }
    #[test]
    fn verification_captures_progress_and_rejects_nonzero_exit() -> Result<()> {
        let progress = "Processing: test.app\nThe validate action worked!\n";
        let result = output(Command::new("/bin/sh").args([
            "-c",
            r#"printf '%s' "$1"; printf diagnostic >&2"#,
            "fixture",
            progress,
        ]))?;
        assert_eq!(result.stdout, progress.as_bytes());
        assert_eq!(result.stderr, b"diagnostic");
        let failure =
            output(Command::new("/bin/sh").args(["-c", "echo 'reviewed-digest matched'; exit 1"]))
                .unwrap_err();
        assert!(!failure.to_string().contains("matched"));
        Ok(())
    }

    #[test]
    fn release_signature_requires_exact_team_identity_runtime_and_timestamp() {
        let team = "AA12345678";
        let sample = "Identifier=dev.devkey.control\nCodeDirectory v=20500 size=123 flags=0x10000(runtime) hashes=3\nAuthority=Developer ID Application: Test (AA12345678)\nAuthority=Developer ID Certification Authority\nTimestamp=Jan 1, 2026\nTeamIdentifier=AA12345678\n";
        signature(sample, APP_ID, Some(team)).unwrap();
        assert!(signature(sample, HELPER_ID, Some(team)).is_err());
        assert!(signature(sample, APP_ID, None).is_err());
        assert!(signature(sample, APP_ID, Some("AB12345678")).is_err());
        for corrupt in [
            sample.replace("flags=0x10000", "flags=0x0"),
            sample.replace("Timestamp=", "Signed Time="),
            sample.replace("Developer ID Application", "Apple Development"),
            sample.replace(" (AA12345678)", " (AA12345679)"),
            format!("{sample}TeamIdentifier=AA12345678"),
        ] {
            assert!(signature(&corrupt, APP_ID, Some(team)).is_err());
        }
        let adhoc = "Identifier=dev.devkey.helper\nSignature=adhoc\nTeamIdentifier=not set\n";
        signature(adhoc, HELPER_ID, None).unwrap();
        assert!(signature(adhoc, HELPER_ID, Some(team)).is_err());
        for bad in [
            "",
            "012345678",
            "AA1234567Z1",
            "aa12345678",
            "ABCDEF 123",
            "ABC\"DEFGHI",
        ] {
            assert!(!valid_team(bad));
        }
    }
    #[test]
    fn successful_exit_alone_cannot_authorize_stapling() {
        let good = br#"{"status":"Accepted","id":"00000000-0000-4000-8000-000000000001"}"#;
        accepted(true, good).unwrap();
        assert!(accepted(false, good).is_err());
        for status in ["Invalid", "Rejected", "In Progress", "Accepted "] {
            assert!(
                accepted(
                    true,
                    String::from_utf8_lossy(good)
                        .replace("Accepted", status)
                        .as_bytes()
                )
                .is_err()
            );
        }
        for raw in [
            "not json",
            r#"{"status":"Accepted"}"#,
            r#"{"id":"bad","status":"Accepted"}"#,
        ] {
            assert!(accepted(true, raw.as_bytes()).is_err());
        }
    }
}
