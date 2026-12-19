//! Device signing stays local. The provisioning profile is a ceiling on
//! privileges, not the set of entitlements to copy into the executable.
pub(crate) mod install;
use crate::{distribution, run};
use anyhow::{Context, Result, bail, ensure};
use plist::{Dictionary, Value};
use sha1::{Digest, Sha1};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

const SECURITY: &str = "/usr/bin/security";
const SIGN: &str = "/usr/bin/codesign";
const APP_ID: &str = "application-identifier";
const TEAM: &str = "com.apple.developer.team-identifier";
const GROUPS: &str = "keychain-access-groups";
const DEBUG: &str = "get-task-allow";
const BETA: &str = "beta-reports-active";

fn output(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output()?;
    // The system utilities can print profile contents, device numbers or
    // Keychain labels on either stream. Do not echo these in diagnostics.
    ensure!(out.status.success(), "Apple tool returned {}", out.status);
    Ok(out.stdout)
}

fn optional(key: &str) -> Result<Option<String>> {
    match env::var(key) {
        Ok(s) => Ok(Some(s)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => bail!("invalid {key}"),
    }
}

#[derive(PartialEq)]
struct Settings {
    id: String,
    identity: String,
    team: Option<String>,
    device: Option<String>,
    push: Option<String>,
}

impl Settings {
    fn read() -> Result<Self> {
        Ok(Self {
            id: env::var("DEVKEY_IOS_ID").context("set DEVKEY_IOS_ID")?,
            identity: env::var("DEVKEY_IOS_IDENTITY").context("set DEVKEY_IOS_IDENTITY")?,
            team: optional("DEVKEY_APPLE_TEAM_ID")?,
            device: optional("DEVKEY_IOS_UDID")?,
            push: optional("DEVKEY_IOS_PUSH")?,
        })
    }
    fn development(&self) -> Result<bool> {
        ensure!(
            self.id.len() <= 255
                && self.id.contains('.')
                && self.id.split('.').all(|part| !part.is_empty()
                    && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
            "invalid DEVKEY_IOS_ID"
        );
        let dev = self.identity.starts_with("Apple Development: ");
        ensure!(
            (dev || self.identity.starts_with("Apple Distribution: "))
                && !self.identity.chars().any(char::is_control)
                && !self.identity.contains('"'),
            "expected Apple Development or Apple Distribution in DEVKEY_IOS_IDENTITY"
        );
        Ok(dev)
    }
}

// Apple's security find-identity and codesign use SHA-1 as an identity
// selector. Trust and validity are checked by the platform. After signing
// we also compare the complete DER leaf with the profile certificate.
pub(crate) fn select_identity(list: &str, label: &str) -> Result<String> {
    let mut matches = list.lines().filter_map(|line| {
        let (before, name) = line.trim().split_once('"')?;
        let hash = before.split_whitespace().last()?;
        (name.strip_suffix('"') == Some(label)
            && hash.len() == 40
            && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_uppercase())
    });
    let hash = matches
        .next()
        .context("no matching valid signing identity with private key in Keychain")?;
    ensure!(
        matches.next().is_none(),
        "ambiguous signing identity in Keychain"
    );
    Ok(hash)
}

fn strings<'a>(dict: &'a Dictionary, field: &str) -> Result<Vec<&'a str>> {
    let items = dict
        .get(field)
        .and_then(Value::as_array)
        .with_context(|| format!("missing array {field}"))?;
    ensure!(!items.is_empty(), "empty {field}");
    items
        .iter()
        .map(|v| {
            v.as_string()
                .filter(|s| !s.trim().is_empty())
                .with_context(|| format!("bad value in {field}"))
        })
        .collect()
}

#[derive(PartialEq)]
struct Plan {
    kind: &'static str,
    expires: SystemTime,
    cert: Vec<u8>,
    rights: Value,
}

fn plan(
    settings: &Settings,
    profile: &Dictionary,
    identity: &str,
    now: SystemTime,
) -> Result<Plan> {
    let dev = settings.development()?;
    ensure!(
        strings(profile, "Platform")?.contains(&"iOS"),
        "expected iOS profile"
    );
    let time = |key: &str| {
        profile
            .get(key)
            .and_then(Value::as_date)
            .map(SystemTime::from)
            .with_context(|| format!("missing {key}"))
    };
    let expires = time("ExpirationDate")?;
    ensure!(
        time("CreationDate")? <= now && now < expires,
        "profile expired or not yet valid"
    );
    let teams = strings(profile, "TeamIdentifier")?;
    ensure!(
        teams.len() == 1
            && distribution::valid_team(teams[0])
            && settings.team.as_deref().is_none_or(|v| v == teams[0]),
        "profile team mismatch"
    );
    let team = teams[0];
    let prefixes = strings(profile, "ApplicationIdentifierPrefix")?;
    ensure!(
        prefixes.len() == 1 && distribution::valid_team(prefixes[0]),
        "invalid App ID prefix"
    );
    // Older developer accounts can have a prefix different from their team.
    let prefix = prefixes[0];
    let app = format!("{prefix}.{}", settings.id);
    let grant = profile
        .get("Entitlements")
        .and_then(Value::as_dictionary)
        .context("missing profile entitlements")?;
    ensure!(
        grant.get(TEAM).and_then(Value::as_string) == Some(team),
        "entitlement team mismatch"
    );
    ensure!(
        grant.get(APP_ID).and_then(Value::as_string) == Some(&app),
        "use a profile for this explicit Bundle ID"
    );
    ensure!(
        strings(grant, GROUPS)?
            .iter()
            .any(|v| *v == app || *v == format!("{prefix}.*")),
        "profile must allow this app's own Keychain group"
    );
    ensure!(
        grant.get(DEBUG).and_then(Value::as_boolean) == Some(dev),
        "identity and development profile type disagree"
    );
    ensure!(
        profile
            .get("ProvisionsAllDevices")
            .is_none_or(|v| v.as_boolean() == Some(false)),
        "enterprise profile unsupported"
    );
    let kind = if profile.contains_key("ProvisionedDevices") {
        let devices = strings(profile, "ProvisionedDevices")?;
        if let Some(udid) = &settings.device {
            ensure!(
                devices.iter().any(|v| v.eq_ignore_ascii_case(udid)),
                "target device missing from profile"
            );
        }
        if dev { "development" } else { "ad hoc" }
    } else {
        ensure!(
            !dev && settings.device.is_none(),
            "device installation requires a profile with registered devices"
        );
        "store distribution"
    };
    let cert = profile
        .get("DeveloperCertificates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_data)
        .find(|der| !der.is_empty() && format!("{:X}", Sha1::digest(der)) == identity)
        .context("selected signing certificate missing from profile")?
        .to_vec();
    let mut rights = Dictionary::new();
    rights.insert(APP_ID.into(), app.clone().into());
    rights.insert(TEAM.into(), team.into());
    rights.insert(GROUPS.into(), Value::Array(vec![app.into()]));
    rights.insert(DEBUG.into(), dev.into());
    if let Some(push) = &settings.push {
        let expected = if dev { "development" } else { "production" };
        ensure!(
            push == expected
                && grant.get("aps-environment").and_then(Value::as_string) == Some(expected),
            "DEVKEY_IOS_PUSH must match the signing identity and profile aps-environment"
        );
        rights.insert("aps-environment".into(), expected.into());
    }
    if grant.get(BETA).and_then(Value::as_boolean) == Some(true) {
        ensure!(
            kind == "store distribution",
            "unexpected beta entitlement for device profile"
        );
        rights.insert(BETA.into(), true.into());
    }
    Ok(Plan {
        kind,
        expires,
        cert,
        rights: Value::Dictionary(rights),
    })
}

#[derive(PartialEq)]
pub struct Device {
    settings: Settings,
    profile: Vec<u8>,
    identity: String,
    plan: Plan,
}

impl Device {
    fn load(root: &Path) -> Result<Self> {
        let settings = Settings::read()?;
        settings.development()?;
        let path =
            PathBuf::from(env::var_os("DEVKEY_IOS_PROFILE").context("set DEVKEY_IOS_PROFILE")?)
                .canonicalize()?;
        ensure!(
            path.is_file() && !path.starts_with(root) && path.metadata()?.len() <= 16 * 1024 * 1024,
            "use a provisioning profile outside the repository"
        );
        let profile = fs::read(&path)?;
        let xml = output(Command::new(SECURITY).args(["cms", "-D", "-i"]).arg(&path))
            .context("cannot decode provisioning profile")?;
        ensure!(
            profile == fs::read(&path)?,
            "profile changed during preflight"
        );
        let decoded = Value::from_reader_xml(xml.as_slice())
            .ok()
            .context("invalid provisioning plist")?;
        let identities =
            output(Command::new(SECURITY).args(["find-identity", "-v", "-p", "codesigning"]))
                .context("cannot read signing identities")?;
        let identity = select_identity(std::str::from_utf8(&identities)?, &settings.identity)?;
        let plan = plan(
            &settings,
            decoded.as_dictionary().context("invalid profile")?,
            &identity,
            SystemTime::now(),
        )?;
        Ok(Self {
            settings,
            profile,
            identity,
            plan,
        })
    }
    // Preflight reports only a boolean, without exporting local profile data.
    pub(crate) fn development_ready(root: &Path) -> bool {
        Self::load(root).is_ok_and(|device| {
            device.plan.kind == "development"
                && device.settings.team.is_some()
                && device.settings.device.is_some()
        })
    }
    pub fn check(root: &Path) -> Result<Self> {
        let device = Self::load(root)?;
        let plan = &device.plan;
        let settings = &device.settings;
        println!(
            "iOS {} preflight passed. Expires {}. {}",
            plan.kind,
            plist::Date::from(plan.expires).to_xml_format(),
            if settings.device.is_some() {
                "Target device listed."
            } else {
                "No individual device checked."
            }
        );
        println!(
            "APNs entitlement: {}",
            settings.push.as_deref().unwrap_or("disabled")
        );
        Ok(device)
    }
}

fn info(plist: &Dictionary, id: &str, device: bool) -> Result<()> {
    let platform = if device {
        "iPhoneOS"
    } else {
        "iPhoneSimulator"
    };
    ensure!(
        strings(plist, "CFBundleSupportedPlatforms")? == [platform],
        "wrong iOS platform"
    );
    for (key, want) in [
        ("CFBundleIdentifier", id),
        ("CFBundleExecutable", "DevKey"),
        ("CFBundlePackageType", "APPL"),
    ] {
        ensure!(
            plist.get(key).and_then(Value::as_string) == Some(want),
            "unexpected {key}"
        );
    }
    let handlers = plist
        .get("CFBundleURLTypes")
        .and_then(Value::as_array)
        .context("missing pairing handler")?;
    ensure!(handlers.len() == 1, "unexpected URL handlers");
    let pair = handlers[0]
        .as_dictionary()
        .context("invalid pairing handler")?;
    ensure!(
        strings(pair, "CFBundleURLSchemes")? == ["devkey-pair"]
            && pair.get("CFBundleURLName").and_then(Value::as_string) == Some(id),
        "unexpected pairing URL scheme"
    );
    ensure!(
        plist
            .get("NSFaceIDUsageDescription")
            .and_then(Value::as_string)
            .is_some_and(|v| !v.trim().is_empty()),
        "missing Face ID explanation"
    );
    Ok(())
}
fn inspect(app: &Path, id: &str, device: bool) -> Result<()> {
    let data = Value::from_file(app.join("Info.plist"))?;
    info(
        data.as_dictionary().context("invalid Info.plist")?,
        id,
        device,
    )?;
    ensure!(
        !app.join("PlugIns").try_exists()? && !app.join("Frameworks").try_exists()?,
        "nested iOS code requires separate signing review"
    );
    run(Command::new("/usr/bin/lipo")
        .arg(app.join("DevKey"))
        .args(["-verify_arch", "arm64"]))
}
fn verify(app: &Path) -> Result<()> {
    run(Command::new(SIGN)
        .args(["--verify", "--deep", "--strict"])
        .arg(app))
}
fn check_rights(bytes: &[u8], expected: &Value) -> Result<()> {
    let signed = Value::from_reader_xml(bytes).context("read signed entitlements")?;
    ensure!(
        &signed == expected,
        "signed entitlements differ from DevKey policy"
    );
    Ok(())
}

fn sign_and_archive(dir: &Path, identity: &str, rights: &Value) -> Result<PathBuf> {
    let app = dir.join("Payload/DevKey.app");
    let ent = dir.join("DevKey.entitlements");
    rights.to_file_xml(&ent)?;
    run(Command::new(SIGN)
        .args([
            "--force",
            "--sign",
            identity,
            "--generate-entitlement-der",
            "--entitlements",
        ])
        .arg(ent)
        .arg(&app))?;
    verify(&app)?;
    let archive = dir.join("candidate.ipa");
    run(Command::new("/usr/bin/ditto")
        .args(["-c", "-k", "--norsrc", "--keepParent"])
        .arg(dir.join("Payload"))
        .arg(&archive))?;
    run(Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(archive)
        .arg(dir.join("verify")))?;
    let restored = dir.join("verify/Payload/DevKey.app");
    verify(&restored)?;
    // Without --xml recent versions of codesign emit a human-readable tree.
    let bytes = output(
        Command::new(SIGN)
            .args(["--display", "--entitlements", "-", "--xml"])
            .arg(&restored),
    )?;
    check_rights(&bytes, rights)?;
    Ok(restored)
}

// A local visual comparison after a lost installation receipt. The ID is
// public metadata, never a credential, device identifier or approval signal.
const BUILD_KEY: &str = "DevKeyDevelopmentBuildID";

fn verify_build_id(app: &Path, expected: Option<&str>) -> Result<()> {
    let info = Value::from_file(app.join("Info.plist"))?;
    let stored = info
        .as_dictionary()
        .context("invalid Info.plist")?
        .get(BUILD_KEY);
    ensure!(
        match expected {
            Some(id) => stored.and_then(Value::as_string) == Some(id),
            None => stored.is_none(),
        },
        "unexpected development build ID"
    );
    Ok(())
}

fn stamp(app: &Path) -> Result<String> {
    use std::{io::Read, os::unix::fs::MetadataExt};
    let path = app.join("Info.plist");
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && fs::canonicalize(app)? == app,
        "unexpected device plist location"
    );
    let mut plist = Value::from_file(&path)?;
    let dict = plist.as_dictionary_mut().context("invalid Info.plist")?;
    ensure!(
        !dict.contains_key(BUILD_KEY),
        "unexpected preassigned build ID"
    );
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let id = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|part| format!("{:08X}", u32::from_be_bytes(*part)))
        .collect::<Vec<_>>()
        .join("-");
    dict.insert(BUILD_KEY.into(), id.clone().into());
    let temporary = app.join(".devkey-plist.tmp");
    let mut out = fs::File::create_new(&temporary)?;
    plist.to_writer_binary(&mut out)?;
    out.sync_all()?;
    fs::rename(temporary, path)?;
    verify_build_id(app, Some(&id))?;
    Ok(id)
}

pub fn package(root: &Path, dir: &Path, device: Option<&Device>) -> Result<Option<String>> {
    let mut cmd = Command::new("nsh");
    for name in [
        "DEVKEY_IOS_UDID",
        "DEVKEY_IOS_IDENTITY",
        "DEVKEY_IOS_PROFILE",
        "DEVKEY_IOS_PUSH",
        "DEVKEY_APPLE_TEAM_ID",
    ] {
        cmd.env_remove(name);
    }
    cmd.current_dir(root.join("phone"))
        .args(["package", "--target"]);
    let Some(d) = device else {
        run(cmd.args(["ios-simulator", "--out"]).arg(dir))?;
        let app = dir.join("DevKey.app");
        inspect(&app, "dev.devkey.phone", false)?;
        verify(&app)?;
        verify_build_id(&app, None)?;
        println!("{}", app.display());
        return Ok(None);
    };
    // Native Shell 0.9 signs with all grants from the profile by default.
    // Let it build the device app, then sign only our explicit rights.
    let staging = dir.join("Payload");
    fs::create_dir(&staging)?;
    run(cmd
        .args(["ios", "--id", &d.settings.id, "--out"])
        .arg(&staging))?;
    let app = staging.join("DevKey.app");
    inspect(&app, &d.settings.id, true)?;
    ensure!(
        !app.join("embedded.mobileprovision").try_exists()?,
        "unexpected embedded profile"
    );
    let build_id = if d.plan.kind == "development" {
        Some(stamp(&app)?)
    } else {
        verify_build_id(&app, None)?;
        None
    };
    fs::write(app.join("embedded.mobileprovision"), &d.profile)?;
    let restored = sign_and_archive(dir, &d.identity, &d.plan.rights)?;
    inspect(&restored, &d.settings.id, true)?;
    verify_build_id(&restored, build_id.as_deref())?;
    ensure!(
        fs::read(restored.join("embedded.mobileprovision"))? == d.profile,
        "embedded profile mismatch"
    );
    output(
        Command::new(SIGN)
            .current_dir(dir)
            .args(["--display", "--extract-certificates"])
            .arg(&restored),
    )
    .context("cannot inspect leaf certificate")?;
    ensure!(
        fs::read(dir.join("codesign0"))? == d.plan.cert,
        "unexpected signing certificate"
    );
    ensure!(
        SystemTime::now() < d.plan.expires,
        "profile expired during build"
    );
    let ipa = dir.join("DevKey.ipa");
    fs::rename(dir.join("candidate.ipa"), &ipa)?;
    println!("Verified {} IPA: {}", d.plan.kind, ipa.display());
    if let Some(id) = &build_id {
        println!("Development build ID: {id}");
    }
    Ok(build_id)
}

#[cfg(test)]
mod tests;
