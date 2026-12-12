//! Preview-only, deny-only environment controls. A pause spans all active
//! sessions for the selected environment. No network or OS grants are affected.
use super::*;
use std::collections::BTreeSet;

impl<H: Handler> Manager<H> {
    // This consumes a not-yet-serving manager. Never clear an existing pause.
    pub fn with_pauses(mut self, paused: BTreeSet<String>) -> Result<Self> {
        ensure!(
            self.config.service == "preview" && self.grants.is_empty(),
            "offline preview only"
        );
        for name in paused {
            ensure!(
                devkey_protocol::grant::name(&name),
                "invalid paused environment"
            );
            self.paused.entry(name).or_insert(true);
        }
        Ok(self)
    }

    pub(super) fn environments(&self) -> BTreeSet<&str> {
        self.issuer
            .iter()
            .map(|i| i.policy.environment.as_str())
            .chain(self.catalog.iter().map(|p| p.environment.as_str()))
            .collect()
    }

    pub(super) fn paused_status(&self) -> Vec<Value> {
        self.paused
            .iter()
            .map(|(environment, saved)| json!({"environment":environment,"saved":saved}))
            .collect()
    }

    pub fn pause_environment(&mut self, environment: &str, at: u64) -> Result<Value> {
        ensure!(
            self.config.service == "preview"
                && devkey_protocol::grant::name(environment)
                && self.environments().contains(environment),
            "unknown environment"
        );
        let mut revoked = 0;
        for grant in self.grants.values_mut() {
            if matches!(grant.state, "active" | "waiting")
                && grant.scope.environment() == Some(environment)
            {
                grant.close("revoked");
                revoked += 1;
                let _ = self
                    .handler
                    .record(at, &grant.scope.id, "environment_revoked");
            }
        }
        // A storage error must never leave the current session authorized.
        // The owner can repeat a local pause to retry persistence.
        let saved = self.handler.persist_pause(environment).is_ok();
        self.paused.insert(environment.to_owned(), saved);
        let _ = self.handler.record(
            at,
            environment,
            if saved {
                "environment_paused"
            } else {
                "environment_pause_unsaved"
            },
        );
        Ok(json!({"state":"paused","environment":environment,"saved":saved,"revoked":revoked}))
    }
}
