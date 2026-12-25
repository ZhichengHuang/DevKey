//! New, unprivileged network-only candidate and matching handoff package.
//! The selected parent is the helper's pinned working directory.
use super::{LIMIT, decode, write_package};
use crate::{
    MAX,
    network_form::{Form, Receipt},
    policy, random, storage, uid,
};
use anyhow::{Result, anyhow, ensure};
use devkey::Config;
use devkey_protocol::{Network, phone_keys};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(crate) fn run() -> Result<()> {
    ensure!(
        cfg!(target_os = "macos") && uid() != 0 && uid() == unsafe { libc::getuid() },
        "login user on macOS required"
    );
    let mut input = Vec::new();
    io::stdin().take(MAX + 1).read_to_end(&mut input)?;
    ensure!(input.len() as u64 <= MAX, "form too large");
    let form: Form = serde_json::from_slice(&input).map_err(|_| anyhow!("invalid form"))?;
    let receipt = prepare(Path::new("."), form, random(), devkey::network::draft_macos)?;
    println!("{}", serde_json::to_string(&receipt)?);
    Ok(())
}

fn parent_ok(parent: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(parent)?;
    ensure!(
        meta.is_dir() && meta.uid() == uid() && meta.mode() & 0o022 == 0,
        "choose a personal folder"
    );
    for name in [
        "config.json",
        "network.json",
        "pending-network.json",
        "DevKey.policy",
        "control.sock",
    ] {
        ensure!(
            matches!(fs::symlink_metadata(parent.join(name)),Err(e) if e.kind()==io::ErrorKind::NotFound),
            "choose a folder outside existing policy and service data"
        );
    }
    Ok(())
}

fn prepare(
    parent: &Path,
    form: Form,
    mac: String,
    observe: impl FnOnce(&[String]) -> Result<Vec<Network>>,
) -> Result<Receipt> {
    parent_ok(parent)?;
    ensure!(form.valid(), "check network selection");
    let (reader, approver) = form
        .keys
        .split_once('.')
        .ok_or_else(|| anyhow!("missing public keys"))?;
    let config = Config {
        mac: mac.clone(),
        project: form.project.clone(),
        uid: uid(),
        service: "network-only".into(),
        reader: reader.into(),
        approver: approver.into(),
    };
    config.validate(true)?;
    ensure!(
        phone_keys(reader, approver)?.1 == form.phone_id,
        "phone mismatch"
    );
    let args: Vec<_> = form
        .selected()
        .flat_map(|(kind, name)| [kind.to_owned(), name.to_owned()])
        .collect();
    let targets = observe(&args)?;
    ensure!(form.matches(&targets), "unexpected network targets");
    let config = serde_json::to_vec_pretty(&config)?;
    let network = serde_json::to_vec_pretty(&targets)?;
    let receipt = Receipt {
        version: 1,
        uid: uid(),
        mac,
        project: form.project,
        phone_id: form.phone_id,
        targets,
        config_sha256: policy::digest(&config),
        network_sha256: policy::digest(&network),
    };
    let candidate = policy::Candidate {
        config,
        network: Some(network),
    };
    let report = candidate.report(uid())?;

    parent_ok(parent)?;
    let dest = parent.join(format!("DevKey-{}", receipt.mac));
    let tmp = parent.join(format!(".DevKey-{}", random()));
    let stage = tmp.join("stage");
    let package = tmp.join("DevKey.policy");
    fs::DirBuilder::new().mode(0o700).create(&tmp)?;
    let result = (|| -> Result<()> {
        fs::DirBuilder::new().mode(0o700).create(&stage)?;
        let new_file = |p: &Path| {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(p)
        };
        for (name, bytes) in [
            ("config.json", &candidate.config),
            ("network.json", candidate.network.as_ref().unwrap()),
        ] {
            let mut f = new_file(&stage.join(name))?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        let saved = policy::stage_at(&stage)?;
        ensure!(saved.report(uid())? == report, "candidate changed");
        write_package(&saved, &mut new_file(&package)?)?;
        let raw =
            storage::private_file(&package, LIMIT)?.ok_or_else(|| anyhow!("missing package"))?;
        let verified = decode(
            &raw,
            &[
                uid().to_string(),
                receipt.config_sha256.clone(),
                receipt.network_sha256.clone(),
            ],
        )?;
        ensure!(verified.report == report, "package changed");
        File::open(&stage)?.sync_all()?;
        File::open(&tmp)?.sync_all()?;
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            &tmp,
            rustix::fs::CWD,
            &dest,
            rustix::fs::RenameFlags::NOREPLACE,
        )?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&package);
        for name in ["config.json", "network.json"] {
            let _ = fs::remove_file(stage.join(name));
        }
        let _ = fs::remove_dir(&stage);
        let _ = fs::remove_dir(&tmp);
    }
    result?;
    File::open(parent)?.sync_all()?;
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use p256::ecdsa::SigningKey;
    use std::{os::unix::fs::symlink, path::PathBuf};

    struct Lab(PathBuf);
    impl Lab {
        fn new() -> Self {
            let root = std::env::temp_dir().join(random());
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn form() -> Form {
        let key = |i| {
            STANDARD.encode(
                SigningKey::from_slice(&[i; 32])
                    .unwrap()
                    .verifying_key()
                    .to_encoded_point(false),
            )
        };
        Form {
            version: 1,
            project: "Example".into(),
            keys: format!("{}.{}", key(1), key(2)),
            phone_id: phone_keys(&key(1), &key(2)).unwrap().1,
            services: [
                "Wi-Fi".into(),
                "".into(),
                "USB LAN".into(),
                "".into(),
                "".into(),
            ],
        }
    }

    fn mock(args: &[String]) -> Result<Vec<Network>> {
        assert_eq!(args, ["dns", "Wi-Fi", "https", "USB LAN"]);
        Ok(vec![
            Network::Dns {
                service: "Wi-Fi".into(),
            },
            Network::Https {
                service: "USB LAN".into(),
                port: 8080,
            },
        ])
    }

    #[test]
    fn form_creates_private_verified_pair_without_overwriting() {
        let lab = Lab::new();
        let mac = random();
        let receipt = prepare(&lab.0, form(), mac.clone(), mock).unwrap();
        let dest = lab.0.join(format!("DevKey-{mac}"));
        assert_eq!(fs::metadata(&dest).unwrap().mode() & 0o7777, 0o700);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 2);
        let candidate = policy::stage_at(&dest.join("stage")).unwrap();
        let raw = storage::private_file(&dest.join("DevKey.policy"), LIMIT)
            .unwrap()
            .unwrap();
        let package = decode(
            &raw,
            &[
                uid().to_string(),
                receipt.config_sha256.clone(),
                receipt.network_sha256.clone(),
            ],
        )
        .unwrap();
        assert_eq!(package.report, candidate.report(uid()).unwrap());
        assert_eq!(package.network_targets(uid()).unwrap(), receipt.targets);
        assert_eq!(package.report["mac"], mac);
        assert_eq!(package.report["phoneId"], form().phone_id);
        assert_eq!(package.report["capabilities"].as_array().unwrap().len(), 2);
        let config: Config = serde_json::from_slice(&candidate.config).unwrap();
        assert_eq!(config.service, "network-only");
        let text = serde_json::to_string(&receipt).unwrap();
        assert!(!text.contains(&config.reader) && !text.contains(&config.approver));
        assert!(prepare(&lab.0, form(), mac, mock).is_err());
        assert_eq!(fs::read_dir(&lab.0).unwrap().count(), 1);
        assert_eq!(fs::read(dest.join("DevKey.policy")).unwrap(), raw);
    }

    #[test]
    fn invalid_or_changed_form_never_publishes_partial_files() {
        let lab = Lab::new();
        for field in 0..7 {
            let mut bad = form();
            match field {
                0 => bad.version = 2,
                1 => bad.phone_id.clear(),
                2 => bad.keys.clear(),
                3 => bad.project = "../other".into(),
                4 => bad.services = Default::default(),
                5 => bad.services[0] = "-setdnsservers".into(),
                _ => bad.services[4] = "00000000-0000-4000-8000-000000000001".into(),
            }
            assert!(prepare(&lab.0, bad, random(), |_| panic!()).is_err());
        }
        assert!(prepare(&lab.0, form(), random(), |_| anyhow::bail!("unknown")).is_err());
        assert!(
            prepare(&lab.0, form(), random(), |args| {
                let mut targets = mock(args)?;
                targets.swap(0, 1);
                Ok(targets)
            })
            .is_err()
        );
        assert_eq!(fs::read_dir(&lab.0).unwrap().count(), 0);
        let pending = lab.0.join("pending-network.json");
        assert!(
            prepare(&lab.0, form(), random(), |args| {
                symlink("missing", &pending)?;
                mock(args)
            })
            .is_err()
        );
        assert!(prepare(&lab.0, form(), random(), |_| panic!()).is_err());
        assert!(pending.is_symlink());
        assert_eq!(fs::read_dir(&lab.0).unwrap().count(), 1);
    }
}
