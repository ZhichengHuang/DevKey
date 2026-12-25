//! ShipKey discovery names, scoped to one local connection. These views
//! never serialize a manager snapshot, a complete grant or gateway credentials.
use super::*;
use models::Provider;

pub fn discovery_tool(name: &str) -> bool {
    matches!(
        name,
        "get_deployment" | "get_status" | "list_capabilities" | "mac_check_network"
    )
}

/// Shared description of an already registered operation. No authority or grant.
pub fn operation_policy(operation: &str, resource: &str, preview: bool) -> Value {
    let mut policy = json!({"options":approval_options(operation)});
    let effect = match operation {
        models::OPERATION if models::cloud(resource).is_some() => {
            policy["deadlineFromRequestSeconds"] = json!(models::SECONDS);
            "phoneGatewayRead"
        }
        models::OPERATION => "externalHttpsRead",
        "service.restart" => {
            if preview {
                "simulation"
            } else {
                "serviceRestart"
            }
        }
        _ => {
            policy["restoreAfterSeconds"] = json!(LEASE_SECONDS);
            policy["roundsShareDeadline"] = json!(true);
            policy["restoreTool"] = json!("mac_restore_network");
            if preview {
                "simulation"
            } else {
                "networkChange"
            }
        }
    };
    policy["effect"] = json!(effect);
    policy
}

struct Target {
    operation: &'static str,
    resource: String,
    provider: Option<Provider>,
}

impl Target {
    fn name(&self) -> String {
        match self.provider {
            Some(p) => format!("{}.{}", self.operation, p.name()),
            None => self.operation.into(),
        }
    }

    fn policy(&self, preview: bool) -> Value {
        operation_policy(self.operation, &self.resource, preview)
    }

    fn describe(&self, preview: bool, task: Option<&Grant>, at: u64) -> Value {
        let (request, description) = match self.operation {
            "service.restart" => ("mac_request", "Restart the configured test service"),
            models::OPERATION => (
                "provider_request_models",
                "Read model IDs from one provider",
            ),
            _ => ("mac_request_network", "Test one registered network setting"),
        };
        let policy = self.policy(preview);
        let (tier, worst) = match policy["effect"].as_str() {
            Some("simulation") => (
                "green",
                "Simulated changes do not establish actual system behavior.",
            ),
            Some("phoneGatewayRead") => (
                "yellow",
                "The configured gateway receives the signed request proof and can see account-specific model availability.",
            ),
            Some("externalHttpsRead") => (
                "yellow",
                "A real provider request exposes account-specific model availability.",
            ),
            Some("serviceRestart") => (
                "red",
                "A restart can interrupt work or lose in-memory state.",
            ),
            _ => (
                "red",
                "Traffic can be redirected or disconnected. Recovery may require local intervention.",
            ),
        };
        let uses = task
            .filter(|g| g.scope.operation == self.operation && g.scope.resource == self.resource)
            .map_or(0, |g| g.usable(at));
        json!({
            "name":self.name(), "operation":self.operation, "provider":self.provider,
            "resource":self.resource, "requestTool":request, "description":description,
            "mode":if self.operation==models::OPERATION {"once"}else{"task"},
            "tier":tier, "worst":worst,"effect":policy["effect"],"policy":policy,
            "held":false, "temporaryUses":uses,
        })
    }
}

impl Grant {
    fn usable(&self, at: u64) -> u8 {
        if self.state == "active" && at < self.until {
            self.remaining
        } else {
            0
        }
    }
}

fn local_targets(config: &Config, network: &[Network]) -> Vec<Target> {
    let mut targets = Vec::new();
    let preview = config.service == "preview";
    if config.restart_enabled() {
        targets.push(Target {
            operation: "service.restart",
            resource: config.service.clone(),
            provider: None,
        });
    }
    for t in network {
        targets.push(Target {
            operation: t.operation(),
            resource: t.resource(preview),
            provider: None,
        });
    }
    targets
}

// Describe exactly the choices the system service would expose with no
// current task. Never construct a controller here: recovery can write.
pub fn system_capabilities(config: &Config, network: &[Network]) -> Result<Vec<Value>> {
    config.validate(true)?;
    network::validate_targets(network)?;
    Ok(local_targets(config, network)
        .iter()
        .map(|t| t.describe(false, None, 0))
        .collect())
}

impl<H: Handler> Manager<H> {
    /// Compute once before applying runtime pauses. Only the configured
    /// ceiling is pinned. Revocation, expiry and suspension still apply live.
    pub fn codex_binding(&self, bridge_key: &str, contract: &str) -> String {
        use sha2::{Digest, Sha256};
        let data = serde_json::to_vec(&(&self.config, bridge_key, contract, self.operations()))
            .expect("JSON configuration");
        format!(
            "{:x}",
            Sha256::new()
                .chain_update(b"devkey.codex.binding.v1\0")
                .chain_update(data)
                .finalize()
        )
    }

    fn targets(&self) -> Vec<Target> {
        let network = self.network.as_ref().map_or(&[][..], |n| n.targets());
        let mut targets = local_targets(&self.config, network);
        for (provider, resource) in self.catalog_targets() {
            targets.push(Target {
                operation: models::OPERATION,
                resource,
                provider: Some(provider),
            });
        }
        targets
    }

    pub(super) fn resolve_capability(
        &self,
        name: &str,
        why: &Value,
    ) -> Result<(&'static str, Value)> {
        let target = self
            .targets()
            .into_iter()
            .find(|t| t.name() == name)
            .context("unknown capability")?;
        match target.operation {
            "service.restart" => Ok(("mac_request", json!({"reason":why}))),
            models::OPERATION => Ok((
                "provider_request_models",
                json!({"provider":target.provider,"reason":why}),
            )),
            op if op.starts_with("network.") => {
                Ok(("mac_request_network", json!({"operation":op,"reason":why})))
            }
            _ => bail!("unsupported capability"),
        }
    }

    // Keep both discovery formats on the same allowlist and effect policy.
    pub(super) fn operations(&self) -> Value {
        let preview = self.config.service == "preview";
        let restart = self.config.restart_enabled();
        let mut policies = BTreeMap::new();
        let mut network = Vec::new();
        let mut catalogs = Vec::new();
        for t in self.targets() {
            policies.insert(t.operation, t.policy(preview));
            if let Some(p) = t.provider {
                catalogs.push(json!({"provider":p,"resource":t.resource,"external":true}));
            } else if t.operation.starts_with("network.") {
                network.push(
                    json!({"operation":t.operation,"resource":t.resource,"seconds":LEASE_SECONDS}),
                );
            }
        }
        json!({
            "operation":restart.then_some("service.restart"),
            "resource":restart.then_some(&self.config.service),
            "project":self.config.project,"preview":preview,"network":network,
            "externalModelCatalogs":catalogs,
            "approvalPolicy":{"decisionSeconds":DECISION_SECONDS,"operations":policies}
        })
    }

    // Check exactly one registered setting. Never accept a client-supplied
    // address or profile for a system query, or probe through a live task.
    fn check_network(&mut self, session: &str, args: &Value) -> Result<Value> {
        let preview = self.config.service == "preview";
        let target = self.registered_network(&args["operation"])?;
        let resource = target.resource(preview);
        ensure!(
            args.as_object().is_some_and(|fields| fields.len() == 2)
                && args["resource"] == resource,
            "expected operation and exact registered resource"
        );
        let readiness = if self.current_tasks.contains_key(session) {
            json!("current_task")
        } else {
            json!(self.network_readiness(&target))
        };
        Ok(
            json!({"project":self.config.project, "scope":"macConnection", "preview":preview,
            "operation":target.operation(), "resource":resource,"readiness":readiness}),
        )
    }

    // Only the last explicit finish on this connection can authorize a
    // readback. Never search other sessions or take a target from the caller.
    fn finished_round(
        &mut self,
        session: &str,
        query: &Value,
        at: u64,
        status: &mut Value,
    ) -> Result<()> {
        const MISSING: &str = "No matching finished network round on this connection. Check the original task and Mac. Do not retry execution.";
        ensure!(query.as_object().is_some_and(|o| o.len() == 4), MISSING);
        let field = |key: &str| query[key].as_str().context(MISSING);
        let id = field("id")?;
        let code = field("checkCode")?;
        let operation = field("operation")?;
        let pin = field("roundCheck")?;
        let preview = self.config.service == "preview";
        let finish = self
            .finished_tasks
            .get(session)
            .filter(|receipt| {
                !self.current_tasks.contains_key(session)
                    && receipt["id"] == id
                    && receipt["finished"] == true
                    && receipt["preview"] == preview
            })
            .context(MISSING)?
            .clone();
        // The recent decision binds the exact current revision, operation
        // and final round. It expires independently of the finish receipt.
        ensure!(pin.len() == 40 && pin.starts_with("nr1-"), MISSING);
        let readback = self
            .recovery_after_tick(id, code, preview, at, Some((operation, pin)))
            .map_err(|_| anyhow::anyhow!(MISSING))?;
        let terminal = match finish["stateBeforeFinish"].as_str() {
            Some("applied" | "active") => "finished",
            Some(state @ ("expired" | "revoked" | "spent")) => state,
            _ => bail!(MISSING),
        };
        ensure!(
            readback.state == terminal && readback.progress.attempt > 0,
            MISSING
        );
        // Keep the historical cleanup and current observation distinct. A
        // missing finish audit prevents a positive result even on a clean Mac.
        status["networkRecovery"] = json!({
            "id": id, "preview": preview, "operation": readback.operation,
            "state": readback.state, "progress": readback.progress,
            "readiness": readback.readiness, "roundMatched": true,
            "confirmed": readback.confirmed() && finish["auditRecorded"] == true,
        });
        status["finishReceipt"] = finish;
        Ok(())
    }

    pub(super) fn discover(
        &mut self,
        session: &str,
        name: &str,
        args: &Value,
        at: u64,
    ) -> Result<Value> {
        if name == "mac_check_network" {
            ensure!(!self.stopped, "emergency stop active");
            return self.check_network(session, args);
        }
        let fields = args.as_object().context("expected object")?;
        let step = fields.get("step");
        let finish = fields.get("finishId");
        let review = fields.get("reviewId");
        let recovery = fields.get("recovery");
        ensure!(
            fields.is_empty()
                || (name == "get_status"
                    && fields.len() == 1
                    && (step.is_some()
                        || finish.is_some()
                        || review.is_some()
                        || recovery.is_some())),
            "unexpected discovery arguments"
        );
        let preview = self.config.service == "preview";
        if name == "get_deployment" {
            // The service remains reachable after a stop for local diagnostics.
            // Never claim that a configured phone or network is online.
            return Ok(json!({
                "name":self.config.project, "preview":preview, "scope":"macConnection",
                "approvalPage":null, "app":!self.phone_revoked,
                "approvalMethod":"pairedIPhone", "newEnvironments":"localPairingRequired",
                "profiles":[], "deployApprovals":false, "renewsWithoutOwner":false,
                "stopped":self.stopped, "phoneRevoked":self.phone_revoked,
                "recoveryRequired":self.recovery_required(),
                "decisionSeconds":DECISION_SECONDS
            }));
        }
        ensure!(!self.stopped, "emergency stop active");
        let task = self
            .current_tasks
            .get(session)
            .map(|id| {
                self.grants
                    .get(id)
                    .filter(|g| g.scope.session == session && g.scope.operation != GATEWAY)
                    .context("unknown task")
            })
            .transpose()?;
        let targets = self.targets();
        if name == "list_capabilities" {
            let capabilities: Vec<_> = targets
                .iter()
                .map(|t| t.describe(preview, task, at))
                .collect();
            return Ok(
                json!({"env":self.config.project,"scope":"macConnection","preview":preview,"capabilities":capabilities}),
            );
        }
        ensure!(name == "get_status", "unknown discovery tool");
        let mut waiting = Vec::new();
        let mut live = 0;
        let summary = task.map(|g| {
            let target = targets
                .iter()
                .find(|t| t.operation == g.scope.operation && t.resource == g.scope.resource);
            let capability = target.map(Target::name);
            let uses = if target.is_some() { g.usable(at) } else { 0 };
            live = usize::from(uses > 0);
            if g.state == "waiting" {
                waiting.push(
                    json!({"id":g.scope.id,"capability":capability,"deadline":g.scope.deadline}),
                );
            }
            let left = if matches!(g.state, "waiting" | "active" | "applied") {
                g.until.saturating_sub(at)
            } else {
                0
            };
            json!({"id":g.scope.id,"capability":capability,"operation":g.scope.operation,
                "state":g.state,"temporaryUses":uses,"secondsLeft":left})
        });
        // held and approval describe durable environment rights in ShipKey.
        // A short-lived task or an already applied network change is neither.
        let mut status = json!({
            "env":self.config.project,"scope":"macConnection","preview":preview,"provedWith":"localUser",
            "profile":null,"approval":null,"renewsWithoutOwner":false,
            "capabilities":{"held":[],"changed":[]},"liveGrants":live,"waiting":waiting,"task":summary
        });
        if let Some(id) = review {
            let g = task
                .filter(|g| {
                    g.scope.id == *id
                        && g.state == "waiting"
                        && g.scope.deadline > at
                        && !self.phone_revoked
                        && !self.recovery_required()
                        && targets.iter().any(|t| {
                            t.operation == g.scope.operation && t.resource == g.scope.resource
                        })
                })
                .context("No matching pending request on this connection. Do not resubmit.")?;
            let link = devkey_protocol::pairing::ReviewLink::new(&g.scope, preview);
            status["review"] = json!({"id":g.scope.id, "url":link.url(),
                "checkCode":g.scope.check_code(), "deadline":g.scope.deadline});
        } else if let Some(query) = recovery {
            self.finished_round(session, query, at, &mut status)?;
        } else if let Some(id) = finish {
            // Querying completion must not call finish_task: that would
            // actually revoke a still-live grant and might restore a network.
            let receipt=self.finished_tasks.get(session)
                .filter(|r| task.is_none() && id.is_string() && r["id"]==*id)
                .context("No matching finish receipt on this connection. Check the original task and Mac.")?;
            status["finishReceipt"] = receipt.clone();
        } else if let Some(step) = step {
            let call = step["callId"]
                .as_str()
                .filter(|s| label(s))
                .context("invalid callId")?;
            ensure!(
                step.as_object().is_some_and(|v| v.len() == 2),
                "invalid step"
            );
            let g = task
                .filter(|g| g.scope.id == step["id"] && g.scope.operation != models::OPERATION)
                .context("unknown mac_perform task")?;
            let receipt = g.calls.get(call);
            // No device reads or implicit state changes. This count is a
            // precondition, never a replacement for the live approval.
            let expected = if receipt.is_none() && live == 1 {
                g.guarded_uses(at)
            } else {
                None
            };
            status["step"] = json!({"id":g.scope.id,"callId":call,"receipt":receipt,
                "expectedRemaining":expected,"guardRequired":g.guard_required()});
        } else if task.is_none() {
            status["requestGuard"] = json!(
                self.request_guards
                    .entry(session.to_owned())
                    .or_insert_with(random)
            );
        }
        Ok(status)
    }
}
