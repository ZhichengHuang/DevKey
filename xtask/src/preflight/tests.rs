use super::*;

const TARGET: &str = "00008110-aBcDeF1234567890";
fn phone() -> Value {
    json!({
        "identifier":TARGET.to_uppercase(),"platform":"com.apple.platform.iphoneos",
        "simulator":false,"available":true,"modelCode":"iPhone16,2",
        "name":"Private device name","interface":"usb"
    })
}

#[test]
fn require_one_available_physical_iphone_with_exact_identifier() {
    let real = phone();
    assert!(connected(&json!([real]).to_string(), TARGET));
    assert!(udid(&"b".repeat(40)));
    for device in [
        "",
        "00008110-zzzzzzzzzzzzzzzz",
        "00008110-1234567890abcdef0",
        "00008110_1234567890abcdef",
        "AABBCCDD-ABCD-1234-9000-111111111111",
    ] {
        assert!(!udid(device));
        assert!(!connected(&json!([real]).to_string(), device));
    }
    for (field, wrong) in [
        ("identifier", json!("00008110-0000000000000001")),
        ("available", json!(false)),
        ("simulator", json!(true)),
        ("simulator", Value::Null),
        ("platform", json!("com.apple.platform.iphonesimulator")),
        ("modelCode", json!("iPad14,1")),
        ("error", json!({"description":"unpaired"})),
    ] {
        let mut other = real.clone();
        other[field] = wrong;
        assert!(!connected(&json!([other]).to_string(), TARGET), "{field}");
    }
    for invalid in ["bad json", "[]", "{}", &json!([real, real]).to_string()] {
        assert!(!connected(invalid, TARGET));
    }
}

#[test]
fn simulator_requires_available_iphone_type_and_ios_runtime() {
    let device = json!({"name":"Renamed","deviceTypeIdentifier":"com.apple.CoreSimulator.SimDeviceType.iPhone-17","isAvailable":true});
    let devices = |os: &str, d: &Value| {
        json!({"devices":{(format!("com.apple.CoreSimulator.SimRuntime.{os}-26-0")):[d]}})
            .to_string()
    };
    assert!(simulator(&devices("iOS", &device)));
    assert!(!simulator(&devices("watchOS", &device)));
    let mut invalid = device.clone();
    invalid["isAvailable"] = json!(false);
    assert!(!simulator(&devices("iOS", &invalid)));
    invalid["isAvailable"] = json!(true);
    invalid["name"] = json!("iPhone");
    invalid["deviceTypeIdentifier"] = json!("com.apple.CoreSimulator.SimDeviceType.iPad-Pro");
    assert!(!simulator(&devices("iOS", &invalid)));
    assert!(!simulator("{}"));
}

#[test]
fn checks_each_target_independently_without_disclosing_device_data() -> Result<()> {
    for (target, next, extra) in [
        ("preview", "mac", vec![]),
        (
            "simulator",
            "ios-simulator",
            vec!["native-shell", "iphone-simulator"],
        ),
        (
            "iphone",
            "ios",
            vec!["native-shell", "team", "udid", "development", "connected"],
        ),
        (
            "release",
            "mac-release",
            vec!["team", "developer-id", "notary-tools"],
        ),
    ] {
        let mut required = vec!["macos", "xcode", "sdk", "rust-target"];
        required.extend(extra);
        let mut calls = Vec::new();
        let ok = report(target, true, State::NotSelected, |id| {
            calls.push(id.to_owned());
            Ok(id != "connected" || connected(&json!([phone()]).to_string(), TARGET))
        })?;
        assert_eq!(ok["passed"], true);
        assert_eq!(ok["next"], next);
        assert_eq!(calls, required);
        let text = ok.to_string();
        for hidden in [
            TARGET,
            &TARGET.to_uppercase(),
            "Private device name",
            "iPhone16,2",
            "/Users/",
        ] {
            assert!(!text.contains(hidden));
        }
        for failed in &required {
            let blocked = report(target, true, State::NotSelected, |c| Ok(c != *failed))?;
            assert_eq!(blocked["passed"], false);
            assert!(blocked.get("next").is_none());
            let errors = blocked["checks"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["passed"] == false)
                .collect::<Vec<_>>();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0]["check"], *failed);
            assert!(errors[0]["action"].as_str().is_some_and(|s| !s.is_empty()));
        }
        let unsupported = report(target, false, State::NotSelected, |_| unreachable!())?;
        assert_eq!(unsupported["passed"], false);
        assert!(unsupported.get("next").is_none());
        assert_eq!(unsupported["checks"].as_array().unwrap().len(), 1);
    }
    assert!(report("mac-notarize", true, State::NotSelected, |_| unreachable!()).is_err());
    Ok(())
}

#[test]
fn toolchain_versions_match_build_inputs() {
    assert!(nsh("nsh 0.9.0 (24aaed6)"));
    assert!(nsh("nsh 0.9.0"));
    for bad in ["nsh 0.9.01", "nsh 0.9.0-rc", "0.9.0", "nsh 0.8.0"] {
        assert!(!nsh(bad));
    }
    for version in ["14.0", "15.7.3", "26.1"] {
        assert!(modern_macos(version));
    }
    for bad in ["13.9", "14", "14.", "invalid", "14.0.x"] {
        assert!(!modern_macos(bad));
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn hosted_apple_silicon_runner_passes_preview_preflight() -> Result<()> {
    // Exercise the real SDK on the project's CI build host only. Users
    // with a partial Xcode installation can still run the fixture tests.
    if env::var("GITHUB_ACTIONS").as_deref() == Ok("true") {
        let preview = check("preview")?;
        assert_eq!(preview["passed"], true, "{preview}");
    }
    Ok(())
}

#[test]
fn selected_keychain_blocks_identity_checks_only_for_signed_targets() -> Result<()> {
    for target in ["iphone", "release", "preview", "simulator"] {
        for state in [
            State::Unlocked,
            State::Locked,
            State::Invalid,
            State::Unavailable,
        ] {
            let mut identity = false;
            let result = report(target, true, state, |id| {
                identity |= matches!(id, "development" | "developer-id");
                Ok(true)
            })?;
            let signed = matches!(target, "iphone" | "release");
            let passes = !signed || state == State::Unlocked;
            assert_eq!(result["passed"], passes);
            assert_eq!(result.get("next").is_some(), passes);
            assert_eq!(identity, signed && passes);
            let entry = result["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["check"] == "signing-keychain");
            assert_eq!(entry.is_some(), signed);
            if !passes {
                let message = entry.unwrap()["action"].as_str().unwrap();
                assert_eq!(message.contains("已锁定"), state == State::Locked);
            }
        }
    }
    Ok(())
}

#[test]
fn signing_query_hints_are_typed_and_never_publish_tool_text() -> Result<()> {
    for (target, id) in [("release", "developer-id"), ("iphone", "development")] {
        for (cause, expected) in [
            (Some(QueryIssue::Locked), "已锁定"),
            (Some(QueryIssue::InteractionBlocked), "系统交互限制"),
            (Some(QueryIssue::Cancelled), "身份查询已取消"),
            (Some(QueryIssue::IdentityTimeout), "身份查询超时"),
            (Some(QueryIssue::ProfileTimeout), "描述文件解析超时"),
            (Some(QueryIssue::Oversize), "输出超限"),
            (Some(QueryIssue::Incomplete), "输出不完整"),
            (
                None,
                if target == "release" {
                    "DEVKEY_MAC_IDENTITY"
                } else {
                    "DEVKEY_IOS_PROFILE"
                },
            ),
        ] {
            let report = report(target, true, State::Unlocked, |check| {
                if check != id {
                    return Ok(true);
                }
                let raw = "PRIVATE_TEST signing identity lookup timed out /Users/private-test";
                Err(match cause {
                    Some(issue) => anyhow::Error::new(issue).context(raw),
                    None => anyhow::anyhow!(raw),
                })
            })?;
            assert_eq!(report["passed"], false);
            assert!(report.get("next").is_none());
            let failed = report["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["check"] == id)
                .unwrap();
            assert_eq!(failed["passed"], false);
            assert!(failed["action"].as_str().unwrap().contains(expected));
            assert!(!report.to_string().contains("PRIVATE_TEST"));
            assert!(!report.to_string().contains("/Users/"));
        }
    }
    Ok(())
}
