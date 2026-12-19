//! Only the operator's verified development archive is eligible. An ad hoc
//! signature detects packaging mistakes, it does not authenticate a publisher.
use std::{
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

fn signature(info: &str, id: &str) -> bool {
    let unique = |key, expected| {
        info.lines()
            .filter_map(|line| line.strip_prefix(key))
            .eq([expected])
    };
    unique("Identifier=", id) && unique("Signature=", "adhoc")
}

fn verified(path: &Path, id: &str) -> bool {
    let invoke = |args: &[&str]| {
        Command::new("/usr/bin/codesign")
            .env_clear()
            .env("LC_ALL", "C")
            .args(args)
            .arg(path)
            .output()
    };
    invoke(&["--verify", "--strict", "--deep"]).is_ok_and(|res| res.status.success())
        && invoke(&["-dvvv"]).is_ok_and(|res| {
            res.status.success()
                && std::str::from_utf8(&res.stderr).is_ok_and(|info| signature(info, id))
        })
}

fn regular(path: &Path) -> bool {
    path.canonicalize().is_ok_and(|real| real == path)
        && path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o6022 == 0)
}

pub(crate) fn helper(app: &Path) -> Option<PathBuf> {
    let contents = app.join("Contents");
    let bin = contents.join("Helpers/devkey");
    if !app.is_absolute()
        || !app.ends_with("DevKey.app")
        || !regular(&bin)
        || bin.metadata().ok()?.mode() & 0o111 == 0
        || !regular(&contents.join("Library/LaunchAgents/dev.devkey.preview.plist"))
        || !matches!(contents.join("Library/LaunchDaemons").symlink_metadata(), Err(err) if err.kind()==io::ErrorKind::NotFound)
        || !verified(app, "dev.devkey.control")
        || !verified(&bin, "dev.devkey.helper")
    {
        return None;
    }
    Some(bin)
}

#[test]
fn signature_must_have_one_matching_identifier_and_one_adhoc_marker() {
    let id = "dev.devkey.helper";
    let info = "Identifier=dev.devkey.helper\nSignature=adhoc\n";
    assert!(signature(info, id));
    assert!(!signature(info, "dev.devkey.control"));
    for line in ["Signature=adhoc", "Signature=other", "Identifier=other"] {
        assert!(!signature(&format!("{info}{line}"), id));
    }
    assert!(!signature(
        "Identifier=dev.devkey.helper\nAuthority=Apple",
        id
    ));
}
