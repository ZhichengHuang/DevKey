//! Optional, unprivileged personal APNs sender. The local authority has no
//! provider key, Internet connection or APNs client. No user-supplied URL.
use super::{now, one, random};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use bytes::Bytes;
use devkey::alerts::Sender;
use devkey_protocol::alerts::{valid_token, valid_topic};
use h2::client::SendRequest;
use http::{HeaderValue, Request};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{
    net::TcpStream,
    time::{sleep, timeout},
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};
use zeroize::Zeroizing;

const NOTICE: &str = r#"{"aps":{"alert":{"title":"DevKey","body":"有新提示。请打开 DevKey 并刷新。"},"sound":"default"}}"#;
const ALERT: &str = r#"{"aps":{"alert":{"title":"DevKey","body":"有待核对的申请。请打开 DevKey 并刷新。"},"sound":"default"}}"#;

struct Provider {
    sender: Sender,
    team: String,
    key_id: String,
    key: SigningKey,
    cached: Option<(u64, HeaderValue)>,
}
#[path = "../notify_pipe.rs"]
mod pipe;
use pipe::*;

#[cfg(target_os = "macos")]
fn signing_key(team: &str, id: &str) -> Result<SigningKey> {
    use p256::pkcs8::DecodePrivateKey;
    use security_framework::passwords::{PasswordOptions, generic_password};
    let account = format!("{team}.{id}");
    let opts = PasswordOptions::new_generic_password("dev.devkey.apns.v1", &account);
    let data = Zeroizing::new(
        generic_password(opts).map_err(|_| anyhow::anyhow!("APNs key unavailable in Keychain"))?,
    );
    std::str::from_utf8(&data)
        .ok()
        .and_then(|s| SigningKey::from_pkcs8_pem(s.trim()).ok())
        .context("invalid APNs PKCS#8 key")
}
#[cfg(not(target_os = "macos"))]
fn signing_key(_: &str, _: &str) -> Result<SigningKey> {
    bail!("APNs sender requires Mac Keychain")
}

impl Provider {
    fn host(&self) -> &'static str {
        if self.sender.environment == "development" {
            "api.sandbox.push.apple.com"
        } else {
            "api.push.apple.com"
        }
    }
    fn bearer(&mut self, at: u64) -> Result<HeaderValue> {
        if let Some((issued, value)) = &self.cached
            && (0..2700).contains(&at.checked_sub(*issued).context("clock rollback")?)
        {
            return Ok(value.clone());
        }
        let head = B64.encode(serde_json::to_vec(
            &json!({"alg":"ES256","kid":self.key_id}),
        )?);
        let body = B64.encode(serde_json::to_vec(&json!({"iss":self.team,"iat":at}))?);
        let input = format!("{head}.{body}");
        let sig: Signature = self.key.sign(input.as_bytes());
        let text = Zeroizing::new(format!("bearer {input}.{}", B64.encode(sig.to_bytes())));
        let mut value = HeaderValue::from_str(&text)?;
        value.set_sensitive(true);
        self.cached = Some((at, value.clone()));
        Ok(value)
    }
    fn request(&mut self, delivery: &Value, at: u64) -> Result<Request<()>> {
        let token = delivery["token"]
            .as_str()
            .filter(|s| valid_token(s))
            .context("invalid delivery")?;
        let until = delivery["until"].as_u64().context("missing deadline")?;
        ensure!(until > at && until - at <= 120, "stale delivery");
        Ok(
            Request::post(format!("https://{}/3/device/{token}", self.host()))
                .version(http::Version::HTTP_2)
                .header("authorization", self.bearer(at)?)
                .header("apns-topic", &self.sender.topic)
                .header("apns-push-type", "alert")
                .header("apns-priority", "10")
                .header("apns-expiration", "0")
                .header(
                    "apns-collapse-id",
                    if delivery["notice"] == true {
                        "devkey-notice-v1"
                    } else {
                        "devkey-waiting-v1"
                    },
                )
                .header("content-type", "application/json")
                .body(())?,
        )
    }
    async fn connect(&self) -> Result<SendRequest<Bytes>> {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // Share the existing ring backend with the catalog client. Avoid
        // installing a process-global provider or selecting one implicitly.
        #[allow(deprecated)]
        let crypto = tokio_rustls::rustls::crypto::ring::default_provider();
        let mut config = ClientConfig::builder_with_provider(Arc::new(crypto))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec()];
        let host = self.host();
        let stream = TcpStream::connect((host, 443)).await?;
        let tls = TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from(host)?, stream)
            .await?;
        ensure!(
            tls.get_ref().1.alpn_protocol() == Some(b"h2"),
            "requires HTTP/2"
        );
        let (send, connection) = h2::client::handshake(tls).await?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(send)
    }
    async fn send(
        &mut self,
        connection: &mut Option<SendRequest<Bytes>>,
        delivery: &Value,
    ) -> Result<u16> {
        let mut tx = match connection.take() {
            Some(tx) => match tx.ready().await {
                Ok(tx) => tx,
                Err(_) => self.connect().await?.ready().await?,
            },
            None => self.connect().await?.ready().await?,
        };
        let (reply, mut stream) = tx.send_request(self.request(delivery, now())?, false)?;
        let body = if delivery["notice"] == true {
            NOTICE
        } else {
            ALERT
        };
        stream.send_data(Bytes::from_static(body.as_bytes()), true)?;
        let status = reply.await?.status().as_u16();
        if status == 200 {
            *connection = Some(tx);
        }
        Ok(status)
    }
}

fn attach() -> Result<()> {
    use std::io::Read;
    let mut start = [0];
    std::io::stdin().read_exact(&mut start)?;
    ensure!(start == [START], "missing desktop handshake");
    // The parent holds the only writer. Even a crash or forced quit closes
    // this pipe. Do not wait for a Keychain prompt, network or socket timeout.
    std::thread::Builder::new().spawn(|| {
        let _ = std::io::stdin().read(&mut [0]);
        std::process::exit(0);
    })?;
    Ok(())
}

fn event(code: u8) -> Result<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    out.write_all(&[code])?;
    out.flush()?;
    Ok(())
}

#[derive(Default)]
struct Enrollment {
    active: bool,
}
impl Enrollment {
    fn update(&mut self, registered: bool, elapsed: Duration) -> Option<u8> {
        if self.active && !registered
            || !self.active && elapsed >= Duration::from_secs(300)
            || elapsed >= Duration::from_secs(8 * 3600)
        {
            return Some(ENDED);
        }
        if !self.active && registered {
            self.active = true;
            return Some(REGISTERED);
        }
        None
    }
}

pub async fn run(sock: &Path, args: &[String], desktop: Option<bool>) -> Result<()> {
    let [environment, team, key_id, topic] = args else {
        bail!("notify development|production TEAM_ID KEY_ID BUNDLE_ID")
    };
    ensure!(
        identifier(team) && identifier(key_id) && valid_topic(topic, environment),
        "invalid APNs settings"
    );
    let attached = desktop.is_some();
    if let Some(system) = desktop {
        attach()?;
        let state = one(sock, json!({"kind":"status"}))
            .await
            .unwrap_or_default();
        let service = state["service"].as_str().unwrap_or_default();
        let valid = devkey_protocol::pairing::system_service(service) == Some(system);
        if !valid
            || state["phoneRevoked"] != false
            || state["stopped"] != false
            || state["recoveryRequired"] != false
        {
            return event(UNAVAILABLE);
        }
        event(KEYCHAIN)?;
    }
    let mut provider = Provider {
        sender: Sender {
            instance: random(),
            topic: topic.clone(),
            environment: environment.clone(),
        },
        team: team.clone(),
        key_id: key_id.clone(),
        key: match signing_key(team, key_id) {
            Err(_) if attached => return event(KEY_FAILED),
            result => result?,
        },
        cached: None,
    };
    let mut conn = None;
    let mut first = true;
    let mut enrollment = Enrollment::default();
    let started = now();
    let kind = if attached {
        "reminder-desktop"
    } else {
        "reminder"
    };
    loop {
        let reply = match one(
            sock,
            json!({"kind":kind,"sender":&provider.sender,"noticeVersion":1}),
        )
        .await
        {
            Ok(value) => value,
            Err(_) if attached => return event(UNAVAILABLE),
            Err(_) => bail!("alert sender unavailable, check service status or another sender"),
        };
        let delivery = if attached {
            let registered = reply["enrolled"].as_bool().context("missing enrollment")?;
            let elapsed =
                Duration::from_secs(now().checked_sub(started).context("clock rollback")?);
            if let Some(code) = enrollment.update(registered, elapsed) {
                event(code)?;
                if code == ENDED {
                    return Ok(());
                }
            } else if first {
                event(WAITING)?;
            }
            let data = reply.get("delivery").context("missing delivery")?;
            ensure!(registered || data.is_null(), "missing registration");
            data
        } else {
            if first {
                println!("Sender ready. Enable alerts for this Mac in DevKey on iPhone.");
            }
            &reply
        };
        first = false;
        if !delivery.is_null() {
            // Never print an APNs URL, headers, key, server body or transport errors.
            match timeout(Duration::from_secs(8), provider.send(&mut conn, delivery)).await {
                Ok(Ok(200)) if attached => event(ACCEPTED)?,
                Ok(Ok(_)) if attached => return event(REJECTED),
                Err(_) | Ok(Err(_)) if attached => event(UNCONFIRMED)?,
                Ok(Ok(200)) => {
                    println!("APNs accepted an alert. Delivery and approval are unconfirmed.")
                }
                Ok(Ok(status)) => bail!(
                    "APNs rejected an alert (HTTP {status}). Check credentials, topic, environment and phone registration."
                ),
                _ => {
                    eprintln!("APNs delivery unconfirmed. Use manual refresh. No automatic retry.")
                }
            }
        }
        sleep(Duration::from_secs(3)).await;
    }
}

#[cfg(test)]
mod tests;
