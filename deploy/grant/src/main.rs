//! Operator-assisted enrollment and one bounded read or a separately reviewed paid request. Never print tokens,
//! client secrets, private keys, raw diagnostics or unfiltered provider data.
mod cleanup;
mod cloud_setup;
mod control;
mod gemini;
mod mcp;
mod mount;
mod read;
mod team;
mod terminal_qr;
const TTY: &str = "Use a private interactive terminal, without redirection, SSH or Codex.";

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
const USAGE: &str = "Use budget-schema MIN_CENTS MAX_CENTS DAILY_CENTS | budget-status | finance-schema | finance-status | team-schema | team-cosign-schema | team-audit RESOURCE SHA256 < roster.json | team-verify RESOURCE SHA256 < result.json | team-verify-offboard RESOURCE SHA256 ACCOUNT single|dual RECEIPT_FILE < roster.json | team-impact|team-offboard RESOURCE SHA256 ACCOUNT single|dual < roster.json | team-add|team-remove|team-check RESOURCE ACCOUNT (owner | member DEVICE) < profile.json | workload-schema | window-schema | read-window DIR [--gateway-report] | invite-schema | invite NEW_DIR < profile.json | join DIR < invite.code | device-status DIR | cloud-setup --platform codex|claude|cursor|copilot|gemini|generic --ref COMMIT [--inventory SHA256 RESOURCE] [--script|--json] | cloud-routes [--select SHA256 RESOURCE] < routes.json | cloud-pin OWNER DEVICE < route.json | cloud-client DIR PIN [--key-dir KEYDIR] gemini-config|gemini-check [--allow-request] [--allow-watch] | cloud-client DIR PIN [--key-dir KEYDIR] codex-config|codex-check [STDIO_CATALOG_FLAGS] | cloud-client DIR PIN [--key-dir KEYDIR] mcp-http PORT [--allow-watch] [--allow-window-status | [--require-probe] [--allow-request --exchange-wag]] | cloud-client DIR PIN [--key-dir KEYDIR] mcp --gateway [--allow-health] | cloud-client DIR PIN [--key-dir KEYDIR] mcp [--require-probe] [--allow-request] [--require-wag|--exchange-wag] [--allow-watch] [--allow-model-read] [--allow-window-status] | cloud-client DIR PIN [--key-dir KEYDIR] mcp --allow-window-status --allow-window-read | cloud-client DIR PIN [--key-dir KEYDIR] window-status | cloud-client DIR PIN [--key-dir KEYDIR] watch GRANT_ID | cloud-client DIR PIN [--key-dir KEYDIR] check-resume GRANT_ID | cloud-client DIR PIN [--key-dir KEYDIR] check-outcome GRANT_ID | cloud-client DIR PIN [--key-dir KEYDIR] review-link GRANT_ID [--qr] | cloud-client DIR PIN [--key-dir KEYDIR] check|check-wag|check-oauth|probe|status|request|request-wag|request-oauth|wait|read|read-window [ARGS] | cloud-route < route.json | cloud-profile OWNER < route.json | control-upgrade | check-control [--restored] | control-text MODEL init|status|pause|resume VERSION|block TICKET < profile.json | cleanup-query account|gateway | check-cleanup account|gateway [--restored] | storage-key DIR | issuer-key DIR | gateway [check] DIR | inspect [DIR] | inspect-text MODEL MAX_TOKENS < profile.json | init DIR | public DIR | request DIR | status DIR | review-link DIR GRANT_ID [--qr] | wait DIR GRANT_ID [--gateway-report] | read DIR [--gateway-report] | check-text-json PROVIDER MODEL MAX_TOKENS < request.json | request-text-json DIR MODEL MAX_TOKENS [--review-link|--review-qr] < request.json | request-text DIR MODEL MAX_TOKENS [--review-link|--review-qr] < prompt.txt | enable-text SITE OWNER DEVICE | disable-text SITE OWNER DEVICE | enroll SITE OWNER DEVICE | revoke SITE OWNER DEVICE | retire SITE OWNER DEVICE GRANT_ID | retire-text SITE OWNER DEVICE TICKET. See deploy/grant/README.md.";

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
    // Offline plan. No file access, signer, prompt, ticket or transport.
    fn text_plan(&self, model: &str, limit: &str) -> Result<grants::Claim> {
        let generation = grants::Generation {
            details: None,
            model: model.into(),
            max_tokens: limit.parse().map_err(|_| INVALID)?,
            text: "example".into(),
        };
        let check = grants::Claim {
            owner: self.owner.clone(),
            device: B64.encode([0; 32]),
            issued: 1,
            target: self.target.clone(),
            ticket: B64.encode([0; 32]),
            generation: Some(generation),
        };
        if !check.valid(&self.site, 1) {
            return Err(INVALID);
        }
        Ok(check)
    }
    fn inspect_text(&self, model: &str, limit: &str) -> Result<String> {
        let check = self.text_plan(model, limit)?;
        let generation = check.generation.as_ref().ok_or(INVALID)?;
        serde_json::to_string(&serde_json::json!({
            "site":self.site,"owner":self.owner,"issuer":self.target.issuer,
            "provider":self.target.provider,"environment":self.target.environment,
            "method":"POST","audience":check.audience(),"model":model,"maxTokens":generation.max_tokens,
            "reviewSeconds":grants::REVIEW,"maxSeconds":grants::LIFETIME,
            "maxUses":1,"mayBill":true,"promptStoredForReview":true
        })).map_err(|_|INVALID)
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
    fn retire_text(&self, site: &str, owner: &str, device: &str, ticket: &str) -> Result<String> {
        self.verify(site, owner, device)?;
        if !grants::id(ticket) {
            return Err(INVALID);
        }
        let key = &self.public_key;
        Ok(format!(
            "UPDATE review_requests SET state='denied',details=NULL,approval_session=NULL,approved_until=NULL WHERE owner='{owner}' AND device='{device}' AND ticket='{ticket}' AND state IN ('pending','approved') AND issued<=unixepoch() AND expires>unixepoch() AND EXISTS (SELECT 1 FROM devices WHERE owner='{owner}' AND device='{device}' AND public_key='{key}') RETURNING ticket;"
        ))
    }
    fn text_access(&self, site: &str, owner: &str, device: &str, enable: bool) -> Result<String> {
        self.verify(site, owner, device)?;
        let key = &self.public_key;
        if enable {
            // An opted-out device cannot resume an old approval. Require a fresh enrollment.
            Ok(format!(
                "INSERT INTO review_access(owner,device,enabled) SELECT d.owner,d.device,1 FROM devices d JOIN accounts a ON a.id=d.owner WHERE d.owner='{owner}' AND d.device='{device}' AND d.public_key='{key}' AND d.revoked=0 AND a.disabled=0 RETURNING device;"
            ))
        } else {
            Ok(format!(
                "UPDATE review_access SET enabled=0 WHERE owner='{owner}' AND device='{device}' AND enabled=1 AND EXISTS(SELECT 1 FROM devices WHERE owner='{owner}' AND device='{device}' AND public_key='{key}') RETURNING device;"
            ))
        }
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
    read_limit(source, 4096)
}
fn read_limit(source: impl Read, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    source
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() > limit {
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
    load_limited(file, 4096)
}
fn load_limited(file: &Path, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .map_err(|_| INVALID)?;
    private_bytes_limited(input, limit)
}
fn private_bytes(input: fs::File) -> Result<Zeroizing<Vec<u8>>> {
    private_bytes_limited(input, 4096)
}
fn private_bytes_limited(input: fs::File, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let meta = input.metadata().map_err(|_| INVALID)?;
    if !meta.is_file()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.nlink() != 1
    {
        return Err(INVALID);
    }
    read_limit(input, limit)
}
fn existing(dir: &Path) -> Result<(Profile, SigningKey)> {
    directory(dir, false)?;
    profile_and_key(dir, &load(&dir.join("client.key"))?)
}
fn profile_and_key(dir: &Path, bytes: &[u8]) -> Result<(Profile, SigningKey)> {
    let p: Profile = decode(&load(&dir.join("client.json"))?)?;
    if !p.valid() {
        return Err(INVALID);
    }
    if bytes.len() != 32 {
        return Err(INVALID);
    }
    Ok((p, SigningKey::from_slice(bytes).map_err(|_| INVALID)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeclaredText {
    text: String,
    details: grants::Details,
}

fn text_input(
    bytes: &[u8],
    declared: bool,
    model: &str,
    limit: &str,
    provider: &str,
) -> Result<grants::Generation> {
    let (text, details) = if declared {
        let shape: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if !grants::Generation::named_input(&shape) {
            return Err(INVALID);
        }
        let input: DeclaredText = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        (input.text, Some(input.details))
    } else {
        // Refuse a misplaced declaration rather than forwarding it as a
        // literal prompt when the caller forgets the JSON subcommand.
        if serde_json::from_slice::<serde_json::Value>(bytes)
            .is_ok_and(|v| v.get("details").is_some())
        {
            return Err(INVALID);
        }
        let raw = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
        (raw.strip_suffix('\n').unwrap_or(raw).to_owned(), None)
    };
    let generation = grants::Generation {
        details,
        text,
        model: model.into(),
        max_tokens: limit.parse().map_err(|_| INVALID)?,
    };
    let provider = grants::Provider::parse(provider).ok_or(INVALID)?;
    let _body = Zeroizing::new(generation.wire(provider).ok_or(INVALID)?);
    Ok(generation)
}

fn run() -> Result<String> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [mode, resource, pin, account, policy, result] if mode == "team-verify-offboard" => {
            team::verify_departure(
                resource,
                pin,
                account,
                policy,
                &read_limit(io::stdin().lock(), 32768)?,
                &load_limited(Path::new(result), 131072)?,
            )
        }
        [mode, resource, pin, account, policy]
            if matches!(mode.as_str(), "team-impact" | "team-offboard") =>
        {
            team::departure(
                mode,
                resource,
                pin,
                account,
                policy,
                &read_limit(io::stdin().lock(), 32768)?,
            )
        }
        [mode, resource, pin] if mode == "team-audit" => {
            team::audit(resource, pin, &read_limit(io::stdin().lock(), 32768)?)
        }
        [mode, resource, pin] if mode == "team-verify" => {
            team::verify(resource, pin, &read_limit(io::stdin().lock(), 16384)?)
        }
        [mode, min, max, daily] if mode == "budget-schema" => {
            grants::budget::schema(min, max, daily).ok_or(INVALID)
        }
        [mode] if mode == "budget-status" => Ok(grants::budget::status(false)),
        [mode] if mode == "finance-schema" => Ok(grants::finance::schema()),
        [mode] if mode == "finance-status" => Ok(grants::budget::status(true)),
        [mode] if mode == "team-cosign-schema" => Ok(grants::team::cosign::schema()),
        [mode] if mode == "team-schema" => Ok(grants::team::schema()),
        [mode, resource, account, role @ ..]
            if matches!(mode.as_str(), "team-add" | "team-remove" | "team-check") =>
        {
            let profile: Profile = decode(&bounded(io::stdin().lock())?)?;
            team::operation(&profile, mode, resource, account, role)
        }
        [mode] if mode == "workload-schema" => Ok(grants::workload::SCHEMA.into()),
        [mode] if mode == "window-schema" => Ok(grants::windows::SCHEMA.into()),
        [mode] if mode == "invite-schema" => Ok(read::enroll::SCHEMA.into()),
        [mode, path] if mode == "invite" => {
            let profile: Profile = decode(&bounded(io::stdin().lock())?)?;
            read::enroll::issue(Path::new(path), &profile)
        }
        [mode, options @ ..] if mode == "cloud-setup" => {
            let plan = cloud_setup::Options::parse(options)?;
            plan.render(&read_limit(io::stdin().lock(), plan.input_limit())?)
        }
        [mode, options @ ..] if mode == "cloud-routes" => {
            cloud_setup::routes(options, io::stdin().lock())
        }
        [mode, owner, device] if mode == "cloud-pin" => {
            cloud_setup::pin(&bounded(io::stdin().lock())?, owner, device)
        }
        [mode, path, pin, action, tail @ ..] if mode == "cloud-client" => {
            let dir = Path::new(path);
            let (mount, action, tail) = if action == "--key-dir" {
                let [path, command, args @ ..] = tail else {
                    return Err(USAGE);
                };
                let source =
                    mount::Mount::new(dir, Path::new(path)).map_err(|_| cloud_setup::CHANGED)?;
                (Some(source), command, args)
            } else {
                (None, action, tail)
            };
            let (profile, key) = mount::identity(dir, mount.as_ref(), pin)?;
            // Hold the same in-memory identity for verification and use.
            // A long-lived MCP session repeats this check per tool call.
            if action == "probe" {
                if !tail.is_empty() {
                    return Err(USAGE);
                }
                return cloud_setup::probe(&profile, &key, pin, read::Transport::default());
            }
            if action == "check" && tail.is_empty() {
                return Ok(serde_json::json!({"localOnly":true,"identityMatched":true,"enrollmentChecked":false,"permissionChecked":false}).to_string());
            }
            if matches!(action.as_str(), "codex-config" | "codex-check") {
                drop(key);
                return mcp::codex_profile(dir, pin, mount, tail, action == "codex-check");
            }
            if matches!(action.as_str(), "gemini-config" | "gemini-check") {
                drop(key);
                return gemini::profile(
                    dir,
                    pin,
                    mount.as_ref().map(mount::Mount::path),
                    tail,
                    action == "gemini-check",
                );
            }
            if action == "mcp-http" {
                drop(key);
                mcp::remote::run(dir, pin, mount, tail)?;
                return Ok(String::new());
            }
            if action == "mcp" {
                drop(key);
                mcp::run(dir, pin, mount, tail)?;
                return Ok(String::new());
            }
            read::catalog::run(
                dir,
                &profile,
                &key,
                read::Transport::default(),
                action,
                tail,
            )
        }
        [mode] if mode == "cloud-route" => cloud_setup::route(&bounded(io::stdin().lock())?, None),
        [mode, owner] if mode == "cloud-profile" => {
            cloud_setup::route(&bounded(io::stdin().lock())?, Some(owner))
        }
        [mode] if mode == "control-upgrade" => control::upgrade(),
        [mode, role] if mode == "cleanup-query" => Ok(cleanup::query(role)?.into()),
        [mode, role, options @ ..]
            if mode == "check-cleanup" && (options.is_empty() || options == ["--restored"]) =>
        {
            cleanup::check(role, &bounded(io::stdin().lock())?, !options.is_empty())
        }
        [mode, tail @ ..] if mode == "gateway" => {
            // Both modes load only the configured public route. No device key.
            let (path, check) = match tail {
                [path] => (path, false),
                [flag, path] if flag == "check" => (path, true),
                _ => return Err(USAGE),
            };
            let dir = Path::new(path);
            directory(dir, false)?;
            let p: Profile = decode(&load(&dir.join("client.json"))?)?;
            read::gateway(&p, check, read::Transport::default())
        }
        [mode] if mode == "inspect" => Profile::inspect(&bounded(io::stdin().lock())?),
        [mode, path] if mode == "inspect" => {
            let dir = Path::new(path);
            directory(dir, false)?;
            Profile::inspect(&load(&dir.join("client.json"))?)
        }

        [mode, options @ ..]
            if mode == "check-control" && (options.is_empty() || options == ["--restored"]) =>
        {
            control::check(&bounded(io::stdin().lock())?, !options.is_empty())
        }
        [mode, model, actions @ ..] if mode == "control-text" => {
            let profile: Profile = decode(&bounded(io::stdin().lock())?)?;
            control::statement(&profile, model, actions)
        }
        [mode, provider, model, limit] if mode == "check-text-json" => {
            text_input(&bounded(io::stdin().lock())?, true, model, limit, provider)?;
            Ok(serde_json::json!({"localOnly":true,"inputValid":true,"submitted":false,"spendEnforced":false}).to_string())
        }
        [mode, model, limit] if mode == "inspect-text" => {
            let profile: Profile = decode(&bounded(io::stdin().lock())?)?;
            profile.inspect_text(model, limit)
        }
        [mode, site, owner, device, ticket] if mode == "retire-text" => {
            let e: Enrollment = decode(&bounded(io::stdin().lock())?)?;
            e.retire_text(site, owner, device, ticket)
        }
        [mode, site, owner, device, gid] if mode == "retire" => {
            let e: Enrollment = decode(&bounded(io::stdin().lock())?)?;
            e.retire(site, owner, device, gid)
        }
        [mode, site, owner, device] if matches!(mode.as_str(), "enable-text" | "disable-text") => {
            let e: Enrollment = decode(&bounded(io::stdin().lock())?)?;
            e.text_access(site, owner, device, mode == "enable-text")
        }
        [mode, site, owner, device] if matches!(mode.as_str(), "enroll" | "revoke") => {
            let e: Enrollment = decode(&bounded(io::stdin().lock())?)?;
            e.statement(site, owner, device, mode == "enroll")
        }
        [mode, path] if mode == "storage-key" => {
            let dir = Path::new(path);
            directory(dir, true)?;
            let secret = random()?;
            save(&dir.join("review.key"), secret.as_bytes())?;
            Ok("Created review.key for the account Worker. Keep it private.".into())
        }
        [mode, path] if mode == "issuer-key" => {
            let dir = Path::new(path);
            directory(dir, true)?;
            let seed = random()?;
            let key = grants::key(&seed).ok_or(INVALID)?;
            save(&dir.join("issuer.seed"), seed.as_bytes())?;
            Ok(B64.encode(key.verifying_key().as_bytes()))
        }
        [mode, path, tail @ ..]
            if (tail.is_empty()
                && matches!(
                    mode.as_str(),
                    "init"
                        | "public"
                        | "read"
                        | "read-window"
                        | "request"
                        | "status"
                        | "join"
                        | "device-status"
                ))
                || (matches!(mode.as_str(), "read" | "read-window")
                    && tail == ["--gateway-report"])
                || (mode == "review-link"
                    && (tail.len() == 1 || (tail.len() == 2 && tail[1] == "--qr")))
                || (mode == "wait"
                    && (tail.len() == 1 || (tail.len() == 2 && tail[1] == "--gateway-report")))
                || (matches!(mode.as_str(), "request-text" | "request-text-json")
                    && (tail.len() == 2
                        || (tail.len() == 3
                            && matches!(tail[2].as_str(), "--review-link" | "--review-qr")))) =>
        {
            let dir = Path::new(path);
            let init = mode == "init";
            let (profile, key) = if init {
                directory(dir, true)?;
                let config = dir.join("client.json");
                let file = dir.join("client.key");
                let p: Profile = decode(&bounded(io::stdin().lock())?)?;
                if !p.valid() {
                    return Err(INVALID);
                }
                let key = SigningKey::random(&mut OsRng);
                save(&file, &Zeroizing::new(key.to_bytes())[..])?;
                save(&config, &serde_json::to_vec(&p).map_err(|_| INVALID)?)?;
                (p, key)
            } else {
                existing(dir)?
            };
            if matches!(mode.as_str(), "join" | "device-status") {
                read::enroll::run(&profile, &key, read::Transport::default(), mode == "join")
            } else if matches!(mode.as_str(), "request-text" | "request-text-json") {
                let generation = text_input(
                    &bounded(io::stdin().lock())?,
                    mode == "request-text-json",
                    &tail[0],
                    &tail[1],
                    &profile.target.provider,
                )?;
                read::paid(
                    &profile,
                    &key,
                    read::Transport::default(),
                    generation,
                    tail.get(2).map(String::as_str),
                )
            } else if matches!(
                mode.as_str(),
                "read" | "read-window" | "request" | "wait" | "status" | "review-link"
            ) {
                read::catalog::run(dir, &profile, &key, read::Transport::default(), mode, tail)
            } else {
                serde_json::to_string(&Enrollment::new(&profile, &key)?).map_err(|_| INVALID)
            }
        }
        _ => Err(USAGE),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(output) if output.is_empty() => return ExitCode::SUCCESS,
        Ok(output) => {
            if writeln!(io::stdout(), "{output}").is_ok() {
                return ExitCode::SUCCESS;
            }
        }
        Err(message) => eprintln!("{message}"),
    }
    ExitCode::FAILURE
}
