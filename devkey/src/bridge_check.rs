//! Probe the same HTTP → Unix → Noise path as the phone. Only a local peer
//! can arm a challenge. Neither status nor a phone response goes over HTTP.
use super::*;
use devkey_protocol::{pairing::Pairing, wire};
use std::collections::HashMap;

pub const PREFIX: &[u8] = b"devkey.bridge.check.v1\n";
pub const ACK: &[u8] = b"devkey.bridge.checked.v1";
const TTL: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct Checks {
    pending: HashMap<String, (String, Duration)>,
    last_read: Option<Duration>,
    refresh_code: Option<String>,
}

impl Checks {
    // Called only after the reader signature and nonce have been accepted.
    // Keep the code out of the general snapshot, bridge probe and audit log.
    pub fn record_inbox(&mut self, response: &mut Value, read: Option<Duration>) {
        self.last_read = read;
        self.refresh_code = None;
        if read.is_none() || ready_mode(response).is_none() {
            return;
        }
        // First 48 random bits, before the UUID version field.
        let id = random().to_ascii_uppercase();
        let code = format!("{}-{}-{}", &id[..4], &id[4..8], &id[9..13]);
        response["refreshCode"] = json!(code);
        self.refresh_code = Some(code);
    }

    pub fn refresh(&self, identity: &Identity, state: &Value, at: Duration) -> Result<Value> {
        let system = ready_mode(state).context("service unavailable")?;
        let pairing = format!(
            "{}.{}",
            state["mac"].as_str().context("Mac ID")?,
            identity.public()
        );
        let remaining = self
            .last_read
            .and_then(|read| at.checked_sub(read))
            .and_then(|age| Duration::from_secs(60).checked_sub(age))
            .map_or(0, |d| d.as_millis() as u64);
        let code = self.refresh_code.as_deref().filter(|_| remaining > 0);
        Ok(json!({"version":1,"preview":!system,"pairing":pairing,
            "refreshCode":code,"remainingMillis": if code.is_some() {remaining} else {0}}))
    }

    pub fn close(&mut self, session: &str) {
        self.pending.remove(session);
    }

    pub fn begin(
        &mut self,
        session: &str,
        identity: &Identity,
        state: &Value,
        at: Duration,
    ) -> Result<Value> {
        self.close(session);
        let preview = state["service"] == "preview";
        let status = if state["recoveryRequired"] != false {
            "recoveryRequired"
        } else if state["phoneRevoked"] != false {
            "phoneRevoked"
        } else if state["stopped"] != false {
            "stopped"
        } else {
            "ready"
        };
        if status != "ready" {
            return Ok(json!({"preview":preview,"status":status}));
        }
        self.pending.retain(|_, (_, t)| fresh(*t, at));
        ensure!(self.pending.len() < 8, "busy");
        let nonce = random();
        self.pending.insert(session.into(), (nonce.clone(), at));
        let age = self
            .last_read
            .and_then(|t| at.checked_sub(t))
            .map(|d| d.as_secs());
        let code = format!(
            "{}.{}",
            state["mac"].as_str().context("Mac ID")?,
            identity.public()
        );
        Ok(
            json!({"preview":preview,"status":status,"nonce":nonce,"pairing":code,"lastInboxSeconds":age}),
        )
    }

    pub fn consume(&mut self, session: &str, nonce: &[u8], at: Duration) -> Result<()> {
        let owner = self
            .pending
            .iter()
            .find(|(owner, (n, t))| {
                owner.as_str() != session && n.as_bytes() == nonce && fresh(*t, at)
            })
            .map(|(owner, _)| owner.clone())
            .context("unarmed check")?;
        self.close(&owner);
        Ok(())
    }
}

fn ready_mode(state: &Value) -> Option<bool> {
    if state["recoveryRequired"] != false
        || state["phoneRevoked"] != false
        || state["stopped"] != false
    {
        return None;
    }
    devkey_protocol::pairing::system_service(state["service"].as_str()?)
}

fn fresh(start: Duration, at: Duration) -> bool {
    at.checked_sub(start).is_some_and(|d| d < TTL)
}

enum Destination<'a> {
    Local(u16),
    Private,
    Https(&'a str),
}
impl<'a> Destination<'a> {
    fn parse(system: bool, args: &'a [String]) -> Result<Self> {
        match args {
            [] => Ok(Self::Local(if system { 8792 } else { 8791 })),
            [flag] if flag == "--private" => Ok(Self::Private),
            [flag, p] if flag == "--local-port" => {
                let port: u16 = p.parse()?;
                ensure!(
                    port >= 1024 && port.to_string() == *p,
                    "expected unprivileged port"
                );
                Ok(Self::Local(port))
            }
            [flag, host] if flag == "--https" => Ok(Self::Https(host)),
            _ => bail!("bridge-check [--private | --local-port PORT | --https HOST]"),
        }
    }

    fn url(&self, code: &str, system: bool) -> Result<String> {
        Ok(match self {
            Self::Private => bail!("private socket has no URL"),
            Self::Local(p) => format!("http://127.0.0.1:{p}/devkey/v2"),
            Self::Https(host) => {
                let pair = Pairing::new(host, code, system)?;
                format!("https://{}/devkey/v2", pair.host())
            }
        })
    }
}

fn round_trip(url: &str, pin: &str, nonce: &str) -> Result<()> {
    let (packet, pending) = wire::start(pin, &[PREFIX, nonce.as_bytes()].concat())?;
    let cfg = ureq::Agent::config_builder()
        .proxy(None)
        .https_only(url.starts_with("https://"))
        .max_redirects(0)
        .max_response_header_size(16384)
        .timeout_connect(Some(Duration::from_secs(4)))
        .timeout_global(Some(Duration::from_secs(8)))
        .build();
    let mut response = ureq::Agent::new_with_config(cfg)
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("accept-encoding", "identity")
        .header("cache-control", "no-store")
        .send(serde_json::to_vec(&packet)?)?;
    let headers = response.headers();
    ensure!(
        response.status() == 200
            && !headers.contains_key("content-encoding")
            && headers
                .get("content-type")
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.split(';').next())
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json")),
        "bad reply"
    );
    let bytes = response
        .body_mut()
        .with_config()
        .limit(4096)
        .read_to_vec()?;
    ensure!(
        pending.finish(&serde_json::from_slice(&bytes)?)? == ACK,
        "bad receipt"
    );
    Ok(())
}

async fn inspect(
    sock: &Path,
    system: bool,
    target: &Destination<'_>,
) -> Result<(&'static str, Option<u64>)> {
    let mut peer = binding::connect(sock, system).await?;
    let r = exchange(&mut peer, json!({"kind":"bridge-check"})).await?;
    let v = &r["result"];
    ensure!(
        r.get("error").is_none() && v["preview"] == !system,
        "service mismatch"
    );
    let code = match v["status"].as_str() {
        Some("stopped") => return Ok(("stopped", None)),
        Some("phoneRevoked") => return Ok(("phoneRevoked", None)),
        Some("recoveryRequired") => return Ok(("recoveryRequired", None)),
        Some("ready") => v["pairing"].as_str().context("pairing")?,
        _ => bail!("unknown service"),
    };
    let (_, pin) = code.split_once('.').context("pin")?;
    wire::pin(pin)?;
    let nonce = v["nonce"].as_str().context("nonce")?;
    ensure!(uuid::Uuid::parse_str(nonce)?.to_string() == nonce, "nonce");
    // Keep the private socket open until the check completes. Closing it
    // invalidates an unused nonce, including on cancellations and timeouts.
    let ok = if matches!(target, Destination::Private) {
        private_bridge::verify(system, pin, nonce).await.is_ok()
    } else {
        let Ok(url) = target.url(code, system) else {
            return Ok(("invalidHost", None));
        };
        let pin = pin.to_owned();
        let nonce = nonce.to_owned();
        tokio::task::spawn_blocking(move || round_trip(&url, &pin, &nonce).is_ok()).await?
    };
    drop(peer);
    Ok((
        if ok { "verified" } else { "unverified" },
        v["lastInboxSeconds"].as_u64(),
    ))
}

pub async fn run(sock: &Path, system: bool, args: &[String]) -> Result<()> {
    let target = Destination::parse(system, args)?;
    let route = match target {
        Destination::Local(_) => "local",
        Destination::Private => "private",
        Destination::Https(_) => "https",
    };
    let (status, age) = match timeout(Duration::from_secs(12), inspect(sock, system, &target)).await
    {
        Ok(Ok(result)) => result,
        _ => ("serviceUnavailable", None),
    };
    println!(
        "{}",
        json!({"version":1,"preview":!system,"route":route,"status":status,"lastInboxSeconds":age})
    );
    ensure!(status == "verified", "phone bridge not verified");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_code_tracks_only_the_latest_ready_inbox() {
        let id = Identity::generate().unwrap();
        let state = json!({"service":"network-only","mac":random(),"stopped":false,"phoneRevoked":false,"recoveryRequired":false});
        let t = Duration::from_secs(8);
        let mut checks = Checks::default();
        let get = |c: &Checks, at| c.refresh(&id, &state, at).unwrap();
        assert_eq!(get(&checks, t)["refreshCode"], Value::Null);
        let mut response = state.clone();
        checks.record_inbox(&mut response, Some(t));
        let first = &response["refreshCode"];
        assert!(devkey_protocol::pairing::valid_refresh_code(
            first.as_str().unwrap()
        ));
        let probe = checks.begin("local", &id, &state, t).unwrap();
        assert!(probe.get("refreshCode").is_none());
        let local = get(&checks, t + Duration::from_millis(59999));
        assert_eq!(local["pairing"], probe["pairing"]);
        assert_eq!(local["preview"], false);
        assert_eq!(local["remainingMillis"], 1);
        assert_eq!(local["refreshCode"], *first);
        for at in [Duration::ZERO, t + Duration::from_secs(60)] {
            assert!(get(&checks, at)["refreshCode"].is_null());
            assert_eq!(get(&checks, at)["remainingMillis"], 0);
        }
        for key in ["phoneRevoked", "stopped", "recoveryRequired", "service"] {
            let mut blocked = state.clone();
            blocked[key] = json!(true);
            checks.record_inbox(&mut state.clone(), Some(t));
            assert!(checks.refresh(&id, &blocked, t).is_err());
            checks.record_inbox(&mut blocked, Some(t));
            assert!(blocked.get("refreshCode").is_none());
            assert!(get(&checks, t)["refreshCode"].is_null());
        }
        checks.record_inbox(&mut state.clone(), Some(t));
        assert_ne!(get(&checks, t)["refreshCode"], *first);
        checks.record_inbox(&mut state.clone(), None);
        assert!(get(&checks, t)["refreshCode"].is_null());
    }

    #[test]
    fn bridge_check_is_single_use_short_lived_session_bound_and_bounded() {
        let mut checks = Checks::default();
        let id = Identity::generate().unwrap();
        let state = json!({"service":"preview","mac":random(),"stopped":false,"phoneRevoked":false,"recoveryRequired":false});
        let t = Duration::from_secs(10);
        let arm = |c: &mut Checks| {
            c.begin("owner", &id, &state, t).unwrap()["nonce"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let old = arm(&mut checks);
        let n = arm(&mut checks);
        assert_ne!(old, n);
        assert!(checks.consume("relay", old.as_bytes(), t).is_err());
        assert!(checks.consume("owner", n.as_bytes(), t).is_err());
        assert!(
            checks
                .consume("relay", n.as_bytes(), t - Duration::from_secs(1))
                .is_err()
        );
        checks.consume("relay", n.as_bytes(), t).unwrap();
        assert!(checks.consume("relay", n.as_bytes(), t).is_err());
        let n = arm(&mut checks);
        assert!(checks.consume("relay", n.as_bytes(), t + TTL).is_err());
        let n = arm(&mut checks);
        checks.close("owner");
        assert!(checks.consume("relay", n.as_bytes(), t).is_err());
        for i in 0..8 {
            checks.begin(&i.to_string(), &id, &state, t).unwrap();
        }
        assert!(checks.begin("extra", &id, &state, t).is_err());
        checks.last_read = Some(t);
        assert_eq!(
            checks.begin("extra", &id, &state, t + TTL).unwrap()["lastInboxSeconds"],
            15
        );
        for (flag, status) in [
            ("stopped", "stopped"),
            ("phoneRevoked", "phoneRevoked"),
            ("recoveryRequired", "recoveryRequired"),
        ] {
            let mut blocked = state.clone();
            blocked[flag] = json!(true);
            assert_eq!(
                checks.begin("extra", &id, &blocked, t).unwrap(),
                json!({"preview":true,"status":status})
            );
            assert!(checks.pending.is_empty());
        }
    }

    #[test]
    fn bridge_check_only_targets_loopback_or_explicit_pairing_host() {
        let code = format!("{}.{}", random(), Identity::generate().unwrap().public());
        for (system, port) in [(true, 8792), (false, 8791)] {
            assert_eq!(
                Destination::parse(system, &[])
                    .unwrap()
                    .url(&code, system)
                    .unwrap(),
                format!("http://127.0.0.1:{port}/devkey/v2")
            );
            for port in ["22", "-1", "008791", "65536", "1234@host"] {
                assert!(Destination::parse(system, &["--local-port".into(), port.into()]).is_err());
            }
            for host in [
                "",
                "http://bad.test",
                "host.test/abc",
                "host.test:443",
                "a@b.test",
                "127.0.0.1",
                "ex.test?",
                "a.test#",
                "a.test\n",
            ] {
                assert!(Destination::Https(host).url(&code, system).is_err());
            }
            assert_eq!(
                Destination::Https("mac.example.org")
                    .url(&code, system)
                    .unwrap(),
                "https://mac.example.org/devkey/v2"
            );
        }
    }
}
