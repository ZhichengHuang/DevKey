//! The preview MCP session can ask for exactly one configured test grant.
//! No token, key, arbitrary collection command or renewal crosses this API.
use super::*;
use crate::tickets::Ticket;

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
        Ok(json!({
            "state":state,"taskState":self.state,"scope":"localTestGrant","pool":"test",
            "ticket":ticket.value(),"requestId":self.scope.id,"checkCode":self.check_code,
            "why":self.scope.reason,"reasonRevision":self.reason_revision,
            "env":env,"profile":profile,"audience":format!("https://{host}"),
            "project":self.scope.project,"approvalLink":null,
            "decisionDeadline":self.scope.deadline,"until":self.until,
            "verifiedAndRetired":self.state=="verified"
        }))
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

impl<H: Handler> Manager<H> {
    pub fn grant_tool(
        &mut self,
        session: &str,
        resource: &str,
        name: &str,
        args: &Value,
        at: u64,
    ) -> Result<Value> {
        self.tick(at);
        let (env, provider, host) =
            grant::parse_verification(resource).context("invalid grant target")?;
        let policy = &self.issuer.as_ref().context("gateway disabled")?.policy;
        ensure!(
            policy.environment == env
                && policy.host == host
                && policy.providers.iter().any(|p| p == provider),
            "unregistered test grant"
        );
        let paused = self.paused.contains_key(env);
        let current = self.grants.values().find(|g| g.scope.session == session);
        ensure!(
            current.is_none_or(|g| g.scope.operation == OPERATION
                && g.ticket.is_some()
                && g.scope.resource == resource),
            "separate grant connection required"
        );
        match name {
            "get_deployment" | "get_status" => {
                fields(args, &[], &[])?;
                let mut view = json!({"name":self.config.project,"scope":"localTestGrant","pool":"test",
                    "env":env,"profile":provider,"profiles":[provider],"audience":format!("https://{host}"),
                    "approvalMethod":"pairedIPhone","paused":paused,"stopped":self.stopped,
                    "phoneRevoked":self.phone_revoked,"renewsWithoutOwner":false,"returnsCredentials":false});
                if name == "get_status" {
                    view["grant"] = current
                        .map(Grant::grant_view)
                        .transpose()?
                        .unwrap_or(Value::Null);
                }
                return Ok(view);
            }
            "request_grant" => {
                fields(args, &["why"], &["profile", "env"])?;
                ensure!(
                    !self.stopped && !self.phone_revoked && !paused,
                    "test grant unavailable"
                );
                ensure!(
                    args.get("env").is_none_or(|v| v == env)
                        && args.get("profile").is_none_or(|v| v == provider),
                    "grant target mismatch"
                );
                let why = args["why"].as_str().context("invalid reason")?;
                if let Some(g) = current {
                    // Even terminal decisions remain sticky until explicitly finished.
                    ensure!(g.submitted_reason(why), "finish existing grant first");
                    return g.grant_view();
                }
                let result = self.propose(session, OPERATION, resource.into(), why, None, at)?;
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
                let issuer = self.issuer.as_ref().context("gateway disabled")?;
                let grant = self.grants.get_mut(&id).context("missing grant")?;
                // One critical section. A failure after issuance also retires
                // the grant. An identical retry never mints a second token.
                let issued = issuer
                    .issue(grant, false, at, &mut self.handler)
                    .inspect_err(|_| grant.close("failed"))?;
                let ok = issuer.check(grant, &issued.token, provider, at) == Ok(Pool::Test);
                grant.close("failed");
                let retired = issuer.check(grant, &issued.token, provider, at)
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
