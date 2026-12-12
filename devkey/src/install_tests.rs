use crate::{install, random, storage, uid};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(random());
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn mode(path: &Path, bits: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(bits)).unwrap();
}

fn create(app: &Path, file: &str) {
    let path = app.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "fixture").unwrap();
    mode(
        &path,
        if file.ends_with("DevKey") || file.ends_with("devkey") {
            0o755
        } else {
            0o644
        },
    );
}

#[test]
fn package_inspection_requires_complete_matching_jobs_and_owned_unlinked_files() {
    let tmp = Temp::new();
    let app = tmp.0.join("DevKey.app");
    for file in [
        "Contents/Info.plist",
        "Contents/MacOS/DevKey",
        "Contents/Helpers/devkey",
        "Contents/Resources/LICENSE",
        "Contents/_CodeSignature/CodeResources",
        "Contents/Library/LaunchAgents/dev.devkey.preview.plist",
        "Contents/Library/LaunchAgents/dev.devkey.preview-bridge.plist",
    ] {
        create(&app, file);
    }
    let check = |system| install::layout(&app, uid(), system);
    assert_eq!(check(false), Ok(false));
    assert!(check(true).is_err());
    fs::create_dir(app.join("Contents/Library/LaunchDaemons")).unwrap();
    assert!(check(false).is_err());
    create(
        &app,
        "Contents/Library/LaunchAgents/dev.devkey.bridge.plist",
    );
    assert!(check(false).is_err() && check(true).is_err());
    create(
        &app,
        "Contents/Library/LaunchDaemons/dev.devkey.authority.plist",
    );
    assert_eq!(check(true), Ok(true));
    create(&app, "Contents/CodeResources");
    assert_eq!(check(false), Ok(true));
    assert!(install::layout(&app, uid() + 1, true).is_err());
    let link = tmp.0.join("indirect");
    symlink(&app, &link).unwrap();
    assert!(install::layout(&link, uid(), true).is_err());
    let helper = app.join("Contents/Helpers/devkey");
    for bits in [0o644, 0o775, 0o4775, 0o4755] {
        mode(&helper, bits);
        assert!(check(true).is_err());
    }
    mode(&helper, 0o755);
    fs::hard_link(&helper, tmp.0.join("alias")).unwrap();
    assert!(check(true).is_err());
    fs::remove_file(tmp.0.join("alias")).unwrap();
    assert_eq!(check(true), Ok(true));
    let sub = app.join("Contents/Helpers");
    mode(&sub, 0o777);
    assert!(check(true).is_err());
    mode(&sub, 0o755);
    fs::rename(&sub, tmp.0.join("elsewhere")).unwrap();
    symlink(tmp.0.join("elsewhere"), &sub).unwrap();
    assert!(check(true).is_err());
    fs::remove_file(&sub).unwrap();
    fs::rename(tmp.0.join("elsewhere"), &sub).unwrap();
    create(&app, "Contents/private-name");
    assert!(!check(true).unwrap_err().contains("private-name"));
}

#[test]
fn offline_inspection_never_parses_private_data_or_clears_recovery() {
    let tmp = Temp::new();
    let home = &tmp.0;
    let inspect = || install::policy(home, uid(), false, false);
    assert!(inspect().is_err());
    let config = home.join("config.json");
    fs::write(&config, "not a real user policy").unwrap();
    mode(&config, 0o644);
    assert!(inspect().is_err());
    mode(&config, 0o600);
    assert!(!inspect().unwrap().network_policy);
    assert!(install::policy(home, uid() + 1, false, false).is_err());
    let policy = home.join("network.json");
    fs::write(&policy, "sensitive-placeholder").unwrap();
    mode(&policy, 0o600);
    let record = home.join("pending-network.json");
    symlink("missing", &record).unwrap();
    let report = inspect().unwrap();
    assert!(report.network_policy && report.recovery_record);
    assert!(
        !storage::network_policy(home)
            .unwrap_err()
            .to_string()
            .contains("sensitive-placeholder")
    );
    assert!(record.is_symlink());
    assert_eq!(fs::read_dir(home).unwrap().count(), 3);
    mode(home, 0o755);
    assert!(inspect().is_err());
    assert!(install::policy(home, uid(), true, true).is_ok());
    mode(home, 0o777);
    assert!(install::policy(home, uid(), true, true).is_err());
}

#[test]
fn network_policy_refuses_unsafe_files_in_inspection_and_service() {
    let tmp = Temp::new();
    let home = &tmp.0;
    storage::write(home, "config.json", b"{}").unwrap();
    let file = home.join("network.json");
    let inspect = || install::policy(home, uid(), false, false);
    let reject = || {
        assert!(inspect().is_err());
        assert!(storage::network_policy(home).is_err());
    };
    let (targets, digest) = storage::network_policy(home).unwrap();
    assert!(targets.is_empty() && digest.is_none());
    storage::write(
        home,
        "network.json",
        include_bytes!("../macos/network.example.json"),
    )
    .unwrap();
    assert!(inspect().unwrap().network_policy);
    let (targets, digest) = storage::network_policy(home).unwrap();
    assert_eq!(targets.len(), 5);
    assert_eq!(
        digest,
        Some(crate::policy::digest(include_bytes!(
            "../macos/network.example.json"
        )))
    );
    mode(&file, 0o666);
    reject();
    mode(&file, 0o644);
    fs::hard_link(&file, home.join("other")).unwrap();
    reject();
    fs::remove_file(home.join("other")).unwrap();
    fs::write(&file, [b' '; 16385]).unwrap();
    reject();
    fs::write(&file, []).unwrap();
    reject();
    fs::remove_file(&file).unwrap();
    symlink("absent", &file).unwrap();
    reject();
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    reject();
}

#[test]
fn startup_audit_failure_is_reported_without_restoring_twice() {
    use crate::{Controller, Executor, Preview, record_startup};
    use devkey_protocol::Network;
    let dir = Temp::new();
    let path = dir.0.join("pending-network.json");
    let audit = dir.0.join("audit.jsonl");
    fs::write(&audit, b"").unwrap();
    let mut executor = Executor {
        target: None,
        preview: Some(dir.0.clone()),
        audit: fs::File::open(&audit).unwrap(),
    };
    let recover = || Controller::recover(&dir.0, Box::<Preview>::default()).unwrap();
    assert!(record_startup(&recover(), &mut executor).is_none());
    let dns = Network::Dns {
        service: "Private".into(),
    };
    fs::write(&path, serde_json::to_vec(&dns).unwrap()).unwrap();
    mode(&path, 0o600);
    let record = record_startup(&recover(), &mut executor).unwrap();
    assert_eq!(record["operation"], "network.dns");
    assert_eq!(record["event"], "network_baseline_confirmed");
    assert_eq!(record["auditRecorded"], false);
    assert_eq!(record["preview"], true);
    assert!(!record.to_string().contains("Private"));
    assert!(!path.try_exists().unwrap());
    assert!(record_startup(&recover(), &mut executor).is_none());
    assert!(fs::read(&audit).unwrap().is_empty());
}
