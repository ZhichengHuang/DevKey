// Exercise the public command without credentials or a connected phone.
use serde_json::Value;
use std::process::Command;

#[test]
fn blocked_preflight_is_machine_readable_private_and_never_builds() {
    let exe = env!("CARGO_BIN_EXE_devkey-xtask");
    for mode in ["iphone", "release"] {
        let out = Command::new(exe)
            .args(["preflight", mode])
            .env("DEVKEY_IOS_UDID", "not-a-device-private-test")
            .env(
                "DEVKEY_IOS_PROFILE",
                "/Users/private-test/Documents/test.mobileprovision",
            )
            .env(
                "DEVKEY_SIGNING_KEYCHAIN",
                "/Users/private-test/Build.keychain-db",
            )
            .env("DEVKEY_IOS_IDENTITY", "Apple Development: private-test")
            .env(
                "DEVKEY_MAC_IDENTITY",
                "Developer ID Application: private-test",
            )
            .env_remove("DEVKEY_APPLE_TEAM_ID")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stderr.is_empty());
        let raw = String::from_utf8(out.stdout).unwrap();
        assert!(!raw.contains("private-test"));
        let data: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(data["schema"], 1);
        assert_eq!(data["target"], mode);
        assert_eq!(data["passed"], false);
        assert!(data.get("next").is_none());
        assert!(
            data["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["passed"] == false && v["action"].is_string())
        );
    }
    for args in [
        &["preflight", "mac-notarize"][..],
        &["preflight", "preview", "private-test"],
        &["preflight"],
    ] {
        let out = Command::new(exe).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("private-test"));
    }
}

#[test]
fn ios_install_rejects_external_inputs_and_noninteractive_use_before_building() {
    let exe = env!("CARGO_BIN_EXE_devkey-xtask");
    for args in [
        &["ios-install"][..],
        &["ios-install", "private-test.ipa"],
        &["ios-install", "--yes"],
        &["ios-upgrade"],
        &["ios-upgrade", "private-test"],
        &["ios-upgrade", "private-test", "--yes"],
    ] {
        let out = Command::new(exe)
            .args(args)
            .env("DEVKEY_IOS_UDID", "private-test")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(!error.contains("private-test"));
        assert!(
            error.contains("unexpected arguments")
                || error.contains("previous development build directory")
                || error.contains("interactive Mac terminal")
                || error.contains("require a Mac")
        );
    }
}

#[test]
fn installed_check_never_accepts_an_alternate_app_or_exposes_invalid_inputs() {
    let exe = env!("CARGO_BIN_EXE_devkey-xtask");
    for (args, team) in [
        (
            &["mac-installed-check", "/tmp/private-test/DevKey.app"][..],
            "TESTTEAM01",
        ),
        (
            &["mac-installed-check", "--skip-signature"][..],
            "TESTTEAM01",
        ),
        (&["mac-installed-check"][..], "private-test"),
        (&["mac-installed-check"][..], "TESTTEAM01"),
    ] {
        let out = Command::new(exe)
            .args(args)
            .env("DEVKEY_APPLE_TEAM_ID", team)
            .env("DEVKEY_BUNDLE_SHA256", "private-test")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(!error.contains("private-test"));
        if args.len() > 1 {
            assert!(error.contains("unexpected arguments"));
        } else if cfg!(target_os = "macos") {
            assert!(error.contains("team ID") || error.contains("DEVKEY_BUNDLE_SHA256"));
        } else {
            assert!(error.contains("require a Mac"));
        }
    }
}

#[test]
fn notary_status_refuses_missing_and_extra_arguments_before_apple_calls() {
    for (args, message) in [
        (&["mac-notary-status"][..], "provide the path"),
        (
            &["mac-notary-status", "private-test.app", "--submit"],
            "unexpected arguments",
        ),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_devkey-xtask"))
            .args(args)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.contains(message) && !err.contains("private-test"));
    }
}

#[test]
fn signing_status_rejects_inline_paths_and_never_prints_file_names() {
    let exe = env!("CARGO_BIN_EXE_devkey-xtask");
    let marker = "PRIVATE_CHAIN_NAME";
    let out = Command::new(exe)
        .args(["signing-status", marker])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&out.stderr).contains(marker));
    let out = Command::new(exe)
        .arg("signing-status")
        .env("DEVKEY_SIGNING_KEYCHAIN", marker)
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stderr).contains(marker));
    if cfg!(target_os = "macos") {
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stderr.is_empty());
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"signingKeychain":"invalid","signingTested":false})
        );
    } else {
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn prebuild_refuses_unknown_targets_and_external_app_or_command_arguments() {
    let exe = env!("CARGO_BIN_EXE_devkey-xtask");
    for args in [
        &["prebuild"][..],
        &["prebuild", "mac-release"],
        &["prebuild", "ios-install"],
        &["prebuild", "mac", "/tmp/private-test.app"],
        &["prebuild", "iphone", "--sign", "private-test"],
        &["prebuild", "iphone", "--run"],
        &["prebuild", "private-test"],
    ] {
        let out = Command::new(exe)
            .args(args)
            .env("PATH", "")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains("expected mac or iphone") || error.contains("unexpected arguments"));
        assert!(!error.contains("private-test"));
    }
}

#[test]
fn preview_install_refuses_external_inputs_and_redirected_homes() {
    let exe = env!("CARGO_BIN_EXE_devkey-xtask");
    for args in [
        &["mac-preview-install", "/tmp/private-test/DevKey.app"][..],
        &["mac-preview-installed-check"],
        &["mac-preview-installed-check", "private-test"],
        &[
            "mac-preview-installed-check",
            &"a".repeat(64),
            "private-test",
        ],
        &["mac-preview-retire"],
        &["mac-preview-retire", "private-test"],
        &["mac-preview-retire", &"b".repeat(64), "private-test"],
        &["mac-preview-restore"],
        &["mac-preview-restore", "../private-test"],
        &["mac-preview-restore", &"c".repeat(64), "private-test"],
        &["mac-preview-install"],
    ] {
        let out = Command::new(exe)
            .args(args)
            .env("HOME", "/tmp/nonexistent-devkey-private-test")
            .env("DEVKEY_HOME", "/tmp/private-test")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("private-test"));
    }
}

#[test]
fn package_wait_is_explicit_and_excludes_install_and_upload() {
    let exe = env!("CARGO_BIN_EXE_devkey-xtask");
    for args in [
        &["mac", "--wait-keychain"][..],
        &["mac", "--wait-desktop"],
        &["ios-simulator", "--wait-desktop"],
        &["ios-install", "--wait-desktop"],
        &["ios-check", "--wait-desktop"],
        &["ios-upgrade", "--wait-desktop"],
        &["ios-upgrade", "private-test", "--wait-desktop"],
        &["mac-notarize", "--wait-desktop"],
        &["mac-notarize", "private-test", "--wait-desktop"],
        &["mac-release", "--wait-desktop", "--wait-keychain"],
        &["ios", "--wait-keychain", "--wait-desktop"],
        &["ios", "--wait-desktop", "--wait-desktop"],
        &["ios-simulator", "--wait-keychain"],
        &["ios-check", "--wait-keychain"],
        &["ios-install", "--wait-keychain"],
        &["ios-upgrade", "--wait-keychain"],
        &["ios-upgrade", "private-test", "--wait-keychain"],
        &["mac-notarize", "--wait-keychain"],
        &["mac-notarize", "private-test", "--wait-keychain"],
        &["mac-release", "--wait-keychain", "--wait-keychain"],
        &["ios", "--wait-keychain", "private-test"],
    ] {
        let out = Command::new(exe)
            .args(args)
            .env("PATH", "")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(
            error.contains("unexpected arguments") && !error.contains("private-test"),
            "{args:?}"
        );
    }
    for (command, flag) in [
        ("mac-release", "--wait-keychain"),
        ("ios", "--wait-keychain"),
        ("mac-release", "--wait-desktop"),
        ("ios", "--wait-desktop"),
    ] {
        let out = Command::new(exe)
            .args([command, flag])
            .env("PATH", "")
            .env_remove("DEVKEY_SIGNING_KEYCHAIN")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty());
        let error = String::from_utf8(out.stderr).unwrap();
        let expected = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "requires an explicit DEVKEY_SIGNING_KEYCHAIN"
        } else if cfg!(target_os = "macos") {
            "requires Apple Silicon"
        } else {
            "Apple builds require a Mac"
        };
        assert!(error.contains(expected), "{command}: {error}");
    }
}
