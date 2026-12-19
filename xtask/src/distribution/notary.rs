//! Persist intent before contacting Apple, then persist the exact submission
//! ID before waiting. The only resume operation is a read-only info query.
use super::{XCRUN, archive, installed};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const LOST: &str = "submission uncertain. Check Apple notary history before taking further action. Do not repeat mac-notarize";
const PENDING: &str =
    "acceptance unconfirmed. Use mac-notary-status with the original candidate, not mac-notarize";
const EXISTS: &str = "this candidate already has a submission attempt. Use mac-notary-status or inspect Apple notary history";
const INVALID: &str = "invalid private notary record. Check Apple notary history";
const LIMIT: u64 = 1024;

#[derive(Deserialize)]
struct Reply {
    id: String,
    status: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    candidate: String,
    id: String,
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

fn parse(data: &[u8]) -> Result<Reply> {
    let reply: Reply = serde_json::from_slice(data).map_err(|_| anyhow::anyhow!(PENDING))?;
    ensure!(valid_id(&reply.id), PENDING);
    Ok(reply)
}

fn private_dir(path: &Path, exact: bool) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir()
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o022 == 0
            && (!exact || m.mode() & 0o7777 == 0o700),
        INVALID
    );
    Ok(())
}

fn location(dist: &Path, candidate: &str) -> Result<PathBuf> {
    ensure!(
        candidate.len() == 64
            && candidate
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        INVALID
    );
    private_dir(dist, false)?;
    Ok(dist.join(format!(".notary-{candidate}")))
}

fn recorded(dist: &Path, candidate: &str) -> Result<Receipt> {
    let dir = location(dist, candidate)?;
    private_dir(&dir, true).context(
        "no trusted local submission attempt for this candidate. Check Apple notary history",
    )?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("submission.json"))
        .context(LOST)?;
    let m = file.metadata()?;
    ensure!(
        m.is_file()
            && m.nlink() == 1
            && m.mode() & 0o7777 == 0o600
            && m.uid() == unsafe { libc::geteuid() }
            && m.len() <= LIMIT,
        INVALID
    );
    let mut data = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == m.len(), INVALID);
    let r: Receipt = serde_json::from_slice(&data).map_err(|_| anyhow::anyhow!(INVALID))?;
    ensure!(r.candidate == candidate && valid_id(&r.id), INVALID);
    Ok(r)
}

type Outcome = (bool, Vec<u8>);

fn begin(
    dist: &Path,
    candidate: &str,
    upload: impl FnOnce() -> Result<Outcome>,
) -> Result<Receipt> {
    let dir = location(dist, candidate)?;
    // create_dir is the one-shot gate across independent processes and
    // different copies of this candidate in the same release workspace.
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .context(EXISTS)?;
    private_dir(&dir, true)?;
    File::open(dist)?.sync_all()?;
    let (success, raw) = upload().context(LOST)?;
    let id = parse(&raw).context(LOST)?.id;
    eprintln!("Apple notary submission {id}");
    let receipt = Receipt {
        candidate: candidate.into(),
        id,
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join("submission.json"))
        .context(LOST)?;
    file.write_all(&serde_json::to_vec(&receipt)?)?;
    file.sync_all()?;
    File::open(dir)?.sync_all()?;
    ensure!(recorded(dist, candidate)?.id == receipt.id, INVALID);
    ensure!(success, PENDING);
    Ok(receipt)
}

fn profile() -> Result<String> {
    let profile = env::var("DEVKEY_NOTARY_PROFILE")
        .context("set DEVKEY_NOTARY_PROFILE to a stored notarytool Keychain profile name")?;
    ensure!(
        !profile.trim().is_empty()
            && !profile.starts_with('-')
            && !profile.chars().any(char::is_control),
        "invalid profile name"
    );
    Ok(profile)
}

fn apple(action: &str, input: &std::ffi::OsStr, profile: &str) -> Result<Outcome> {
    let mut cmd = Command::new(XCRUN);
    cmd.args(["notarytool", action])
        .arg(input)
        .args(["--keychain-profile", profile]);
    if action != "wait" {
        cmd.args(["--output-format", "json"]);
    }
    let out = cmd.output()?;
    Ok((out.status.success(), out.stdout))
}

fn status_of(receipt: &Receipt, info: impl FnOnce(&str) -> Result<Outcome>) -> Result<()> {
    let (success, data) = info(&receipt.id).context(PENDING)?;
    ensure!(success, PENDING);
    let reply = parse(&data)?;
    ensure!(reply.id.eq_ignore_ascii_case(&receipt.id), PENDING);
    let status = match reply.status.as_deref() {
        Some("Accepted") => "Accepted",
        Some("In Progress") => "In Progress",
        Some("Invalid") => "Invalid",
        Some("Rejected") => "Rejected",
        _ => bail!(PENDING),
    };
    eprintln!("Apple notary submission {} · {status}", receipt.id);
    ensure!(status == "Accepted", PENDING);
    Ok(())
}

pub(super) fn submit(app: &Path, dir: &Path, candidate: &str, team: &str) -> Result<()> {
    let profile = profile()?;
    let zip = dir.join("submission.zip");
    archive(app, &zip)?;
    ensure!(
        installed::candidate(app, team)? == candidate,
        "candidate changed during archiving"
    );
    let dist = dir.parent().context(INVALID)?;
    submit_once(
        dist,
        candidate,
        || {
            eprintln!("Submitting signed DevKey candidate to Apple for notarization");
            apple("submit", zip.as_os_str(), &profile)
        },
        |id| apple("wait", id.as_ref(), &profile),
        |id| apple("info", id.as_ref(), &profile),
    )
}

fn submit_once(
    dist: &Path,
    candidate: &str,
    upload: impl FnOnce() -> Result<Outcome>,
    wait: impl FnOnce(&str) -> Result<Outcome>,
    info: impl FnOnce(&str) -> Result<Outcome>,
) -> Result<()> {
    let receipt = begin(dist, candidate, upload)?;
    // A lost wait reply must never result in another upload. Check the
    // final status independently for this ID, even after a successful wait.
    ensure!(wait(&receipt.id).context(PENDING)?.0, PENDING);
    status_of(&receipt, info)
}

pub(crate) fn status(app: &Path, dist: &Path, team: &str) -> Result<()> {
    let digest = installed::candidate(app, team)?;
    let receipt = recorded(dist, &digest)?;
    let profile = profile()?;
    status_of(&receipt, |id| apple("info", id.as_ref(), &profile))?;
    ensure!(
        installed::candidate(app, team)? == digest,
        "candidate changed during query"
    );
    println!("mac-notary-status Accepted\ncandidate-sha256 {digest}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ID: &str = "abcdef01-0000-4000-8000-000000000001";
    const GOOD: &str = r#"{"status":"Accepted","id":"abcdef01-0000-4000-8000-000000000001"}"#;
    fn sent() -> Result<Outcome> {
        Ok((
            true,
            serde_json::to_vec(&serde_json::json!({"id":ID,"message":"private text"}))?,
        ))
    }
    fn fixture(test: impl FnOnce(&Path, &str) -> Result<()>) -> Result<()> {
        super::super::tests::fixture(true, |app| {
            let dist = app.parent().unwrap();
            fs::set_permissions(dist, fs::Permissions::from_mode(0o700))?;
            test(dist, &"a".repeat(64))
        })
    }

    #[test]
    fn successful_exit_alone_cannot_authorize_stapling() {
        let r = Receipt {
            candidate: "a".repeat(64),
            id: ID.into(),
        };
        let check = |ok, raw: &str| {
            status_of(&r, |id| {
                assert_eq!(id, ID);
                Ok((ok, raw.as_bytes().to_owned()))
            })
        };
        check(true, GOOD).unwrap();
        check(true, &GOOD.replace(ID, &ID.to_ascii_uppercase())).unwrap();
        assert!(check(false, GOOD).is_err());
        for status in [
            "Invalid",
            "Rejected",
            "In Progress",
            "Accepted ",
            "accepted",
        ] {
            assert!(check(true, &GOOD.replace("Accepted", status)).is_err());
        }
        for raw in [
            "",
            "not json",
            r#"{"status":"Accepted"}"#,
            r#"{"id":"bad","status":"Accepted"}"#,
            &GOOD.replace(ID, "abcdef01-0000-4000-8000-000000000002"),
            &GOOD.replacen('{', r#"{"status":"Rejected","#, 1),
            &GOOD.replacen('{', &format!(r#"{{"id":"{ID}","#), 1),
        ] {
            assert!(check(true, raw).is_err());
        }
    }

    #[test]
    fn one_submission_even_with_concurrent_attempts() -> Result<()> {
        fixture(|dist, digest| {
            let uploads = AtomicUsize::new(0);
            std::thread::scope(|s| {
                let submit = || {
                    submit_once(
                        dist,
                        digest,
                        || {
                            uploads.fetch_add(1, Ordering::SeqCst);
                            sent()
                        },
                        |id| {
                            assert_eq!(id, recorded(dist, digest)?.id);
                            Ok((true, vec![]))
                        },
                        |id| {
                            assert_eq!(id, ID);
                            Ok((true, GOOD.as_bytes().to_owned()))
                        },
                    )
                };
                let other = s.spawn(submit);
                let one = submit();
                let two = other.join().unwrap();
                assert_ne!(one.is_ok(), two.is_ok());
                assert_eq!(uploads.load(Ordering::SeqCst), 1);
            });
            Ok(())
        })
    }

    #[test]
    fn interruption_keeps_only_id_and_digest_for_read_only_recovery() -> Result<()> {
        fixture(|dist, digest| {
            let file = location(dist, digest)?.join("submission.json");
            assert!(recorded(dist, digest).is_err());
            assert!(!file.parent().unwrap().exists());
            assert!(
                submit_once(
                    dist,
                    digest,
                    sent,
                    |id| {
                        assert_eq!(id, recorded(dist, digest)?.id);
                        bail!("connection lost")
                    },
                    |_| unreachable!()
                )
                .is_err()
            );
            let original = fs::read(&file)?;
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&original)?,
                serde_json::json!({"candidate":digest,"id":ID})
            );
            assert!(begin(dist, digest, || unreachable!()).is_err());
            status_of(&recorded(dist, digest)?, |id| {
                assert_eq!(id, ID);
                Ok((true, GOOD.as_bytes().to_owned()))
            })?;
            assert_eq!(fs::read(file)?, original);
            Ok(())
        })
    }

    #[test]
    fn uncertain_upload_never_retries_or_waits() -> Result<()> {
        fixture(|dist, digest| {
            assert!(
                submit_once(
                    dist,
                    digest,
                    || Ok((false, sent()?.1)),
                    |_| unreachable!(),
                    |_| unreachable!()
                )
                .is_err()
            );
            assert_eq!(recorded(dist, digest)?.id, ID);
            let other = &"b".repeat(64);
            assert!(begin(dist, other, || Ok((true, b"incomplete".to_vec()))).is_err());
            assert!(recorded(dist, other).is_err());
            for key in [digest, other] {
                assert!(begin(dist, key, || unreachable!()).is_err());
            }
            Ok(())
        })
    }

    #[test]
    fn refuse_untrusted_or_mismatched_records() -> Result<()> {
        fixture(|dist, digest| {
            begin(dist, digest, sent)?;
            let dir = location(dist, digest)?;
            let file = dir.join("submission.json");
            let original = fs::read_to_string(&file)?;
            for bad in [
                original.replace(digest, &"b".repeat(64)),
                original.replace(ID, "--bad"),
                "{}".into(),
                " ".repeat(1025),
            ] {
                fs::write(&file, bad)?;
                assert!(recorded(dist, digest).is_err());
            }
            fs::write(&file, original)?;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644))?;
            assert!(recorded(dist, digest).is_err());
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600))?;
            let backup = dist.join("copy");
            fs::hard_link(&file, &backup)?;
            assert!(recorded(dist, digest).is_err());
            fs::remove_file(&file)?;
            symlink(&backup, &file)?;
            assert!(recorded(dist, digest).is_err());
            fs::remove_file(&file)?;
            fs::rename(backup, &file)?;
            recorded(dist, digest)?;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o750))?;
            assert!(recorded(dist, digest).is_err());
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
            let moved = dist.join("other");
            fs::rename(&dir, &moved)?;
            symlink(moved, dir)?;
            assert!(recorded(dist, digest).is_err());
            assert!(begin(dist, digest, || unreachable!()).is_err());
            assert!(begin(dist, "../", || unreachable!()).is_err());
            Ok(())
        })
    }
}
