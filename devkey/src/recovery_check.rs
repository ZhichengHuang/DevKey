//! Request-scoped, local-only readback after a network task ends.
use anyhow::{Context, Result, ensure};
use devkey::{Handler, Manager, RecoveryCheck};
use serde_json::{Value, json};
use std::path::Path;

const KIND: &str = "check-network-recovery";
const USAGE: &str = "check-network-recovery REQUEST_ID CHECK_CODE";
const FAILED: &str = "no recent matching recovery report, inspect status and network settings";

fn request(id: &str, code: &str, preview: bool) -> Result<Value> {
    ensure!(
        uuid::Uuid::parse_str(id).is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == id)
            && code.len() == 9
            && code.bytes().enumerate().all(|(i, b)| {
                if i == 4 {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit() && !b.is_ascii_lowercase()
                }
            }),
        USAGE
    );
    Ok(json!({"kind":KIND, "id":id, "checkCode":code, "preview":preview}))
}

pub fn inspect<H: Handler>(manager: &mut Manager<H>, req: &Value, at: u64) -> Result<Value> {
    let id = req["id"].as_str().context(FAILED)?;
    let code = req["checkCode"].as_str().context(FAILED)?;
    let preview = req["preview"].as_bool().context(FAILED)?;
    ensure!(req == &request(id, code, preview)?, FAILED);
    Ok(serde_json::to_value(
        manager.check_network_recovery(id, code, preview, at)?,
    )?)
}

fn validate(req: &Value, reply: Value) -> Result<Value> {
    let r: RecoveryCheck =
        serde_json::from_value(reply["result"].clone()).map_err(|_| anyhow::anyhow!(FAILED))?;
    ensure!(
        reply == json!({"result":r})
            && req == &request(&r.id, &r.check_code, r.preview)?
            && matches!(
                r.operation.as_str(),
                "network.dns" | "network.http" | "network.https" | "network.socks" | "network.vpn"
            )
            && matches!(
                r.state.as_str(),
                "denied" | "active" | "applied" | "finished" | "revoked" | "expired" | "spent"
            )
            && r.progress.attempt <= devkey_protocol::MAX_NETWORK_ROUNDS,
        FAILED
    );
    let mut report = json!(r);
    report.as_object_mut().unwrap().remove("checkCode");
    report["confirmed"] = json!(r.confirmed());
    Ok(report)
}

pub async fn run(sock: &Path, system: bool, args: &[String]) -> Result<Value> {
    let [id, code] = args else {
        anyhow::bail!(USAGE)
    };
    let req = request(id, code, !system)?;
    let (reply, _) = super::round_check::checked_exchange(sock, system, &req, FAILED).await?;
    validate(&req, reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_requires_exact_binding_and_positive_evidence() {
        let id = devkey::random();
        let code = "A345-89EF";
        for bad in ["a345-89ef", "A34589EF", "A345-89EF ", "A345-89G0"] {
            assert!(request(&id, bad, true).is_err());
        }
        assert!(request(&id.replace('-', ""), code, false).is_err());
        let req = request(&id, code, false).unwrap();
        let reply = json!({"result":{"id":id,"checkCode":code,"preview":false,
            "operation":"network.http","state":"finished","readiness":"ready",
            "progress":{"attempt":1,"recovery":"restored"},"stopped":false,"recoveryRequired":false}});
        let result = validate(&req, reply.clone()).unwrap();
        assert_eq!(result["confirmed"], true);
        assert!(result.get("checkCode").is_none());
        for (field, value) in [
            ("id", json!(devkey::random())),
            ("checkCode", json!("0000-1111")),
            ("preview", json!(true)),
            ("operation", json!("service.restart")),
            ("state", json!("unknown")),
            ("reason", json!("private")),
            ("confirmed", json!(true)),
        ] {
            let mut bad = reply.clone();
            bad["result"][field] = value;
            assert!(validate(&req, bad).is_err());
        }
        for (field, value) in [
            ("readiness", json!("busy")),
            ("stopped", json!(true)),
            ("recoveryRequired", json!(true)),
            ("state", json!("active")),
            ("state", json!("denied")),
            ("progress", json!({"attempt":0,"recovery":"restored"})),
        ] {
            let mut bad = reply.clone();
            bad["result"][field] = value;
            assert_eq!(validate(&req, bad).unwrap()["confirmed"], false);
        }
    }
}
