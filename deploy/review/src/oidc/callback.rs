//! Single callback behind an operator-controlled HTTPS reverse proxy.
//! No public listener, client-selected destinations or artifact download.
use super::{Challenge, MAX_TOKEN, Proof, Target, verify};
use crate::{github, now};
use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const LISTEN: &str = "127.0.0.1:48736";
const PATH: &str = "/v1/devkey/export";
const MAX: usize = MAX_TOKEN + 8192;

// Accept one HTTP/1.1 request only. Never process a body or reuse a
// connection. Reject ambiguous routing, authentication and message framing.
fn bearer<'a>(raw: &'a [u8], host: &str) -> Result<&'a [u8]> {
    ensure!(
        raw.ends_with(b"\r\n\r\n") && !raw.windows(2).any(|s| s == b"\n\n"),
        "bad headers"
    );
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut req = httparse::Request::new(&mut headers);
    ensure!(
        req.parse(raw)? == httparse::Status::Complete(raw.len())
            && req.version == Some(1)
            && req.method == Some("POST")
            && req.path == Some(PATH),
        "wrong callback"
    );
    let mut seen = std::collections::HashSet::new();
    let mut token = None;
    let mut routed = false;
    for field in req.headers {
        let name = field.name.to_ascii_lowercase();
        ensure!(seen.insert(name.clone()), "duplicate header");
        match name.as_str() {
            "host" => routed = field.value == host.as_bytes(),
            "authorization" => token = field.value.strip_prefix(b"Bearer "),
            "content-length" => ensure!(field.value == b"0", "unexpected body"),
            "transfer-encoding"
            | "content-encoding"
            | "expect"
            | "upgrade"
            | "cookie"
            | "origin"
            | "proxy-authorization"
            | "x-http-method-override" => anyhow::bail!("forbidden header"),
            _ => {}
        }
    }
    let token = token.context("missing bearer")?;
    ensure!(
        routed
            && (1..=MAX_TOKEN).contains(&token.len())
            && token
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(b)),
        "invalid callback"
    );
    Ok(token)
}

fn read(socket: &mut TcpStream) -> Result<Zeroizing<Vec<u8>>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut bytes = Zeroizing::new(vec![0u8; MAX]);
    let mut n = 0;
    loop {
        let timeout = deadline
            .checked_duration_since(Instant::now())
            .context("callback timed out")?;
        socket.set_read_timeout(Some(timeout))?;
        let count = socket.read(&mut bytes[n..])?;
        ensure!(count != 0, "incomplete callback");
        let start = n.saturating_sub(3);
        n += count;
        if bytes[start..n].windows(4).any(|s| s == b"\r\n\r\n") {
            bytes.truncate(n);
            return Ok(bytes);
        }
    }
}

pub struct Exchange {
    pub proof: Proof,
    pub(super) socket: TcpStream,
}
impl Exchange {
    pub fn wait(target: Target) -> Result<Self> {
        let listener = TcpListener::bind(LISTEN)?;
        listener.set_nonblocking(true)?;
        let start = now()?;
        let challenge = Challenge::new(target, start)?;
        let until = challenge.target.expires.min(start + 240);
        let deadline = Instant::now() + Duration::from_secs(until - start);
        eprintln!(
            "DevKey export challenge {}\nReceiver {} · {} · deadline {}",
            challenge.code, challenge.target.receiver, challenge.target.sha, until
        );
        let mut socket = loop {
            ensure!(
                Instant::now() < deadline && (start..until).contains(&now()?),
                "callback expired"
            );
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                Err(e) => return Err(e.into()),
            }
        };
        drop(listener);
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let proof = receive(&mut socket, challenge, github::keys)?;
        Ok(Self { proof, socket })
    }

    // Only acknowledge a completed export or verified stage with cleanup. A broken
    // connection does not roll back a consumed approval.
    pub fn complete(mut self) {
        let _ = self.socket.write_all(
            b"HTTP/1.1 204 No Content\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        );
    }
}

pub(super) fn receive(
    socket: &mut TcpStream,
    challenge: Challenge,
    keys: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Proof> {
    let raw = read(socket)?;
    let token = bearer(&raw, &challenge.target.receiver)?;
    verify(challenge, token, &keys()?, now()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callback_rejects_ambiguous_auth_routes_and_bodies() {
        let base = "POST /v1/devkey/export HTTP/1.1\r\nHost: release.example.org\r\nAuthorization: Bearer a.b.c\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(
            bearer(base.as_bytes(), "release.example.org").unwrap(),
            b"a.b.c"
        );
        for bad in [
            base.replace("POST", "GET"),
            base.replace("export", "export?x"),
            base.replace("release.", "wrong."),
            base.replace("Length: 0", "Length: 1"),
            base.replace("Bearer", "Basic"),
            base.to_string() + base,
        ] {
            assert!(bearer(bad.as_bytes(), "release.example.org").is_err())
        }
        for extra in [
            "Host: release.example.org",
            "authorization: Bearer a.b.c",
            "Cookie: x",
            "Content-Length: 0",
            "Transfer-Encoding: chunked",
            "Origin: https://example.org",
            "Upgrade: websocket",
        ] {
            let bad = base.replace("Content-Length:", &format!("{extra}\r\nContent-Length:"));
            assert!(bearer(bad.as_bytes(), "release.example.org").is_err());
        }
    }
}
