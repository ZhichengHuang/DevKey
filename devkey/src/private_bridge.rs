//! HTTP over a login-user-only Unix socket. A lost bridge must not make
//! the tunnel fall through to whichever program next binds the TCP port.
use super::*;
use std::os::unix::fs::FileTypeExt;

const INVALID: &str = "Check the private phone bridge directory and socket.";
const RESPONSE_LIMIT: u64 = 8192;

fn location(home: &Path, system: bool, create: bool) -> Result<PathBuf> {
    ensure!(home.is_absolute(), INVALID);
    let m = fs::symlink_metadata(home)?;
    ensure!(
        m.is_dir() && m.uid() == uid() && m.mode() & 0o022 == 0,
        INVALID
    );
    let dir = home.join(".devkey-bridge");
    if create {
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            result => result?,
        }
    }
    let m = fs::symlink_metadata(&dir)?;
    ensure!(
        m.is_dir() && m.uid() == uid() && m.mode() & 0o7777 == 0o700,
        INVALID
    );
    let path = dir.join(if system {
        "system.sock"
    } else {
        "preview.sock"
    });
    // Darwin reserves 104 bytes including the NUL terminator.
    ensure!(path.as_os_str().len() < 104, INVALID);
    Ok(path)
}

fn path(system: bool, create: bool) -> Result<PathBuf> {
    let home = env::var_os("HOME").context(INVALID)?;
    location(Path::new(&home), system, create)
}

fn socket(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.file_type().is_socket()
            && m.uid() == uid()
            && m.nlink() == 1
            && m.mode() & 0o7777 == 0o600,
        INVALID
    );
    Ok(m)
}

// Called only after acquiring the mode's exclusive default loopback port.
// Never displace a live listener, replace a link or unlink a different file.
async fn listen(path: &Path) -> Result<UnixListener> {
    if path.try_exists()? {
        let before = socket(path)?;
        let connection = timeout(Duration::from_secs(1), UnixStream::connect(path)).await?;
        ensure!(
            matches!(connection, Err(ref e) if e.kind()==std::io::ErrorKind::ConnectionRefused),
            INVALID
        );
        let after = socket(path)?;
        ensure!(
            (before.dev(), before.ino()) == (after.dev(), after.ino()),
            INVALID
        );
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    socket(path)?;
    Ok(listener)
}

pub async fn bind(system: bool) -> Result<UnixListener> {
    listen(&path(system, true)?).await
}

// Only accept the small, fixed-length JSON reply from our bridge. No
// proxy, redirects, authentication headers, retry or TCP fallback.
fn reply(bytes: &[u8]) -> Result<Envelope> {
    let mut headers = [httparse::EMPTY_HEADER; 24];
    let mut response = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(offset) = response.parse(bytes)? else {
        bail!(INVALID);
    };
    ensure!(response.code == Some(200), INVALID);
    let body = &bytes[offset..];
    let mut length = false;
    let mut json = false;
    for h in response.headers.iter() {
        if h.name.eq_ignore_ascii_case("content-length") {
            ensure!(
                !length && h.value == body.len().to_string().as_bytes(),
                INVALID
            );
            length = true;
        } else if h.name.eq_ignore_ascii_case("content-type") {
            ensure!(
                !json && h.value.eq_ignore_ascii_case(b"application/json"),
                INVALID
            );
            json = true;
        } else {
            ensure!(
                !h.name.eq_ignore_ascii_case("transfer-encoding")
                    && !h.name.eq_ignore_ascii_case("content-encoding"),
                INVALID
            );
        }
    }
    ensure!(length && json && body.len() <= 4096, INVALID);
    Ok(serde_json::from_slice(body)?)
}

pub async fn verify(system: bool, pin: &str, nonce: &str) -> Result<()> {
    let path = path(system, false)?;
    socket(&path)?;
    let mut peer = UnixStream::connect(path).await?;
    ensure!(peer.peer_cred()?.uid() == uid(), INVALID);
    let (packet, request) =
        devkey_protocol::wire::start(pin, &[bridge_check::PREFIX, nonce.as_bytes()].concat())?;
    let data = serde_json::to_vec(&packet)?;
    let header = format!(
        "POST /devkey/v2 HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        data.len()
    );
    peer.write_all(header.as_bytes()).await?;
    peer.write_all(&data).await?;
    let mut bytes = Vec::new();
    peer.take(RESPONSE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .await?;
    ensure!(
        bytes.len() <= RESPONSE_LIMIT as usize
            && request.finish(&reply(&bytes)?)? == bridge_check::ACK,
        INVALID
    );
    Ok(())
}

#[cfg(test)]
mod tests;
