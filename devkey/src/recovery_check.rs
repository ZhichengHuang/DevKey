//! Request-scoped, local-only readback after a network task ends.
mod observation;
use anyhow::{Context, Result, ensure};
use devkey::{Handler, Manager, RecoveryCheck};
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Read},
    path::Path,
};

const KIND: &str = "check-network-recovery";
const USAGE: &str = "check-network-recovery REQUEST_ID CHECK_CODE [--round OPERATION ROUND_CHECK] | check-network-recovery --stdin [--observe]";
const FAILED: &str = "no recent matching recovery report, inspect status and network settings";

pub(super) fn schema(description: &str) -> Value {
    json!({"type":"object","required":["id","checkCode","operation","roundCheck"],"additionalProperties":false,
        "description":description,
        "properties":{"id":{"type":"string","minLength":36,"maxLength":36},
                      "checkCode":{"type":"string","pattern":"^[A-F0-9]{4}-[A-F0-9]{4}$"},
                      "operation":{"type":"string","enum":["network.dns","network.http","network.https","network.socks","network.vpn"]},
                      "roundCheck":{"type":"string","minLength":40,"maxLength":40,"pattern":"^nr1-[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$"}}})
}

const TOOL: &str = "check_network_recovery";

pub(super) fn tool(preview: bool) -> Value {
    let mut input = schema(
        "Use the exact id, approved checkCode, operation and last confirmed roundCheck from the same task. Do not guess missing values.",
    );
    input["properties"]["observe"] = json!({"type":"boolean","enum":[true],
        "description":"Opt in to bounded readbacks on this connection. Allow brief pending cleanup, then require three matching restored samples at least one second apart. Only accept observation.stable=true. Never resume or retry a change."});
    let mode = if preview {
        "Preview only. Checks simulated settings."
    } else {
        "System mode. Checks the configured Mac setting."
    };
    json!({
        "name":TOOL,
        "description":format!("{mode} Read back the last network round after disconnect. Check confirmed, state, progress and readiness. No finish receipt, traffic test, retry or permission to resume. Never reapply a change."),
        "inputSchema":input,
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false}
    })
}

fn lookup(params: &Value, preview: bool) -> Result<Value> {
    ensure!(params["name"] == TOOL, FAILED);
    let args = &params["arguments"];
    ensure!(args.as_object().is_some_and(|v| v.len() == 4), FAILED);
    let field = |name: &str| args[name].as_str().context(FAILED);
    let mut req = request(field("id")?, field("checkCode")?, preview)?;
    let operation = field("operation")?;
    let pin = field("roundCheck")?;
    super::round_check::validate_round(operation, pin)?;
    req["operation"] = json!(operation);
    req["roundCheck"] = json!(pin);
    Ok(req)
}

fn unavailable() -> Value {
    json!({"isError":true, "content":[{"type":"text","text":"Recovery not verified. Check the mode, original task and Mac settings. Do not replay any operation."}]})
}

// Always use the connection whose service binding was checked at startup.
// On transport or clock failure drop it, so a late reply cannot be reused.
pub(super) async fn call(
    peer: &mut tokio::io::BufReader<tokio::net::UnixStream>,
    preview: bool,
    params: &Value,
    interrupt: impl Future<Output = Result<()>>,
) -> Result<Option<Value>> {
    let mut params = params.clone();
    let observe = match params
        .get_mut("arguments")
        .and_then(Value::as_object_mut)
        .and_then(|args| args.remove("observe"))
    {
        Some(Value::Bool(true)) => true,
        None => false,
        _ => return Ok(Some(unavailable())),
    };
    let Ok(req) = lookup(&params, preview) else {
        return Ok(Some(unavailable()));
    };
    let report = if observe {
        let observation::Outcome::Completed(result) =
            observation::run(peer, &req, interrupt).await?
        else {
            return Ok(None);
        };
        result
    } else {
        let (reply, _) = super::round_check::timed(super::exchange(peer, req.clone()), FAILED)
            .await
            .map_err(|_| anyhow::anyhow!(FAILED))?;
        validate(&req, reply)
    };
    let Ok(mut report) = report else {
        return Ok(Some(unavailable()));
    };
    // A disconnected task may have been restored without mac_finish.
    report["finishReceiptChecked"] = json!(false);
    Ok(Some(json!({"isError":false,"structuredContent":report,
        "content":[{"type":"text","text":report.to_string()}]})))
}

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

fn parse(args: &[String], preview: bool) -> Result<Value> {
    match args {
        [id, code] => request(id, code, preview),
        [id, code, flag, op, pin] if flag == "--round" => {
            super::round_check::validate_round(op, pin).map_err(|_| anyhow::anyhow!(USAGE))?;
            let mut req = request(id, code, preview)?;
            req["operation"] = json!(op);
            req["roundCheck"] = json!(pin);
            Ok(req)
        }
        _ => anyhow::bail!(USAGE),
    }
}

pub fn inspect<H: Handler>(manager: &mut Manager<H>, req: &Value, at: u64) -> Result<Value> {
    let id = req["id"].as_str().context(FAILED)?;
    let code = req["checkCode"].as_str().context(FAILED)?;
    let preview = req["preview"].as_bool().context(FAILED)?;
    let mut expected = request(id, code, preview)?;
    let round = match (req.get("operation"), req.get("roundCheck")) {
        (None, None) => None,
        (Some(Value::String(op)), Some(Value::String(pin))) => {
            super::round_check::validate_round(op, pin).map_err(|_| anyhow::anyhow!(FAILED))?;
            expected["operation"] = json!(op);
            expected["roundCheck"] = json!(pin);
            Some((op.as_str(), pin.as_str()))
        }
        _ => anyhow::bail!(FAILED),
    };
    ensure!(req == &expected, FAILED);
    let mut result =
        serde_json::to_value(manager.check_network_recovery_for(id, code, preview, at, round)?)?;
    // Echo only an exact match over the authenticated local socket. An
    // older service returning an unbound result cannot satisfy this check.
    if let Some((_, pin)) = round {
        result["roundCheck"] = json!(pin);
    }
    Ok(result)
}

fn validate(req: &Value, mut reply: Value) -> Result<Value> {
    let bound = req.get("roundCheck").is_some();
    if bound {
        // Distinguish an explicit negative answer from a failed exchange or
        // an unrecognized response. Never pass arbitrary peer errors through.
        if reply == json!({"error":devkey::RECOVERY_NOT_FOUND}) {
            anyhow::bail!(devkey::RECOVERY_NOT_FOUND);
        }
        ensure!(reply["result"]["operation"] == req["operation"], FAILED);
        let pin = reply
            .get_mut("result")
            .and_then(Value::as_object_mut)
            .and_then(|v| v.remove("roundCheck"))
            .context(FAILED)?;
        ensure!(pin == req["roundCheck"], FAILED);
    }
    let r: RecoveryCheck =
        serde_json::from_value(reply["result"].clone()).map_err(|_| anyhow::anyhow!(FAILED))?;
    ensure!(
        reply == json!({"result":r})
            && req["id"] == r.id
            && req["checkCode"] == r.check_code
            && req["preview"] == r.preview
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
    if bound {
        ensure!(r.progress.attempt > 0, FAILED);
        report["roundMatched"] = json!(true);
    }
    report["confirmed"] = json!(r.confirmed());
    Ok(report)
}

// The desktop helper receives only the fixed command and --stdin in argv.
// The array uses exactly the positional grammar above, including --round.
// Never include the input, parser diagnostics or peer errors in failures.
fn from_pipe(input: impl Read, preview: bool) -> Result<Value> {
    let mut bytes = Vec::new();
    input
        .take(513)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!(USAGE))?;
    ensure!(bytes.len() <= 512, USAGE);
    let args: Vec<String> = serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!(USAGE))?;
    parse(&args, preview)
}

pub async fn run(sock: &Path, system: bool, args: &[String]) -> Result<Value> {
    let observe = matches!(args,[pipe,flag] if pipe=="--stdin" && flag=="--observe");
    let req = if observe || matches!(args, [flag] if flag == "--stdin") {
        let input = io::stdin();
        ensure!(!input.is_terminal(), USAGE);
        from_pipe(input.lock(), !system)?
    } else {
        parse(args, !system)?
    };
    if observe {
        ensure!(req.get("roundCheck").is_some(), USAGE);
        let mut peer = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::binding::connect(sock, system),
        )
        .await
        .context(FAILED)??;
        let observation::Outcome::Completed(result) =
            observation::run(&mut peer, &req, std::future::pending()).await?
        else {
            anyhow::bail!(FAILED)
        };
        return result;
    }
    let (reply, _) = super::round_check::checked_exchange(sock, system, &req, FAILED).await?;
    validate(&req, reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn call(
        peer: &mut tokio::io::BufReader<tokio::net::UnixStream>,
        preview: bool,
        params: &Value,
    ) -> Result<Value> {
        super::call(peer, preview, params, std::future::pending())
            .await?
            .context(FAILED)
    }

    #[tokio::test]
    async fn recovery_mcp_accepts_only_an_exact_round_and_filters_peer_failures() {
        use tokio::{io::BufReader, net::UnixStream};
        let id = devkey::random();
        let pin = format!("nr1-{}", devkey::random());
        let args =
            json!({"id":id,"checkCode":"A011-4A56","operation":"network.dns","roundCheck":pin});
        let params = json!({"name":TOOL,"arguments":args});
        for preview in [true, false] {
            let req = lookup(&params, preview).unwrap();
            assert_eq!(
                req,
                json!({"kind":KIND,"id":id,"preview":preview,"operation":"network.dns","checkCode":"A011-4A56","roundCheck":pin})
            );
            for field in ["id", "checkCode", "operation", "roundCheck"] {
                let mut partial = params.clone();
                partial["arguments"].as_object_mut().unwrap().remove(field);
                assert!(lookup(&partial, preview).is_err());
            }
            let (peer, other) = UnixStream::pair().unwrap();
            let mut peer = BufReader::new(peer);
            let respond = async {
                let mut other = BufReader::new(other);
                for bad in [
                    json!({"error":"PRIVATE_PEER_ERROR"}),
                    json!({"result":{"operation":"network.dns","roundCheck":pin,"other":"PRIVATE"}}),
                ] {
                    assert_eq!(crate::line(&mut other, 4096).await.unwrap().unwrap(), req);
                    crate::send(other.get_mut(), &bad).await.unwrap();
                }
            };
            let query = async {
                // Invalid calls must not produce control messages, even when
                // using valid round details or trying to override the mode.
                for bad in [
                    json!({"name":"mac_finish","arguments":args}),
                    json!({"name":"mac_perform","arguments":args}),
                ] {
                    assert_eq!(call(&mut peer, preview, &bad).await.unwrap(), unavailable());
                }
                let mut extra = params.clone();
                extra["arguments"]["preview"] = json!(!preview);
                assert_eq!(
                    call(&mut peer, preview, &extra).await.unwrap(),
                    unavailable()
                );
                for _ in 0..2 {
                    let result = call(&mut peer, preview, &params).await.unwrap();
                    assert_eq!(result, unavailable());
                    assert!(!result.to_string().contains("PRIVATE"));
                }
            };
            tokio::join!(respond, query);
        }
    }

    #[test]
    fn recovery_pipe_is_bounded_private_and_never_drops_a_partial_round() {
        let id = devkey::random();
        let pin = format!("nr1-{}", devkey::random());
        let args = [
            id.as_str(),
            "ABCD-1234",
            "--round",
            "network.https",
            pin.as_str(),
        ];
        for preview in [true, false] {
            for n in 0..=args.len() {
                let data = serde_json::to_vec(&args[..n]).unwrap();
                let result = from_pipe(data.as_slice(), preview);
                if matches!(n, 2 | 5) {
                    let direct = args[..n].iter().map(|s| s.to_string()).collect::<Vec<_>>();
                    assert_eq!(result.unwrap(), parse(&direct, preview).unwrap());
                } else {
                    assert_eq!(result.unwrap_err().to_string(), USAGE);
                }
            }
        }
        for data in [
            json!({"id":id, "checkCode":"ABCD-1234"}).to_string(),
            json!([id, "ABCD-1234", "--round", "network.https", "PRIVATE"]).to_string(),
            json!([id, "ABCD-1234", "--round", "network.https", pin, "PRIVATE"]).to_string(),
            json!([id, "ABCD-1234", "--round", "service.restart", pin]).to_string(),
            json!([id, "ABCD-1234", "--round", "network.https", null]).to_string(),
            format!("{}[]", json!(args)),
            format!("{}{}", json!(args), " ".repeat(512)),
            String::from("[\"--stdin\"]"),
        ] {
            assert_eq!(
                from_pipe(data.as_bytes(), true).unwrap_err().to_string(),
                USAGE
            );
        }
    }

    #[test]
    fn round_recovery_rejects_downgrades_and_does_not_print_the_pin() {
        let id = devkey::random();
        let pin = format!("nr1-{}", devkey::random());
        let args = [
            id.clone(),
            "ABCD-1234".into(),
            "--round".into(),
            "network.vpn".into(),
            pin.clone(),
        ];
        for length in [0, 1, 3, 4] {
            assert!(parse(&args[..length], true).is_err());
        }
        for (i, bad) in [
            (2, "--other"),
            (3, "service.restart"),
            (4, "nr1-"),
            (4, "ABCD-1234"),
        ] {
            let mut bad_args = args.clone();
            bad_args[i] = bad.into();
            assert!(parse(&bad_args, true).is_err());
        }
        let req = parse(&args, true).unwrap();
        let missing = json!({"error":devkey::RECOVERY_NOT_FOUND});
        assert_eq!(
            validate(&req, missing.clone()).unwrap_err().to_string(),
            devkey::RECOVERY_NOT_FOUND
        );
        for error in [
            json!({"error":"private"}),
            json!({"error":devkey::RECOVERY_NOT_FOUND,"extra":true}),
        ] {
            assert_eq!(validate(&req, error).unwrap_err().to_string(), FAILED);
        }
        assert_eq!(
            validate(&parse(&args[..2], true).unwrap(), missing)
                .unwrap_err()
                .to_string(),
            FAILED
        );
        let reply = json!({"result":{"id":id,"checkCode":"ABCD-1234","preview":true,
            "operation":"network.vpn","roundCheck":pin,"state":"finished","readiness":"ready",
            "progress":{"attempt":2,"recovery":"restored"},"stopped":false,"recoveryRequired":false}});
        let report = validate(&req, reply.clone()).unwrap();
        assert_eq!(report["confirmed"], true);
        assert_eq!(report["roundMatched"], true);
        for hidden in [pin.as_str(), "ABCD-1234", "roundCheck", "checkCode"] {
            assert!(!report.to_string().contains(hidden));
        }
        assert!(validate(&parse(&args[..2], true).unwrap(), reply.clone()).is_err());
        for (key, value) in [
            ("roundCheck", json!(format!("nr1-{}", devkey::random()))),
            ("operation", json!("network.http")),
            ("roundMatched", json!(true)),
            ("progress", json!({"attempt":0,"recovery":"restored"})),
        ] {
            let mut bad = reply.clone();
            bad["result"][key] = value;
            assert!(validate(&req, bad).is_err());
        }
        let mut unbound = reply;
        unbound["result"]
            .as_object_mut()
            .unwrap()
            .remove("roundCheck");
        assert!(validate(&req, unbound).is_err());
    }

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
