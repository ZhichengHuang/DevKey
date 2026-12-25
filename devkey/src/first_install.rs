//! First install only. No user-supplied paths, updates, job control or online API.
//! An unprivileged process opens the package. The installer reads only the
//! inherited descriptor and checks both reviewed digests before parsing JSON.
use crate::{
    MAX, SYSTEM, codex_config, install,
    policy::{self, Candidate},
    random, storage, uid,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
};

pub(crate) mod handoff;
pub(crate) mod prepare;

const MAGIC: &[u8] = b"DevKeyPolicy/1\n";
const HEADER: usize = MAGIC.len() + 4;
const LIMIT: u64 = HEADER as u64 + 2 * MAX;
const FILE: &str = "expected a private 0600 single-link package file";
const INVALID: &str = "invalid package or policy hashes differ from review";

fn private(meta: &fs::Metadata) -> bool {
    meta.is_file() && meta.nlink() == 1 && meta.mode() & 0o7777 == 0o600
}

pub fn pack() -> Result<()> {
    let candidate = policy::stage()?;
    candidate.report(uid())?;
    let mut out = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let meta = out.metadata()?;
    ensure!(
        private(&meta) && meta.uid() == uid() && meta.len() == 0,
        FILE
    );
    write_package(&candidate, &mut out)
}

fn write_package(candidate: &Candidate, out: &mut File) -> Result<()> {
    out.write_all(MAGIC)?;
    out.write_all(&(candidate.config.len() as u32).to_be_bytes())?;
    out.write_all(&candidate.config)?;
    if let Some(bytes) = &candidate.network {
        out.write_all(bytes)?;
    }
    out.sync_all()?;
    Ok(())
}

pub(crate) struct Reviewed {
    pub candidate: Candidate,
    pub report: Value,
    owner: u32,
    targets: Vec<devkey_protocol::Network>,
}

impl Reviewed {
    pub(crate) fn new(candidate: Candidate, owner: u32) -> Result<Self> {
        let (report, targets) = candidate.report_and_targets(owner)?;
        Ok(Self {
            candidate,
            report,
            owner,
            targets,
        })
    }

    // Only expose targets decoded from the same bytes as the reviewed
    // report. The installation and offline review paths never observe them.
    pub(crate) fn network_targets(&self, operator: u32) -> Result<&[devkey_protocol::Network]> {
        ensure!(
            operator != 0 && self.owner == operator,
            "run as the intended login user"
        );
        Ok(&self.targets)
    }
}

fn decode(input: &[u8], args: &[String]) -> Result<Reviewed> {
    let [owner, config, network] = args else {
        bail!("expected UID CONFIG_SHA256 NETWORK_SHA256_OR_none")
    };
    let id = owner
        .parse::<u32>()
        .ok()
        .filter(|v| *v > 0 && *v < u32::MAX && v.to_string() == *owner)
        .context("invalid user ID")?;
    ensure!(
        codex_config::valid(config) && (network == "none" || codex_config::valid(network)),
        INVALID
    );
    ensure!(
        input.len() as u64 <= LIMIT && input.len() > HEADER && input.starts_with(MAGIC),
        INVALID
    );
    let len = u32::from_be_bytes(input[MAGIC.len()..HEADER].try_into()?) as usize;
    let body = &input[HEADER..];
    ensure!(
        (1..=MAX as usize).contains(&len) && len <= body.len(),
        INVALID
    );
    let (config_bytes, network_bytes) = body.split_at(len);
    ensure!(
        policy::digest(config_bytes) == *config && network_bytes.len() as u64 <= MAX,
        INVALID
    );
    let network = if network == "none" {
        ensure!(network_bytes.is_empty(), INVALID);
        None
    } else {
        ensure!(
            !network_bytes.is_empty() && policy::digest(network_bytes) == *network,
            INVALID
        );
        Some(network_bytes.to_vec())
    };
    let candidate = Candidate {
        config: config_bytes.to_vec(),
        network,
    };
    Reviewed::new(candidate, id)
}

pub(crate) fn read_package(args: &[String], system: bool) -> Result<Reviewed> {
    if system {
        ensure!(
            cfg!(target_os = "macos") && uid() == 0,
            "administrator on macOS required"
        );
        install::bundle(true, false).map_err(anyhow::Error::msg)?;
    }
    let mut file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let meta = file.metadata()?;
    ensure!(
        private(&meta) && meta.len() <= LIMIT && (system || meta.uid() == uid()),
        FILE
    );
    let mut input = Vec::new();
    (&mut file).take(LIMIT + 1).read_to_end(&mut input)?;
    ensure!(
        input.len() as u64 == meta.len() && private(&file.metadata()?),
        FILE
    );
    decode(&input, args)
}

pub fn from_input(args: &[String], system: bool) -> Result<()> {
    let reviewed = read_package(args, system)?;
    if !system {
        println!("{}", serde_json::to_string_pretty(&reviewed.report)?);
        return Ok(());
    }
    let destination = Path::new(SYSTEM);
    let parent = destination.parent().context("missing system directory")?;
    publish(parent, &reviewed, confirm)?;
    println!("Installed reviewed policy. The system service has not been registered or started.");
    Ok(())
}

fn confirm(report: &Value) -> Result<()> {
    ask(
        report,
        &format!("INSTALL {}", report["uid"]),
        "create /Library/DevKey once",
    )
}

pub(crate) fn ask(report: &Value, expected: &str, action: &str) -> Result<()> {
    use std::io::IsTerminal;
    let mut tty = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open("/dev/tty")?;
    ensure!(
        tty.is_terminal(),
        "interactive administrator terminal required"
    );
    writeln!(tty, "{}", serde_json::to_string_pretty(report)?)?;
    write!(
        tty,
        "Check the reviewed digests, phone ID, user and operations. To {action}, type {expected}: "
    )?;
    tty.flush()?;
    let mut answer = String::new();
    BufReader::new(tty.take(64)).read_line(&mut answer)?;
    ensure!(
        answer.strip_suffix('\n') == Some(expected),
        "policy operation cancelled"
    );
    Ok(())
}

fn publish(
    parent: &Path,
    reviewed: &Reviewed,
    confirm: impl FnOnce(&Value) -> Result<()>,
) -> Result<()> {
    let meta = fs::symlink_metadata(parent)?;
    ensure!(
        meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o022 == 0,
        "unsafe system parent"
    );
    let home = parent.join("DevKey");
    ensure!(
        matches!(fs::symlink_metadata(&home),Err(e) if e.kind()==io::ErrorKind::NotFound),
        "existing installation or inaccessible destination; use the upgrade procedure"
    );
    confirm(&reviewed.report)?;
    let temp = parent.join(format!(".DevKey-install-{}", random()));
    fs::DirBuilder::new().mode(0o700).create(&temp)?;
    let result = (|| -> Result<()> {
        let write = |name: &str, bytes: &[u8]| -> Result<()> {
            let path = temp.join(name);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(bytes)?;
            file.sync_all()?;
            ensure!(
                storage::private_file(&path, MAX)?.as_deref() == Some(bytes),
                "policy readback failed"
            );
            Ok(())
        };
        write("config.json", &reviewed.candidate.config)?;
        if let Some(bytes) = &reviewed.candidate.network {
            write("network.json", bytes)?;
        }
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o755))?;
        let check = install::policy(&temp, uid(), true, true).map_err(anyhow::Error::msg)?;
        ensure!(
            !check.recovery_record && check.network_policy == reviewed.candidate.network.is_some(),
            "unexpected staging layout"
        );
        File::open(&temp)?.sync_all()?;
        // A prior installation or another installer must win even when it
        // has left an empty directory or a dangling link at the destination.
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            &temp,
            rustix::fs::CWD,
            &home,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .context("could not publish new policy without replacement")?;
        Ok(())
    })();
    if result.is_err() {
        for name in ["config.json", "network.json"] {
            let _ = fs::remove_file(temp.join(name));
        }
        let _ = fs::remove_dir(&temp);
    }
    result?;
    File::open(parent).and_then(|d| d.sync_all()).context(
        "policy published but parent sync failed; verify installation before continuing",
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::symlink, path::PathBuf, sync::Barrier, thread};

    struct Lab(PathBuf);
    impl Lab {
        fn new() -> Self {
            let parent = std::env::temp_dir().join(random());
            fs::DirBuilder::new().mode(0o700).create(&parent).unwrap();
            Self(parent)
        }
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn packet(network: Option<&[u8]>) -> (Vec<u8>, [String; 3]) {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use p256::ecdsa::SigningKey;
        let key = |n| {
            STANDARD.encode(
                SigningKey::from_slice(&[n; 32])
                    .unwrap()
                    .verifying_key()
                    .to_encoded_point(false)
                    .as_bytes(),
            )
        };
        let data=serde_json::to_vec(&serde_json::json!({"mac":random(),"uid":501,"project":"Lab","reader":key(1),"approver":key(2),"service":"network-only"})).unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend((data.len() as u32).to_be_bytes());
        bytes.extend(&data);
        bytes.extend(network.unwrap_or_default());
        (
            bytes,
            [
                "501".into(),
                policy::digest(&data),
                network.map(policy::digest).unwrap_or("none".into()),
            ],
        )
    }

    #[test]
    fn transfer_rejects_invalid_uid_hash_framing_and_preview_placeholders() {
        let (bytes, args) = packet(Some(b"[]"));
        assert!(decode(&bytes, &args).is_ok());
        for end in 0..bytes.len() {
            assert!(decode(&bytes[..end], &args).is_err());
        }
        for pos in 0..bytes.len() {
            let mut corrupt = bytes.clone();
            corrupt[pos] ^= 1;
            assert!(decode(&corrupt, &args).is_err());
        }
        for (pos, bad) in [
            (0, "0"),
            (0, "0501"),
            (0, "502"),
            (0, "4294967295"),
            (1, "none"),
            (2, "none"),
            (2, "bad"),
        ] {
            let mut wrong = args.clone();
            wrong[pos] = bad.into();
            assert!(decode(&bytes, &wrong).is_err());
        }
        let (missing, args) = packet(None);
        assert!(decode(&missing, &args).is_ok());
        let mut extra = missing.clone();
        extra.extend(b"[]");
        assert!(decode(&extra, &args).is_err());
        let (danger, args) = packet(Some(include_bytes!("../macos/network.example.json")));
        assert!(decode(&danger, &args).is_err());
        let (malformed, args) = packet(Some(b"CANARY"));
        assert!(
            !decode(&malformed, &args)
                .err()
                .unwrap()
                .to_string()
                .contains("CANARY")
        );
    }

    #[test]
    fn only_the_target_user_can_observe_the_exact_reviewed_network() {
        let network = include_str!("../macos/network.example.json")
            .replace("00000000-0000-4000-8000-000000000001", &random());
        let (bytes, args) = packet(Some(network.as_bytes()));
        let reviewed = decode(&bytes, &args).unwrap();
        for other in [0, 502] {
            assert!(reviewed.network_targets(other).is_err());
        }
        let expected: Vec<devkey_protocol::Network> = serde_json::from_str(&network).unwrap();
        assert_eq!(reviewed.network_targets(501).unwrap(), expected);
        for invalid in [
            br#"[{"kind":"dns","service":"Wi-Fi"},{"kind":"dns","service":"Other"}]"#.as_slice(),
            br#"[{"kind":"http","service":"-setwebproxystate","port":8080}]"#,
            br#"[{"kind":"https","service":"USB LAN","port":80}]"#,
        ] {
            let (bytes, args) = packet(Some(invalid));
            assert!(decode(&bytes, &args).is_err());
        }
    }

    #[test]
    fn first_install_is_confirmed_private_and_preserves_existing_state() {
        for network in [
            None,
            Some(&br#"[{"kind":"https","service":"Wi-Fi","port":8080}]"#[..]),
        ] {
            let lab = Lab::new();
            let parent = &lab.0;
            let home = parent.join("DevKey");
            let (bytes, args) = packet(network);
            let reviewed = decode(&bytes, &args).unwrap();
            assert!(publish(parent, &reviewed, |_| bail!("cancelled")).is_err());
            assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
            publish(parent, &reviewed, |report| {
                assert_eq!(report["uid"], 501);
                assert_eq!(report["sha256"]["config.json"], args[1]);
                assert!(!home.exists());
                Ok(())
            })
            .unwrap();
            assert_eq!(fs::metadata(&home).unwrap().mode() & 0o7777, 0o755);
            assert_eq!(
                storage::private_file(&home.join("config.json"), MAX)
                    .unwrap()
                    .unwrap(),
                reviewed.candidate.config
            );
            assert_eq!(
                storage::private_file(&home.join("network.json"), MAX).unwrap(),
                reviewed.candidate.network
            );
            assert_eq!(
                fs::read_dir(&home).unwrap().count(),
                1 + usize::from(network.is_some())
            );
            let journal = home.join("pending-network.json");
            fs::write(&journal, "untouched").unwrap();
            assert!(
                publish(parent, &reviewed, |_| panic!(
                    "must reject before confirmation"
                ))
                .is_err()
            );
            assert_eq!(fs::read_to_string(journal).unwrap(), "untouched");
        }
    }

    #[test]
    fn first_install_rejects_links_unsafe_parent_and_last_moment_conflicts() {
        let (bytes, args) = packet(None);
        let reviewed = decode(&bytes, &args).unwrap();
        let lab = Lab::new();
        let parent = &lab.0;
        let home = parent.join("DevKey");
        fs::set_permissions(parent, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(publish(parent, &reviewed, |_| panic!()).is_err());
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).unwrap();
        symlink("missing", &home).unwrap();
        assert!(publish(parent, &reviewed, |_| panic!()).is_err());
        assert!(home.is_symlink());
        fs::remove_file(&home).unwrap();
        assert!(
            publish(parent, &reviewed, |_| {
                fs::create_dir(&home)?;
                Ok(())
            })
            .is_err()
        );
        assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
    }

    #[test]
    fn concurrent_first_install_publishes_one_complete_pair() {
        let lab = Lab::new();
        let barrier = Barrier::new(2);
        let a = packet(None);
        let b = packet(Some(b"[]"));
        let candidates = [decode(&a.0, &a.1).unwrap(), decode(&b.0, &b.1).unwrap()];
        let results = thread::scope(|scope| {
            let tasks = candidates.each_ref().map(|c| {
                scope.spawn(|| {
                    publish(&lab.0, c, |_| {
                        barrier.wait();
                        Ok(())
                    })
                })
            });
            tasks.map(|task| task.join().unwrap().is_ok())
        });
        assert_ne!(results[0], results[1]);
        let winner = &candidates[usize::from(results[1])].candidate;
        let home = lab.0.join("DevKey");
        assert_eq!(fs::read_dir(&lab.0).unwrap().count(), 1);
        assert_eq!(fs::read(home.join("config.json")).unwrap(), winner.config);
        assert_eq!(
            storage::private_file(&home.join("network.json"), MAX).unwrap(),
            winner.network
        );
    }
}
