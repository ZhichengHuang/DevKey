//! Real, read-only requests require their own phone action. No test grant,
//! bearer value, caller URL, caller headers or command can start a request.
use super::*;
use devkey_protocol::catalog::{self as wire, Provider};
use std::{sync::Arc, time::Duration};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

pub const KEYCHAIN_SERVICE: &str = "dev.devkey.models.v1";

pub fn valid_secret(bytes: &[u8]) -> bool {
    (16..=512).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Policy {
    allow_external_read: bool,
    pub(super) environment: String,
    providers: Vec<Provider>,
    #[serde(default, deserialize_with = "configured_asc")]
    asc: Option<wire::Asc>,
    #[serde(default, deserialize_with = "configured_host")]
    phone_gateway: Option<String>,
}
// Missing means direct access. An explicit null or malformed gateway
// must never silently fall back to a Keychain credential.
fn configured_host<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}
fn configured_asc<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<wire::Asc>, D::Error> {
    wire::Asc::deserialize(d).map(Some)
}
impl Policy {
    fn asc_resource(&self) -> Option<String> {
        self.asc
            .as_ref()?
            .resource(&self.environment, self.phone_gateway.as_deref()?)
    }

    fn resource(&self, p: Provider) -> String {
        match &self.phone_gateway {
            Some(host) => {
                wire::cloud_resource(&self.environment, p, host).expect("validated policy")
            }
            None => p.resource(&self.environment),
        }
    }
    pub fn registration(&self, config: &Config) -> Result<Value> {
        let host = self
            .phone_gateway
            .as_deref()
            .context("no phone gateway configured")?;
        ensure!(
            self.valid() && config.service == "preview",
            "invalid cloud target"
        );
        Ok(
            json!({"binding":wire::binding(&config.mac,config.uid,&config.project),
                  "approver":config.approver,"resource":self.asc_resource().unwrap_or_else(||self.resource(self.providers[0])),"host":host}),
        )
    }
    pub fn valid(&self) -> bool {
        if self.asc.is_some() {
            return self.allow_external_read
                && self.providers.is_empty()
                && self.asc_resource().is_some();
        }
        self.allow_external_read
            && self
                .phone_gateway
                .as_ref()
                .is_none_or(|h| self.providers.len() == 1 && devkey_protocol::grant::valid_host(h))
            && devkey_protocol::grant::name(&self.environment)
            && matches!(
                self.providers.as_slice(),
                [_] | [Provider::Anthropic, Provider::Openai]
                    | [Provider::Openai, Provider::Anthropic]
            )
    }

    pub fn model_account(&self, environment: &str, provider: Provider) -> Result<String> {
        ensure!(
            self.valid()
                && self.phone_gateway.is_none()
                && self.environment == environment
                && self.providers.contains(&provider),
            "target unavailable in model-catalog.json"
        );
        Ok(format!("{}:{}", self.environment, provider.name()))
    }
}

enum Source<T = String> {
    Direct(Provider, T),
    Cloud(Provider, String, Zeroizing<Vec<u8>>),
    App(wire::Asc, String, Zeroizing<Vec<u8>>),
}
impl<H: Handler> Manager<H> {
    pub fn with_catalog(mut self, policy: Policy) -> Result<Self> {
        ensure!(
            self.config.service == "preview" && self.catalog.is_none() && policy.valid(),
            "invalid external catalog policy"
        );
        self.catalog = Some(policy);
        Ok(self)
    }
    pub(super) fn catalog_targets(&self) -> Vec<(Provider, String)> {
        self.catalog
            .iter()
            .filter(|policy| !self.paused.contains_key(&policy.environment))
            .flat_map(|policy| policy.providers.iter().map(|p| (*p, policy.resource(*p))))
            .collect()
    }
    pub(super) fn catalog_resource(&self, provider: Provider) -> Result<String> {
        let policy = self
            .catalog
            .as_ref()
            .filter(|p| p.providers.contains(&provider))
            .context("external model catalog disabled")?;
        ensure!(
            !self.paused.contains_key(&policy.environment),
            "environment paused"
        );
        Ok(policy.resource(provider))
    }
    pub(super) fn asc_resource(&self) -> Result<String> {
        self.catalog
            .as_ref()
            .filter(|p| !self.paused.contains_key(&p.environment))
            .and_then(Policy::asc_resource)
            .context("App Store Connect check disabled")
    }
    fn live_catalog(&mut self, session: &str, id: &str, at: u64) -> Result<&mut Grant> {
        self.tick(at);
        ensure!(!self.stopped && !self.phone_revoked, "stopped");
        ensure!(
            self.catalog
                .as_ref()
                .is_some_and(|p| !self.paused.contains_key(&p.environment)),
            "environment unavailable"
        );
        self.grants
            .get_mut(id)
            .filter(|g| {
                g.scope.session == session
                    && matches!(
                        g.scope.operation.as_str(),
                        wire::OPERATION | wire::ASC_OPERATION
                    )
                    && g.state == "active"
                    && g.until > at
            })
            .context("active catalog approval required")
    }
    fn reserve_catalog(
        &mut self,
        session: &str,
        id: &str,
        at: u64,
        operation: &str,
    ) -> Result<Source> {
        let grant = self.live_catalog(session, id, at)?;
        ensure!(
            grant.scope.operation == operation && grant.remaining == 1,
            "wrong operation or already used"
        );
        let resource = &grant.scope.resource;
        let source = if let Some(claim) = wire::Claim::from_scope(&grant.scope) {
            ensure!(claim.valid_at(at), "cloud scope expired");
            let signature = grant.cloud_signature.take().context("missing approval")?;
            let proof = wire::Proof {
                claim,
                signature: signature.to_string(),
            };
            let body = Zeroizing::new(serde_json::to_vec(&proof)?);
            if operation == wire::ASC_OPERATION {
                let (app, _, host) = wire::asc(resource).context("wrong Apple app")?;
                Source::App(app, host.into(), body)
            } else {
                let (provider, _, host) = wire::cloud(resource).context("invalid target")?;
                Source::Cloud(provider, host.into(), body)
            }
        } else {
            ensure!(operation == wire::OPERATION, "no direct Apple access");
            let (provider, env) = wire::parse(resource).context("invalid target")?;
            Source::Direct(provider, format!("{env}:{}", provider.name()))
        };
        grant.remaining = 0;
        if self.handler.record(at, id, "catalog_reserved").is_err() {
            self.grants.get_mut(id).unwrap().close("spent");
            bail!("audit unavailable");
        }
        Ok(source)
    }
}

trait Transport: Send + Sync + 'static {
    fn asc(
        &self,
        _app: &wire::Asc,
        _host: &str,
        _id: &str,
        _proof: Zeroizing<Vec<u8>>,
    ) -> Option<()> {
        None
    }
    fn cloud(&self, _host: &str, _id: &str, _proof: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        None
    }
    fn credential(&self, account: &str) -> Option<Zeroizing<Vec<u8>>>;
    fn fetch(&self, provider: Provider, secret: Zeroizing<Vec<u8>>) -> Option<Vec<String>>;
}
struct External;
impl Transport for External {
    #[cfg(target_os = "macos")]
    fn asc(&self, app: &wire::Asc, host: &str, id: &str, proof: Zeroizing<Vec<u8>>) -> Option<()> {
        http::asc(
            app,
            host,
            id,
            proof,
            #[cfg(test)]
            None,
        )
    }
    #[cfg(target_os = "macos")]
    fn cloud(&self, host: &str, id: &str, proof: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        http::cloud(
            host,
            id,
            proof,
            #[cfg(test)]
            None,
        )
    }
    #[cfg(target_os = "macos")]
    fn credential(&self, account: &str) -> Option<Zeroizing<Vec<u8>>> {
        use security_framework::os::macos::keychain::SecKeychain;
        let chain = SecKeychain::default().ok()?;
        let (value, _) = chain
            .find_generic_password(KEYCHAIN_SERVICE, account)
            .ok()?;
        Some(Zeroizing::new(value.to_vec()))
    }
    #[cfg(not(target_os = "macos"))]
    fn credential(&self, _: &str) -> Option<Zeroizing<Vec<u8>>> {
        None
    }
    #[cfg(target_os = "macos")]
    fn fetch(&self, provider: Provider, secret: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        http::fetch(
            provider,
            secret,
            #[cfg(test)]
            None,
        )
    }
    #[cfg(not(target_os = "macos"))]
    fn fetch(&self, _: Provider, _: Zeroizing<Vec<u8>>) -> Option<Vec<String>> {
        None
    }
}

pub async fn read<H: Handler + 'static>(
    operation: &str,
    state: &Arc<Mutex<Manager<H>>>,
    session: &str,
    args: &Value,
) -> Result<Value> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let slot = SLOTS.try_acquire().context("catalog busy")?;
    execute(operation, state, session, args, Arc::new(External), slot).await
}

async fn execute<H: Handler + 'static, T: Transport>(
    operation: &str,
    state: &Arc<Mutex<Manager<H>>>,
    session: &str,
    args: &Value,
    transport: Arc<T>,
    slot: tokio::sync::SemaphorePermit<'static>,
) -> Result<Value> {
    let id = args["id"].as_str().context("missing id")?;
    ensure!(args == &json!({"id":id}), "only id is allowed");
    let source = state
        .lock()
        .await
        .reserve_catalog(session, id, now(), operation)?;
    // Keychain may wait for a user. Never hold the authority lock during
    // Keychain access or network I/O. Dropping the receiver after timeout
    // cannot cause a delayed lookup to continue into an HTTP request.
    let task = async {
        let lookup = transport.clone();
        let (source, slot) = match source {
            Source::Direct(provider, account) => {
                let (secret, slot) =
                    tokio::task::spawn_blocking(move || (lookup.credential(&account), slot))
                        .await
                        .ok()?;
                (Source::Direct(provider, secret?), slot)
            }
            Source::Cloud(p, h, b) => (Source::Cloud(p, h, b), slot),
            Source::App(a, h, b) => (Source::App(a, h, b), slot),
        };
        let state = state.clone();
        let session = session.to_owned();
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            {
                let mut manager = state.blocking_lock();
                manager.live_catalog(&session, &id, now()).ok()?;
                manager
                    .handler
                    .record(now(), &id, "catalog_dispatch")
                    .ok()?;
                manager.live_catalog(&session, &id, now()).ok()?;
            }
            let (provider, models) = match source {
                Source::App(app, host, body) => {
                    transport.asc(&app, &host, &id, body)?;
                    return Some(json!({
                        "appId":app.app_id, "bundleId":app.bundle_id,
                        "external":true, "state":"spent"
                    }));
                }
                Source::Cloud(provider, host, body) => {
                    (provider, transport.cloud(&host, &id, body)?)
                }
                Source::Direct(provider, secret) => (provider, transport.fetch(provider, secret)?),
            };
            Some(json!({"provider":provider,"models":models,"external":true,"state":"spent"}))
        })
        .await
        .ok()?
    };
    let result = tokio::time::timeout(Duration::from_secs(28), task)
        .await
        .ok()
        .flatten();
    let mut manager = state.lock().await;
    manager.live_catalog(session, id, now())?.close("spent");
    manager.handler.record(
        now(),
        id,
        if result.is_some() {
            "catalog_returned"
        } else {
            "catalog_failed"
        },
    )?;
    result.context("external lookup unavailable")
}

#[cfg(any(target_os = "macos", test))]
mod http;
#[cfg(test)]
mod tests;
