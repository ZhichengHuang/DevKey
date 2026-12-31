//! Verify one preconfigured Apple app through the dedicated DevKey gateway.
//! The only input on stdin is the grant. No provider key or token is returned.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_edge::asc::App;
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::json;
use std::{
    env,
    io::{self, IsTerminal, Read},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use ureq::{Agent, http::HeaderValue};
use zeroize::Zeroizing;

const USAGE: &str =
    "Use devkey-asc inspect|check HOST ENV APP_ID BUNDLE_ID GRANT_PUBLIC_KEY. See edge/ASC.md.";
const INVALID: &str = "Invalid app configuration or grant. Nothing sent.";
const LOST: &str = "App identity was not confirmed. Check gateway status and authorization.";
type Result<T> = std::result::Result<T, &'static str>;
fn clock() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(|_| LOST)
}

#[derive(Default)]
struct Transport {
    #[cfg(test)]
    local: Option<std::net::SocketAddr>,
}
impl Transport {
    fn check(&self, app: &App, issuer: &str, grant: &str) -> Result<String> {
        if grant.len() > 8192 {
            return Err(INVALID);
        }
        let key = VerifyingKey::from_bytes(
            &B64.decode(issuer)
                .map_err(|_| INVALID)?
                .try_into()
                .map_err(|_| INVALID)?,
        )
        .map_err(|_| INVALID)?;
        let (input, sig) = grant.rsplit_once('.').ok_or(INVALID)?;
        let sig =
            Signature::from_slice(&B64.decode(sig).map_err(|_| INVALID)?).map_err(|_| INVALID)?;
        key.verify_strict(input.as_bytes(), &sig)
            .map_err(|_| INVALID)?;
        let raw = B64
            .decode(input.strip_prefix("sk1.").ok_or(INVALID)?)
            .map_err(|_| INVALID)?;
        let at = clock()?;
        let end = app.expiry(&raw, at).ok_or(INVALID)?;
        let mut bearer = HeaderValue::from_str(&Zeroizing::new(format!("Bearer {grant}")))
            .map_err(|_| INVALID)?;
        bearer.set_sensitive(true);
        let cfg = Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .max_response_header_size(16384)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(15)));
        let url = app.audience();
        #[cfg(test)]
        let (url, cfg) = match self.local {
            Some(peer) if peer.ip().is_loopback() => (
                format!(
                    "http://{peer}/{}",
                    url.strip_prefix("https://").ok_or(INVALID)?
                ),
                cfg.https_only(false),
            ),
            Some(_) => return Err(INVALID),
            None => (url.to_owned(), cfg),
        };
        let client = Agent::new_with_config(cfg.build());
        if !(at..end).contains(&clock()?) {
            return Err(INVALID);
        }
        let mut reply = client
            .get(url)
            .header("authorization", bearer)
            .header("accept", "application/json")
            .header("accept-encoding", "identity")
            .header("cache-control", "no-store")
            .call()
            .map_err(|_| LOST)?;
        if reply.status() != 200
            || reply.headers().contains_key("content-encoding")
            || reply
                .headers()
                .get("content-type")
                .and_then(|h| h.to_str().ok())
                .and_then(|v| v.split(';').next())
                != Some("application/json")
            || reply
                .headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok())
                != Some("no-store")
        {
            return Err(LOST);
        }
        let raw = Zeroizing::new(
            reply
                .body_mut()
                .with_config()
                .limit(2048)
                .read_to_vec()
                .map_err(|_| LOST)?,
        );
        let report = app.report();
        // Worker returns compact JSON. The minimum length check also rules
        // out duplicate keys, irrespective of object key ordering.
        let expected = report.to_string();
        if raw.len() != expected.len()
            || serde_json::from_slice::<serde_json::Value>(&raw).ok() != Some(report)
            || !(at..end).contains(&clock()?)
        {
            return Err(LOST);
        }
        Ok(expected)
    }
}

fn run() -> Result<String> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let [action, host, environment, id, bundle, issuer] = args.as_slice() else {
        return Err(USAGE);
    };
    let app = App::new(host, environment, id, bundle, issuer).ok_or(INVALID)?;
    match action.as_str(){
        "inspect"=>Ok(json!({"audience":app.audience(),"upstream":app.endpoint(),"appId":id,"bundleId":bundle,
            "environment":environment,"method":"GET","issuer":issuer,"provider":"asc"}).to_string()),
        "check" if !io::stdin().is_terminal()=>{
            let mut data=Zeroizing::new(Vec::new());
            io::stdin().lock().take(8195).read_to_end(&mut data).map_err(|_|INVALID)?;
            let line=std::str::from_utf8(&data).map_err(|_|INVALID)?;
            let grant=line.strip_suffix("\r\n").or_else(||line.strip_suffix('\n')).unwrap_or(line);
            Transport::default().check(&app,issuer,grant)
        }
        _=>Err(USAGE)
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[test]
#[ignore = "local workerd harness only"]
fn isolated_worker() {
    let param = |key| env::var(key).unwrap();
    let issuer = param("DEVKEY_TEST_ISSUER");
    let app = App::new(
        "asc.example.com",
        "demo",
        "1234567890",
        "org.example.DevKey",
        &issuer,
    )
    .unwrap();
    let local = Some(param("DEVKEY_TEST_LOOPBACK").parse().unwrap());
    let result = Transport { local }.check(&app, &issuer, &param("DEVKEY_TEST_GRANT"));
    match param("DEVKEY_TEST_OUTCOME").as_str() {
        "ok" => assert_eq!(result.unwrap(), app.report().to_string()),
        "invalid" => assert_eq!(result.unwrap_err(), INVALID),
        "lost" => assert_eq!(result.unwrap_err(), LOST),
        _ => panic!(),
    }
}
