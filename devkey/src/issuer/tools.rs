//! The preview MCP session can ask for exactly one configured test grant.
//! No token, key, arbitrary collection command or renewal crosses this API.
use super::*;
use crate::tickets::{Ticket, take_details};

impl Grant {
    fn grant_view(&self) -> Result<Value> {
        let ticket = self.ticket.as_ref().context("not a grant ticket")?;
        let (env, profile, host) =
            grant::parse_verification(&self.scope.resource).context("invalid grant scope")?;
        let state = match self.state {
            "waiting" => "pending",
            "active" => "approved",
            "denied" => "rejected",
            "verified" => "verified",
            _ => "lapsed",
        };
        let mut reply = json!({
            "state":state,"taskState":self.state,"scope":"localTestGrant","pool":"test",
            "ticket":ticket.value(),"requestId":self.scope.id,"checkCode":self.check_code,
            "why":self.scope.reason,"reasonRevision":self.reason_revision,
            "env":env,"profile":profile,"audience":format!("https://{host}"),
            "project":self.scope.project,"approvalLink":null,
            "decisionDeadline":self.scope.deadline,"until":self.until,
            "verifiedAndRetired":self.state=="verified"
        });
        self.append_declaration(&mut reply);
        Ok(reply)
    }
}

fn fields(args: &Value, required: &[&str], optional: &[&str]) -> Result<()> {
    ensure!(
        args.as_object()
            .is_some_and(|map| required.iter().all(|name| map.contains_key(*name))
                && map.iter().all(|(k, v)| v.is_string()
                    && (required.contains(&k.as_str()) || optional.contains(&k.as_str())))),
        "invalid grant arguments"
    );
    Ok(())
}

/// Single-profile clients use the original string. Explicit lists are
/// metadata for this connection only. Only one canonical resource can be
/// signed, approved or passed to the issuer.
pub struct VerificationTargets<'a> {
    env: &'a str,
    host: &'a str,
    pub profiles: Vec<&'a str>,
    resources: Vec<&'a str>,
}

pub fn verification_targets(input: &Value) -> Result<VerificationTargets<'_>> {
    let entries = match input {
        Value::String(_) => std::slice::from_ref(input),
        Value::Array(list) if (2..=16).contains(&list.len()) => list.as_slice(),
        _ => bail!("invalid grant targets"),
    };
    let mut resources = Vec::with_capacity(entries.len());
    let mut profiles = Vec::with_capacity(entries.len());
    let mut scope = None;
    for entry in entries {
        let resource = entry.as_str().context("invalid grant target")?;
        let (env, profile, host) =
            grant::parse_verification(resource).context("invalid grant target")?;
        ensure!(
            *scope.get_or_insert((env, host)) == (env, host) && !profiles.contains(&profile),
            "grant targets must be distinct profiles for one environment and audience"
        );
        resources.push(resource);
        profiles.push(profile);
    }
    let (env, host) = scope.context("missing grant target")?;
    Ok(VerificationTargets {
        env,
        host,
        profiles,
        resources,
    })
}

impl<H: Handler> Manager<H> {
    pub fn grant_tool(
        &mut self,
        session: &str,
        resource: &str,
        name: &str,
        args: &Value,
        at: u64,
    ) -> Result<Value> {
        self.grant_profile_tool(session, &json!(resource), name, args, at)
    }

    pub fn grant_profile_tool(
        &mut self,
        session: &str,
        resources: &Value,
        name: &str,
        args: &Value,
        at: u64,
    ) -> Result<Value> {
        self.tick(at);
        let VerificationTargets {
            env,
            host,
            profiles,
            resources: targets,
        } = verification_targets(resources)?;
        let policy = &self.issuer.as_ref().context("gateway disabled")?.policy;
        ensure!(
            policy.environment == env
                && policy.host == host
                && profiles
                    .iter()
                    .all(|profile| policy.providers.iter().any(|p| p == profile)),
            "unregistered test grant"
        );
        let fixed = (profiles.len() == 1).then_some(profiles[0]);
        let paused = self.paused.contains_key(env);
        let ready = !self.stopped && !self.phone_revoked && !paused && !self.recovery_required();
        let current = self.grants.values().find(|g| g.scope.session == session);
        ensure!(
            current.is_none_or(|g| g.scope.operation == OPERATION
                && g.ticket.is_some()
                && targets.contains(&g.scope.resource.as_str())),
            "separate grant connection required"
        );
        match name {
            "get_deployment" | "get_status" => {
                if name == "get_status" && args.get("reviewId").is_some() {
                    fields(args, &["reviewId"], &[])?;
                    let g = current
                        .filter(|g| {
                            g.scope.id == args["reviewId"]
                                && g.state == "waiting"
                                && at < g.scope.deadline
                                && ready
                        })
                        .context("no matching pending grant on this connection")?;
                    let link = devkey_protocol::pairing::ReviewLink::new(&g.scope, true);
                    return Ok(json!({"review":{"id":g.scope.id,"url":link.url(),
                        "checkCode":g.scope.check_code(),"deadline":g.scope.deadline}}));
                }
                fields(args, &[], &[])?;
                let mut view = json!({"name":self.config.project,"scope":"localTestGrant","pool":"test",
                    "env":env,"profile":fixed,"profiles":profiles,"profileRequired":fixed.is_none(),"audience":format!("https://{host}"),
                    "approvalMethod":"pairedIPhone","paused":paused,"stopped":self.stopped,
                    "phoneRevoked":self.phone_revoked,"renewsWithoutOwner":false,"returnsCredentials":false});
                if name == "get_deployment" {
                    // Describe only this grant connection. Pairing is local
                    // configuration, not proof of a reachable phone.
                    view["approvalPage"] = Value::Null;
                    view["app"] = json!(!self.phone_revoked);
                    view["newEnvironments"] = json!("localPairingRequired");
                    view["deployApprovals"] = json!(false);
                    view["recoveryRequired"] = json!(self.recovery_required());
                    view["remoteChecked"] = json!(false);
                } else {
                    if current.is_none() && ready {
                        let mint = || GrantGuard {
                            key: random(),
                            targets: resources.clone(),
                            deadline: at.saturating_add(DECISION_SECONDS),
                        };
                        let guard = self.grant_guards.entry(session.into()).or_insert_with(mint);
                        if guard.deadline <= at || guard.targets != *resources {
                            *guard = mint();
                        }
                        view["requestGuard"] = json!(guard.key);
                        view["requestGuardDeadline"] = json!(guard.deadline);
                    }
                    view["grant"] = current
                        .map(Grant::grant_view)
                        .transpose()?
                        .unwrap_or(Value::Null);
                }
                return Ok(view);
            }
            "request_grant" => {
                let mut args = args.clone();
                let details = take_details(&mut args)?;
                fields(&args, &["why", "requestGuard"], &["profile", "env"])?;
                ensure!(ready, "test grant unavailable");
                ensure!(
                    self.grant_guards
                        .get(session)
                        .is_some_and(|guard| guard.key == args["requestGuard"]
                            && guard.targets == *resources
                            && (current.is_some() || at < guard.deadline)),
                    "Stale grant request guard. Inspect get_status on the original connection. Do not resubmit."
                );
                ensure!(
                    args.get("env").is_none_or(|v| v == env),
                    "grant target mismatch"
                );
                let provider = args
                    .get("profile")
                    .and_then(Value::as_str)
                    .or(fixed)
                    .context("choose one configured profile")?;
                let index = profiles
                    .iter()
                    .position(|p| *p == provider)
                    .context("grant target mismatch")?;
                let resource = targets[index];
                let why = args["why"].as_str().context("invalid reason")?;
                if let Some(g) = current {
                    // Even terminal decisions remain sticky until explicitly finished.
                    ensure!(
                        g.scope.resource == resource
                            && g.scope.details == details
                            && g.submitted_reason(why),
                        "finish existing grant first"
                    );
                    return g.grant_view();
                }
                // Commit the guard to this grant under the manager lock. An
                // audit/preflight error must not leave a replayable proposal.
                let result = self
                    .propose(
                        session,
                        Proposal {
                            operation: OPERATION,
                            resource: resource.into(),
                            reason: why,
                            network_target: None,
                            details,
                        },
                        at,
                    )
                    .inspect_err(|_| {
                        self.grant_guards.remove(session);
                    })?;
                let id = result["scope"]["id"].as_str().context("missing grant")?;
                let g = self.grants.get_mut(id).context("missing grant")?;
                g.ticket = Some(Ticket::new());
                return g.grant_view();
            }
            "add_reason" => fields(args, &["ticket", "why"], &[])?,
            "wait_for_approval" | "verify_grant" | "finish_grant" => {
                fields(args, &["ticket"], &[])?
            }
            _ => bail!("unknown grant tool"),
        }
        let g = current.context("unknown grant ticket")?;
        let ticket = g.ticket.as_ref().context("unknown grant ticket")?;
        let id = g.scope.id.clone();
        if name == "add_reason" {
            ensure!(
                !self.stopped && !self.phone_revoked && !paused,
                "test grant unavailable"
            );
            ensure!(
                ticket.permits_edit(&args["ticket"], args["why"] == g.scope.reason),
                "unknown grant ticket"
            );
            let change = json!({"id":id,"expectedRevision":g.reason_revision,"reason":args["why"]});
            self.revise_reason(session, change, at, true)?;
            return self.grants[&id].grant_view();
        }
        ensure!(ticket.value() == args["ticket"], "unknown grant ticket");
        match name {
            "finish_grant" => {
                self.finish(session);
                Ok(json!({"finished":true,"requestId":id,"pool":"test"}))
            }
            "wait_for_approval" => g.grant_view(),
            "verify_grant" if g.state == "verified" => g.grant_view(),
            "verify_grant" => {
                ensure!(
                    !self.stopped
                        && !self.phone_revoked
                        && !paused
                        && g.state == "active"
                        && at < g.until,
                    "approval required"
                );
                // Verification always uses the signed profile, never the first
                // entry in the list or a new argument from the caller.
                let (_, provider, _) = grant::parse_verification(&g.scope.resource)
                    .context("invalid verification scope")?;
                let provider = provider.to_owned();
                let issuer = self.issuer.as_ref().context("gateway disabled")?;
                let grant = self.grants.get_mut(&id).context("missing grant")?;
                // One critical section. A failure after issuance also retires
                // the grant. An identical retry never mints a second token.
                let issued = issuer
                    .issue(grant, false, at, &mut self.handler)
                    .inspect_err(|_| grant.close("failed"))?;
                let ok = issuer.check(grant, &issued.token, &provider, at) == Ok(Pool::Test);
                grant.close("failed");
                let retired = issuer.check(grant, &issued.token, &provider, at)
                    == Err(devkey_gateway::Error::Denied);
                drop(issued);
                ensure!(ok && retired, "test grant verification failed");
                self.handler.record(at, &id, "gateway_verified_retired")?;
                grant.close("verified");
                grant.until = at;
                grant.grant_view()
            }
            _ => bail!("unknown grant tool"),
        }
    }
}
