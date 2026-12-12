//! Check the actual control connection before advertising any Mac tools.
//! Binding prevents accidental profile drift. It is not a secret or an
//! authorization check. All decisions still go through the authority.
pub mod check;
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

async fn connect(sock: &Path, system: bool) -> Result<BufReader<UnixStream>> {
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

pub async fn profile(sock: &Path, system: bool) -> Result<String> {
    let mut peer = connect(sock, system).await?;
    let pin = inspect(&mut peer, system).await?;
    let home = env::var_os("DEVKEY_HOME").map(PathBuf::from);
    codex_config::render(&env::current_exe()?, system, &pin, home.as_deref())
        .context("Expected absolute UTF-8 helper and preview home paths without control characters")
}

pub async fn server(sock: &Path, system: bool, args: &[String]) -> Result<Mcp> {
    let expected = match args {
        [name] if name == "mcp" => None,
        [name, value] if name == "mcp-bound" && codex_config::valid(value) => Some(value),
        _ => bail!("Expected mcp or mcp-bound CHECKSUM from codex-config"),
    };
    let mut peer = connect(sock, system).await?;
    if let Some(pin) = expected {
        ensure!(&inspect(&mut peer, system).await? == pin, MISMATCH);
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
