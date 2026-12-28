//! One local recovery record per device. Keep pickup credentials, signed
//! requests, bearer tokens, model output and paid prompts out of the journal.
pub(crate) mod window;
use super::*;
use grants::link::CatalogLink;
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;
use std::fs::File;
use std::io::ErrorKind;

const FILE: &str = "catalog-request.json";
const BUSY: &str =
    "Another catalog operation is active or the directory cannot be locked. Check status.";
const EXISTING: &str =
    "This device already has a recent catalog request. Check status. Do not resubmit.";
const MISMATCH: &str =
    "Expected the current unexpired, unfinished grant ID. Check status before continuing.";
const RECORD: &str = "Cannot verify the local catalog record. Check the original private directory, profile and device. Do not resubmit.";

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Stage {
    Unconfirmed,
    Submitted,
    Waiting,
    Denied,
    Reading,
    Read,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    issued: u64,
    nonce: String,
    stage: Stage,
    tag: String,
}

struct Client<'a> {
    dir: &'a Path,
    profile: &'a Profile,
    key: &'a SigningKey,
    enrollment: Enrollment,
}

impl Stage {
    fn can_wait(self) -> bool {
        matches!(self, Self::Unconfirmed | Self::Submitted | Self::Waiting)
    }
}

impl<'a> Client<'a> {
    fn new(dir: &'a Path, profile: &'a Profile, key: &'a SigningKey) -> Result<Self> {
        Ok(Self {
            dir,
            profile,
            key,
            enrollment: Enrollment::new(profile, key)?,
        })
    }

    fn require_resumable(&self, r: &Record, c: &Claim, id: &str, at: u64) -> Result<()> {
        if !r.stage.can_wait()
            || !c.valid(&self.profile.site, at)
            || id.strip_prefix("cg-") != Some(c.ticket.as_str())
        {
            return Err(MISMATCH);
        }
        Ok(())
    }

    // A local snapshot only. Never contact the issuer or advance the journal.
    fn check_resume(&self, id: &str) -> Result<String> {
        let _lock = lock(self.dir)?;
        let at = now()?;
        let r = self.read(at)?.ok_or(MISMATCH)?;
        let (claim, _) = self.recover(&r)?;
        self.require_resumable(&r, &claim, id, at)?;
        Ok(json!({
            "localOnly":true, "identityMatched":true, "requestMatched":true,
            "state":r.stage, "canWait":true, "deadline":r.issued + REVIEW,
            "enrollmentChecked":false, "permissionChecked":false
        })
        .to_string())
    }

    // Historical evidence only. Expiry and terminal stages prevent further
    // action but must not hide a completed or interrupted gateway read.
    fn check_outcome(&self, id: &str) -> Result<String> {
        const WRONG_RECEIPT: &str =
            "Cannot match this receipt to the current local record. Do not retry the operation.";
        let _lock = lock(self.dir)?;
        let at = now()?;
        let record = self.read(at)?.ok_or(WRONG_RECEIPT)?;
        let (claim, _) = self.recover(&record)?;
        if id.strip_prefix("cg-") != Some(claim.ticket.as_str()) {
            return Err(WRONG_RECEIPT);
        }
        // poll() persists Reading before sending the request, Read only
        // after parsing its response. Neither proves delivery to the user.
        let (pickup, models) = match record.stage {
            Stage::Unconfirmed | Stage::Submitted | Stage::Waiting => {
                ("unconfirmed", "notRecorded")
            }
            Stage::Denied => ("denied", "notRecorded"),
            Stage::Reading => ("verified", "uncertain"),
            Stage::Read => ("verified", "verified"),
        };
        let deadline = record.issued + REVIEW;
        Ok(json!({
            "localOnly":true,"remoteChecked":false,"identityMatched":true,"requestMatched":true,
            "state":record.stage,"deadline":deadline,"expired":at >= deadline,
            "pickupEvidence":pickup,"modelListEvidence":models,
            "deliveryConfirmed":false,"retryAuthorized":false
        })
        .to_string())
    }

    // Release the journal lock before waiting for the user to hide a QR.
    // A local receipt says submitted, never that the server is still waiting.
    fn lookup_link(&self, id: &str) -> Result<(CatalogLink, u64)> {
        let _lock = lock(self.dir)?;
        let at = now()?;
        let r = self.read(at)?.ok_or(MISMATCH)?;
        if !matches!(r.stage, Stage::Submitted | Stage::Waiting) {
            return Err(MISMATCH);
        }
        let (c, _) = self.recover(&r)?;
        self.require_resumable(&r, &c, id, at)?;
        Ok((
            CatalogLink::new(&self.profile.site, &c, at).ok_or(MISMATCH)?,
            c.issued + REVIEW,
        ))
    }

    // Lengths and alphabets are validated before use. Separate domains
    // prevent a journal authenticator from being used as a pickup secret.
    fn mac(&self, entry: &Record, purpose: &str) -> Result<Hmac<Sha256>> {
        let bytes = Zeroizing::new(self.key.to_bytes());
        let mut mac = Hmac::<Sha256>::new_from_slice(&bytes[..]).map_err(|_| INVALID)?;
        let p = self.profile;
        for part in [
            purpose,
            &p.site,
            &p.owner,
            &self.enrollment.device,
            &p.target.resource(&p.site),
            &entry.issued.to_string(),
            &entry.nonce,
        ] {
            mac.update(part.as_bytes());
            mac.update(&[0]);
        }
        Ok(mac)
    }
    fn proof(&self, r: &Record) -> Result<Hmac<Sha256>> {
        let mut mac = self.mac(r, "devkey.catalog.record.v1")?;
        mac.update(&serde_json::to_vec(&r.stage).map_err(|_| RECORD)?);
        Ok(mac)
    }
    fn recover(&self, r: &Record) -> Result<(Claim, Zeroizing<String>)> {
        let material = Zeroizing::new(
            self.mac(r, "devkey.catalog.pickup.v1")?
                .finalize()
                .into_bytes(),
        );
        let secret = Zeroizing::new(B64.encode(&material[..]));
        let p = self.profile;
        let c = Claim {
            owner: p.owner.clone(),
            device: self.enrollment.device.clone(),
            ticket: grants::ticket(&p.site, &secret).ok_or(INVALID)?,
            issued: r.issued,
            target: p.target.clone(),
            generation: None,
        };
        Ok((c, secret))
    }
    fn read(&self, at: u64) -> Result<Option<Record>> {
        let path = self.dir.join(FILE);
        match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(RECORD),
            Ok(_) => {}
        }
        let r: Record = decode(&load(&path).map_err(|_| RECORD)?).map_err(|_| RECORD)?;
        if !grants::id(&r.nonce)
            || !grants::id(&r.tag)
            || r.issued == 0
            || r.issued > at
            || r.issued >= 9007199254740991
        {
            return Err(RECORD);
        }
        self.proof(&r)?
            .verify_slice(&B64.decode(&r.tag).map_err(|_| RECORD)?)
            .map_err(|_| RECORD)?;
        Ok(Some(r))
    }
    // Only mutate under the directory lock. Publish a whole synced record
    // before allowing either the submission or a gateway read to proceed.
    fn publish(&self, lock: &File, r: &mut Record, stage: Stage) -> Result<()> {
        r.stage = stage;
        r.tag = B64.encode(self.proof(r)?.finalize().into_bytes());
        let bytes = serde_json::to_vec(r).map_err(|_| RECORD)?;
        let temp = self.dir.join(format!(".catalog-{}", random()?.as_str()));
        save(&temp, &bytes).map_err(|_| RECORD)?;
        if fs::rename(&temp, self.dir.join(FILE)).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(RECORD);
        }
        lock.sync_all().map_err(|_| RECORD)
    }
    fn summary(&self, r: &Record, c: &Claim, at: u64) -> String {
        let p = self.profile;
        json!({
            "localOnly":true,"state":r.stage,"grantId":format!("cg-{}",c.ticket),
            "checkCode":c.code(&p.site),"site":p.site,"environment":c.target.environment,
            "audience":c.audience(),"issued":r.issued,"deadline":r.issued+REVIEW,
            "expired":!c.valid(&p.site,at),
            "canWait":r.stage.can_wait()&&c.valid(&p.site,at),
        })
        .to_string()
    }
}

// Return a local journal view with no request locator or one-use material.
// Read only under the same lock as submission, recovery and redemption.
pub(crate) fn local_summary(
    dir: &Path,
    profile: &Profile,
    key: &SigningKey,
) -> Result<serde_json::Value> {
    let client = Client::new(dir, profile, key)?;
    let _lock = lock(dir)?;
    let at = now()?;
    let Some(record) = client.read(at)? else {
        return Ok(json!({"state":"empty","expired":null,"deadline":null}));
    };
    // The journal MAC covers the profile, device, stage and issue time.
    // Do not derive a pickup secret or reconstruct a grant ID for this view.
    let deadline = record.issued + REVIEW;
    Ok(json!({
        "state":record.stage,
        "expired":at >= deadline,
        "deadline":deadline
    }))
}

// Return only a locator and comparison fields. Reconstruct the entire
// original receipt while holding the journal lock so that a resumed wait,
// another submission, or a different client cannot inherit this lookup.
pub(crate) fn session_review(
    dir: &Path,
    p: &Profile,
    key: &SigningKey,
    receipt: &serde_json::Value,
) -> Result<serde_json::Value> {
    let _lock = lock(dir)?;
    let client = Client::new(dir, p, key)?;
    let at = now()?;
    let r = client.read(at)?.ok_or(MISMATCH)?;
    if r.stage != Stage::Submitted {
        return Err(MISMATCH);
    }
    let (c, _) = client.recover(&r)?;
    let current: serde_json::Value = decode(client.summary(&r, &c, at).as_bytes())?;
    if &current != receipt {
        return Err(MISMATCH);
    }
    let link = CatalogLink::new(&p.site, &c, at).ok_or(MISMATCH)?;
    Ok(json!({
        "localOnly":true, "remoteChecked":false, "scope":"cloudCatalog",
        "site":p.site, "environment":c.target.environment, "provider":c.target.provider,
        "audience":c.audience(),
        "review":{"id":current["grantId"],"checkCode":current["checkCode"],
                  "deadline":current["deadline"],"url":link.url()}
    }))
}

// Validate a present record without deriving a pickup secret or rendering
// a status report. A new client may legitimately have no record.
pub(crate) fn verify_record(dir: &Path, p: &Profile, key: &SigningKey) -> Result<()> {
    Client::new(dir, p, key)?.read(now()?).map(|_| ())
}

fn lock(dir: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(dir)
        .map_err(|_| BUSY)?;
    f.try_lock().map_err(|_| BUSY)?;
    Ok(f)
}

fn watch_receipt(query: &grants::Watch, reply: &[u8]) -> Result<String> {
    let receipt: grants::WatchReceipt = decode(reply)?;
    if receipt.nonce != query.nonce
        || receipt.ticket != query.claim.ticket
        || !matches!(
            receipt.state.as_str(),
            "pending" | "approved" | "denied" | "inactive" | "collected"
        )
    {
        return Err(DENIED);
    }
    Ok(receipt.state)
}

/// Only the MCP session that received a successful submission receipt
/// and then observed approval may enter here. Re-verify the exact journal
/// under the CLI lock and make one pickup attempt. No waiting or resubmit.
pub(crate) fn read_approved(
    dir: &Path,
    p: &Profile,
    key: &SigningKey,
    http: Transport,
    id: &str,
) -> Result<Vec<String>> {
    let lock = lock(dir)?;
    let started = Instant::now();
    let at = now()?;
    let client = Client::new(dir, p, key)?;
    let mut r = client.read(at)?.ok_or(MISMATCH)?;
    let (c, secret) = client.recover(&r)?;
    if r.stage != Stage::Submitted
        || !c.valid(&p.site, at)
        || id.strip_prefix("cg-") != Some(c.ticket.as_str())
    {
        return Err(MISMATCH);
    }
    client.publish(&lock, &mut r, Stage::Waiting)?;
    let ids = poll(p, &http, &c, &secret, started, Poll::Once, |stage| {
        client.publish(&lock, &mut r, stage)
    })?;
    serde_json::from_str(&ids).map_err(|_| LOST)
}

// This single destination is chosen by the host, never by a tool argument.
// Load it only after the local request checks and before publishing a journal.
fn assertion(dir: &Path, site: &str, at: u64, exchange: bool) -> Result<Zeroizing<String>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join("workload.jwt"))
        .map_err(|_| INVALID)?;
    if file.metadata().map_err(|_| INVALID)?.mode() & 0o7777 != 0o400 {
        return Err(INVALID);
    }
    let mut raw = private_bytes(file)?;
    if raw.last() == Some(&b'\n') {
        raw.pop();
    }
    let jwt = std::str::from_utf8(&raw).map_err(|_| INVALID)?;
    let valid = if exchange {
        grants::workload::exchange_destination(site, jwt, at)
    } else {
        grants::workload::addressed_to(site, jwt, at)
    };
    if !valid {
        return Err(INVALID);
    }
    Ok(Zeroizing::new(jwt.to_string()))
}

fn render_link(link: &CatalogLink, (cols, rows): (usize, usize)) -> Result<String> {
    use qrcodegen::{QrCode, QrCodeEcc};
    let qr = QrCode::encode_text(&link.url(), QrCodeEcc::Medium).map_err(|_| INVALID)?;
    let width = qr.size() as usize + 8;
    if cols <= width.max(65) || rows < width.div_ceil(2) + 3 {
        return Err("Enlarge the terminal to show the catalog lookup QR.");
    }
    let mut screen = terminal_qr::cells(&qr);
    screen.push_str("Catalog lookup only. Check the account and original request.\r\nEnter to hide (up to 60 s). Hiding does not revoke the request.");
    Ok(screen)
}

pub(crate) fn run(
    dir: &Path,
    p: &Profile,
    key: &SigningKey,
    http: Transport,
    mode: &str,
    args: &[String],
) -> Result<String> {
    if !p.valid() {
        return Err(INVALID);
    }
    let client = Client::new(dir, p, key)?;
    let exchange = matches!(mode, "request-oauth" | "check-oauth");
    if matches!(mode, "check-wag" | "check-oauth") && args.is_empty() {
        let _jwt = assertion(dir, &p.site, now()?, exchange)?;
        return Ok(
            json!({"localOnly":true,"destinationMatched":true,"timeValid":true,
            "signatureChecked":false,"permissionChecked":false})
            .to_string(),
        );
    }
    if mode == "window-status" && args.is_empty() {
        return window::inspect(&client, http).map(|(summary, _)| summary.to_string());
    }
    if mode == "status" && args.is_empty() {
        let at = now()?;
        let Some(r) = client.read(at)? else {
            return Ok(json!({"localOnly":true,"state":"empty","canWait":false}).to_string());
        };
        let (c, _) = client.recover(&r)?;
        return Ok(client.summary(&r, &c, at));
    }
    if mode == "review-link" {
        let [id, options @ ..] = args else {
            return Err(USAGE);
        };
        if options.is_empty() {
            return Ok(client.lookup_link(id)?.0.url());
        }
        if options != ["--qr"] {
            return Err(USAGE);
        }
        let size = terminal_qr::terminal()?;
        let (link, deadline) = client.lookup_link(id)?;
        let screen = render_link(&link, size)?;
        let remaining = deadline.saturating_sub(now()?);
        if remaining == 0 {
            return Err(MISMATCH);
        }
        terminal_qr::display(&screen, remaining.min(60))?;
        return Ok(String::new());
    }
    if let ("check-outcome", [id]) = (mode, args) {
        return client.check_outcome(id);
    }
    if let ("check-resume", [id]) = (mode, args) {
        return client.check_resume(id);
    }
    if let ("watch", [id]) = (mode, args) {
        let at = now()?;
        let r = client.read(at)?.ok_or(MISMATCH)?;
        let (c, _) = client.recover(&r)?;
        client.require_resumable(&r, &c, id, at)?;
        let mut query = grants::Watch {
            claim: c,
            timestamp: at,
            nonce: random()?.to_string(),
            public_key: client.enrollment.public_key.clone(),
            signature: String::new(),
        };
        let sig: Signature = key.sign(query.message(&p.site).as_bytes());
        query.signature = STANDARD.encode(sig.to_der());
        let encoded = Zeroizing::new(serde_json::to_vec(&query).map_err(|_| INVALID)?);
        let reply = http.call(&format!("{}/v1/grants/watch", p.site), Some(&encoded), None)?;
        let checked = now()?;
        let state = watch_receipt(&query, &reply)?;
        if !query.claim.valid(&p.site, checked)
            || client
                .read(checked)?
                .is_none_or(|current| current.tag != r.tag)
        {
            return Err(DENIED);
        }
        return Ok(json!({"grantId":id,"remoteState":state,"checkedAt":checked,
            "reviewDeadline":query.claim.issued+REVIEW,"readPerformed":false})
        .to_string());
    }
    let window = mode == "read-window";
    let (resume, report) = match (mode, args) {
        ("request" | "request-wag" | "request-oauth" | "read" | "read-window", []) => (None, false),
        ("read" | "read-window", [flag]) if flag == "--gateway-report" => (None, true),
        ("wait", [id]) => (Some(id), false),
        ("wait", [id, flag]) if flag == "--gateway-report" => (Some(id), true),
        _ => return Err(USAGE),
    };
    let lock = lock(dir)?;
    let started = Instant::now();
    let at = now()?;
    let old = client.read(at)?;
    let mut r = if resume.is_some() {
        old.ok_or(MISMATCH)?
    } else {
        if old.is_some_and(|r| at - r.issued < REVIEW) {
            return Err(EXISTING);
        }
        Record {
            issued: if window { at } else { at.saturating_sub(1) },
            nonce: random()?.to_string(),
            stage: Stage::Unconfirmed,
            tag: String::new(),
        }
    };
    let (c, secret) = client.recover(&r)?;
    if let Some(id) = resume {
        client.require_resumable(&r, &c, id, at)?;
    } else {
        let token = matches!(mode, "request-wag" | "request-oauth")
            .then(|| assertion(dir, &p.site, at, exchange))
            .transpose()?;
        client.publish(&lock, &mut r, Stage::Unconfirmed)?;
        submit(
            p,
            key,
            client.enrollment.public_key.clone(),
            &http,
            &c,
            window,
            token.as_ref().map(|v| {
                if exchange {
                    Workload::Exchange(v)
                } else {
                    Workload::Direct(v)
                }
            }),
        )?;
        client.publish(&lock, &mut r, Stage::Submitted)?;
        if matches!(mode, "request" | "request-wag" | "request-oauth") {
            return Ok(client.summary(&r, &c, now()?));
        }
    }
    // Even a lost collection reply could have consumed the one-shot pickup.
    // A resumed wait is only ever allowed to query that exact same claim.
    if r.stage != Stage::Waiting {
        client.publish(&lock, &mut r, Stage::Waiting)?;
    }
    if window {
        eprintln!(
            "{}\n{} · {}\n核对码 {}\n客户端 {}\n授权编号 cg-{}\n使用已批准的环境时段，仅领取本次模型列表授权。",
            p.site,
            c.audience(),
            p.target.environment,
            c.code(&p.site),
            c.device,
            c.ticket
        );
    } else {
        show(p, &c);
    }
    let ids = poll(
        p,
        &http,
        &c,
        &secret,
        started,
        Poll::UntilDecision,
        |stage| client.publish(&lock, &mut r, stage),
    )?;
    format_models(p, ids, report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    struct Temp(std::path::PathBuf);
    impl Temp {
        fn new() -> Self {
            let d = env::temp_dir()
                .canonicalize()
                .unwrap()
                .join(format!("dk-record-{}", random().unwrap().as_str()));
            directory(&d, true).unwrap();
            Self(d)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    pub(super) fn profile() -> Profile {
        Profile {
            site: "https://accounts.example.org".into(),
            owner: B64.encode([3; 32]),
            target: Target {
                gateway: "models.example.org".into(),
                environment: "demo".into(),
                provider: "openai".into(),
                issuer: B64.encode(
                    grants::key(&B64.encode([8; 32]))
                        .unwrap()
                        .verifying_key()
                        .as_bytes(),
                ),
            },
        }
    }
    fn client<'a>(d: &'a Temp, p: &'a Profile, key: &'a SigningKey) -> Client<'a> {
        Client {
            dir: &d.0,
            profile: p,
            key,
            enrollment: Enrollment::new(p, key).unwrap(),
        }
    }
    fn record(at: u64) -> Record {
        Record {
            issued: at,
            nonce: B64.encode([5; 32]),
            stage: Stage::Unconfirmed,
            tag: String::new(),
        }
    }
    #[test]
    fn local_summary_authenticates_the_record_without_exposing_a_locator() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let client = client(&d, &p, &key);
        let at = now().unwrap();
        for stage in [
            Stage::Unconfirmed,
            Stage::Submitted,
            Stage::Waiting,
            Stage::Denied,
            Stage::Reading,
            Stage::Read,
        ] {
            for expired in [false, true] {
                let mut r = record(if expired { at - REVIEW } else { at });
                client.publish(&lock(&d.0).unwrap(), &mut r, stage).unwrap();
                let bytes = fs::read(d.0.join(FILE)).unwrap();
                assert_eq!(
                    local_summary(&d.0, &p, &key).unwrap(),
                    json!({
                        "state":stage,"expired":expired,"deadline":r.issued+REVIEW
                    })
                );
                assert!(local_summary(&d.0, &p, &SigningKey::random(&mut OsRng)).is_err());
                assert_eq!(bytes, fs::read(d.0.join(FILE)).unwrap());
            }
        }
    }
    #[test]
    fn watch_requires_exact_nonce_ticket_and_closed_state_set() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let original = client(&d, &p, &key);
        let (claim, _) = original.recover(&record(100)).unwrap();
        let query = grants::Watch {
            claim,
            public_key: original.enrollment.public_key,
            signature: String::new(),
            timestamp: 101,
            nonce: random().unwrap().to_string(),
        };
        let ok = json!({"ticket":query.claim.ticket,"nonce":query.nonce,"state":"approved"});
        assert_eq!(
            watch_receipt(&query, ok.to_string().as_bytes()).unwrap(),
            "approved"
        );
        for (name, value) in [
            ("nonce", json!(query.claim.ticket)),
            ("ticket", json!(query.nonce)),
            ("state", json!("read")),
            ("token", json!("unexpected")),
            ("state", json!(true)),
        ] {
            let mut bad = ok.clone();
            bad[name] = value;
            assert!(watch_receipt(&query, bad.to_string().as_bytes()).is_err());
        }
    }

    #[test]
    fn recovery_requires_unchanged_device_profile_stage_and_nonce() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let guard = lock(&d.0).unwrap();
        let original = client(&d, &p, &key);
        let mut r = record(110);
        original.publish(&guard, &mut r, Stage::Submitted).unwrap();
        let (c, s) = original.recover(&r).unwrap();
        let raw = fs::read_to_string(d.0.join(FILE)).unwrap();
        for text in [
            p.site.as_str(),
            p.owner.as_str(),
            s.as_str(),
            c.ticket.as_str(),
            c.device.as_str(),
            p.target.gateway.as_str(),
            "sk1.",
        ] {
            assert!(!raw.contains(text));
        }
        let loaded = original.read(111).unwrap().unwrap();
        let (c2, s2) = original.recover(&loaded).unwrap();
        assert!(c == c2 && s.as_str() == s2.as_str());
        assert!(original.read(109).is_err());
        assert!(
            client(&d, &p, &SigningKey::random(&mut OsRng))
                .read(111)
                .is_err()
        );
        for i in 0..6 {
            let mut q = profile();
            match i {
                0 => q.owner = B64.encode([7; 32]),
                1 => q.site = "https://other.example.org".into(),
                2 => q.target.gateway = "other.example.org".into(),
                3 => q.target.environment = "other".into(),
                4 => q.target.provider = "gemini".into(),
                _ => {
                    q.target.issuer = B64.encode(
                        grants::key(&B64.encode([4; 32]))
                            .unwrap()
                            .verifying_key()
                            .as_bytes(),
                    )
                }
            }
            assert!(q.valid() && client(&d, &q, &key).read(111).is_err());
        }
        for (field, changed) in [
            ("nonce", json!(B64.encode([6; 32]))),
            ("issued", json!(100)),
            ("tag", json!(B64.encode([1; 32]))),
            ("stage", json!("denied")),
            ("extra", json!(true)),
        ] {
            let mut bad: serde_json::Value = serde_json::from_str(&raw).unwrap();
            bad[field] = changed;
            fs::write(d.0.join(FILE), bad.to_string()).unwrap();
            assert!(original.read(111).is_err());
        }
    }

    #[test]
    fn catalog_lock_and_unexpired_record_block_new_and_stale_operations() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let guard = lock(&d.0).unwrap();
        let client = client(&d, &p, &key);
        let at = now().unwrap();
        let mut r = record(at - 1);
        let call = |mode: &str, args: &[String]| {
            run(
                &d.0,
                &p,
                &key,
                Transport {
                    loopback: Some("192.0.2.1:443".parse().unwrap()),
                },
                mode,
                args,
            )
        };
        assert_eq!(call("request", &[]), Err(BUSY));
        assert!(!d.0.join(FILE).exists());
        client.publish(&guard, &mut r, Stage::Unconfirmed).unwrap();
        let status =
            || serde_json::from_str::<serde_json::Value>(&call("status", &[]).unwrap()).unwrap();
        let s = status();
        assert!(s["localOnly"] == true && s["canWait"] == true);
        let id = s["grantId"].as_str().unwrap().to_string();
        assert_eq!(call("wait", std::slice::from_ref(&id)), Err(BUSY));
        drop(guard);
        assert_eq!(call("wait", &["cg-stale".into()]), Err(MISMATCH));
        for stage in [
            Stage::Submitted,
            Stage::Waiting,
            Stage::Reading,
            Stage::Denied,
            Stage::Read,
        ] {
            client.publish(&lock(&d.0).unwrap(), &mut r, stage).unwrap();
            let info = status();
            assert_eq!(info["grantId"], id);
            assert_eq!(info["deadline"], at - 1 + REVIEW);
            assert_eq!(call("read", &[]), Err(EXISTING));
            assert_eq!(call("request", &[]), Err(EXISTING));
            if !stage.can_wait() {
                assert_eq!(info["canWait"], false);
                assert_eq!(call("wait", std::slice::from_ref(&id)), Err(MISMATCH));
            }
        }
        let mut stale = record(at - REVIEW);
        client
            .publish(&lock(&d.0).unwrap(), &mut stale, Stage::Submitted)
            .unwrap();
        let s = status();
        assert!(s["expired"] == true && s["canWait"] == false);
        assert_eq!(
            call("wait", &[s["grantId"].as_str().unwrap().into()]),
            Err(MISMATCH)
        );
    }

    #[test]
    fn lookup_link_matches_only_the_current_submitted_catalog_without_mutations() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let client = client(&d, &p, &key);
        let at = now().unwrap();
        let mut r = record(at - 2);
        let (c, secret) = client.recover(&r).unwrap();
        let id = format!("cg-{}", c.ticket);
        let link = |id: &str| {
            run(
                &d.0,
                &p,
                &key,
                Transport::default(),
                "review-link",
                &[id.into()],
            )
        };
        assert_eq!(link(&id), Err(MISMATCH));
        for stage in [
            Stage::Submitted,
            Stage::Waiting,
            Stage::Unconfirmed,
            Stage::Denied,
            Stage::Reading,
            Stage::Read,
        ] {
            let guard = lock(&d.0).unwrap();
            client.publish(&guard, &mut r, stage).unwrap();
            assert_eq!(link(&id), Err(BUSY));
            drop(guard);
            let before = fs::read(d.0.join(FILE)).unwrap();
            assert_eq!(link(&c.ticket), Err(MISMATCH));
            assert_eq!(link(&format!("cg-{}", p.owner)), Err(MISMATCH));
            if matches!(stage, Stage::Submitted | Stage::Waiting) {
                let url = link(&id).unwrap();
                let hint = CatalogLink::parse(&url).unwrap();
                assert!(hint.matches(&p.site, &c, at));
                assert!(!url.contains(secret.as_str()) && !url.contains(&r.nonce));
                let screen = render_link(&hint, (100, 50)).unwrap();
                let (n, decoded) = terminal_qr::decode(&screen);
                assert_eq!(decoded, url);
                assert!(render_link(&hint, (n, 50)).is_err());
                assert!(render_link(&hint, (100, 10)).is_err());
            } else {
                assert_eq!(link(&id), Err(MISMATCH));
            }
            assert_eq!(fs::read(d.0.join(FILE)).unwrap(), before);
        }
        let mut stale = record(at - REVIEW);
        client
            .publish(&lock(&d.0).unwrap(), &mut stale, Stage::Submitted)
            .unwrap();
        assert_eq!(
            link(&format!("cg-{}", client.recover(&stale).unwrap().0.ticket)),
            Err(MISMATCH)
        );
    }

    #[test]
    fn session_review_requires_the_original_submitted_receipt_under_lock() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let client = client(&d, &p, &key);
        let at = now().unwrap();
        let mut r = record(at - 1);
        let guard = lock(&d.0).unwrap();
        client.publish(&guard, &mut r, Stage::Submitted).unwrap();
        let (claim, secret) = client.recover(&r).unwrap();
        let receipt: serde_json::Value = decode(client.summary(&r, &claim, at).as_bytes()).unwrap();
        let review = |receipt: &serde_json::Value| session_review(&d.0, &p, &key, receipt);
        assert_eq!(review(&receipt), Err(BUSY));
        drop(guard);
        let snapshot = fs::read(d.0.join(FILE)).unwrap();
        let response = review(&receipt).unwrap();
        assert_eq!(
            response["review"]["url"],
            CatalogLink::new(&p.site, &claim, at).unwrap().url()
        );
        for hidden in [secret.as_str(), &r.nonce, &r.tag, &claim.device, &p.owner] {
            assert!(!response.to_string().contains(hidden));
        }
        for field in [
            "site",
            "environment",
            "checkCode",
            "deadline",
            "issued",
            "grantId",
            "audience",
            "state",
            "canWait",
        ] {
            let mut changed = receipt.clone();
            changed[field] = json!(null);
            assert_eq!(review(&changed), Err(MISMATCH));
        }
        assert_eq!(snapshot, fs::read(d.0.join(FILE)).unwrap());
        for stage in [
            Stage::Unconfirmed,
            Stage::Waiting,
            Stage::Reading,
            Stage::Denied,
            Stage::Read,
        ] {
            client.publish(&lock(&d.0).unwrap(), &mut r, stage).unwrap();
            assert_eq!(review(&receipt), Err(MISMATCH));
        }
        let mut other = record(at);
        client
            .publish(&lock(&d.0).unwrap(), &mut other, Stage::Submitted)
            .unwrap();
        assert_eq!(review(&receipt), Err(MISMATCH));
    }

    #[test]
    fn outcome_matches_only_the_saved_request_without_reopening_it() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let client = client(&d, &p, &key);
        let at = now().unwrap();
        let outcome = |id: &str, signer: &SigningKey| {
            run(
                &d.0,
                &p,
                signer,
                Transport::default(),
                "check-outcome",
                &[id.to_owned()],
            )
        };
        let mut previous = format!("cg-{}", B64.encode([1; 32]));
        assert!(outcome(&previous, &key).is_err());
        for expired in [false, true] {
            for (stage, pickup, models) in [
                (Stage::Unconfirmed, "unconfirmed", "notRecorded"),
                (Stage::Submitted, "unconfirmed", "notRecorded"),
                (Stage::Waiting, "unconfirmed", "notRecorded"),
                (Stage::Denied, "denied", "notRecorded"),
                (Stage::Reading, "verified", "uncertain"),
                (Stage::Read, "verified", "verified"),
            ] {
                let mut r = record(if expired { at - REVIEW } else { at });
                r.nonce = random().unwrap().to_string();
                let (claim, _) = client.recover(&r).unwrap();
                let id = format!("cg-{}", claim.ticket);
                let guard = lock(&d.0).unwrap();
                client.publish(&guard, &mut r, stage).unwrap();
                assert_eq!(outcome(&id, &key), Err(BUSY));
                drop(guard);
                let before = fs::read(d.0.join(FILE)).unwrap();
                assert!(outcome(&previous, &key).is_err());
                assert!(outcome(&id, &SigningKey::random(&mut OsRng)).is_err());
                assert!(outcome(&claim.ticket, &key).is_err());
                let data = outcome(&id, &key).unwrap();
                assert_eq!(
                    serde_json::from_str::<serde_json::Value>(&data).unwrap(),
                    json!({
                        "localOnly":true,"remoteChecked":false,"identityMatched":true,"requestMatched":true,
                        "state":stage,"deadline":r.issued+REVIEW,"expired":expired,
                        "pickupEvidence":pickup,"modelListEvidence":models,
                        "deliveryConfirmed":false,"retryAuthorized":false
                    })
                );
                assert_eq!(
                    client.check_resume(&id).is_ok(),
                    !expired && stage.can_wait()
                );
                assert_eq!(before, fs::read(d.0.join(FILE)).unwrap());
                previous = id;
            }
        }
    }

    #[test]
    fn resume_check_cannot_race_a_locked_pickup_or_accept_an_older_request() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let client = client(&d, &p, &key);
        let at = now().unwrap();
        let mut r = record(at - 2);
        let id = format!("cg-{}", client.recover(&r).unwrap().0.ticket);
        assert_eq!(client.check_resume(&id), Err(MISMATCH));
        let guard = lock(&d.0).unwrap();
        client.publish(&guard, &mut r, Stage::Waiting).unwrap();
        assert_eq!(client.check_resume(&id), Err(BUSY));
        drop(guard);
        assert!(client.check_resume(&id).is_ok());
        let mut other = record(at - 1);
        client
            .publish(&lock(&d.0).unwrap(), &mut other, Stage::Submitted)
            .unwrap();
        let before = fs::read(d.0.join(FILE)).unwrap();
        assert_eq!(client.check_resume(&id), Err(MISMATCH));
        assert_eq!(fs::read(d.0.join(FILE)).unwrap(), before);
    }

    #[test]
    fn corrupt_or_shared_journal_is_not_replaced() {
        let d = Temp::new();
        let p = profile();
        let key = SigningKey::random(&mut OsRng);
        let path = d.0.join(FILE);
        let other = d.0.join("other");
        save(&other, b"private").unwrap();
        let reject = || {
            for mode in ["request", "status", "read"] {
                assert_eq!(
                    run(
                        &d.0,
                        &p,
                        &key,
                        Transport {
                            loopback: Some("192.0.2.1:443".parse().unwrap())
                        },
                        mode,
                        &[]
                    ),
                    Err(RECORD)
                );
            }
        };
        symlink(&other, &path).unwrap();
        reject();
        assert!(path.is_symlink());
        fs::remove_file(&path).unwrap();
        fs::hard_link(&other, &path).unwrap();
        reject();
        assert_eq!(fs::metadata(&other).unwrap().nlink(), 2);
        fs::remove_file(&path).unwrap();
        save(&path, b"{").unwrap();
        reject();
        assert_eq!(fs::read(&path).unwrap(), b"{");
        client(&d, &p, &key)
            .publish(
                &lock(&d.0).unwrap(),
                &mut record(now().unwrap()),
                Stage::Submitted,
            )
            .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        reject();
        assert_eq!(fs::read(&other).unwrap(), b"private");
    }
}
