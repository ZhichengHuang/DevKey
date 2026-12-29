//! Process-local correlation for the three ShipKey-style request tools.
//! No bearer credential. The current connection, task and revision must
//! match. Never put a ticket into the phone inbox, audit log or a receipt.
use super::*;

// Strip only the two optional, write-once fields before validating
// the regular request. A malformed declaration must never disappear.
pub(super) fn take_details(args: &mut Value) -> Result<Option<Details>> {
    let fields = args.as_object_mut().context("expected object")?;
    let title = fields
        .remove("title")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| anyhow::anyhow!("invalid title"))?;
    // Serde accepts positional arrays for structs, and explicit null for
    // Option. Neither is a valid declaration under the two MCP schemas.
    if let Some(spend) = fields.get("spend") {
        ensure!(
            spend.is_object() && spend.get("estimateUsd").is_none_or(Value::is_number),
            "invalid spend"
        );
    }
    let spend = fields
        .remove("spend")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| anyhow::anyhow!("invalid spend"))?;
    if title.is_none() && spend.is_none() {
        return Ok(None);
    }
    let details = Details { title, spend };
    ensure!(details.valid(), "invalid task or spend");
    Ok(Some(details))
}

pub(super) struct Ticket {
    current: String,
    previous: Option<String>,
}

fn fresh() -> String {
    format!("dk1-{}", random())
}

impl Ticket {
    pub(super) fn new() -> Self {
        Self {
            current: fresh(),
            previous: None,
        }
    }
    pub(super) fn value(&self) -> &str {
        &self.current
    }
    pub(super) fn permits_edit(&self, presented: &Value, same_reason: bool) -> bool {
        presented == &self.current
            || (same_reason && self.previous.as_ref().is_some_and(|p| presented == p))
    }
    pub(super) fn rotate(&mut self) {
        self.previous = Some(std::mem::replace(&mut self.current, fresh()));
    }
}

impl Grant {
    pub(super) fn append_declaration(&self, reply: &mut Value) {
        if let Some(details) = &self.scope.details {
            if let Some(title) = &details.title {
                reply["title"] = json!(title);
            }
            if let Some(spend) = &details.spend {
                reply["spend"] = json!(spend);
            }
        }
    }

    fn ticket_reply(&self) -> Result<Value> {
        let ticket = &self.ticket.as_ref().context("no ticket")?.current;
        let capability = if self.scope.operation == models::OPERATION {
            let (provider, _) =
                models::parse_any(&self.scope.resource).context("invalid provider")?;
            format!("{}.{}", models::OPERATION, provider.name())
        } else {
            self.scope.operation.clone()
        };
        // Once the last use has been reserved or a network setting applied,
        // do not convey another executable approval to a polling client.
        let state = match self.state {
            "waiting" => "pending",
            "active" if self.remaining > 0 => "approved",
            "denied" => "rejected",
            _ => "lapsed",
        };
        let mut reply = json!({
            "state":state, "taskState":self.state, "scope":"macConnection",
            "ticket":ticket, "requestId":self.scope.id, "capability":capability,
            "operation":self.scope.operation,"resource":self.scope.resource,
            "env":self.scope.project,"why":self.scope.reason,"reasonRevision":self.reason_revision,
            "approvalLink":null,"checkCode":self.check_code,"decisionDeadline":self.scope.deadline,
            "remaining":self.remaining,"until":self.until
        });
        self.append_declaration(&mut reply);
        Ok(reply)
    }
}

impl<H: Handler> Manager<H> {
    fn ticket_task(&self, session: &str) -> Result<&Grant> {
        self.current_tasks
            .get(session)
            .and_then(|id| self.grants.get(id))
            .filter(|g| {
                g.scope.session == session && g.scope.operation != GATEWAY && g.ticket.is_some()
            })
            .context("unknown ticket")
    }

    pub(super) fn request_capability(
        &mut self,
        session: &str,
        args: &Value,
        details: Option<Details>,
        at: u64,
    ) -> Result<Value> {
        let (method, request) =
            self.resolve_capability(args["capability"].as_str().unwrap(), &args["why"])?;
        // Re-enter only the fixed native request handlers. They retain the
        // original preflight, deduplication and request lifetime.
        let grant = self.native_tool(session, method, request, details, at)?;
        let g = self
            .current_tasks
            .get(session)
            .and_then(|id| self.grants.get_mut(id))
            .filter(|g| {
                g.scope.session == session
                    && g.scope.id == grant["scope"]["id"]
                    && g.scope.operation != GATEWAY
            })
            .context("not the current task")?;
        g.ticket.get_or_insert_with(Ticket::new);
        g.ticket_reply()
    }

    pub(super) fn add_reason(&mut self, session: &str, args: &Value, at: u64) -> Result<Value> {
        let g = self.ticket_task(session)?;
        let ticket = g.ticket.as_ref().unwrap();
        let presented = &args["ticket"];
        // Only an exact retry of the last edit may recover its lost reply.
        // A stale ticket cannot change text or observe the new decision.
        ensure!(
            ticket.permits_edit(presented, args["why"] == g.scope.reason),
            "unknown ticket"
        );
        let change =
            json!({"id":g.scope.id,"reason":args["why"],"expectedRevision":g.reason_revision});
        self.clarify(session, change, at)?;
        self.ticket_task(session)?.ticket_reply()
    }

    pub fn ticket_status(&mut self, session: &str, ticket: &str, at: u64) -> Result<Value> {
        self.tick(at);
        ensure!(!self.stopped, "emergency stop active");
        let g = self.ticket_task(session)?;
        ensure!(
            g.ticket.as_ref().is_some_and(|t| t.current == ticket),
            "unknown ticket"
        );
        g.ticket_reply()
    }
}
