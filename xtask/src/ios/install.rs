//! Explicit, single-device development install. Never accept an external
//! artifact or select a default device. Keep CoreDevice reports off stdout.
mod upgrade;
use super::*;
use crate::preflight;
use serde::Deserialize;
use sha2::Sha256;
use std::{
    io::{self, BufRead, IsTerminal, Write},
    process::Stdio,
    time::{Duration, Instant},
};

const XCRUN: &str = "/usr/bin/xcrun";
const TARGET: &str =
    "Unlock and pair the selected iPhone. Check the exact Identifier and Developer Mode in Xcode.";
const CHANGED: &str = "Phone, profile or verified app changed. Installation cancelled.";
const UNCERTAIN: &str = "Install could not be confirmed. Compare the development build ID in DevKey and inspect Installed Apps in Xcode before retrying.";

pub(crate) fn ready() -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stderr().is_terminal(),
        "iPhone installation requires an interactive Mac terminal"
    );
    let uid = output(Command::new("/usr/bin/id").arg("-u"))?;
    ensure!(
        std::str::from_utf8(&uid)?.trim().parse::<u32>()? > 0,
        "run as a regular user"
    );
    ensure!(
        preflight::check("iphone")?["passed"] == true,
        "run preflight iphone and resolve the failed checks"
    );
    output(Command::new(XCRUN).args(["--find", "devicectl"]))
        .context("Xcode devicectl unavailable")?;
    Ok(())
}

fn target(device: &Device) -> Result<&str> {
    ensure!(
        device.plan.kind == "development"
            && device.settings.development()?
            && device
                .settings
                .team
                .as_deref()
                .is_some_and(distribution::valid_team),
        "iPhone installation requires a development profile and explicit team"
    );
    device
        .settings
        .device
        .as_deref()
        .filter(|s| preflight::udid(s))
        .context(TARGET)
}

#[derive(Deserialize)]
struct Response<T> {
    info: Info,
    result: T,
}
#[derive(Deserialize)]
struct Info {
    outcome: String,
}
#[derive(Deserialize)]
struct Inventory {
    devices: Vec<Phone>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Phone {
    identifier: String,
    hardware_properties: Option<Hardware>,
    device_properties: Option<Properties>,
    connection_properties: Option<Connection>,
}
#[derive(Deserialize)]
struct Hardware {
    udid: Option<String>,
}
#[derive(Deserialize)]
struct Properties {
    name: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    pairing_state: Option<String>,
}

#[derive(Deserialize)]
struct Receipt {
    #[serde(rename = "installedApplications")]
    apps: Vec<App>,
}
#[derive(Deserialize)]
struct App {
    #[serde(rename = "bundleID")]
    id: String,
}

fn result<T: serde::de::DeserializeOwned>(data: &[u8]) -> Option<T> {
    let reply: Response<T> = serde_json::from_slice(data).ok()?;
    (reply.info.outcome == "success").then_some(reply.result)
}

fn unique_phone(data: &[u8], expected: &str) -> Option<String> {
    if !preflight::udid(expected) {
        return None;
    }
    let devices = result::<Inventory>(data)?.devices;
    let mut found = devices.iter().filter(|d| {
        d.hardware_properties
            .as_ref()
            .and_then(|h| h.udid.as_deref())
            .is_some_and(|u| u.eq_ignore_ascii_case(expected))
    });
    let phone = found.next()?;
    let id = &phone.identifier;
    if found.next().is_some()
        || id.len() != 36
        || !id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        || phone
            .connection_properties
            .as_ref()?
            .pairing_state
            .as_deref()
            != Some("paired")
        || devices
            .iter()
            .filter(|d| d.identifier.eq_ignore_ascii_case(id))
            .count()
            != 1
        || devices.iter().any(|d| {
            d.device_properties
                .as_ref()
                .and_then(|p| p.name.as_deref())
                .is_some_and(|v| v.eq_ignore_ascii_case(id))
        })
    {
        return None;
    }
    Some(id.clone())
}

fn confirmed(data: &[u8], bundle: &str) -> bool {
    result::<Receipt>(data).is_some_and(|r| matches!(r.apps.as_slice(), [app] if app.id==bundle))
}

fn xcrun(args: &[&str]) -> Command {
    let mut cmd = Command::new(XCRUN);
    cmd.args(args).stdin(Stdio::null()).stderr(Stdio::null());
    for (key, _) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"DEVKEY_") {
            cmd.env_remove(key);
        }
    }
    cmd
}

// Each file is created by Xcode within this invocation's private build
// directory. Clean up even when devicectl reports an error.
fn report(mut cmd: Command, path: &Path) -> Result<Vec<u8>> {
    ensure!(!path.try_exists()?, "unexpected report");
    let status = cmd
        .arg("--json-output")
        .arg(path)
        .stdout(Stdio::null())
        .status();
    let bytes = (|| -> Result<_> {
        ensure!(status?.success(), "devicectl failed");
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file() && meta.len() <= 4 * 1024 * 1024,
            "unexpected report"
        );
        Ok(fs::read(path)?)
    })();
    if path.try_exists()? {
        fs::remove_file(path)?;
    }
    bytes
}

fn resolve(dir: &Path, udid: &str) -> Result<String> {
    let raw = output(&mut xcrun(&["xcdevice", "list", "--timeout", "5"])).context(TARGET)?;
    ensure!(
        preflight::connected(std::str::from_utf8(&raw)?, udid),
        TARGET
    );
    let data = report(
        xcrun(&["devicectl", "list", "devices", "--timeout", "30"]),
        &dir.join("phones.json"),
    )
    .context(TARGET)?;
    unique_phone(&data, udid).context(TARGET)
}

fn hash(app: &Path) -> Result<Vec<u8>> {
    let mut file = fs::File::open(app.join("DevKey"))?;
    let mut h = Sha256::new();
    io::copy(&mut file, &mut h)?;
    Ok(h.finalize().to_vec())
}

fn install_command(id: &str, app: &Path) -> Command {
    let mut cmd = xcrun(&[
        "devicectl",
        "device",
        "install",
        "app",
        "--device",
        id,
        "--timeout",
        "120",
    ]);
    cmd.arg(app);
    cmd
}

fn perform(
    expected: &str,
    input: impl BufRead,
    start: Instant,
    recheck: impl FnOnce() -> Result<()>,
    install: impl FnOnce() -> Result<Vec<u8>>,
    bundle: &str,
) -> Result<()> {
    let mut answer = String::new();
    input.take(64).read_line(&mut answer)?;
    let line = answer
        .strip_suffix('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    ensure!(
        line == Some(expected) && start.elapsed() < Duration::from_secs(120),
        "installation cancelled"
    );
    recheck()?;
    ensure!(
        start.elapsed() < Duration::from_secs(120),
        "installation confirmation expired"
    );
    let receipt = install().map_err(|_| anyhow::anyhow!(UNCERTAIN))?;
    ensure!(confirmed(&receipt, bundle), UNCERTAIN);
    Ok(())
}

pub(crate) fn build_and_install(
    root: &Path,
    dir: &Path,
    device: Device,
    prior: Option<&Path>,
) -> Result<()> {
    let udid = target(&device)?;
    let previous = prior.map(|p| upgrade::read(p, &device)).transpose()?;
    let selected = resolve(dir, udid)?;
    let build_id = package(root, dir, Some(&device))?.context(CHANGED)?;
    let app = dir.join("verify/Payload/DevKey.app");
    let verified = hash(&app)?;
    let bundle = &device.settings.id;
    let suffix = &udid[udid.len() - 6..];
    let expected = if let Some(old) = &previous {
        ensure!(old.marker != build_id, CHANGED);
        eprintln!(
            "将升级 {bundle}，设备标识末六位 {suffix}。请在 Xcode 核对目标。120 秒内输入 UPGRADE、一个空格和手机当前显示的完整旧开发包编号（含连字符）。"
        );
        format!("UPGRADE {}", old.marker)
    } else {
        eprintln!(
            "将安装 {bundle}，设备标识末六位 {suffix}。可能覆盖原应用，已有配对请取消并改用 ios-upgrade。请在 Xcode 核对目标，120 秒内输入 INSTALL 确认。"
        );
        "INSTALL".into()
    };
    io::stderr().flush()?;
    perform(
        &expected,
        io::stdin().lock(),
        Instant::now(),
        || {
            ensure!(
                Device::load(root)? == device
                    && prior.map(|p| upgrade::read(p, &device)).transpose()? == previous
                    && resolve(dir, udid)? == selected,
                CHANGED
            );
            ensure!(
                fs::canonicalize(&app)? == app
                    && fs::read(app.join("embedded.mobileprovision"))? == device.profile,
                CHANGED
            );
            verify(&app)?;
            verify_build_id(&app, Some(&build_id)).context(CHANGED)?;
            ensure!(
                hash(&app)? == verified && SystemTime::now() < device.plan.expires,
                CHANGED
            );
            Ok(())
        },
        || {
            report(
                install_command(&selected, &app),
                &dir.join("installed.json"),
            )
        },
        bundle,
    )?;
    println!(
        "Xcode confirmed installation of {bundle}. Compare the development build ID in DevKey on this iPhone before pairing."
    );
    Ok(())
}

#[cfg(test)]
mod tests;
