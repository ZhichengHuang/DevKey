use super::*;
use serde_json::{Value as Json, json};

const UDID: &str = "00008110-aBcDeF1234567890";
const CORE: &str = "894ee03d-43a7-4250-bf71-d89f7f56289a";
const BUNDLE: &str = "org.example.devkey";

fn phone() -> Json {
    json!({"identifier":CORE,"hardwareProperties":{"udid":UDID.to_uppercase()},
           "connectionProperties":{"pairingState":"paired"},"deviceProperties":{"name":"PRIVATE"}})
}

fn reply(value: Json) -> Vec<u8> {
    serde_json::to_vec(&json!({"info":{"outcome":"success"},"result":value})).unwrap()
}

#[test]
fn core_device_requires_unique_paired_udid_and_unambiguous_identifier() {
    let find = |phones: Json| unique_phone(&reply(json!({"devices":phones})), UDID);
    let other = json!({"identifier":"12345678-1234-1234-1234-123456789012"});
    assert_eq!(find(json!([other, phone()])).as_deref(), Some(CORE));
    assert!(find(json!([phone(), phone()])).is_none());
    assert!(find(json!([phone(),{"identifier":CORE.to_uppercase()}])).is_none());
    let mut alias = other;
    alias["deviceProperties"] = json!({"name":CORE.to_uppercase()});
    assert!(find(json!([phone(), alias])).is_none());
    for (field, value) in [
        ("identifier", json!("--device")),
        ("identifier", json!(UDID)),
        (
            "hardwareProperties",
            json!({"udid":"00008110-0000000000000000"}),
        ),
        ("connectionProperties", json!({"pairingState":"unpaired"})),
        ("connectionProperties", Json::Null),
    ] {
        let mut bad = phone();
        bad[field] = value;
        assert!(find(json!([bad])).is_none());
    }
}

#[test]
fn only_development_team_and_explicit_phone_are_eligible() {
    let mut d = Device {
        settings: Settings {
            id: BUNDLE.into(),
            identity: "Apple Development: PRIVATE".into(),
            team: Some("TEAM000001".into()),
            device: Some(UDID.into()),
            push: None,
        },
        profile: vec![],
        keychain: crate::signing::Keychain::default(),
        identity: String::new(),
        plan: Plan {
            kind: "development",
            cert: vec![],
            expires: SystemTime::now(),
            rights: Value::Boolean(false),
        },
    };
    assert_eq!(target(&d).unwrap(), UDID);
    for kind in ["store distribution", "ad hoc"] {
        d.plan.kind = kind;
        assert!(target(&d).is_err());
    }
    d.plan.kind = "development";
    d.settings.device = None;
    assert!(target(&d).is_err());
    d.settings.device = Some(UDID.into());
    d.settings.team = None;
    assert!(target(&d).is_err());
}

#[test]
fn install_never_runs_on_cancel_expiry_or_changed_selection() {
    let now = Instant::now();
    for answer in ["", "install\n", "INSTALL", "INSTALL \n", "YES\n"] {
        assert!(
            perform(
                "INSTALL",
                answer.as_bytes(),
                now,
                || panic!(),
                || panic!(),
                BUNDLE
            )
            .is_err()
        );
    }
    if let Some(start) = now.checked_sub(Duration::from_secs(121)) {
        assert!(
            perform(
                "INSTALL",
                &b"INSTALL\n"[..],
                start,
                || panic!(),
                || panic!(),
                BUNDLE
            )
            .is_err()
        );
    }
    assert!(
        perform(
            "INSTALL",
            &b"INSTALL\n"[..],
            now,
            || bail!(CHANGED),
            || panic!(),
            BUNDLE
        )
        .is_err()
    );
}

#[test]
fn install_needs_one_exact_receipt_and_does_not_retry_or_echo_failures() {
    let app = json!({"bundleID":BUNDLE});
    let success = reply(json!({"installedApplications":[app]}));
    let mut calls = 0;
    perform(
        "INSTALL",
        &b"INSTALL\n"[..],
        Instant::now(),
        || Ok(()),
        || {
            calls += 1;
            Ok(success.clone())
        },
        BUNDLE,
    )
    .unwrap();
    assert_eq!(calls, 1);
    for response in [
        Ok(reply(json!({"installedApplications":[]}))),
        Ok(reply(json!({"installedApplications":[app,app]}))),
        Ok(reply(
            json!({"installedApplications":[{"bundleID":"PRIVATE"}]}),
        )),
        Ok(String::from_utf8(success)
            .unwrap()
            .replace("success", "failure")
            .into_bytes()),
        Ok(b"not json PRIVATE".to_vec()),
        Err(anyhow::anyhow!("PRIVATE")),
    ] {
        let mut tries = 0;
        let err = perform(
            "INSTALL",
            &b"INSTALL\n"[..],
            Instant::now(),
            || Ok(()),
            || {
                tries += 1;
                response
            },
            BUNDLE,
        )
        .unwrap_err();
        assert_eq!(tries, 1);
        assert_eq!(format!("{err:#}"), UNCERTAIN);
    }
}

#[test]
fn command_pins_core_device_and_uses_one_app_argument() {
    let path = Path::new("/private/folder with spaces/verify/Payload/DevKey.app");
    let cmd = install_command(CORE, path);
    assert_eq!(cmd.get_program(), XCRUN);
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        [
            "devicectl",
            "device",
            "install",
            "app",
            "--device",
            CORE,
            "--timeout",
            "120",
            path.to_str().unwrap()
        ]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn xcode_exposes_install_and_inventory_commands_without_accessing_a_phone() -> Result<()> {
    if env::var("GITHUB_ACTIONS").as_deref() == Ok("true") {
        for args in [
            &["devicectl", "list", "devices", "--help"][..],
            &["devicectl", "device", "install", "app", "--help"][..],
        ] {
            let help = output(&mut xcrun(args))?;
            let text = std::str::from_utf8(&help)?;
            assert!(text.contains("--json-output") && text.contains("--timeout"));
            if args.contains(&"install") {
                assert!(text.contains("--device"));
            }
        }
    }
    Ok(())
}

#[test]
fn core_device_reports_are_private_ephemeral_and_never_silently_replaced() -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let tmp = env::temp_dir().join(format!(
        "devkey-device-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&tmp)?;
    let file = tmp.join("phones.json");
    let fake = |status: &str| {
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            r#"test "$2" = --json-output || exit 2
printf '%s' 'PRIVATE' > "$3"
exit "$1""#,
            "devkey-test",
            status,
        ]);
        cmd
    };
    assert_eq!(report(fake("0"), &file)?, b"PRIVATE");
    assert!(!file.try_exists()?);
    assert!(report(fake("1"), &file).is_err());
    assert!(!file.try_exists()?);
    fs::write(&file, b"original")?;
    assert!(report(fake("0"), &file).is_err());
    assert_eq!(fs::read(&file)?, b"original");
    fs::remove_file(file)?;
    fs::remove_dir(tmp)?;
    Ok(())
}
