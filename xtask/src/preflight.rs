//! Read-only Apple build and device checks. Never serialize environment
//! values, subprocess output, device names, signing labels or local paths.
use crate::{
    distribution, ios,
    signing::{self, QueryIssue, State},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::Path,
    process::{Command, Stdio},
};

// Compilation and packaging have no need for DevKey signing settings.
// Keep toolchain variables (PATH, SDKROOT, Cargo profiles) unchanged.
pub(crate) fn tool(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    for (key, _) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"DEVKEY_") {
            cmd.env_remove(key);
        }
    }
    cmd.stdin(Stdio::null());
    cmd
}

fn probe(bin: &str, args: &[&str]) -> Option<String> {
    let out = tool(bin).args(args).stderr(Stdio::null()).output().ok()?;
    if !out.status.success() || out.stdout.len() > 4 * 1024 * 1024 {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().into())
}

fn installed(target: &str) -> bool {
    let Some(path) = probe("rustc", &["--print", "target-libdir", "--target", target]) else {
        return false;
    };
    Path::new(&path).is_absolute()
        && fs::read_dir(path).is_ok_and(|items| {
            items.flatten().any(|file| {
                let name = file.file_name();
                let s = name.to_string_lossy();
                s.starts_with("libstd-") && s.ends_with(".rlib") && file.path().is_file()
            })
        })
}

fn modern_macos(s: &str) -> bool {
    let mut parts = s.split('.');
    let Some(major) = parts.next().and_then(|v| v.parse::<u16>().ok()) else {
        return false;
    };
    major >= 14
        && parts.next().is_some_and(|p| p.parse::<u16>().is_ok())
        && parts.all(|p| p.parse::<u16>().is_ok())
}
pub(crate) fn native_shell() -> bool {
    probe("nsh", &["--version"]).is_some_and(|s| nsh(&s))
}

fn nsh(s: &str) -> bool {
    let mut words = s.split_ascii_whitespace();
    words.next() == Some("nsh") && words.next() == Some("0.9.0")
}
pub(crate) fn udid(s: &str) -> bool {
    (s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        || (s.len() == 25
            && s.as_bytes()[8] == b'-'
            && s.bytes()
                .enumerate()
                .all(|(i, b)| i == 8 || b.is_ascii_hexdigit()))
}
pub(crate) fn connected(raw: &str, expected: &str) -> bool {
    if !udid(expected) {
        return false;
    }
    let Ok(Value::Array(devices)) = serde_json::from_str(raw) else {
        return false;
    };
    let mut matches = devices.iter().filter(|d| {
        d["identifier"]
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(expected))
    });
    let Some(device) = matches.next() else {
        return false;
    };
    matches.next().is_none()
        && device["available"] == true
        && device["simulator"] == false
        && device["platform"] == "com.apple.platform.iphoneos"
        && device["modelCode"]
            .as_str()
            .is_some_and(|model| model.starts_with("iPhone"))
        && device["error"].is_null()
}
fn simulator(raw: &str) -> bool {
    let Ok(data) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    data["devices"].as_object().is_some_and(|sets| {
        sets.iter().any(|(runtime, devices)| {
            runtime.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-")
                && devices.as_array().is_some_and(|items| {
                    items.iter().any(|d| {
                        d["isAvailable"] == true
                            && d["deviceTypeIdentifier"].as_str().is_some_and(|t| {
                                t.starts_with("com.apple.CoreSimulator.SimDeviceType.iPhone-")
                            })
                    })
                })
        })
    })
}

fn developer_id() -> Result<bool> {
    let team = distribution::expected_team()?;
    let name = distribution::identity(&team)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("project root")?;
    signing::Keychain::configured(root)?.identity(&name)?;
    Ok(true)
}

fn action(issue: &QueryIssue) -> &'static str {
    match issue {
        QueryIssue::Locked => {
            "复查时独立签名钥匙串已锁定。请用构建用户在「钥匙串访问」中解锁该文件后重新预检。"
        }
        QueryIssue::InteractionBlocked => {
            "签名身份查询受系统交互限制。请在原构建账户的桌面核对钥匙串访问条件和待确认提示，暂勿重试。"
        }
        QueryIssue::Cancelled => "签名身份查询已取消。请停止本轮操作，由本人确认是否重新预检。",
        QueryIssue::IdentityTimeout => {
            "签名身份查询超时。请检查构建用户的原桌面和钥匙串提示，再重新预检。"
        }
        QueryIssue::ProfileTimeout => {
            "描述文件解析超时。请核对本地描述文件是否完整可读和系统工具是否可用。"
        }
        QueryIssue::Oversize => {
            "签名查询输出超限。请核对描述文件大小和证书查找范围，不要截断结果。"
        }
        QueryIssue::Incomplete => "签名查询输出不完整。请检查系统工具是否正常结束，再重新预检。",
    }
}

fn report(
    target: &str,
    apple: bool,
    selection: State,
    mut test: impl FnMut(&str) -> Result<bool>,
) -> Result<Value> {
    ensure!(
        matches!(target, "preview" | "release" | "simulator" | "iphone"),
        "expected preview, simulator, iphone or release"
    );
    let mut checks = Vec::new();
    let mut add = |id: &str, ok: bool, fix: &str| {
        let mut entry = json!({"check":id,"passed":ok});
        if !ok {
            entry["action"] = json!(fix);
        }
        checks.push(entry);
    };
    add(
        "apple-silicon",
        apple,
        "请在 Apple Silicon Mac 的原生 arm64 终端运行。",
    );
    if apple {
        let signed = matches!(target, "iphone" | "release");
        let check_identity = matches!(selection, State::NotSelected | State::Unlocked);
        if signed && selection != State::NotSelected {
            add(
                "signing-keychain",
                check_identity,
                match selection {
                    State::Locked => {
                        "独立签名钥匙串已锁定。请用构建用户在「钥匙串访问」中解锁该文件后重新预检。"
                    }
                    State::Invalid => {
                        "核对 DEVKEY_SIGNING_KEYCHAIN 指向的文件、归属和权限。请勿在构建中途更换文件。"
                    }
                    _ => "无法确认所选文件钥匙串的状态。请在构建用户会话中检查该文件是否可用。",
                },
            );
        }
        let mut check = |id: &str, fix: &str| {
            if check_identity || !matches!(id, "developer-id" | "development") {
                match test(id) {
                    Ok(passed) => add(id, passed, fix),
                    Err(error) => {
                        let hint = error.downcast_ref::<QueryIssue>().map(action);
                        add(id, false, hint.unwrap_or(fix));
                    }
                }
            }
        };
        check("macos", "需要 macOS 14 或以上版本。");
        check(
            "xcode",
            "在 Xcode 中选择完整的开发工具，完成首次启动并核对 xcodebuild -version。",
        );
        check("sdk", "检查所选 Xcode 是否安装了目标平台的 SDK。");
        check(
            "rust-target",
            "按 docs/apple.md 为当前 Rust 工具链安装目标平台的标准库。",
        );
        if matches!(target, "simulator" | "iphone") {
            check("native-shell", "核对 PATH 中的 nsh，需 0.9.0 版。");
        }
        match target {
            "simulator" => check(
                "iphone-simulator",
                "在 Xcode 安装 iOS 模拟器运行时，并创建可用的 iPhone 模拟器。",
            ),
            "iphone" => {
                check("team", "核对 DEVKEY_APPLE_TEAM_ID。");
                check(
                    "udid",
                    "从 Xcode 复制真机 Identifier 并在本机设置 DEVKEY_IOS_UDID。",
                );
                check(
                    "development",
                    "核对 DEVKEY_IOS_ID、DEVKEY_IOS_IDENTITY 和 DEVKEY_IOS_PROFILE 及可选的 DEVKEY_SIGNING_KEYCHAIN，运行 ios-check 查看详细原因。",
                );
                check(
                    "connected",
                    "连接并解锁指定的 iPhone，检查信任关系和开发者模式，在 Xcode 设备窗口核实设备可用。",
                );
            }
            "release" => {
                check("team", "核对 DEVKEY_APPLE_TEAM_ID。");
                check(
                    "developer-id",
                    "核对 DEVKEY_MAC_IDENTITY 以及所选钥匙串中的唯一有效 Developer ID Application 身份和私钥。使用独立钥匙串时检查 DEVKEY_SIGNING_KEYCHAIN。",
                );
                check(
                    "notary-tools",
                    "核对当前 Xcode 能找到 notarytool 和 stapler。",
                );
            }
            _ => (),
        }
    }
    let passed = checks.iter().all(|entry| entry["passed"] == true);
    let mut value = json!({"schema":1,"target":target,"passed":passed,"checks":checks,
        "scope":"仅检查本机构建条件。没有执行签名、公证、安装、配对或网络变更。"});
    if passed {
        value["next"] = json!(match target {
            "preview" => "mac",
            "release" => "mac-release",
            "simulator" => "ios-simulator",
            "iphone" => "ios",
            _ => unreachable!(),
        });
    }
    Ok(value)
}

pub fn check(target: &str) -> Result<Value> {
    let (sdk, triple) = match target {
        "simulator" => ("iphonesimulator", "aarch64-apple-ios-sim"),
        "iphone" => ("iphoneos", "aarch64-apple-ios"),
        _ => ("macosx", crate::TARGET),
    };
    let xcrun = |args: &[&str]| probe("/usr/bin/xcrun", args);
    let device = env::var("DEVKEY_IOS_UDID").unwrap_or_default();
    let apple = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let selection = if apple && matches!(target, "iphone" | "release") {
        signing::selected(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
    } else {
        State::NotSelected
    };
    report(target, apple, selection, |id| {
        Ok(match id {
            "macos" => {
                probe("/usr/bin/sw_vers", &["-productVersion"]).is_some_and(|s| modern_macos(&s))
            }
            "xcode" => {
                probe("/usr/bin/xcodebuild", &["-version"]).is_some_and(|s| s.starts_with("Xcode "))
            }
            "sdk" => {
                xcrun(&["--sdk", sdk, "--show-sdk-path"]).is_some_and(|p| Path::new(&p).is_dir())
            }
            "rust-target" => installed(triple),
            "native-shell" => native_shell(),
            "iphone-simulator" => xcrun(&["simctl", "list", "devices", "available", "-j"])
                .is_some_and(|s| simulator(&s)),
            "team" => distribution::expected_team().is_ok(),
            "udid" => udid(&device),
            "development" => {
                distribution::expected_team().is_ok()
                    && udid(&device)
                    && ios::Device::development_ready(
                        &Path::new(env!("CARGO_MANIFEST_DIR"))
                            .parent()
                            .context("project root")?
                            .canonicalize()?,
                    )?
            }
            "connected" => {
                udid(&device)
                    && xcrun(&["xcdevice", "list", "--timeout", "5"])
                        .is_some_and(|s| connected(&s, &device))
            }
            "developer-id" => developer_id()?,
            "notary-tools" => ["notarytool", "stapler"]
                .iter()
                .all(|bin| xcrun(&["--find", bin]).is_some_and(|p| Path::new(&p).is_file())),
            _ => false,
        })
    })
}

#[cfg(test)]
mod tests;
