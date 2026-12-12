//! One local HTTP consumer, one approval, one read. No TCP listener,
//! forwarded request bytes, bearer credentials or caller-chosen URL.
use super::*;
use std::os::unix::fs::FileTypeExt;
use zeroize::Zeroizing;

struct Bound {
    path: PathBuf,
    identity: (u64, u64),
}
impl Drop for Bound {
    fn drop(&mut self) {
        if let Ok(m) = fs::symlink_metadata(&self.path)
            && m.file_type().is_socket()
            && (m.dev(), m.ino()) == self.identity
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) async fn run(home: &Path, provider: &str, reason: &str) -> Result<()> {
    ensure!(
        matches!(provider, "openai" | "anthropic"),
        "invalid provider"
    );
    use std::os::fd::AsFd;
    let output = File::from(std::io::stdout().as_fd().try_clone_to_owned()?)
        .metadata()?
        .file_type();
    ensure!(
        output.is_fifo() || output.is_socket(),
        "models-http requires a private output pipe"
    );
    let ticket = Zeroizing::new(random());
    check_owner(home)?;
    let dir = fs::symlink_metadata(home)?;
    ensure!(
        dir.is_dir() && dir.mode() & 0o077 == 0,
        "private directory required"
    );
    let path = home.join(format!("models-{}.sock", &random()[..13]));
    let listener = UnixListener::bind(&path)?;
    let metadata = fs::symlink_metadata(&path)?;
    let bound = Bound {
        path,
        identity: (metadata.dev(), metadata.ino()),
    };
    fs::set_permissions(&bound.path, fs::Permissions::from_mode(0o600))?;
    let descriptor = Zeroizing::new(json!({"ticket":ticket.as_str(),"socket":bound.path.to_str().context("invalid socket path")?,
                        "provider":provider,"method":"GET","path":"/v1/models","acceptSeconds":60}).to_string());
    writeln!(std::io::stdout(), "{}", descriptor.as_str())?;
    drop(descriptor);
    std::io::stdout().flush()?;
    let (mut client, _) = timeout(Duration::from_secs(60), listener.accept()).await??;
    drop(listener);
    drop(bound);
    ensure!(client.peer_cred()?.uid() == uid(), "wrong user");
    handle(
        &mut client,
        &home.join("control.sock"),
        provider,
        reason,
        &ticket,
    )
    .await
}

// Intentionally narrow HTTP/1.1 subset. Require the exact origin-form
// target, one unambiguous Host and no request framing or extra fields.
fn valid(bytes: &[u8], ticket: &str) -> bool {
    let Ok(raw) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some(headers) = raw
        .strip_prefix("GET /v1/models HTTP/1.1\r\n")
        .and_then(|s| s.strip_suffix("\r\n\r\n"))
    else {
        return false;
    };
    let mut seen = std::collections::HashSet::new();
    for line in headers.split("\r\n") {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        let name = name.to_ascii_lowercase();
        if !value.bytes().all(|b| matches!(b, 32..=126)) || !seen.insert(name.clone()) {
            return false;
        }
        let value = value.trim();
        match name.as_str() {
            "x-devkey-ticket" if value == ticket => {}
            "host" if value == "localhost" => {}
            "accept" if matches!(value, "*/*" | "application/json") => {}
            "connection" if value.eq_ignore_ascii_case("close") => {}
            "user-agent" if !value.is_empty() => {}
            _ => return false,
        }
    }
    seen.contains("host") && seen.contains("x-devkey-ticket")
}

async fn request(client: &mut UnixStream, ticket: &str) -> Result<bool> {
    let mut bytes = Zeroizing::new([0u8; 4096]);
    let mut used = 0;
    while used < bytes.len() {
        let n = client.read(&mut bytes[used..]).await?;
        if n == 0 {
            return Ok(false);
        }
        let start = used.saturating_sub(3);
        used += n;
        if bytes[start..used].windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(valid(&bytes[..used], ticket));
        }
    }
    Ok(false)
}

async fn reply(client: &mut UnixStream, status: &str, body: Value) -> Result<()> {
    let body = body.to_string();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    timeout(
        Duration::from_secs(5),
        client.write_all(response.as_bytes()),
    )
    .await??;
    Ok(())
}

async fn handle(
    client: &mut UnixStream,
    sock: &Path,
    provider: &str,
    reason: &str,
    ticket: &str,
) -> Result<()> {
    if !timeout(Duration::from_secs(5), request(client, ticket)).await?? {
        reply(
            client,
            "400 Bad Request",
            json!({"error":"invalid_request"}),
        )
        .await?;
        bail!("invalid HTTP request")
    }
    let mut extra = [0; 1];
    let result = tokio::select! {
        biased;
        _=client.read(&mut extra)=>bail!("HTTP client disconnected or sent more bytes"),
        result=timeout(Duration::from_secs(160),models(sock,provider,reason))=>result,
    };
    let Ok(Ok(data)) = result else {
        reply(
            client,
            "502 Bad Gateway",
            json!({"error":"catalog_unavailable"}),
        )
        .await?;
        bail!("catalog unavailable")
    };
    ensure!(
        data["external"] == true && data["provider"] == provider && data["state"] == "spent",
        "invalid result"
    );
    let ids: Vec<String> = serde_json::from_value(data["models"].clone())?;
    let list: Vec<_> = ids.into_iter().map(|id| json!({"id":id})).collect();
    reply(client, "200 OK", json!({"data":list})).await
}

#[cfg(test)]
mod tests {
    use super::*;
    const GET: &str = "GET /v1/models HTTP/1.1\r\nHost: localhost\r\nX-DevKey-Ticket: one\r\n";
    #[test]
    fn strict_request_shape() {
        let full = format!("{GET}Accept: */*\r\nUser-Agent: curl/9\r\nConnection: close\r\n\r\n");
        assert!(valid(full.as_bytes(), "one"));
        assert!(!valid(full.as_bytes(), "two"));
        for bad in [
            "Authorization: Bearer example",
            "Origin: https://example.com",
            "Cookie: example",
            "Host: localhost",
            "x-devkey-ticket: one",
            "Host : remote",
            "Transfer-Encoding: chunked",
            "Content-Length: 0",
            "User-Agent: ok\nX: bad",
            "Connection: upgrade",
            " Accept: */*",
            "Accept: text/html",
        ] {
            assert!(!valid(format!("{GET}{bad}\r\n\r\n").as_bytes(), "one"));
        }
        for bad in [
            full.replace("GET", "POST"),
            full.replace("localhost", "other"),
            full.replace("/v1/models", "/v1/models?q"),
            full.replace("/v1", "https://localhost/v1"),
            full.replace("X-DevKey-Ticket: one\r\n", ""),
            full.repeat(2),
        ] {
            assert!(!valid(bad.as_bytes(), "one"))
        }
    }

    #[tokio::test]
    async fn one_http_consumer_gets_only_ids_over_a_dedicated_control_session() {
        let path = PathBuf::from(format!("/tmp/dk-{}.sock", random()));
        let listener = UnixListener::bind(&path).unwrap();
        let control = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut client = BufReader::new(stream);
            for (name, args, result) in [
                (
                    "provider_request_models",
                    json!({"provider":"anthropic","reason":"check"}),
                    json!({"scope":{"id":"test","resource":devkey_protocol::catalog::Provider::Anthropic.resource("demo")},"checkCode":"code"}),
                ),
                (
                    "mac_status",
                    json!({"id":"test"}),
                    json!({"state":"active"}),
                ),
                (
                    "provider_read_models",
                    json!({"id":"test"}),
                    json!({"external":true,"provider":"anthropic","models":["alpha","beta-2"],"state":"spent","extra":"never"}),
                ),
                (
                    "mac_finish",
                    json!({"id":"test"}),
                    json!({"id":"test","finished":true,"auditRecorded":true}),
                ),
            ] {
                let req = line(&mut client, MAX).await.unwrap().unwrap();
                assert_eq!(req, json!({"kind":"tool","name":name,"args":args}));
                send(client.get_mut(), &json!({"result":result}))
                    .await
                    .unwrap();
            }
        });
        let (mut local, mut consumer) = UnixStream::pair().unwrap();
        let job = async {
            consumer.write_all(GET.as_bytes()).await.unwrap();
            consumer.write_all(b"\r\n").await.unwrap();
            let mut response = String::new();
            consumer.read_to_string(&mut response).await.unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 200 OK\r\n"));
            assert!(head.contains("Cache-Control: no-store"));
            assert!(head.contains(&format!("Content-Length: {}\r\n", body.len())));
            assert_eq!(
                serde_json::from_str::<Value>(body).unwrap(),
                json!({"data":[{"id":"alpha"},{"id":"beta-2"}]})
            );
        };
        let serve = async {
            handle(&mut local, &path, "anthropic", "check", "one")
                .await
                .unwrap();
            drop(local);
        };
        timeout(Duration::from_secs(6), async {
            tokio::join!(job, serve);
            control.await.unwrap();
        })
        .await
        .unwrap();
        fs::remove_file(path).unwrap();
    }
}
