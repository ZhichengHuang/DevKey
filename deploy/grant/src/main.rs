//! Operator-assisted enrollment and one bounded read. Never print tokens,
//! client secrets, private keys, raw diagnostics or unfiltered provider data.
mod read;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
};
use devkey_cloud::grants::{self, Target};
use p256::ecdsa::SigningKey;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    process::ExitCode,
};
use zeroize::Zeroizing;
type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "Invalid private profile, file permissions or enrollment data.";
const USAGE: &str = "Use issuer-key DIR | inspect [DIR] | init DIR | public DIR | read DIR | enroll SITE OWNER DEVICE | revoke SITE OWNER DEVICE | retire SITE OWNER DEVICE GRANT_ID. See deploy/grant/README.md.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    site: String,
    owner: String,
    target: Target,
}
impl Profile {
    /// Inspect public routing inputs only, without loading the device key.
    fn inspect(bytes: &[u8]) -> Result<String> {
        let p: Self = decode(bytes)?;
        if !p.valid() {
            return Err(INVALID);
        }
        let provider = grants::Provider::parse(&p.target.provider).ok_or(INVALID)?;
        let report = serde_json::json!({
            "site":p.site, "owner":p.owner, "issuer":p.target.issuer,
            "provider":provider.name(), "environment":p.target.environment, "origin":"test",
            "method":"GET", "audience":p.target.audience(), "upstream":provider.endpoint(),
            "resource":p.target.resource(&p.site), "maxSeconds":grants::LIFETIME,
            "maxModels":provider.model_limit(),
        });
        serde_json::to_string(&report).map_err(|_| INVALID)
    }
    fn valid(&self) -> bool {
        grants::id(&self.owner) && self.target.valid(&self.site)
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    site: String,
    owner: String,
    device: String,
    public_key: String,
}
impl Enrollment {
    fn new(profile: &Profile, key: &SigningKey) -> Result<Self> {
        let public_key = STANDARD.encode(key.verifying_key().to_encoded_point(false).as_bytes());
        Ok(Self {
            site: profile.site.clone(),
            owner: profile.owner.clone(),
            device: grants::device(&profile.site, &public_key).ok_or(INVALID)?,
            public_key,
        })
    }
    fn verify(&self, site: &str, owner: &str, device: &str) -> Result<()> {
        if !grants::site(site)
            || !grants::id(owner)
            || !grants::id(device)
            || self.site != site
            || self.owner != owner
            || self.device != device
            || grants::device(site, &self.public_key).as_deref() != Some(device)
            || devkey_cloud::enrollment_id(site, &self.public_key).as_deref() == Some(owner)
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn retire(&self, site: &str, owner: &str, device: &str, gid: &str) -> Result<String> {
        self.verify(site, owner, device)?;
        let ticket = gid
            .strip_prefix("cg-")
            .filter(|v| grants::id(v))
            .ok_or(INVALID)?;
        // Affect one reviewed ticket, never a later request, a sibling
        // device, or the account session. Keep the terminal row for replay protection.
        let key = &self.public_key;
        Ok(format!(
            "UPDATE catalog_grants SET state='denied',approval_session=NULL,approved_until=NULL WHERE owner='{owner}' AND device='{device}' AND ticket='{ticket}' AND state IN ('pending','approved','collected') AND issued<=unixepoch() AND expires>unixepoch() AND EXISTS (SELECT 1 FROM devices WHERE owner='{owner}' AND device='{device}' AND public_key='{key}') RETURNING 'cg-'||ticket AS grant_id;"
        ))
    }
    fn statement(&self, site: &str, owner: &str, device: &str, enroll: bool) -> Result<String> {
        self.verify(site, owner, device)?;
        // owner and device are canonical Base64URL. The public key was
        // validated as standard base64 and an uncompressed P-256 point.
        let key = &self.public_key;
        if enroll {
            Ok(format!(
                "INSERT INTO devices(owner,device,public_key) SELECT id,'{device}','{key}' FROM accounts WHERE id='{owner}' AND disabled=0 AND public_key<>'{key}' RETURNING device;"
            ))
        } else {
            Ok(format!(
                "UPDATE devices SET revoked=1 WHERE owner='{owner}' AND device='{device}' AND public_key='{key}' AND revoked=0 RETURNING device;"
            ))
        }
    }
}

fn random() -> Result<Zeroizing<String>> {
    let mut raw = Zeroizing::new([0u8; 32]);
    OsRng
        .try_fill_bytes(raw.as_mut())
        .map_err(|_| "No secure randomness.")?;
    Ok(Zeroizing::new(B64.encode(raw.as_slice())))
}
fn bounded(source: impl Read) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    source
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() > 4096 {
        return Err(INVALID);
    }
    Ok(bytes)
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if !v.is_object() || v.get("target").is_some_and(|t| !t.is_object()) {
        return Err(INVALID);
    }
    serde_json::from_slice(bytes).map_err(|_| INVALID)
}
fn directory(dir: &Path, create: bool) -> Result<()> {
    if !dir.is_absolute() || dir.parent().is_none() || unsafe { libc::geteuid() } == 0 {
        return Err(INVALID);
    }
    if create {
        DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(|_| "Use a new private directory.")?;
    }
    let meta = dir.symlink_metadata().map_err(|_| INVALID)?;
    if !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
        || fs::canonicalize(dir).map_err(|_| INVALID)? != dir
    {
        return Err(INVALID);
    }
    Ok(())
}
fn save(file: &Path, data: &[u8]) -> Result<()> {
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(file)
        .map_err(|_| INVALID)?;
    out.write_all(data)
        .and_then(|_| out.sync_all())
        .map_err(|_| INVALID)
}
fn load(file: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .map_err(|_| INVALID)?;
    let meta = input.metadata().map_err(|_| INVALID)?;
    if !meta.is_file()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
    {
        return Err(INVALID);
    }
    bounded(input)
}
fn run() -> Result<String> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [mode] if mode == "inspect" => Profile::inspect(&bounded(io::stdin().lock())?),
        [mode, path] if mode == "inspect" => {
            let dir = Path::new(path);
            directory(dir, false)?;
            Profile::inspect(&load(&dir.join("client.json"))?)
        }

        [mode, site, owner, device, gid] if mode == "retire" => {
            let e: Enrollment = decode(&bounded(io::stdin().lock())?)?;
            e.retire(site, owner, device, gid)
        }
        [mode, site, owner, device] if matches!(mode.as_str(), "enroll" | "revoke") => {
            let e: Enrollment = decode(&bounded(io::stdin().lock())?)?;
            e.statement(site, owner, device, mode == "enroll")
        }
        [mode, path] if mode == "issuer-key" => {
            let dir = Path::new(path);
            directory(dir, true)?;
            let seed = random()?;
            let key = grants::key(&seed).ok_or(INVALID)?;
            save(&dir.join("issuer.seed"), seed.as_bytes())?;
            Ok(B64.encode(key.verifying_key().as_bytes()))
        }
        [mode, path] if matches!(mode.as_str(), "init" | "public" | "read") => {
            let dir = Path::new(path);
            let init = mode == "init";
            directory(dir, init)?;
            let config = dir.join("client.json");
            let file = dir.join("client.key");
            let (profile, key) = if init {
                let p: Profile = decode(&bounded(io::stdin().lock())?)?;
                if !p.valid() {
                    return Err(INVALID);
                }
                let key = SigningKey::random(&mut OsRng);
                save(&file, &Zeroizing::new(key.to_bytes())[..])?;
                save(&config, &serde_json::to_vec(&p).map_err(|_| INVALID)?)?;
                (p, key)
            } else {
                let p: Profile = decode(&load(&config)?)?;
                if !p.valid() {
                    return Err(INVALID);
                }
                let bytes = load(&file)?;
                if bytes.len() != 32 {
                    return Err(INVALID);
                }
                (p, SigningKey::from_slice(&bytes).map_err(|_| INVALID)?)
            };
            if mode == "read" {
                read::execute(&profile, &key, read::Transport::default())
            } else {
                serde_json::to_string(&Enrollment::new(&profile, &key)?).map_err(|_| INVALID)
            }
        }
        _ => Err(USAGE),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(output) => {
            if writeln!(io::stdout(), "{output}").is_ok() {
                return ExitCode::SUCCESS;
            }
        }
        Err(message) => eprintln!("{message}"),
    }
    ExitCode::FAILURE
}
