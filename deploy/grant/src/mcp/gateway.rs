//! Exclusive stdio mode. The MCP client can never supply a host or read a grant.
//! Only the operator can enable one unauthenticated check of the pinned marker.
use super::*;

pub(super) const FAILURE: &str =
    "Gateway not confirmed. Check the pinned client locally. Do not retry automatically.";

pub(super) enum Mode {
    Offline,
    Ready(Option<Guard>),
    Spent,
}

impl Mode {
    pub(super) fn tools(&self) -> Value {
        let mut tools = vec![json!({
            "name":"get_gateway",
            "description":"Offline. Inspect the pinned test gateway, environment and configured model-list route. No enrollment, grant, permission or connectivity check. A new call replaces any previous checkGuard.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false},
            "annotations":{"readOnlyHint":true,"openWorldHint":false,"idempotentHint":false,"destructiveHint":false}
        })];
        if !matches!(self, Self::Offline) {
            tools.push(json!({
                "name":"check_gateway",
                "description":"Only on explicit user request, GET the pinned gateway's public health marker once, without credentials. Copy checkGuard from the latest get_gateway within 60 seconds. No retry. Success does not verify the configured route, a grant or permission.",
                "inputSchema":{"type":"object","properties":{"checkGuard":{"type":"string","pattern":"^[A-Za-z0-9_-]{43}$"}},"required":["checkGuard"],"additionalProperties":false},
                "annotations":{"readOnlyHint":true,"openWorldHint":true,"idempotentHint":false,"destructiveHint":false}
            }));
        }
        json!({"tools":tools})
    }
}

impl Session<'_> {
    pub(super) fn gateway_call(&mut self, params: &Value) -> Result<Value> {
        let mode = self.gateway.as_mut().ok_or(INVALID)?;
        // Consume the opportunity before argument validation, file I/O or transport.
        let check = match params["name"].as_str() {
            Some("get_gateway") => {
                if let Mode::Ready(offer) = mode {
                    *offer = None;
                }
                None
            }
            Some("check_gateway") if matches!(mode, Mode::Ready(_)) => {
                let Mode::Ready(Some(guard)) = std::mem::replace(mode, Mode::Spent) else {
                    return Err(INVALID);
                };
                Some(guard)
            }
            _ => return Err(INVALID),
        };
        let expected = match &check {
            Some(guard) => json!({"checkGuard":guard.token}),
            None => json!({}),
        };
        if !params.as_object().is_some_and(|m| {
            m.keys()
                .all(|k| matches!(k.as_str(), "name" | "arguments" | "_meta"))
        }) || params.get("arguments").unwrap_or(&json!({})) != &expected
        {
            return Err(INVALID);
        }
        // Recheck local ownership and the operator's pin. Discard the signing
        // key before preparing the GET, which has no authentication at all.
        let (p, key) = self.identity()?;
        drop(key);
        let mut planned = read::configured(&p)?;
        if let Some(guard) = check {
            if !guard.matches(&planned) {
                return Err(INVALID);
            }
            return read::checked_gateway(&p, self.http);
        }
        if let Some(Mode::Ready(offer)) = &mut self.gateway {
            let guard = Guard::new(planned.clone())?;
            planned["checkGuard"] = json!(guard.token);
            *offer = Some(guard);
        }
        Ok(planned)
    }
}
