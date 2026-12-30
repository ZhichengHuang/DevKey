//! Check the actual control connection before advertising any Mac tools.
//! Binding prevents accidental profile drift. It is not a secret or an
//! authorization check. All decisions still go through the authority.
pub mod check;
pub mod doctor;
pub mod plan;
use super::*;
use sha2::{Digest, Sha256};

const MISMATCH: &str = "DevKey service or Codex configuration mismatch. Verify the running service, mode, pairing and policy on the Mac before copying the Codex configuration again.";

fn contract() -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&tools()).expect("JSON tools"))
    )
}

pub fn describe(manager: &Manager<Executor>, identity: &Identity) -> Value {
    let contract = contract();
    json!({"version":1,"contract":contract,"uid":manager.config.uid,
        "preview":manager.config.service=="preview",
        "binding":manager.codex_binding(&identity.public(),&contract)})
}

pub(super) async fn connect(sock: &Path, system: bool) -> Result<BufReader<UnixStream>> {
    let peer = UnixStream::connect(sock).await.context(
        "DevKey service unavailable. Check the selected mode and start its background service.",
    )?;
    ensure!(
        peer.peer_cred()?.uid() == if system { 0 } else { uid() },
        MISMATCH
    );
    Ok(BufReader::new(peer))
}

async fn inspect(peer: &mut BufReader<UnixStream>, system: bool) -> Result<String> {
    let reply = timeout(
        Duration::from_secs(6),
        exchange(peer, json!({"kind":"codex-binding"})),
    )
    .await
    .context("DevKey service did not respond in time")??;
    let pin = codex_config::read(&reply["result"], system, uid()).context(MISMATCH)?;
    ensure!(
        reply.get("error").is_none() && reply["result"]["contract"] == contract(),
        MISMATCH
    );
    Ok(pin.to_owned())
}

// These hashes come from the same reads used to construct the manager.
// Never re-open files on a request: they may have changed since startup.
pub struct Loaded {
    pub config: String,
    pub network: Option<String>,
}

impl Loaded {
    fn parse(system: bool, args: &[String]) -> Result<Option<Self>> {
        match args {
            [] => Ok(None),
            [flag, config, network]
                if system
                    && flag == "--reviewed"
                    && codex_config::valid(config)
                    && (network == "none" || codex_config::valid(network)) =>
            {
                Ok(Some(Self {
                    config: config.clone(),
                    network: (network != "none").then(|| network.clone()),
                }))
            }
            _ => bail!(
                "Expected --system codex-config --reviewed CONFIG_SHA256 NETWORK_SHA256_OR_none"
            ),
        }
    }

    pub fn reply(&self, binding: &Value, status: &Value) -> Result<Value> {
        ensure!(
            binding["preview"] == false
                && ["stopped", "phoneRevoked", "recoveryRequired"]
                    .iter()
                    .all(|k| status[k] == false)
                && status.get("pendingNetwork") == Some(&Value::Null)
                && status["grants"]
                    .as_array()
                    .is_some_and(|grants| grants.iter().all(|grant| matches!(
                        grant["state"].as_str(),
                        Some("revoked" | "denied" | "spent" | "expired")
                    ) && grant["remaining"] == 0)),
            "service unavailable or task outstanding"
        );
        Ok(
            json!({"idleChecked":true,"configSha256":self.config,"networkSha256":self.network,"profile":binding}),
        )
    }

    async fn checked_pin(&self, peer: &mut BufReader<UnixStream>) -> Result<String> {
        const ERROR: &str = "Cannot confirm reviewed system policy. Check both SHA-256 values, service version and status before configuring Codex.";
        let reply = timeout(
            Duration::from_secs(6),
            exchange(peer, json!({"kind":"reviewed-binding"})),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .context(ERROR)?;
        let result = &reply["result"];
        let profile = &result["profile"];
        let pin = codex_config::read(profile, true, uid()).context(ERROR)?;
        ensure!(
            reply.get("error").is_none()
                && profile["contract"] == contract()
                && result
                    == &json!({"idleChecked":true,"configSha256":self.config,"networkSha256":self.network,"profile":profile}),
            ERROR
        );
        Ok(pin.to_owned())
    }
}

pub async fn profile(sock: &Path, system: bool, args: &[String], profile: &str) -> Result<String> {
    let reviewed = Loaded::parse(system, args)?;
    let mut peer = connect(sock, system).await?;
    let pin = match reviewed {
        Some(expected) => expected.checked_pin(&mut peer).await?,
        None => inspect(&mut peer, system).await?,
    };
    let home = env::var_os("DEVKEY_HOME").map(PathBuf::from);
    codex_config::render_profile(&env::current_exe()?, system, &pin, home.as_deref(), profile)
        .context("Expected absolute UTF-8 helper and preview home paths without control characters")
}

pub async fn server(sock: &Path, system: bool, args: &[String]) -> Result<Mcp> {
    let expected = match args {
        [name] if name == "mcp" => None,
        [name, value]
            if matches!(
                name.as_str(),
                "mcp-bound" | "mcp-recovery" | "mcp-startup" | "mcp-baseline"
            ) && codex_config::valid(value) =>
        {
            Some(value)
        }
        _ => bail!(
            "Expected mcp or a bound profile from codex-config, codex-recovery-config, codex-startup-config or codex-baseline-config"
        ),
    };
    let mut peer = connect(sock, system).await?;
    if let Some(pin) = expected {
        ensure!(&inspect(&mut peer, system).await? == pin, MISMATCH);
        if args[0] == "mcp-startup" {
            return Ok(Mcp::Startup(peer, !system, startup_check::View::History));
        }
        if args[0] == "mcp-baseline" {
            return Ok(Mcp::Startup(peer, !system, startup_check::View::Baseline));
        }
        if args[0] == "mcp-recovery" {
            return Ok(Mcp::Recovery(peer, !system));
        }
    } else {
        // Older services implement discovery but have no binding endpoint.
        let reply = timeout(
            Duration::from_secs(6),
            exchange(
                &mut peer,
                json!({
                    "kind":"tool","name":"get_deployment","args":{}
                }),
            ),
        )
        .await
        .context("DevKey service did not respond in time")??;
        let deployment = &reply["result"];
        ensure!(
            reply.get("error").is_none()
                && deployment["scope"] == "macConnection"
                && deployment["preview"] == !system,
            MISMATCH
        );
    }
    Ok(Mcp::Mac(peer, expected.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_is_typed_and_paths_cannot_add_configuration() {
        let pin = "b".repeat(64);
        let good =
            json!({"version":1,"uid":501,"preview":true,"binding":pin,"contract":contract()});
        assert_eq!(codex_config::read(&good, false, 501), Some(pin.as_str()));
        assert!(codex_config::read(&good, false, 502).is_none());
        assert!(codex_config::read(&good, true, 501).is_none());
        for (field, v) in [
            ("version", json!(2)),
            ("binding", json!("A".repeat(64))),
            ("binding", json!("0".repeat(63))),
            ("uid", json!(0)),
            ("preview", json!("true")),
            ("extra", json!(true)),
            ("contract", json!(false)),
        ] {
            let mut bad = good.clone();
            bad[field] = v;
            assert!(codex_config::read(&bad, false, 501).is_none());
        }
        let bin = Path::new("/example dir/\"helper\"");
        let home = Path::new("/preview/\"dir\"");
        let s = codex_config::render(bin, false, &pin, Some(home)).unwrap();
        assert_eq!(s.lines().count(), 6);
        assert!(s.contains(&json!(bin).to_string()) && s.contains(&json!(home).to_string()));
        for system in [false, true] {
            let text = codex_config::render_profile(
                bin,
                system,
                &pin,
                Some(home),
                "codex-recovery-config",
            )
            .unwrap();
            assert!(text.starts_with("[mcp_servers.devkey_recovery]"));
            assert_eq!(text.contains("--system"), system);
            assert_eq!(text.contains("DEVKEY_HOME"), !system);
            assert!(text.contains("mcp-recovery") && !text.contains("mcp-bound"));
            assert!(text.contains(&json!(bin).to_string()) && text.contains(&pin));
            let baseline = codex_config::render_profile(
                bin,
                system,
                &pin,
                Some(home),
                "codex-baseline-config",
            )
            .unwrap();
            assert_eq!(
                baseline,
                text.replace("devkey_recovery", "devkey_baseline")
                    .replace("mcp-recovery", "mcp-baseline")
            );
            let startup =
                codex_config::render_profile(bin, system, &pin, Some(home), "codex-startup-config")
                    .unwrap();
            assert_eq!(
                startup,
                text.replace("devkey_recovery", "devkey_startup")
                    .replace("mcp-recovery", "mcp-startup")
            );
        }
        let system = codex_config::render(bin, true, &pin, Some(home)).unwrap();
        assert!(system.contains("--system") && !system.contains("DEVKEY_HOME"));
        for bad in ["relative", "/dir\ncommand", "/dir\u{7f}"] {
            assert!(codex_config::render(Path::new(bad), false, &pin, None).is_none());
            assert!(codex_config::render(bin, false, &pin, Some(Path::new(bad))).is_none());
        }
    }
    #[tokio::test]
    async fn binding_checks_version_mode_user_and_contract_on_the_connected_peer() {
        for fault in [
            "valid", "old", "contract", "uid", "preview", "error", "unknown",
        ] {
            let (client, server) = UnixStream::pair().unwrap();
            let send_reply = async {
                let mut p = BufReader::new(server);
                assert_eq!(
                    line(&mut p, MAX).await.unwrap().unwrap(),
                    json!({"kind":"codex-binding"})
                );
                let mut response = json!({"result":{"version":1,"preview":true,"uid":uid(),"contract":contract(),"binding":"0".repeat(64)}});
                match fault {
                    "valid" => (),
                    "old" => response = json!({"error":"unknown endpoint"}),
                    "contract" => response["result"]["contract"] = json!("f".repeat(64)),
                    "uid" => response["result"]["uid"] = json!(uid() + 1),
                    "preview" => response["result"]["preview"] = json!(false),
                    "error" => response["error"] = json!("hidden"),
                    "unknown" => response["result"]["extra"] = json!("hidden"),
                    _ => unreachable!(),
                }
                send(p.get_mut(), &response).await.unwrap();
            };
            let mut client = BufReader::new(client);
            let (r, _) = tokio::join!(inspect(&mut client, false), send_reply);
            assert_eq!(r.is_ok(), fault == "valid");
            if let Err(e) = r {
                assert!(!e.to_string().contains("hidden"));
            }
        }
    }
}

#[cfg(test)]
mod reviewed_tests {
    use super::*;

    #[tokio::test]
    async fn reviewed_binding_requires_exact_startup_bytes_and_idle_system_authority() {
        let config = policy::digest(b"example config");
        let network = policy::digest(b"[]");
        let idle = json!({"stopped":false,"recoveryRequired":false,"phoneRevoked":false,"pendingNetwork":null,"grants":[]});
        let binding = json!({"version":1,"preview":false,"uid":uid(),"contract":contract(),"binding":"f".repeat(64)});
        for selected in [None, Some(network.clone())] {
            let args = [
                "--reviewed".into(),
                config.clone(),
                selected.clone().unwrap_or_else(|| "none".into()),
            ];
            assert!(Loaded::parse(false, &args).is_err());
            assert!(Loaded::parse(true, &args[..2]).is_err());
            let loaded = Loaded::parse(true, &args).unwrap().unwrap();
            assert_eq!(loaded.network, selected);
            for state in [
                "waiting", "active", "applied", "unknown", "denied", "spent", "expired", "revoked",
            ] {
                let mut busy = idle.clone();
                busy["grants"] = json!([{"state":state,"remaining":0}]);
                assert_eq!(
                    loaded.reply(&binding, &busy).is_ok(),
                    matches!(state, "denied" | "spent" | "expired" | "revoked")
                );
                busy["grants"][0]["remaining"] = json!(1);
                assert!(loaded.reply(&binding, &busy).is_err());
            }
            for key in [
                "stopped",
                "recoveryRequired",
                "phoneRevoked",
                "pendingNetwork",
                "grants",
            ] {
                let mut blocked = idle.clone();
                blocked[key] = json!(true);
                assert!(loaded.reply(&binding, &blocked).is_err());
                blocked.as_object_mut().unwrap().remove(key);
                assert!(loaded.reply(&binding, &blocked).is_err());
            }
            for fault in [
                "valid", "changed", "presence", "network", "uid", "contract", "error", "preview",
                "missing", "legacy",
            ] {
                let mut reply = json!({"result":loaded.reply(&binding,&idle).unwrap()});
                match fault {
                    "valid" => (),
                    "legacy" => {
                        reply["result"]
                            .as_object_mut()
                            .unwrap()
                            .remove("idleChecked");
                    }
                    "changed" => {
                        reply["result"]["configSha256"] = json!(policy::digest(b"example config\n"))
                    }
                    "presence" => {
                        reply["result"]["networkSha256"] =
                            json!(selected.is_none().then_some(&network))
                    }
                    "network" => reply["result"]["networkSha256"] = json!(policy::digest(b"[]\n")),
                    "uid" => reply["result"]["profile"]["uid"] = json!(uid() + 1),
                    "contract" => reply["result"]["profile"]["contract"] = json!("a".repeat(64)),
                    "preview" => reply["result"]["profile"]["preview"] = json!(true),
                    "error" => reply["error"] = json!("hidden"),
                    "missing" => {
                        reply["result"]
                            .as_object_mut()
                            .unwrap()
                            .remove("networkSha256");
                    }
                    _ => unreachable!(),
                }
                let (client, server) = UnixStream::pair().unwrap();
                let respond = async {
                    let mut peer = BufReader::new(server);
                    assert_eq!(
                        line(&mut peer, MAX).await.unwrap().unwrap(),
                        json!({"kind":"reviewed-binding"})
                    );
                    send(peer.get_mut(), &reply).await.unwrap();
                };
                let mut client = BufReader::new(client);
                let (result, ()) = tokio::join!(loaded.checked_pin(&mut client), respond);
                if fault == "valid" {
                    assert_eq!(result.unwrap(), "f".repeat(64));
                } else {
                    assert!(!result.unwrap_err().to_string().contains("hidden"));
                }
            }
        }
    }
}
