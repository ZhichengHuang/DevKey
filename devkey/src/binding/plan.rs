//! Build an advisory migration plan from a local script and a verified
//! connection. Nothing from the script is put on the socket. The only
//! resources sent back for inspection come from this connection's allowlist.
use super::*;
use crate::script_review::shared::{self, Policy, Review};
use devkey::network::Readiness;
use devkey_protocol::{LEASE_SECONDS, Network, pairing::system_service};
use std::io::IsTerminal;

const USAGE: &str = "devkey [--system] plan-script [--check-network] < script";
const FAILED: &str = "No plan. Check codex-doctor, the running service, its targets and the selected mode. No approval requested.";

fn policy(list: &Value, deployment: &Value, preview: bool) -> Result<Policy> {
    let project = deployment["name"].as_str().context(FAILED)?;
    let approval = &list["approvalPolicy"];
    ensure!(
        !project.is_empty()
            && list["project"] == project
            && list["preview"] == preview
            && deployment["app"] == true
            && deployment["approvalMethod"] == "pairedIPhone"
            && deployment["decisionSeconds"] == devkey::DECISION_SECONDS
            && approval["decisionSeconds"] == devkey::DECISION_SECONDS,
        FAILED
    );
    let ops = approval["operations"].as_object().context(FAILED)?;
    let restart = match (list.get("operation"), list.get("resource")) {
        (Some(Value::Null), Some(Value::Null))
            if !preview && !ops.contains_key("service.restart") =>
        {
            None
        }
        (Some(Value::String(op)), Some(Value::String(label)))
            if op == "service.restart"
                && label != "network-only"
                && system_service(label) == Some(!preview)
                && ops.get(op) == Some(&devkey::operation_policy(op, label, preview)) =>
        {
            Some(label.clone())
        }
        _ => bail!(FAILED),
    };
    let entries = list["network"].as_array().context(FAILED)?;
    ensure!(entries.len() <= 5, FAILED);
    let mut targets = Vec::<Network>::new();
    for entry in entries {
        let op = entry["operation"].as_str().context(FAILED)?;
        let resource = entry["resource"].as_str().context(FAILED)?;
        let (target, simulated) = Network::parse(op, resource).context(FAILED)?;
        ensure!(
            simulated == preview
                && targets.iter().all(|n| n.operation() != op)
                && entry == &json!({"operation":op,"resource":resource,"seconds":LEASE_SECONDS})
                && ops.get(op) == Some(&devkey::operation_policy(op, resource, preview)),
            FAILED
        );
        targets.push(target);
    }
    ensure!(
        ops.keys().filter(|op| op.starts_with("network.")).count() == targets.len(),
        FAILED
    );
    Ok(Policy { restart, targets })
}

struct Group {
    operation: &'static str,
    comparison: &'static str,
    resource: String,
    candidates: Vec<usize>,
    restores: Vec<usize>,
}

fn groups(review: &Review, policy: &Policy, preview: bool) -> Vec<Group> {
    let services = policy
        .restart
        .iter()
        .map(|label| ("service.restart", label.clone()));
    let targets = policy
        .targets
        .iter()
        .map(|n| (n.operation(), n.resource(preview)));
    let mut groups = Vec::<Group>::new();
    for (operation, resource) in services.chain(targets) {
        let mut matches = review
            .findings
            .iter()
            .filter(|f| {
                f.operation == Some(operation)
                    && matches!(f.comparison, Some("sameTarget" | "serviceOnly"))
            })
            .peekable();
        let Some(comparison) = matches.peek().and_then(|f| f.comparison) else {
            continue;
        };
        let mut group = Group {
            operation,
            comparison,
            resource,
            candidates: Vec::new(),
            restores: Vec::new(),
        };
        for finding in matches {
            match finding.kind {
                "candidate" => group.candidates.push(finding.line),
                "restoreOnly" => group.restores.push(finding.line),
                _ => (),
            }
        }
        if !group.candidates.is_empty() {
            groups.push(group);
        }
    }
    groups.sort_by_key(|g| g.candidates[0]);
    groups
}

async fn tool(peer: &mut BufReader<UnixStream>, name: &str, args: Value) -> Result<Value> {
    let mut reply = exchange(peer, json!({"kind":"tool","name":name,"args":args})).await?;
    ensure!(
        reply
            .as_object()
            .is_some_and(|r| r.len() == 1 && r.contains_key("result")),
        FAILED
    );
    Ok(reply["result"].take())
}

async fn check_network(
    peer: &mut BufReader<UnixStream>,
    group: &Group,
    preview: bool,
    project: &Value,
) -> Result<Readiness> {
    let operation = group.operation;
    let resource = &group.resource;
    let result = tool(
        peer,
        "mac_check_network",
        json!({"operation":operation,"resource":resource}),
    )
    .await?;
    let state: Readiness = serde_json::from_value(result["readiness"].clone())?;
    ensure!(
        result
            == json!({"scope":"macConnection","project":project,"preview":preview,
        "operation":operation,"resource":resource,"readiness":state}),
        FAILED
    );
    Ok(state)
}

async fn plan(sock: &Path, system: bool, probe: bool, data: &[u8]) -> Result<Value> {
    let preview = !system;
    let mut bound = doctor::diagnose(sock, system)
        .await
        .map_err(anyhow::Error::msg)?;
    let list = tool(&mut bound.peer, "mac_list_operations", json!({})).await?;
    let policy = policy(&list, &bound.deployment, preview)?;
    let review = shared::analyze(data, Some(&policy)).map_err(anyhow::Error::msg)?;
    let mut steps = Vec::new();
    for group in groups(&review, &policy, preview) {
        let operation = group.operation;
        let network = operation.starts_with("network.");
        let readiness = if network && probe {
            Some(check_network(&mut bound.peer, &group, preview, &list["project"]).await?)
        } else {
            None
        };
        let suggestion = match readiness {
            Some(Readiness::Ready) if group.comparison == "serviceOnly" => "verifyProxy",
            Some(Readiness::Ready) => "verifyTarget",
            Some(_) => "stopAndReview",
            None if network => "checkNetworkFirst",
            None => "verifyService",
        };
        let limits = devkey::operation_policy(operation, &group.resource, preview);
        let max = limits["options"]
            .as_array()
            .context(FAILED)?
            .iter()
            .filter_map(|choice| choice["maxUses"].as_u64())
            .max()
            .context(FAILED)?;
        steps.push(json!({"operation":operation,"candidateLines":group.candidates,
            "restoreLines":group.restores,"comparison":group.comparison,"readiness":readiness,
            "next":suggestion,"policy":limits,"lineCountExceedsMaxUses":group.candidates.len() as u64>max}));
    }
    bound.recheck().await?;
    Ok(
        json!({"version":1,"scope":"scriptPlan","source":"userToml","preview":preview,
        "bindingChecked":true,"networkCheckRequested":probe,"decisionSeconds":devkey::DECISION_SECONDS,
        "approvalGranted":false,"executionAllowed":false,"literalAnalysisLimited":review.limited,
        "findings":review.findings,"groups":steps}),
    )
}

pub async fn run(sock: &Path, system: bool, args: &[String]) -> Result<()> {
    let probe = match args {
        [] => false,
        [flag] if flag == "--check-network" => true,
        _ => bail!(USAGE),
    };
    let input = std::io::stdin();
    ensure!(!input.is_terminal(), USAGE);
    // Consume and validate the entire bounded input before opening a socket.
    let data = shared::read_script(input.lock()).map_err(anyhow::Error::msg)?;
    shared::analyze(&data, None).map_err(anyhow::Error::msg)?;
    let result = timeout(Duration::from_secs(35), plan(sock, system, probe, &data))
        .await
        .ok()
        .and_then(Result::ok)
        .context(FAILED)?;
    println!("{result}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_require_consistent_system_targets_and_approval_limits() {
        let deployment = json!({"name":"Test","app":true,"approvalMethod":"pairedIPhone",
            "decisionSeconds":devkey::DECISION_SECONDS});
        let label = "devkey.test.worker";
        let target = Network::Dns {
            service: "Wi-Fi".into(),
        };
        let dns = target.resource(false);
        let mut list = json!({"project":"Test","preview":false,
        "operation":"service.restart","resource":label,
        "network":[{"operation":"network.dns","resource":dns,"seconds":LEASE_SECONDS}],
        "approvalPolicy":{"decisionSeconds":devkey::DECISION_SECONDS,"operations":{
            "network.dns":devkey::operation_policy("network.dns",&dns,false),
            "service.restart":devkey::operation_policy("service.restart",label,false)
        }}});
        let script = b"sudo launchctl kickstart -k system/devkey.test.worker\n\
            sudo launchctl kickstart -k system/devkey.test.other\n\
            networksetup -setdnsservers Wi-Fi Empty\n";
        let compare = |list: &Value| {
            let policy = policy(list, &deployment, false).unwrap();
            groups(
                &shared::analyze(script, Some(&policy)).unwrap(),
                &policy,
                false,
            )
        };
        let matched = compare(&list);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].resource, label);
        assert_eq!(matched[0].candidates, [1]);
        assert!(policy(&list, &deployment, true).is_err());
        for (pointer, bad) in [
            ("/project", json!("Other")),
            ("/resource", json!("preview")),
            ("/network", json!([list["network"][0], list["network"][0]])),
            ("/network/0/resource", json!(target.resource(true))),
            ("/network/0/resource", json!(format!("{dns}|extra"))),
            ("/network/0/seconds", json!(0)),
            (
                "/approvalPolicy/operations/network.dns/effect",
                json!("simulation"),
            ),
            (
                "/approvalPolicy/operations/service.restart/options/0/maxUses",
                json!(99),
            ),
            ("/approvalPolicy/decisionSeconds", json!(0)),
        ] {
            let mut changed = list.clone();
            *changed.pointer_mut(pointer).unwrap() = bad;
            assert!(policy(&changed, &deployment, false).is_err(), "{pointer}");
        }
        list["resource"] = Value::Null;
        list["operation"] = Value::Null;
        assert!(policy(&list, &deployment, false).is_err());
        list["approvalPolicy"]["operations"]
            .as_object_mut()
            .unwrap()
            .remove("service.restart");
        assert!(compare(&list).is_empty());
        list["network"] = json!([]);
        assert!(policy(&list, &deployment, false).is_err());
    }
}
