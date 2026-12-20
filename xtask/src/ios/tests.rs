use super::*;
use std::time::{Duration, UNIX_EPOCH};

fn array(s: &str) -> Value {
    Value::Array(vec![s.into()])
}
const ID: &str = "org.example.devkey";
const LABEL: &str = "Apple Development: Example (PERSONAL01)";
const APP: &str = "PREFIX0001.org.example.devkey";
fn fingerprint() -> String {
    format!("{:X}", Sha1::digest(b"test leaf"))
}
fn at(s: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(s)
}

fn sample() -> (Settings, Dictionary) {
    let settings = Settings {
        id: ID.into(),
        identity: LABEL.into(),
        team: Some("TEAM000001".into()),
        device: Some("A1-B2".into()),
        push: None,
    };
    let mut grant = Dictionary::new();
    grant.insert(TEAM.into(), "TEAM000001".into());
    grant.insert(APP_ID.into(), APP.into());
    grant.insert(
        GROUPS.into(),
        Value::Array(vec!["PREFIX0001.*".into(), "com.apple.token".into()]),
    );
    grant.insert(DEBUG.into(), true.into());
    grant.insert("aps-environment".into(), "development".into());
    let mut p = Dictionary::new();
    p.insert("Platform".into(), array("iOS"));
    p.insert("TeamIdentifier".into(), array("TEAM000001"));
    p.insert("ApplicationIdentifierPrefix".into(), array("PREFIX0001"));
    p.insert("CreationDate".into(), Value::Date(at(100).into()));
    p.insert("ExpirationDate".into(), Value::Date(at(200).into()));
    p.insert(
        "DeveloperCertificates".into(),
        Value::Array(vec![
            Value::Data(b"other".to_vec()),
            Value::Data(b"test leaf".to_vec()),
        ]),
    );
    p.insert("ProvisionedDevices".into(), array("a1-b2"));
    p.insert("Entitlements".into(), Value::Dictionary(grant));
    (settings, p)
}
fn grant(p: &mut Dictionary) -> &mut Dictionary {
    p.get_mut("Entitlements")
        .unwrap()
        .as_dictionary_mut()
        .unwrap()
}

#[test]
fn identity_lookup_is_exact_unique_and_valid() {
    let line = format!(" 1) {} \"{LABEL}\"\n", fingerprint());
    let list = format!("{}  1 valid identities found\n", line);
    assert_eq!(select_identity(&list, LABEL).unwrap(), fingerprint());
    assert!(select_identity(&list, "Apple Development: Example").is_err());
    assert!(select_identity(&line.repeat(2), LABEL).is_err());
    assert!(select_identity(&line.replace(&fingerprint(), "123"), LABEL).is_err());
    assert!(select_identity(&line.replace("\n", " (CSSMERR_TP_CERT_EXPIRED)\n"), LABEL).is_err());
}

#[test]
fn explicit_app_uses_own_group_only_and_checks_archived_rights() -> Result<()> {
    let (s, p) = sample();
    let expected = plan(&s, &p, &fingerprint(), at(100))?;
    assert_eq!(expected.kind, "development");
    assert_eq!(expected.cert, b"test leaf");
    let rights = expected.rights.as_dictionary().unwrap();
    assert_eq!(rights.len(), 4);
    assert_eq!(rights[GROUPS], array(APP));
    assert!(!rights.contains_key("aps-environment"));
    let mut bytes = Vec::new();
    expected.rights.to_writer_xml(&mut bytes)?;
    check_rights(&bytes, &expected.rights)?;
    let mut extra = rights.clone();
    extra.insert(GROUPS.into(), array("PREFIX0001.*"));
    bytes.clear();
    Value::Dictionary(extra).to_writer_xml(&mut bytes)?;
    assert!(check_rights(&bytes, &expected.rights).is_err());
    assert!(check_rights(b"[Dict] [Key] get-task-allow [Bool] true", &expected.rights).is_err());
    assert!(check_rights(b"", &expected.rights).is_err());
    Ok(())
}

#[test]
fn rejects_profile_time_team_certificate_target_and_scope_errors() {
    let (mut s, p) = sample();
    let rejected =
        |s: &Settings, p: &Dictionary| assert!(plan(s, p, &fingerprint(), at(101)).is_err());
    assert!(plan(&s, &p, &fingerprint(), at(99)).is_err());
    assert!(plan(&s, &p, &fingerprint(), at(200)).is_err());
    assert!(plan(&s, &p, &"F".repeat(40), at(101)).is_err());
    for (key, bad) in [
        ("TeamIdentifier", array("TEAM000002")),
        ("Platform", array("OSX")),
        ("ProvisionedDevices", array("unknown")),
        ("ProvisionsAllDevices", true.into()),
        ("ProvisionedDevices", Value::Array(vec![])),
        ("DeveloperCertificates", Value::Array(vec![])),
    ] {
        let mut broken = p.clone();
        broken.insert(key.into(), bad);
        rejected(&s, &broken);
    }
    for (key, bad) in [
        (TEAM, "TEAM000002".into()),
        (APP_ID, "PREFIX0001.*".into()),
        (APP_ID, "PREFIX0001.org.example.other".into()),
        (GROUPS, array("PREFIX0001.other")),
        (DEBUG, false.into()),
        (BETA, true.into()),
    ] {
        let mut broken = p.clone();
        grant(&mut broken).insert(key.into(), bad);
        rejected(&s, &broken);
    }
    s.team = Some("TEAM000002".into());
    rejected(&s, &p);
    s.team = None;
    s.id = "bad..id".into();
    rejected(&s, &p);
}

#[test]
fn distinguishes_device_and_store_profiles() -> Result<()> {
    let (mut s, mut p) = sample();
    s.identity = "Apple Distribution: Example (TEAM000001)".into();
    assert!(plan(&s, &p, &fingerprint(), at(100)).is_err());
    grant(&mut p).insert(DEBUG.into(), false.into());
    assert_eq!(plan(&s, &p, &fingerprint(), at(100))?.kind, "ad hoc");
    p.remove("ProvisionedDevices");
    assert!(plan(&s, &p, &fingerprint(), at(100)).is_err());
    s.device = None;
    grant(&mut p).insert(BETA.into(), true.into());
    let store = plan(&s, &p, &fingerprint(), at(100))?;
    assert_eq!(store.kind, "store distribution");
    assert_eq!(
        store.rights.as_dictionary().unwrap()[BETA],
        Value::Boolean(true)
    );
    s.identity = LABEL.into();
    grant(&mut p).insert(DEBUG.into(), true.into());
    grant(&mut p).remove(BETA);
    assert!(plan(&s, &p, &fingerprint(), at(100)).is_err());
    Ok(())
}

#[test]
fn rejects_swapped_platform_wrong_bundle_or_blank_face_id() {
    let mut data = Dictionary::new();
    data.insert("CFBundleSupportedPlatforms".into(), array("iPhoneOS"));
    data.insert("CFBundleIdentifier".into(), ID.into());
    data.insert("CFBundleExecutable".into(), "DevKey".into());
    data.insert("CFBundlePackageType".into(), "APPL".into());
    data.insert("NSFaceIDUsageDescription".into(), "Approval".into());
    assert!(info(&data, ID, true).is_err());
    let handler = |scheme: &str| {
        let mut entry = Dictionary::new();
        entry.insert("CFBundleURLName".into(), ID.into());
        entry.insert("CFBundleURLSchemes".into(), array(scheme));
        Value::Array(vec![Value::Dictionary(entry)])
    };
    data.insert("CFBundleURLTypes".into(), handler("https"));
    assert!(info(&data, ID, true).is_err());
    data.insert("CFBundleURLTypes".into(), handler("devkey-pair"));
    assert!(info(&data, ID, true).is_ok());
    assert!(info(&data, ID, false).is_err());
    assert!(info(&data, "org.example.other", true).is_err());
    data.insert("NSFaceIDUsageDescription".into(), " ".into());
    assert!(info(&data, ID, true).is_err());
}

// Exercise the exact Apple tools in CI with an ad hoc signed, throwaway
// macOS test executable. This is never used as an iPhone app or distributed.
#[cfg(target_os = "macos")]
#[test]
fn apple_archive_round_trip_preserves_signed_entitlements() -> Result<()> {
    let dir = env::temp_dir().join(format!(
        "dk-archive-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&dir)?;
    let contents = dir.join("Payload/DevKey.app/Contents");
    fs::create_dir_all(contents.join("MacOS"))?;
    fs::copy(env::current_exe()?, contents.join("MacOS/DevKey"))?;
    fs::write(
        contents.join("Info.plist"),
        include_bytes!("../../Info.plist"),
    )?;
    let id = stamp(&contents.canonicalize()?)?;
    let mut test = Dictionary::new();
    test.insert(DEBUG.into(), false.into());
    let restored = sign_and_archive(&dir, &Keychain::default(), "-", &Value::Dictionary(test))?;
    assert!(restored.join("Contents/MacOS/DevKey").is_file());
    verify_build_id(&restored.join("Contents"), Some(&id))?;
    fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn push_requires_explicit_matching_environment_and_profile() -> Result<()> {
    let (mut s, mut p) = sample();
    for wrong in ["", "true", "production"] {
        s.push = Some(wrong.into());
        assert!(plan(&s, &p, &fingerprint(), at(101)).is_err());
    }
    s.push = Some("development".into());
    let allowed = plan(&s, &p, &fingerprint(), at(101))?;
    assert_eq!(
        allowed.rights.as_dictionary().unwrap()["aps-environment"].as_string(),
        Some("development")
    );
    grant(&mut p).remove("aps-environment");
    assert!(plan(&s, &p, &fingerprint(), at(101)).is_err());
    s.identity = "Apple Distribution: Example".into();
    grant(&mut p).insert(DEBUG.into(), false.into());
    grant(&mut p).insert("aps-environment".into(), "production".into());
    assert!(plan(&s, &p, &fingerprint(), at(101)).is_err());
    s.push = Some("production".into());
    let distribution = plan(&s, &p, &fingerprint(), at(101))?;
    assert_eq!(
        distribution.rights.as_dictionary().unwrap()["aps-environment"].as_string(),
        Some("production")
    );
    Ok(())
}

#[test]
fn development_build_id_is_fresh_preserved_and_cannot_be_preassigned() -> Result<()> {
    use std::os::unix::fs::symlink;
    let dir = env::temp_dir().join(format!(
        "dk-id-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir(&dir)?;
    let app = dir.canonicalize()?;
    let path = app.join("Info.plist");
    let mut first = None;
    for _ in 0..2 {
        let mut original = Value::from_reader_xml(include_bytes!("../../Info.plist").as_slice())?;
        original.to_file_xml(&path)?;
        verify_build_id(&app, None)?;
        let id = stamp(&app)?;
        assert!(
            id.len() == 35
                && id.split('-').all(|s| s.len() == 8
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b)))
        );
        assert!(verify_build_id(&app, first.as_deref()).is_err());
        assert!(stamp(&app).is_err());
        verify_build_id(&app, Some(&id))?;
        original
            .as_dictionary_mut()
            .unwrap()
            .insert(BUILD_KEY.into(), id.clone().into());
        assert_eq!(original, Value::from_file(&path)?);
        first = Some(id);
    }
    let old = app.join("old.plist");
    fs::rename(&path, &old)?;
    symlink(&old, &path)?;
    assert!(stamp(&app).is_err());
    fs::remove_file(&path)?;
    fs::hard_link(&old, &path)?;
    assert!(stamp(&app).is_err());
    fs::remove_dir_all(dir)?;
    Ok(())
}
