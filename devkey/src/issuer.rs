//! Opt-in test issuer for the current user's preview daemon. No provider
//! credentials or long-lived signing key are needed. Only the private pipe
//! returns bearer tokens. The grant MCP endpoint verifies and retires internally.
mod tools;
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as URL;
use devkey_gateway::{
    Gateway, Pool,
    status::{Challenge, Proof, token_hash},
};
use devkey_protocol::grant::{self, OPERATION, TTL, WINDOW};
use ed25519_dalek::{Signer, SigningKey};
use p256::elliptic_curve::rand_core::{OsRng, RngCore};
pub use tools::{VerificationTargets, verification_targets};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub(super) environment: String,
    host: String,
    providers: Vec<String>,
}
// One local submission per idle connection. Keep the original key for
// matching retries against its one existing grant until session retirement.
pub(super) struct GrantGuard {
    key: String,
    targets: Value,
    deadline: u64,
}
pub(super) struct Issuer {
    pub(super) policy: Policy,
    key: SigningKey,
    verifier: Gateway,
}
pub(super) struct Lease {
    end: u64,
    current: Option<Current>,
}
struct Current {
    gid: String,
    digest: [u8; 32],
}
impl Lease {
    pub(super) fn new(action: &str, at: u64) -> Self {
        Self {
            end: at + if action == "renewable" { WINDOW } else { TTL },
            current: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Command {
    List {},
    Request {
        provider: String,
        reason: String,
    },
    Status {
        id: String,
    },
    Collect {
        id: String,
    },
    Renew {
        id: String,
    },
    Check {
        id: String,
        provider: String,
        token: String,
    },
    Finish {},
}

struct Issued {
    token: zeroize::Zeroizing<String>,
    expires: u64,
    renew_until: u64,
    renew_after: Option<u64>,
}
impl Issued {
    fn into_private_reply(self) -> Value {
        json!({"token":self.token.as_str(),"expires":self.expires,
            "renewUntil":self.renew_until,"renewAfter":self.renew_after})
    }
}

impl Policy {
    pub fn valid(&self) -> bool {
        (1..=16).contains(&self.providers.len())
            && self
                .providers
                .iter()
                .all(|p| grant::resource(&self.environment, p, &self.host).is_some())
    }
}

impl Issuer {
    fn new(policy: Policy) -> Result<Self> {
        ensure!(policy.valid(), "invalid gateway policy");
        let mut seed = zeroize::Zeroizing::new([0u8; 32]);
        OsRng
            .try_fill_bytes(seed.as_mut())
            .map_err(|_| anyhow::anyhow!("no signing entropy"))?;
        let key = SigningKey::from_bytes(&seed);
        let rule = json!([{"key":URL.encode(key.verifying_key().as_bytes()),"gidPrefix":"cg-",
            "audience":format!("https://{}",policy.host),"maxSeconds":TTL,
            "providers":policy.providers,"environments":[policy.environment],"origin":"test"}]);
        let verifier = Gateway::from_policy(&serde_json::to_vec(&rule)?)
            .map_err(|_| anyhow::anyhow!("invalid gateway policy"))?;
        Ok(Self {
            policy,
            key,
            verifier,
        })
    }
    fn check(
        &self,
        grant: &Grant,
        token: &str,
        provider: &str,
        at: u64,
    ) -> std::result::Result<Pool, devkey_gateway::Error> {
        self.verifier.authorize_live(
            token,
            &self.policy.environment,
            provider,
            at * 1000,
            |gid| {
                Some(
                    grant.state == "active"
                        && grant.until > at
                        && grant
                            .lease
                            .as_ref()
                            .and_then(|lease| lease.current.as_ref())
                            .is_some_and(|current| {
                                current.gid == gid && current.digest == token_hash(token)
                            }),
                )
            },
        )
    }
    fn issue(
        &self,
        grant: &mut Grant,
        renew: bool,
        at: u64,
        handler: &mut impl Handler,
    ) -> Result<Issued> {
        ensure!(
            grant.state == "active" && at < grant.until,
            "approval required"
        );
        let lease = grant.lease.as_mut().context("approval required")?;
        ensure!(renew == lease.current.is_some(), "wrong issuance step");
        if renew {
            ensure!(
                grant.until < lease.end && grant.until - at <= 60,
                "outside renewal window"
            );
        }
        let (_, provider, _) = if grant.ticket.is_some() {
            ensure!(!renew, "verification grants cannot renew");
            grant::parse_verification(&grant.scope.resource)
        } else {
            grant::parse(&grant.scope.resource)
        }
        .context("invalid grant scope")?;
        let exp = (at + TTL).min(lease.end);
        let gid = format!("cg-{}", Uuid::new_v4().simple());
        let claims = json!({"v":1,"gid":gid,"env":self.policy.environment,"iat":at,"exp":exp,
            "p":[provider],"aud":format!("https://{}",self.policy.host)});
        let signed = format!("sk1.{}", URL.encode(serde_json::to_vec(&claims)?));
        let signature = self.key.sign(signed.as_bytes());
        handler.record(
            at,
            &grant.scope.id,
            if renew {
                "gateway_renewed"
            } else {
                "gateway_issued"
            },
        )?;
        // The old gid is retired atomically under the same lock as phone
        // decisions. Do not cache the token, even for retries.
        let token =
            zeroize::Zeroizing::new(format!("{signed}.{}", URL.encode(signature.to_bytes())));
        lease.current = Some(Current {
            gid,
            digest: token_hash(&token),
        });
        grant.until = exp;
        Ok(Issued {
            token,
            expires: exp,
            renew_until: lease.end,
            renew_after: (exp < lease.end).then_some(exp - 60),
        })
    }
}

impl<H: Handler> Manager<H> {
    pub fn with_gateway(mut self, policy: Policy) -> Result<Self> {
        ensure!(
            self.config.service == "preview" && self.issuer.is_none(),
            "preview only"
        );
        self.issuer = Some(Issuer::new(policy)?);
        Ok(self)
    }
    /// Read-only, no bearer or grant data returned. Only an explicit preview
    /// issuer can sign. Querying does not renew a lease or claim its session.
    pub fn grant_status(&mut self, challenge: &Challenge, at: u64) -> Result<Proof> {
        self.tick(at);
        let issuer = self.issuer.as_ref().context("gateway disabled")?;
        Ok(challenge.answer(&issuer.key, |digest| {
            !self.stopped
                && !self.phone_revoked
                && !self.paused.contains_key(&issuer.policy.environment)
                && self.grants.values().any(|g| {
                    g.scope.operation == OPERATION
                        && g.state == "active"
                        && g.until > at
                        && g.lease
                            .as_ref()
                            .and_then(|l| l.current.as_ref())
                            .is_some_and(|c| &c.digest == digest)
                })
        }))
    }

    pub fn gateway(&mut self, session: &str, args: Value, at: u64) -> Result<Value> {
        self.tick(at);
        ensure!(
            !self.stopped && !self.phone_revoked,
            "emergency stop active"
        );
        let issuer = self.issuer.as_ref().context("gateway disabled")?;
        ensure!(
            !self
                .grants
                .values()
                .any(|g| g.scope.session == session && g.ticket.is_some()),
            "separate gateway connection required"
        );
        let req: Command =
            serde_json::from_value(args).map_err(|_| anyhow::anyhow!("invalid gateway request"))?;
        let policy = &issuer.policy;
        let paused = self.paused.contains_key(&policy.environment);
        ensure!(
            !paused
                || matches!(
                    req,
                    Command::List {} | Command::Status { .. } | Command::Finish {}
                ),
            "environment paused"
        );
        let id = match &req {
            Command::List {} => {
                return Ok(
                    json!({"pool":"test","environment":policy.environment,"paused":paused,
                "providers":policy.providers,"audience":format!("https://{}",policy.host),
                "publicKey":URL.encode(issuer.key.verifying_key().as_bytes())}),
                );
            }
            Command::Request { provider, reason } => {
                ensure!(policy.providers.contains(provider), "unknown provider");
                let resource = grant::resource(&policy.environment, provider, &policy.host)
                    .context("invalid policy")?;
                return self.propose(
                    session,
                    Proposal {
                        operation: OPERATION,
                        resource,
                        reason,
                        network_target: None,
                        details: None,
                    },
                    at,
                );
            }
            Command::Finish {} => {
                self.finish(session);
                return Ok(json!({"finished":true}));
            }
            Command::Check { id, .. }
            | Command::Collect { id }
            | Command::Renew { id }
            | Command::Status { id } => id,
        };
        let grant = self
            .grants
            .get_mut(id)
            .filter(|g| g.scope.session == session && g.scope.operation == OPERATION)
            .context("unknown gateway request")?;
        match req {
            Command::Status { .. } => Ok(json!(grant)),
            Command::Collect { .. } | Command::Renew { .. } => issuer
                .issue(
                    grant,
                    matches!(req, Command::Renew { .. }),
                    at,
                    &mut self.handler,
                )
                .map(Issued::into_private_reply),
            Command::Check {
                provider, token, ..
            } => {
                let pool = issuer.check(grant, &token, &provider, at);
                ensure!(pool == Ok(Pool::Test), "gateway denied");
                Ok(json!({"allowed":true,"pool":"test"}))
            }
            _ => bail!("invalid gateway request"),
        }
    }
}
