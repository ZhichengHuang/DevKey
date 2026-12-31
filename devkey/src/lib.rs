//! The privileged boundary. No HTTP, shell, or caller-supplied paths enter the executor.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use devkey_protocol::details::Details;
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
pub mod alerts;
pub mod catalog;
mod clock;
pub use clock::continuous_time;
mod discovery;
pub use discovery::{discovery_tool, system_capabilities};
#[path = "../approval_policy.rs"]
mod approval_policy;
use approval_policy::approval_options;
pub use approval_policy::{DECISION_SECONDS, operation_policy};
mod environments;
pub mod issuer;
mod receipts;
pub use receipts::{RECOVERY_NOT_FOUND, RecoveryCheck};
mod tickets;
use devkey_protocol::catalog as models;
use devkey_protocol::receipt;
pub mod network;
pub mod round_guard;
use devkey_protocol::grant::OPERATION as GATEWAY;
use devkey_protocol::{LEASE_SECONDS, MAX_NETWORK_ROUNDS, NETWORK_ROUNDS, Network};
use network::Readiness;
pub use receipt::MAX_RESTART_USES;

pub fn random() -> String {
    Uuid::new_v4().to_string()
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn label(s: &str) -> bool {
    (1..=90).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}
#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub mac: String,
    pub project: String,
    pub uid: u32,
    pub service: String,
    pub reader: String,
    pub approver: String,
}
fn public(s: &str) -> Result<VerifyingKey> {
    let raw = B64.decode(s)?;
    ensure!(
        raw.len() == 65 && raw[0] == 4,
        "expected uncompressed P-256 key"
    );
    Ok(VerifyingKey::from_sec1_bytes(&raw)?)
}
impl Config {
    pub fn restart_enabled(&self) -> bool {
        self.service != "network-only"
    }
    pub fn validate(&self, system: bool) -> Result<()> {
        ensure!(
            Uuid::parse_str(&self.mac).is_ok() && label(&self.project) && self.uid > 0,
            "invalid Mac, project or UID"
        );
        ensure!(
            devkey_protocol::pairing::system_service(&self.service) == Some(system),
            "invalid service"
        );
        ensure!(
            public(&self.reader)? != public(&self.approver)?,
            "use two different keys"
        );
        Ok(())
    }
}
pub use devkey_protocol::{Phone, Scope};
fn verify(key: &str, message: &str, sig: &str) -> Result<()> {
    let sig = Signature::from_der(&B64.decode(sig)?)?;
    public(key)?
        .verify(message.as_bytes(), &sig)
        .map_err(|_| anyhow::anyhow!("invalid signature"))
}
// Bind the resolved operation and optional declaration before creating a
// phone request. Only propose() assigns identity, session and deadline.
struct Proposal<'a> {
    operation: &'a str,
    resource: String,
    reason: &'a str,
    network_target: Option<Network>,
    details: Option<Details>,
}

#[derive(Serialize)]
pub struct Grant {
    #[serde(rename = "checkCode")]
    check_code: String,
    // A revision is only for concurrency control and UI. The approver
    // signs the actual text. Never accept any superseded text again.
    #[serde(rename = "reasonRevision")]
    reason_revision: usize,
    #[serde(skip)]
    prior_reasons: Vec<(String, String)>,
    #[serde(skip)]
    ticket: Option<tickets::Ticket>,
    pub scope: Scope,
    state: &'static str,
    remaining: u8,
    // Present on registered network tasks only. While waiting this advertises
    // support to the phone. After approval it reflects the signed choice.
    #[serde(rename = "networkRounds", skip_serializing_if = "Option::is_none")]
    network_rounds: Option<bool>,
    #[serde(skip)]
    applied_call: Option<String>,
    // Fresh per activation. A local observer can only check this round,
    // never authorize a change or discover the originating connection.
    #[serde(skip)]
    round_check: Option<String>,
    // Only the originating MCP client may inspect this. Invalidate it on
    // the next reservation, including attempts that fail before activation.
    #[serde(skip)]
    last_round_restore: Option<Value>,
    #[serde(skip)]
    progress: Option<receipt::Progress>,
    #[serde(rename = "revokedByPhone")]
    revoked_by_phone: bool,
    // Operator-only receipt, never included in snapshots or MCP replies.
    #[serde(skip)]
    local_revocation: Option<Value>,
    until: u64,
    #[serde(skip)]
    calls: HashMap<String, Value>,
    #[serde(skip)]
    lease: Option<issuer::Lease>,
    #[serde(skip)]
    cloud_signature: Option<zeroize::Zeroizing<String>>,
}
impl Grant {
    // Remaining uses strictly decrease at reservation, including failures.
    // A step may only spend a *previously observed* count once. No counter
    // is issued for a task with an ambiguous or unsuccessful earlier effect.
    fn guarded_uses(&self, at: u64) -> Option<u8> {
        (self.state == "active"
            && self.remaining > 0
            && at < self.until
            && self
                .calls
                .values()
                .all(|r| r["ok"] == true && r["auditRecorded"] == true))
        .then_some(self.remaining)
    }

    fn guard_required(&self) -> bool {
        self.calls
            .values()
            .any(|r| r.get("expectedRemaining").is_some())
    }

    fn submitted_reason(&self, reason: &str) -> bool {
        self.scope.reason == reason || self.prior_reasons.iter().any(|(old, _)| old == reason)
    }
    fn close(&mut self, status: &'static str) {
        self.applied_call = None;
        self.round_check = None;
        self.state = status;
        self.remaining = 0;
        self.lease = None;
        self.cloud_signature = None;
    }
}
pub trait Handler: Send {
    fn persist_pause(&mut self, _environment: &str) -> Result<()> {
        bail!("environment persistence unavailable")
    }
    fn suspended(&self) -> Result<Duration> {
        clock::suspended()
    }
    fn wall_time(&self) -> u64 {
        now()
    }
    fn record(&mut self, at: u64, id: &str, event: &str) -> Result<()>;
    fn restart(&mut self) -> Result<()>;
}
#[derive(Default)]
struct Cleanup {
    logged: bool,
    tracked_undo: bool,
}

pub struct Manager<H> {
    pub config: Config,
    handler: H,
    grants: BTreeMap<String, Grant>,
    current_tasks: HashMap<String, String>,
    // One idle-connection generation. A guard can prevent a stale proposal,
    // never approve a task. Not serialized into grants, audits or snapshots.
    request_guards: HashMap<String, String>,
    grant_guards: HashMap<String, issuer::GrantGuard>,
    // At most one non-authorizing receipt per live connection. Never in
    // snapshots or phone responses. Cleared on a new task or disconnect.
    finished_tasks: HashMap<String, Value>,
    nonces: HashMap<String, u64>,
    alerts: Option<alerts::Channel>,
    recent: receipts::Recent,
    start: Instant,
    wall: u64,
    suspended: Duration,
    stopped: bool,
    phone_id: String,
    phone_revoked: bool,
    revocation_saved: bool,
    network: Option<network::Controller>,
    // Retain the owner across disconnect, removal of the grant and a
    // failed recovery. Never infer it from another grant or the target.
    recovery_owner: Option<(String, u8)>,
    issuer: Option<issuer::Issuer>,
    catalog: Option<catalog::Policy>,
    paused: BTreeMap<String, bool>,
}
impl<H: Handler> Manager<H> {
    pub fn new(config: Config, handler: H, system: bool) -> Result<Self> {
        config.validate(system)?;
        let (_, phone_id) = devkey_protocol::phone_keys(&config.reader, &config.approver)?;
        Ok(Self {
            phone_id,
            phone_revoked: false,
            revocation_saved: false,
            config,
            suspended: handler.suspended()?,
            handler,
            grants: BTreeMap::new(),
            current_tasks: HashMap::new(),
            request_guards: HashMap::new(),
            grant_guards: HashMap::new(),
            finished_tasks: HashMap::new(),
            nonces: HashMap::new(),
            alerts: None,
            recent: receipts::Recent::default(),
            start: Instant::now(),
            wall: now(),
            stopped: false,
            network: None,
            recovery_owner: None,
            issuer: None,
            catalog: None,
            paused: BTreeMap::new(),
        })
    }
    pub fn with_network(mut self, network: network::Controller) -> Self {
        // Startup already attempted recovery under the service lock. Do not
        // repeatedly overwrite an ambiguous state on the watchdog's timer.
        if network.pending().is_some() {
            self.stop();
        }
        self.network = Some(network);
        self
    }
    /// Local operator guidance only. A later stop will only verify this target.
    pub fn recovery_verify_only(&self) -> bool {
        self.recovery_required()
            && self
                .network
                .as_ref()
                .is_some_and(network::Controller::verification_only)
    }
    /// Local status only. None outside a pending verify-only recovery.
    /// A matching marker never certifies the actual network state.
    pub fn recovery_verify_recorded(&self) -> Option<bool> {
        self.recovery_verify_only().then(|| {
            self.network
                .as_ref()
                .is_some_and(network::Controller::verification_recorded)
        })
    }

    fn recovery_required(&self) -> bool {
        self.network.as_ref().and_then(|n| n.pending()).is_some()
            && !self.grants.values().any(|g| g.state == "applied")
    }
    fn restore_if_idle(&mut self) -> Cleanup {
        if !self.recovery_required() {
            return Cleanup::default();
        }
        let network = self.network.as_mut().unwrap();
        let attempted = network.activation_attempted();
        let outcome = network.restore_pending();
        let ok = outcome.is_ok();
        let logged = self.handler.record(
            now(),
            "-",
            if !ok {
                "recovery_required"
            } else if attempted {
                "network_restored"
            } else {
                "network_preparation_cleared"
            },
        );
        if let Some((id, attempt)) = &self.recovery_owner {
            let recovery = if !ok {
                receipt::Recovery::NeedsRecovery
            } else if !attempted {
                receipt::Recovery::NoRecord
            } else if logged.is_err() {
                receipt::Recovery::RestoredWithoutLog
            } else {
                receipt::Recovery::Restored
            };
            let progress = receipt::Progress {
                attempt: *attempt,
                recovery,
            };
            self.recent.update_network(id, progress, None);
            if let Some(g) = self.grants.get_mut(id) {
                g.progress = Some(progress);
            }
            if ok {
                self.recovery_owner = None;
            }
        }
        if !ok {
            self.stopped = true;
            for g in self.grants.values_mut() {
                if matches!(g.state, "active" | "waiting") {
                    g.close("revoked")
                }
            }
        }
        Cleanup {
            logged: ok && logged.is_ok(),
            tracked_undo: matches!(outcome, Ok(network::Restoration::TrackedUndo)),
        }
    }
    pub fn tick(&mut self, at: u64) {
        self.expire_alerts(at);
        self.recent.expire(at);
        // Only an explicit stop can retry an ambiguous recovery. In particular,
        // a latched clock rollback must not re-run it every second.
        if self.stopped {
            self.nonces.retain(|_, t| *t > at);
            return;
        }
        let elapsed = self.wall.saturating_add(self.start.elapsed().as_secs());
        let Ok(suspended) = self.handler.suspended() else {
            self.stop();
            return;
        };
        if at.saturating_add(2) < elapsed {
            self.stop();
            return;
        }
        if clock::changed(self.suspended, suspended) {
            self.suspended = suspended;
            self.revoke_live();
            self.restore_if_idle();
            let _ = self.handler.record(at, "-", "wake_revoked");
        }
        // Track forward jumps including sleep. Never extend a grant when the clock goes back.
        if at > elapsed.saturating_add(2) {
            self.wall = at;
            self.start = Instant::now()
        }
        for g in self.grants.values_mut() {
            if matches!(g.state, "waiting" | "active" | "applied") && at >= g.until {
                g.close("expired");
                let _ = self.handler.record(at, &g.scope.id, "expired");
            }
        }
        if !self.stopped {
            self.restore_if_idle();
        }
        self.nonces.retain(|_, t| *t > at);
    }
    pub fn stop(&mut self) {
        self.alerts = None;
        if self.stopped {
            self.restore_if_idle();
            return;
        }
        self.stopped = true;
        self.revoke_live();
        self.restore_if_idle();
        let _ = self.handler.record(now(), "-", "stop");
    }
    fn revoke_live(&mut self) {
        self.grant_guards.clear();
        for g in self.grants.values_mut() {
            if matches!(g.state, "waiting" | "active" | "applied") {
                g.close("revoked");
            }
        }
    }
    pub fn finish(&mut self, session: &str) {
        self.retire_session(session);
    }

    // Failure to log must never prevent revocation or network recovery.
    fn retire_session(&mut self, session: &str) -> bool {
        self.grant_guards.remove(session);
        self.request_guards.remove(session);
        self.finished_tasks.remove(session);
        self.current_tasks.remove(session);
        let mut recorded = true;
        self.grants.retain(|id, g| {
            if g.scope.session == session {
                self.recent.finish(g);
                recorded &= self.handler.record(now(), id, "finished").is_ok();
                false
            } else {
                true
            }
        });
        if !self.stopped && self.recovery_required() {
            recorded &= self.restore_if_idle().logged;
        }
        recorded
    }

    // The authority lock spans comparison, cleanup and receipt publication.
    // A delayed retry must never tear down a newer task on this connection.
    fn finish_task(&mut self, session: &str, id: &str) -> Result<Value> {
        if let Some(receipt) = self.finished_tasks.get(session) {
            ensure!(receipt["id"] == id, "current task required");
            return Ok(receipt.clone());
        }
        let g = self
            .current_tasks
            .get(session)
            .filter(|current| current.as_str() == id)
            .and_then(|key| self.grants.get(key))
            .filter(|g| g.scope.session == session && g.scope.operation != GATEWAY)
            .context("current task required")?;
        ensure!(
            !self
                .grants
                .values()
                .any(|other| other.scope.session == session && other.scope.operation == GATEWAY),
            "separate gateway session required"
        );
        let state = g.state;
        let applied = g.applied_call.clone();
        if state == "applied" {
            let (target, preview) = Network::parse(&g.scope.operation, &g.scope.resource)
                .context("invalid network task")?;
            ensure!(
                applied.is_some()
                    && preview == (self.config.service == "preview")
                    && self.network.as_ref().and_then(|n| n.pending()) == Some(&target),
                "network recovery record mismatch"
            );
        }
        let recorded = self.retire_session(session);
        ensure!(!self.recovery_required(), "network recovery required");
        let receipt = json!({"finished":true, "id":id, "preview":self.config.service=="preview",
            "stateBeforeFinish":state, "appliedCallId":applied, "restoredOnFinish":state=="applied",
            "auditRecorded":recorded});
        self.finished_tasks
            .insert(session.to_owned(), receipt.clone());
        Ok(receipt)
    }

    /// Deny-only control for the local operator. A changed reason invalidates
    /// the old code. A racing approval does not prevent revocation.
    pub fn revoke_task(&mut self, id: &str, code: &str, preview: bool, at: u64) -> Result<Value> {
        self.tick(at);
        ensure!(
            preview == (self.config.service == "preview"),
            "wrong service mode"
        );
        let grant = self
            .grants
            .get_mut(id)
            .filter(|g| g.check_code == code)
            .context("task missing or changed, check local status")?;
        if let Some(receipt) = &grant.local_revocation {
            let mut historical = receipt.clone();
            historical["replayed"] = json!(true);
            return Ok(historical);
        }
        let previous = grant.state;
        ensure!(
            matches!(previous, "waiting" | "active" | "applied"),
            "task already closed"
        );
        let applied = previous == "applied";
        if applied {
            ensure!(
                self.recovery_owner
                    .as_ref()
                    .is_some_and(|(owner, _)| owner == id)
                    && self.network.as_ref().and_then(|n| n.pending()).is_some(),
                "network state uncertain, use emergency stop"
            );
        }
        grant.close("revoked");
        grant.until = at;
        let logged = self.handler.record(at, id, "local_revoke").is_ok();
        // Never skip recovery when the revocation log fails. Do not touch
        // another session's network test when retiring a different grant.
        let restored_and_logged = applied && self.restore_if_idle().logged;
        let required = self.recovery_required();
        let receipt = json!({"id":id, "checkCode":code, "preview":preview,
            "stateBeforeRevoke":previous, "state":"revoked", "replayed":false,
            "restoredOnRevoke":applied && !required, "recoveryRequired":required,
            "auditRecorded":logged && (!applied || restored_and_logged)});
        self.grants
            .get_mut(id)
            .expect("revocation retains the grant")
            .local_revocation = Some(receipt.clone());
        Ok(receipt)
    }

    pub fn phone_id(&self) -> &str {
        &self.phone_id
    }
    pub fn phone_revoked(&self) -> bool {
        self.phone_revoked
    }
    /// Called before accepting clients when either configured key is retired.
    pub fn with_revoked_phone(mut self, both_saved: bool) -> Self {
        self.phone_revoked = true;
        self.revocation_saved = both_saved;
        self.stopped = true;
        self
    }
    /// The server holds the same exclusive manager lock as all phone decisions.
    /// A write error still stops this process and revokes outstanding grants.
    pub fn revoke_phone(
        &mut self,
        expected: &str,
        persist: impl FnOnce(&Config) -> Result<()>,
    ) -> Result<Value> {
        ensure!(expected == self.phone_id, "phone fingerprint changed");
        if !self.revocation_saved {
            self.phone_revoked = true;
            self.recent = receipts::Recent::default();
            self.revocation_saved = persist(&self.config).is_ok();
            self.stop();
            let _ = self.handler.record(
                now(),
                &self.phone_id,
                if self.revocation_saved {
                    "phone_revoked"
                } else {
                    "phone_revocation_unsaved"
                },
            );
        }
        Ok(self.snapshot())
    }
    pub fn snapshot(&self) -> Value {
        json!({
            "mac":self.config.mac, "project":self.config.project, "uid":self.config.uid,
            "service":self.config.service,"stopped":self.stopped,
            "phoneId":self.phone_id,"phoneRevoked":self.phone_revoked,
            "revocationSaved":self.revocation_saved,
            "pausedEnvironments":self.paused_status(),"configuredEnvironments":self.environments(),
            "recoveryRequired":self.recovery_required(),
            "pendingNetwork":self.network.as_ref().and_then(|n|n.pending()),
            "grants":self.grants.values().collect::<Vec<_>>()
        })
    }
    fn registered_network(&self, operation: &Value) -> Result<Network> {
        self.network
            .iter()
            .flat_map(|n| n.targets())
            .find(|t| operation == t.operation())
            .cloned()
            .context("network operation not registered")
    }
    fn network_readiness(&mut self, target: &Network) -> Readiness {
        if self.recovery_required() {
            return Readiness::RecoveryRequired;
        }
        if self.stopped {
            return Readiness::Stopped;
        }
        if self.grants.values().any(|g| {
            g.scope.operation.starts_with("network.")
                && matches!(g.state, "waiting" | "active" | "applied")
        }) {
            return Readiness::Busy;
        }
        self.network
            .as_mut()
            .map_or(Readiness::Unknown, |n| n.check(target))
    }
    /// Local startup readback, independent of grant history. Only inspect
    /// the exact recovered setting if the loaded policy still contains it.
    pub fn startup_readiness(&mut self) -> Option<Readiness> {
        let target = self.network.as_ref()?.startup_target()?.clone();
        Some(self.network_readiness(&target))
    }
    /// A local-only diagnostic. It neither creates a grant nor accepts a target.
    pub fn network_report(&mut self) -> Value {
        let targets = self
            .network
            .as_ref()
            .map(|n| n.targets().to_vec())
            .unwrap_or_default();
        let checks: Vec<_> = targets
            .into_iter()
            .map(|target| {
                let readiness = self.network_readiness(&target);
                json!({"target":target,"readiness":readiness})
            })
            .collect();
        json!({"preview":self.config.service=="preview", "stopped":self.stopped,
            "recoveryRequired":self.recovery_required(), "checks":checks})
    }
    pub fn phone(&mut self, p: Phone, at: u64) -> Result<Value> {
        self.tick(at);
        ensure!(!self.phone_revoked, "phone revoked");
        if p.action == devkey_protocol::alerts::ACTION {
            return self.set_alerts(p, at);
        }
        let lookup = matches!(
            p.action.as_str(),
            receipt::BASELINE_QUERY
                | receipt::QUERY
                | receipt::NETWORK_QUERY
                | receipt::RESTART_QUERY
        );
        if p.action == "inbox" || lookup {
            let (ts, tail) = p.id.split_once(':').context("bad nonce")?;
            let (nonce, query) = if lookup {
                let (nonce, digest) = tail.split_once(':').context("bad lookup")?;
                ensure!(
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                    "bad digest"
                );
                (nonce, Some(digest))
            } else {
                (tail, None)
            };
            ensure!(
                at.abs_diff(ts.parse()?) <= 60
                    && Uuid::parse_str(nonce).is_ok()
                    && !self.nonces.contains_key(&p.id)
                    && self.nonces.len() < 1024,
                "stale read"
            );
            let text = if p.action == receipt::BASELINE_QUERY {
                receipt::baseline_message(&self.config.mac, &p.id)
            } else if p.action == receipt::RESTART_QUERY {
                receipt::restart_message(&self.config.mac, &p.id)
            } else if p.action == receipt::NETWORK_QUERY {
                receipt::network_message(&self.config.mac, &p.id)
            } else if query.is_some() {
                receipt::message(&self.config.mac, &p.id)
            } else {
                format!("devkey.inbox.v1\n{}\n{}", self.config.mac, p.id)
            };
            verify(&self.config.reader, &text, &p.signature)?;
            self.nonces.insert(p.id.clone(), at.saturating_add(125));
            return match query {
                Some(digest) if p.action == receipt::BASELINE_QUERY => {
                    self.baseline_confirmation(digest, at)
                }
                Some(digest) => self.confirmation(digest, &p.action),
                None => {
                    let mut inbox = self.snapshot();
                    if let Some(grants) = inbox["grants"].as_array_mut() {
                        for grant in grants {
                            if grant.get("networkRounds").is_some() {
                                grant["networkReceipt"] = json!(true);
                                grant["networkBaseline"] = json!(true);
                            } else if grant["scope"]["operation"] == "service.restart" {
                                grant["restartReceipt"] = json!(true);
                            }
                        }
                    }
                    if let Some(offer) = self.offer() {
                        inbox["alerts"] = json!(offer);
                    }
                    Ok(inbox)
                }
            };
        }
        let g = self.grants.get_mut(&p.id).context("unknown request")?;
        verify(
            &self.config.approver,
            &g.scope.message(&p.action),
            &p.signature,
        )?;
        if p.action == devkey_protocol::PAUSE_ENVIRONMENT {
            ensure!(
                matches!(g.state, "waiting" | "active"),
                "decision no longer valid"
            );
            let environment = g
                .scope
                .environment()
                .context("not an environment grant")?
                .to_owned();
            let mut result = self.pause_environment(&environment, at)?;
            self.recent
                .remember(&p, at, Some(result["saved"] == true), None);
            result["id"] = json!(p.id);
            return Ok(result);
        }
        let (status, uses, lifetime) = match (g.state, p.action.as_str()) {
            ("waiting", devkey_protocol::grant::VERIFY)
                if g.scope.operation == GATEWAY
                    && g.ticket.is_some()
                    && devkey_protocol::grant::parse_verification(&g.scope.resource).is_some() =>
            {
                ("active", 1, 60)
            }
            ("waiting", "issue" | "renewable")
                if g.scope.operation == GATEWAY
                    && g.ticket.is_none()
                    && devkey_protocol::grant::parse(&g.scope.resource).is_some() =>
            {
                ("active", 1, 60)
            }
            ("waiting", "deny") => ("denied", 0, 0),
            ("waiting", action) => {
                let option = approval_options(&g.scope.operation)
                    .iter()
                    .find(|option| option.action == action)
                    .context("decision no longer valid")?;
                ("active", option.max_uses, option.valid_seconds)
            }
            ("active" | "applied", "revoke") => ("revoked", 0, 0),
            _ => bail!("decision no longer valid"),
        };
        // Revocation must succeed even with a full disk.
        let log = self.handler.record(at, &p.id, &p.action);
        if uses > 0 {
            log?;
        }
        if g.scope.operation == GATEWAY {
            g.lease = (status == "active").then(|| issuer::Lease::new(&p.action, at));
        }
        if status == "active" && g.network_rounds.is_some() {
            g.network_rounds = Some(p.action == NETWORK_ROUNDS);
        }
        g.applied_call = None;
        g.round_check = None;
        g.state = status;
        g.revoked_by_phone = p.action == "revoke";
        g.remaining = uses;
        g.until = at + lifetime;
        if let Some(action) = models::cloud_action(&g.scope.operation, &g.scope.resource) {
            g.until = g.until.min(g.scope.deadline);
            g.cloud_signature = (status == "active" && p.action == action)
                .then(|| zeroize::Zeroizing::new(p.signature.clone()));
        }
        self.recent.remember(&p, at, None, Some(g));
        self.restore_if_idle();
        ensure!(
            !self.recovery_required(),
            "manual network recovery required"
        );
        Ok(json!({"id":p.id,"state":status}))
    }
    fn propose(&mut self, session: &str, proposal: Proposal<'_>, at: u64) -> Result<Value> {
        let Proposal {
            operation,
            resource,
            reason,
            network_target,
            details,
        } = proposal;
        ensure!(devkey_protocol::valid_reason(reason), "invalid reason");
        if let Some(g) = self.grants.values().find(|g| {
            g.scope.session == session
                && matches!(g.state, "waiting" | "active" | "denied" | "applied")
        }) {
            ensure!(
                g.submitted_reason(reason)
                    && g.scope.details == details
                    && g.scope.operation == operation
                    && g.scope.resource == resource,
                "finish existing task first"
            );
            return Ok(json!(g));
        }
        // A late retry after expiry, revocation or the last use must not
        // silently ask the phone again. Return only the latest MCP task on
        // this connection. mac_finish explicitly ends that retry window.
        if operation != GATEWAY
            && let Some(g) = self
                .current_tasks
                .get(session)
                .and_then(|id| self.grants.get(id))
            && g.scope.session == session
            && g.scope.operation == operation
            && g.submitted_reason(reason)
            && g.scope.resource == resource
        {
            ensure!(g.scope.details == details, "finish existing task first");
            return Ok(json!(g));
        }
        // Bound the entire inbox below one Noise response.
        ensure!(self.grants.len() < 32, "too many requests");
        if let Some(d) = &details {
            // Reserve space for all 32 ordinary entries, later reason
            // revisions, recovery state and the phone's alert offer.
            let size = |v: &Details| serde_json::to_vec(v).expect("validated details").len() + 11;
            let used: usize = self
                .grants
                .values()
                .filter_map(|g| g.scope.details.as_ref())
                .map(size)
                .sum();
            ensure!(used + size(d) <= 8192, "request details inbox full");
        }
        if let Some(target) = network_target {
            match self.network_readiness(&target) {
                Readiness::Ready => (),
                Readiness::Busy => bail!("another network request is pending or active"),
                Readiness::AlreadyActive => bail!("network target already active"),
                _ => bail!("network baseline unavailable, check settings on the Mac"),
            }
        }
        let id = random();
        let deadline = at
            + if models::cloud_action(operation, &resource).is_some() {
                models::SECONDS
            } else {
                DECISION_SECONDS
            };
        let scope = Scope {
            mac: self.config.mac.clone(),
            id: id.clone(),
            session: session.into(),
            uid: self.config.uid,
            project: self.config.project.clone(),
            operation: operation.into(),
            resource,
            reason: reason.into(),
            details,
            deadline,
        };
        ensure!(scope.valid_details(), "invalid declaration for this target");
        self.handler.record(at, &id, "requested")?;
        self.request_guards.remove(session);
        self.finished_tasks.remove(session);
        let g = Grant {
            check_code: scope.check_code(),
            reason_revision: 0,
            prior_reasons: Vec::new(),
            ticket: None,
            scope,
            state: "waiting",
            remaining: 0,
            network_rounds: operation.starts_with("network.").then_some(true),
            applied_call: None,
            round_check: None,
            last_round_restore: None,
            progress: operation
                .starts_with("network.")
                .then_some(receipt::Progress {
                    attempt: 0,
                    recovery: receipt::Recovery::NoRecord,
                }),
            revoked_by_phone: false,
            local_revocation: None,
            until: deadline,
            calls: HashMap::new(),
            lease: None,
            cloud_signature: None,
        };
        let result = json!(g);
        if operation != GATEWAY {
            self.current_tasks.insert(session.to_owned(), id.clone());
        }
        self.grants.insert(id, g);
        Ok(result)
    }
    /// Local scripts can check a specific live round without joining the
    /// originating MCP session. Never forward its task, receipts or IDs.
    pub fn check_network_round(
        &mut self,
        operation: &str,
        pin: &str,
        preview: bool,
        at: u64,
    ) -> Result<u64> {
        const INVALID: &str = "network round unavailable";
        ensure!(
            !self.stopped && !self.phone_revoked && preview == (self.config.service == "preview"),
            INVALID
        );
        let g = self
            .grants
            .values()
            .find(|g| {
                g.state == "applied"
                    && g.until > at
                    && g.scope.operation == operation
                    && g.round_check.as_deref() == Some(pin)
                    && self.current_tasks.get(&g.scope.session) == Some(&g.scope.id)
            })
            .context(INVALID)?;
        let session = g.scope.session.clone();
        let until = g.until;
        let task = self.current_task(&session, at)?;
        ensure!(
            task["networkConfirmed"] == true && task["roundCheck"] == pin,
            INVALID
        );
        Ok(until)
    }

    // A client may have lost a reply or no longer remember the request ID.
    // Look up only the latest MCP task on this connection, even if terminal.
    // The execution receipts stay local and separate from phone confirmations.
    fn current_task(&mut self, session: &str, mut at: u64) -> Result<Value> {
        let preview = self.config.service == "preview";
        let Some(id) = self.current_tasks.get(session).cloned() else {
            return Ok(json!({"preview":preview,"grant":null,"receipts":{},
                "networkConfirmed":false,"secondsLeft":0}));
        };
        let g = self
            .grants
            .get(&id)
            .filter(|g| g.scope.session == session && g.scope.operation != GATEWAY)
            .context("unknown task")?;
        let mut confirmed = false;
        let mut baseline = false;
        let between = g.state == "active" && g.last_round_restore.is_some();
        if g.state == "applied" || between {
            let (target, mode) = Network::parse(&g.scope.operation, &g.scope.resource)
                .context("invalid network task")?;
            ensure!(mode == preview, "mode mismatch");
            if between {
                // A stored receipt describes an earlier point in time. The
                // OS can have changed again since the successful restore.
                baseline = self
                    .network
                    .as_mut()
                    .is_some_and(|n| n.confirm_baseline(&target));
            } else {
                confirmed = g.round_check.is_some()
                    && g.applied_call
                        .as_ref()
                        .is_some_and(|call| g.calls.contains_key(call))
                    && g.calls
                        .values()
                        .all(|r| r["ok"] == true && r["auditRecorded"] == true)
                    && self
                        .network
                        .as_mut()
                        .is_some_and(|n| n.confirm_applied(&target));
            }
            // A system getter can block past expiry or across sleep. Re-read
            // the grant after the normal watchdog checks, never renew it.
            let observed = self.handler.wall_time();
            self.tick(observed);
            at = at.max(observed);
            ensure!(!self.stopped, "emergency stop active");
        }
        // A failed observation between rounds breaks continuity. Retire
        // only this approval, even if a later getter happens to look clean.
        // Preserve the historical restore receipt and any external changes.
        if between && !baseline {
            let grant = self.grants.get_mut(&id).context("task ended")?;
            if grant.state == "active" {
                grant.close("revoked");
                let _ = self.handler.record(at, &id, "round_baseline_lost");
            }
        }
        // Once an applied setting or its recovery record cannot be verified,
        // a later matching read must not revive this round or any unused
        // rounds. Keep the current call and recovery ownership for cleanup.
        if !between && !confirmed {
            let grant = self.grants.get_mut(&id).context("task ended")?;
            if grant.state == "applied" && grant.round_check.take().is_some() {
                grant.remaining = 0;
                let _ = self.handler.record(at, &id, "round_setting_lost");
            }
        }
        let grant = self.grants.get(&id).context("task ended")?;
        let seconds = if matches!(grant.state, "waiting" | "active" | "applied") {
            grant.until.saturating_sub(at)
        } else {
            0
        };
        let mut task = json!({"preview":preview,"grant":grant,"receipts":grant.calls,
            "networkConfirmed":confirmed && grant.state == "applied" && seconds > 0,
            "appliedCallId":grant.applied_call,
            "secondsLeft":seconds});
        if task["networkConfirmed"] == true {
            task["roundCheck"] = json!(grant.round_check);
        }
        if let Some(restore) = &grant.last_round_restore {
            task["lastRoundRestore"] = restore.clone();
            task["baselineConfirmed"] = json!(
                baseline
                    && grant.state == "active"
                    && grant.remaining > 0
                    && grant.network_rounds == Some(true)
                    && seconds > 0
            );
        }
        Ok(task)
    }

    // Restore only the exact currently applied round. No prior receipt or
    // delayed cleanup may undo a newer round. Hold the authority lock across
    // restoration. Re-enable remaining uses only after verified cleanup.
    fn restore_round(&mut self, session: &str, id: &str, call: &str, at: u64) -> Result<Value> {
        let g = self
            .grants
            .get_mut(id)
            .filter(|g| {
                g.scope.session == session
                    && g.state == "applied"
                    && g.network_rounds == Some(true)
                    && g.applied_call.as_deref() == Some(call)
            })
            .context("current network round required")?;
        let (target, preview) = Network::parse(&g.scope.operation, &g.scope.resource)
            .context("invalid network task")?;
        ensure!(
            preview == (self.config.service == "preview"),
            "mode mismatch"
        );
        let remaining = g.remaining;
        let controller = self.network.as_mut().context("network disabled")?;
        ensure!(
            controller.pending() == Some(&target),
            "missing network recovery record"
        );
        let confirmed = controller.confirm_applied(&target);
        g.close("spent");
        // Cleanup must still run when the audit disk fills or a setting
        // changes. A conflict latches the same stop as expiry or revoke.
        let cleanup = self.restore_if_idle();
        // A baseline observed during cleanup or a missing verification marker
        // invalidates the earlier observation even if recovery succeeded.
        let confirmed = confirmed && cleanup.tracked_undo;
        ensure!(!self.recovery_required(), "network recovery required");
        let round_logged = self
            .handler
            .record(
                at,
                id,
                if confirmed && cleanup.logged {
                    "round_restored"
                } else {
                    "round_invalidated"
                },
            )
            .is_ok();
        let g = self.grants.get_mut(id).unwrap();
        let recorded = cleanup.logged && round_logged;
        if recorded && confirmed && remaining > 0 {
            g.remaining = remaining;
            g.state = "active";
        }
        self.tick(self.handler.wall_time());
        ensure!(!self.stopped, "emergency stop active");
        let g = self.grants.get_mut(id).unwrap();
        let result = json!({"id":id,"preview":preview,"restored":true,"callId":call,
            "auditRecorded":recorded,"confirmedBeforeRestore":confirmed,
            "state":g.state,"remaining":g.remaining,"until":g.until});
        g.last_round_restore = Some(result.clone());
        Ok(result)
    }

    fn clarify(&mut self, session: &str, args: Value, at: u64) -> Result<Value> {
        self.revise_reason(session, args, at, false)
    }

    fn revise_reason(
        &mut self,
        session: &str,
        args: Value,
        at: u64,
        gateway_ticket: bool,
    ) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        struct Change {
            id: String,
            expected_revision: usize,
            reason: String,
        }
        let change: Change =
            serde_json::from_value(args).map_err(|_| anyhow::anyhow!("invalid clarification"))?;
        ensure!(
            devkey_protocol::valid_reason(&change.reason),
            "invalid reason"
        );
        let g = self
            .grants
            .get_mut(&change.id)
            .filter(|g| {
                g.scope.session == session
                    && if gateway_ticket {
                        g.scope.operation == GATEWAY && g.ticket.is_some()
                    } else {
                        g.scope.operation != GATEWAY
                            && self.current_tasks.get(session) == Some(&change.id)
                    }
            })
            .context("unknown request")?;
        ensure!(
            g.state == "waiting" && at < g.scope.deadline,
            "request no longer pending"
        );
        if change.reason == g.scope.reason {
            // An identical retry after a lost reply may name the preceding version.
            ensure!(
                change.expected_revision == g.reason_revision
                    || change.expected_revision.checked_add(1) == Some(g.reason_revision),
                "refresh current task"
            );
            return Ok(json!(g));
        }
        ensure!(
            change.expected_revision == g.reason_revision,
            "refresh current task"
        );
        ensure!(
            g.reason_revision < devkey_protocol::MAX_REASON_REVISIONS,
            "clarification limit reached"
        );
        // A -> B -> A would make a delayed signature over A valid again.
        ensure!(!g.submitted_reason(&change.reason), "superseded reason");
        let mut scope = g.scope.clone();
        scope.reason = change.reason;
        let check_code = scope.check_code();
        ensure!(
            check_code != g.check_code && g.prior_reasons.iter().all(|(_, old)| old != &check_code),
            "choose a different clarification"
        );
        self.handler.record(at, &change.id, "reason_updated")?;
        let old_scope = std::mem::replace(&mut g.scope, scope);
        let old_code = std::mem::replace(&mut g.check_code, check_code);
        g.prior_reasons.push((old_scope.reason, old_code));
        g.reason_revision = g.prior_reasons.len();
        if let Some(ticket) = &mut g.ticket {
            ticket.rotate();
        }
        Ok(json!(g))
    }

    pub fn local(&mut self, session: &str, name: &str, args: Value, at: u64) -> Result<Value> {
        self.tick(at);
        if discovery_tool(name) {
            return self.discover(session, name, &args, at);
        }
        ensure!(!self.stopped, "emergency stop active");
        let mut args = args;
        if matches!(
            name,
            "mac_request"
                | "mac_request_network"
                | "provider_request_models"
                | "asc_request"
                | "request_capability"
        ) && let Some(presented) = args
            .as_object_mut()
            .and_then(|fields| fields.remove("requestGuard"))
        {
            // Consume under the same authority lock as proposal creation.
            // A failed preflight must not leave an old request replayable.
            ensure!(
                !self.current_tasks.contains_key(session)
                    && self
                        .request_guards
                        .get(session)
                        .is_some_and(|g| presented.as_str() == Some(g.as_str())),
                "Stale request guard. Inspect mac_current_task on the original connection. Do not resubmit."
            );
            self.request_guards.remove(session);
        }
        let details = if name == "request_capability" {
            tickets::take_details(&mut args)?
        } else {
            None
        };
        self.native_tool(session, name, args, details, at)
    }

    fn native_tool(
        &mut self,
        session: &str,
        name: &str,
        args: Value,
        details: Option<Details>,
        at: u64,
    ) -> Result<Value> {
        let fields = args.as_object().context("expected object")?;
        let allowed: &[&str] = match name {
            "mac_finish" if !fields.is_empty() => &["id"],
            "mac_list_operations" | "mac_current_task" | "mac_finish" => &[],
            "request_capability" => &["capability", "why"],
            "add_reason" => &["ticket", "why"],
            "mac_request" | "asc_request" => &["reason"],
            "provider_request_models" => &["provider", "reason"],
            "mac_request_network" => &["operation", "reason"],
            "mac_status" => &["id"],
            "mac_update_reason" => return self.clarify(session, args, at),
            "mac_perform" | "mac_restore_network" => &["id", "callId"],
            _ => bail!("unknown tool"),
        };
        let expected = if name == "mac_perform" {
            fields
                .get("expectedRemaining")
                .map(|value| {
                    value
                        .as_u64()
                        .and_then(|n| u8::try_from(n).ok())
                        .filter(|n| (1..=MAX_RESTART_USES.max(MAX_NETWORK_ROUNDS)).contains(n))
                        .context("invalid expectedRemaining")
                })
                .transpose()?
        } else {
            None
        };
        ensure!(
            fields.len() == allowed.len() + usize::from(expected.is_some())
                && allowed.iter().all(|key| args[key].is_string()),
            "invalid arguments"
        );
        match name {
            "request_capability" => return self.request_capability(session, &args, details, at),
            "add_reason" => return self.add_reason(session, &args, at),
            "mac_current_task" => return self.current_task(session, at),
            "mac_list_operations" => return Ok(self.operations()),
            "mac_finish" => {
                if let Some(id) = args["id"].as_str() {
                    return self.finish_task(session, id);
                }
                self.finish(session);
                ensure!(!self.recovery_required(), "network recovery required");
                return Ok(json!({"finished":true}));
            }
            "asc_request" => {
                return self.propose(
                    session,
                    Proposal {
                        operation: models::ASC_OPERATION,
                        resource: self.asc_resource()?,
                        reason: args["reason"].as_str().unwrap(),
                        network_target: None,
                        details,
                    },
                    at,
                );
            }
            "provider_request_models" => {
                let provider = serde_json::from_value(args["provider"].clone())
                    .map_err(|_| anyhow::anyhow!("unknown provider"))?;
                let resource = self.catalog_resource(provider)?;
                return self.propose(
                    session,
                    Proposal {
                        operation: models::OPERATION,
                        resource,
                        reason: args["reason"].as_str().unwrap(),
                        network_target: None,
                        details,
                    },
                    at,
                );
            }
            "mac_request" | "mac_request_network" => {
                let (operation, resource, network_target) = if name == "mac_request" {
                    ensure!(self.config.restart_enabled(), "service restart disabled");
                    ("service.restart", self.config.service.clone(), None)
                } else {
                    let target = self.registered_network(&args["operation"])?;
                    (
                        target.operation(),
                        target.resource(self.config.service == "preview"),
                        Some(target),
                    )
                };
                let reason = args["reason"].as_str().unwrap();
                return self.propose(
                    session,
                    Proposal {
                        operation,
                        resource,
                        reason,
                        network_target,
                        details,
                    },
                    at,
                );
            }
            _ => (),
        }
        let id = args["id"].as_str().unwrap();
        if name == "mac_restore_network" {
            return self.restore_round(session, id, args["callId"].as_str().unwrap(), at);
        }
        let g = self
            .grants
            .get_mut(id)
            .filter(|g| g.scope.session == session && g.scope.operation != GATEWAY)
            .context("unknown request")?;
        if name == "mac_status" {
            return Ok(json!(g));
        }
        ensure!(
            !matches!(
                g.scope.operation.as_str(),
                models::OPERATION | models::ASC_OPERATION
            ),
            "use the approved external read tool"
        );
        let call = args["callId"].as_str().unwrap();
        ensure!(label(call), "invalid callId");
        if let Some(previous) = g.calls.get(call) {
            // Only the exact original argument tuple may replay a receipt.
            ensure!(
                previous.get("expectedRemaining") == fields.get("expectedRemaining"),
                "step already recorded, check get_status"
            );
            return Ok(previous.clone());
        }
        if let Some(count) = expected {
            ensure!(
                g.guarded_uses(at) == Some(count),
                "step state changed, inspect original request and receipts"
            );
        } else {
            ensure!(
                !g.guard_required(),
                "expectedRemaining required for this task"
            );
        }
        ensure!(g.state == "active" && g.remaining > 0, "approval required");
        let target = if g.scope.operation == "service.restart" {
            None
        } else {
            let (target, preview) = Network::parse(&g.scope.operation, &g.scope.resource)
                .context("invalid network scope")?;
            ensure!(
                preview == (self.config.service == "preview"),
                "mode mismatch"
            );
            let ctrl = self.network.as_ref().context("network disabled")?;
            ensure!(ctrl.pending().is_none(), "another network test is running");
            Some(target)
        };
        // All operations are serialized, including decision changes. Reserve before side effects.
        self.handler.record(at, id, "reserved")?;
        g.last_round_restore = None;
        g.remaining -= 1;
        if g.remaining == 0 {
            g.close("spent")
        }
        // Audit sync and network preflight can block across a sleep. Recheck
        // immediately before the mutation and after network verification.
        let current = |until: u64| {
            let wall = self.handler.wall_time();
            wall.saturating_add(2) >= at
                && wall < until
                && self
                    .handler
                    .suspended()
                    .is_ok_and(|v| !clock::changed(self.suspended, v))
        };
        let repeated = g.network_rounds == Some(true);
        let ok = if let Some(t) = target {
            let end = if repeated {
                g.until
            } else {
                at + LEASE_SECONDS
            };
            let success = self
                .network
                .as_mut()
                .unwrap()
                .apply_checked(&t, || current(g.until))
                .is_ok()
                && current(end);
            let attempt = g.calls.len() as u8 + 1;
            let pending = self.network.as_ref().and_then(|n| n.pending()).is_some();
            if pending {
                self.recovery_owner = Some((id.to_owned(), attempt));
            }
            let progress = receipt::Progress {
                attempt,
                recovery: if pending {
                    receipt::Recovery::Pending
                } else {
                    receipt::Recovery::NoRecord
                },
            };
            g.progress = Some(progress);
            g.round_check = success.then(|| format!("nr1-{}", random()));
            self.recent
                .update_network(id, progress, g.round_check.as_deref());
            if success {
                g.state = "applied";
                g.applied_call = Some(call.into());
                g.until = end;
            }
            success
        } else {
            current(g.until) && self.handler.restart().is_ok()
        };
        let recorded = self
            .handler
            .record(at, id, if ok { "completed" } else { "failed" })
            .is_ok();
        // Never keep a change applied or allow more attempts if its
        // completion could not be audited, even for a single-use change.
        // Guarded restart failures may have had partial effects. Do not
        // advertise remaining uses or allow another step on this grant.
        if !recorded || ((repeated || expected.is_some()) && !ok) {
            g.close("spent");
        }
        let mut result = json!({"ok":ok,"auditRecorded":recorded,"preview":self.config.service=="preview","remaining":g.remaining,"callId":call,"state":g.state,"until":g.until});
        if let Some(count) = expected {
            result["expectedRemaining"] = json!(count);
        }
        g.calls.insert(call.into(), result.clone());
        self.recent.update_restart(g);
        self.restore_if_idle();
        ensure!(!self.recovery_required(), "network recovery required");
        Ok(result)
    }
}
