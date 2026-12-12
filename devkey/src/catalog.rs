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
}
impl Policy {
    fn valid(&self) -> bool {
        self.allow_external_read
            && devkey_protocol::grant::name(&self.environment)
            && matches!(
                self.providers.as_slice(),
                [_] | [Provider::Anthropic, Provider::Openai]
                    | [Provider::Openai, Provider::Anthropic]
            )
    }

    pub fn model_account(&self, environment: &str, provider: Provider) -> Result<String> {
        ensure!(
            self.valid() && self.environment == environment && self.providers.contains(&provider),
            "target unavailable in model-catalog.json"
        );
        Ok(format!("{}:{}", self.environment, provider.name()))
    }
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
            .flat_map(|policy| {
                policy
                    .providers
                    .iter()
                    .map(|p| (*p, p.resource(&policy.environment)))
            })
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
        Ok(provider.resource(&policy.environment))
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
                    && g.scope.operation == wire::OPERATION
                    && g.state == "active"
                    && g.until > at
            })
            .context("active catalog approval required")
    }
    fn reserve_catalog(&mut self, session: &str, id: &str, at: u64) -> Result<(Provider, String)> {
        let grant = self.live_catalog(session, id, at)?;
        ensure!(grant.remaining == 1, "already used");
        let (provider, env) = wire::parse(&grant.scope.resource).context("invalid target")?;
        let account = format!("{env}:{}", provider.name());
        grant.remaining = 0;
        if self.handler.record(at, id, "catalog_reserved").is_err() {
            self.grants.get_mut(id).unwrap().close("spent");
            bail!("audit unavailable");
        }
        Ok((provider, account))
    }
}

trait Transport: Send + Sync + 'static {
    fn credential(&self, account: &str) -> Option<Zeroizing<Vec<u8>>>;
    fn fetch(&self, provider: Provider, secret: Zeroizing<Vec<u8>>) -> Option<Vec<String>>;
}
struct External;
impl Transport for External {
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
    state: &Arc<Mutex<Manager<H>>>,
    session: &str,
    args: &Value,
) -> Result<Value> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let slot = SLOTS.try_acquire().context("catalog busy")?;
    execute(state, session, args, Arc::new(External), slot).await
}

async fn execute<H: Handler + 'static, T: Transport>(
    state: &Arc<Mutex<Manager<H>>>,
    session: &str,
    args: &Value,
    transport: Arc<T>,
    slot: tokio::sync::SemaphorePermit<'static>,
) -> Result<Value> {
    let id = args["id"].as_str().context("missing id")?;
    ensure!(args == &json!({"id":id}), "only id is allowed");
    let (provider, account) = state.lock().await.reserve_catalog(session, id, now())?;
    // Keychain may wait for a user. Never hold the authority lock during
    // Keychain access or network I/O. Dropping the receiver after timeout
    // cannot cause a delayed lookup to continue into an HTTP request.
    let task = async {
        let lookup = transport.clone();
        let (secret, slot) =
            tokio::task::spawn_blocking(move || (lookup.credential(&account), slot))
                .await
                .ok()?;
        let secret = secret?;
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
            transport.fetch(provider, secret)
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
    let models = result.context("model catalog unavailable")?;
    Ok(json!({"provider":provider,"models":models,"external":true,"state":"spent"}))
}

#[cfg(any(target_os = "macos", test))]
mod http;
#[cfg(test)]
mod tests;
