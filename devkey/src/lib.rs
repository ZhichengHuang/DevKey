//! The privileged boundary. No HTTP, shell, or caller-supplied paths enter the executor.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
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
    pub fn validate(&self, system: bool) -> Result<()> {
        ensure!(
            Uuid::parse_str(&self.mac).is_ok() && label(&self.project) && self.uid > 0,
            "invalid Mac, project or UID"
        );
        ensure!(
            label(&self.service)
                && if system {
                    self.service.starts_with("devkey.test.") && self.service.len() > 13
                } else {
                    self.service == "preview"
                },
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
#[derive(Serialize)]
pub struct Grant {
    pub scope: Scope,
    state: &'static str,
    remaining: u8,
    until: u64,
    #[serde(skip)]
    calls: HashMap<String, Value>,
}
impl Grant {
    fn close(&mut self, status: &'static str) {
        self.state = status;
        self.remaining = 0;
    }
}
pub trait Handler: Send {
    fn record(&mut self, at: u64, id: &str, event: &str) -> Result<()>;
    fn restart(&mut self) -> Result<()>;
}
pub struct Manager<H> {
    pub config: Config,
    handler: H,
    grants: BTreeMap<String, Grant>,
    nonces: HashMap<String, u64>,
    start: Instant,
    wall: u64,
    stopped: bool,
}
impl<H: Handler> Manager<H> {
    pub fn new(config: Config, handler: H, system: bool) -> Result<Self> {
        config.validate(system)?;
        Ok(Self {
            config,
            handler,
            grants: BTreeMap::new(),
            nonces: HashMap::new(),
            start: Instant::now(),
            wall: now(),
            stopped: false,
        })
    }
    pub fn tick(&mut self, at: u64) {
        let elapsed = self.wall.saturating_add(self.start.elapsed().as_secs());
        if at.saturating_add(2) < elapsed {
            self.stop();
        }
        // Track forward jumps including sleep. Never extend a grant when the clock goes back.
        if at > elapsed.saturating_add(2) {
            self.wall = at;
            self.start = Instant::now()
        }
        for g in self.grants.values_mut() {
            if matches!(g.state, "waiting" | "active") && at >= g.until {
                g.close("expired");
                let _ = self.handler.record(at, &g.scope.id, "expired");
            }
        }
        self.nonces.retain(|_, t| *t > at);
    }
    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        for g in self.grants.values_mut() {
            if matches!(g.state, "waiting" | "active") {
                g.close("revoked");
            }
        }
        let _ = self.handler.record(now(), "-", "stop");
    }
    pub fn finish(&mut self, session: &str) {
        self.grants.retain(|id, g| {
            if g.scope.session == session {
                let _ = self.handler.record(now(), id, "finished");
                false
            } else {
                true
            }
        });
    }
    pub fn snapshot(&self) -> Value {
        json!({"mac":self.config.mac,"project":self.config.project,"uid":self.config.uid,"service":self.config.service,"stopped":self.stopped,
 "grants":self.grants.values().collect::<Vec<_>>()})
    }
    pub fn phone(&mut self, p: Phone, at: u64) -> Result<Value> {
        self.tick(at);
        if p.action == "inbox" {
            let (ts, nonce) = p.id.split_once(':').context("bad nonce")?;
            ensure!(
                at.abs_diff(ts.parse()?) <= 60
                    && Uuid::parse_str(nonce).is_ok()
                    && !self.nonces.contains_key(&p.id)
                    && self.nonces.len() < 1024,
                "stale read"
            );
            verify(
                &self.config.reader,
                &format!("devkey.inbox.v1\n{}\n{}", self.config.mac, p.id),
                &p.signature,
            )?;
            self.nonces.insert(p.id, at + 125);
            return Ok(self.snapshot());
        }
        let g = self.grants.get_mut(&p.id).context("unknown request")?;
        verify(
            &self.config.approver,
            &g.scope.message(&p.action),
            &p.signature,
        )?;
        let (status, uses, lifetime) = match (g.state, p.action.as_str()) {
            ("waiting", "once") => ("active", 1, 60),
            ("waiting", "session") => ("active", 10, 1800),
            ("waiting", "deny") => ("denied", 0, 0),
            ("active", "revoke") => ("revoked", 0, 0),
            _ => bail!("decision no longer valid"),
        };
        // Revocation must succeed even with a full disk.
        let log = self.handler.record(at, &p.id, &p.action);
        if uses > 0 {
            log?;
        }
        g.state = status;
        g.remaining = uses;
        g.until = at + lifetime;
        Ok(json!({"id":p.id,"state":status}))
    }
    pub fn local(&mut self, session: &str, name: &str, args: Value, at: u64) -> Result<Value> {
        self.tick(at);
        ensure!(!self.stopped, "emergency stop active");
        let fields = args.as_object().context("expected object")?;
        let allowed: &[&str] = match name {
            "mac_list_operations" | "mac_finish" => &[],
            "mac_request" => &["reason"],
            "mac_status" => &["id"],
            "mac_perform" => &["id", "callId"],
            _ => bail!("unknown tool"),
        };
        ensure!(
            fields.len() == allowed.len() && allowed.iter().all(|key| args[key].is_string()),
            "invalid arguments"
        );
        match name {
            "mac_list_operations" => {
                return Ok(
                    json!({"operation":"service.restart","resource":self.config.service,"project":self.config.project,"preview":self.config.service=="preview"}),
                );
            }
            "mac_finish" => {
                self.finish(session);
                return Ok(json!({"finished":true}));
            }
            "mac_request" => {
                let reason = args["reason"].as_str().unwrap();
                ensure!(
                    !reason.trim().is_empty()
                        && reason.len() <= 240
                        && !reason.chars().any(|c| c.is_control()
                            || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')),
                    "invalid reason"
                );
                if let Some(g) = self.grants.values().find(|g| {
                    g.scope.session == session && matches!(g.state, "waiting" | "active" | "denied")
                }) {
                    ensure!(g.scope.reason == reason, "finish existing task first");
                    return Ok(json!(g));
                }
                ensure!(self.grants.len() < 64, "too many requests");
                let id = random();
                let scope = Scope {
                    mac: self.config.mac.clone(),
                    id: id.clone(),
                    session: session.into(),
                    uid: self.config.uid,
                    project: self.config.project.clone(),
                    operation: "service.restart".into(),
                    resource: self.config.service.clone(),
                    reason: reason.into(),
                    deadline: at + 120,
                };
                self.handler.record(at, &id, "requested")?;
                let g = Grant {
                    scope,
                    state: "waiting",
                    remaining: 0,
                    until: at + 120,
                    calls: HashMap::new(),
                };
                let result = json!(g);
                self.grants.insert(id, g);
                return Ok(result);
            }
            _ => (),
        }
        let id = args["id"].as_str().unwrap();
        let g = self
            .grants
            .get_mut(id)
            .filter(|g| g.scope.session == session)
            .context("unknown request")?;
        if name == "mac_status" {
            return Ok(json!(g));
        }
        let call = args["callId"].as_str().unwrap();
        ensure!(label(call), "invalid callId");
        if let Some(previous) = g.calls.get(call) {
            return Ok(previous.clone());
        }
        ensure!(g.state == "active" && g.remaining > 0, "approval required");
        // All operations are serialized, including decision changes. Reserve before side effects.
        self.handler.record(at, id, "reserved")?;
        g.remaining -= 1;
        if g.remaining == 0 {
            g.close("spent")
        }
        let ok = self.handler.restart().is_ok();
        let recorded = self
            .handler
            .record(at, id, if ok { "completed" } else { "failed" })
            .is_ok();
        let result = json!({"ok":ok,"auditRecorded":recorded,"preview":self.config.service=="preview","remaining":g.remaining,"callId":call});
        g.calls.insert(call.into(), result.clone());
        Ok(result)
    }
}
