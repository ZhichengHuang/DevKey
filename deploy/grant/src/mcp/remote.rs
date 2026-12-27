//! Single-operator Streamable HTTP over a private SSH forward. A process
//! shares one submission budget across all Codex discovery/thread sessions.
//! The listener never accepts a public address or URL from configuration.
#[cfg(test)]
pub(in crate::mcp) mod window;
use super::*;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use subtle::ConstantTimeEq;

const HEADER: usize = 8192;
const TTL: Duration = Duration::from_secs(600);
type Http<T> = std::result::Result<T, u16>;

struct Channel {
    id: Zeroizing<String>,
    version: String,
    phase: u8,
    guard: Option<Guard>,
    review: Option<Review>,
    probe: probe::Channel,
}

struct Server<'a> {
    backend: Session<'a>,
    channels: Vec<Channel>,
    host: String,
    bearer: Zeroizing<Vec<u8>>,
    start: Instant,
    wall: SystemTime,
}

#[derive(Debug, Default, PartialEq)]
struct Scope {
    allow: bool,
    watch: bool,
    probe: bool,
    window: bool,
}

impl Scope {
    fn backend<'a>(&self, dir: &'a Path, pin: &'a str, http: read::Transport) -> Session<'a> {
        let mut s = Session::new(dir, pin, self.allow, self.watch, http);
        s.probe = self.probe.then(probe::Gate::default);
        s.require_wag = self.allow;
        s.exchange = self.allow;
        s.window_checks = self.window.then_some(WINDOW_CHECKS);
        s
    }
}

fn options(args: &[String]) -> Result<(u16, Scope)> {
    let [port, flags @ ..] = args else {
        return Err(USAGE);
    };
    let n = port.parse::<u16>().map_err(|_| USAGE)?;
    if n < 1024 || n.to_string() != *port {
        return Err(USAGE);
    }
    let (mut allow, mut exchange, mut watch) = (false, false, false);
    let (mut probe, mut window) = (false, false);
    for flag in flags {
        match flag.as_str() {
            "--allow-request" if !allow => allow = true,
            "--exchange-wag" if !exchange => exchange = true,
            "--allow-watch" if !watch => watch = true,
            "--require-probe" if !probe => probe = true,
            "--allow-window-status" if !window => window = true,
            _ => return Err(USAGE),
        }
    }
    if allow != exchange || (window && (allow || probe)) {
        return Err(USAGE);
    }
    Ok((
        n,
        Scope {
            allow,
            watch,
            probe,
            window,
        },
    ))
}

pub(in crate::mcp) fn credential(input: impl Read) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    input
        .take(66)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() != 65
        || bytes.pop() != Some(b'\n')
        || !bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(
            "Supply a fresh 32-byte random bearer as 64 lowercase hex digits and newline on stdin.",
        );
    }
    Ok(bytes)
}

pub(crate) fn run<'a>(
    dir: &'a Path,
    pin: &'a str,
    mount: Option<mount::Mount<'a>>,
    args: &[String],
) -> Result<()> {
    let (port, scope) = options(args)?;
    let mut backend = scope.backend(dir, pin, read::Transport::default());
    backend.mount = mount;
    let bearer = credential(io::stdin().lock())?;
    serve(backend, port, bearer)
}

pub(in crate::mcp) fn serve(
    backend: Session<'_>,
    port: u16,
    bearer: Zeroizing<Vec<u8>>,
) -> Result<()> {
    if backend.gateway.is_some()
        || backend.model_read
        || backend.window_read
        || backend.window_permit.is_some()
        || backend
            .window_checks
            .is_some_and(|n| n != WINDOW_CHECKS || backend.allow || backend.probe.is_some())
        || backend.allow != backend.exchange
        || backend.exchange != backend.require_wag
    {
        return Err(USAGE);
    }
    let socket =
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|_| "Loopback port unavailable.")?;
    let host = socket.local_addr().map_err(|_| INVALID)?.to_string();
    socket.set_nonblocking(true).map_err(|_| INVALID)?;
    let mut server = Server {
        backend,
        channels: Vec::new(),
        host,
        bearer,
        start: Instant::now(),
        wall: SystemTime::now(),
    };
    eprintln!("DevKey MCP listening on http://{}/mcp", server.host);
    let mut remaining = 128;
    while server.live() && remaining > 0 {
        match socket.accept() {
            Ok((mut stream, addr)) => {
                remaining -= 1;
                if !addr.ip().is_loopback()
                    || stream.set_nonblocking(false).is_err()
                    || stream
                        .set_write_timeout(Some(Duration::from_secs(3)))
                        .is_err()
                {
                    continue;
                }
                let reply = server
                    .request(&mut stream)
                    .unwrap_or_else(|code| response(code, None, None));
                let _ = stream.write_all(reply.as_bytes());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("Loopback listener unavailable."),
        }
    }
    Ok(())
}

fn response(code: u16, id: Option<&str>, body: Option<&Value>) -> String {
    let data = body.map(Value::to_string).unwrap_or_default();
    let reason = match code {
        200 => "OK",
        202 => "Accepted",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Bad Request",
    };
    let mut out = format!(
        "HTTP/1.1 {code} {reason}\r\nConnection: close\r\nCache-Control: no-store\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        data.len()
    );
    if code == 401 {
        out.push_str("WWW-Authenticate: Bearer\r\n")
    }
    if code == 405 {
        out.push_str("Allow: POST, DELETE\r\n")
    }
    if let Some(s) = id {
        out.push_str(&format!("Mcp-Session-Id: {s}\r\n"))
    }
    out.push_str("\r\n");
    out.push_str(&data);
    out
}

// One request, a fixed buffer and one absolute deadline per socket. Never
// process a pipelined second frame. HTTP intermediaries are unsupported.
fn read_more(input: &mut TcpStream, buf: &mut [u8], start: Instant) -> Http<usize> {
    let left = Duration::from_secs(4)
        .checked_sub(start.elapsed())
        .ok_or(400u16)?;
    input.set_read_timeout(Some(left)).map_err(|_| 400u16)?;
    input.read(buf).ok().filter(|n| *n > 0).ok_or(400)
}

impl Server<'_> {
    fn live(&self) -> bool {
        self.start.elapsed() < TTL && self.wall.elapsed().is_ok_and(|age| age < TTL)
    }
    fn request(&mut self, input: &mut TcpStream) -> Http<String> {
        let start = Instant::now();
        let mut raw = Zeroizing::new(vec![0u8; HEADER + LIMIT]);
        let mut n = 0;
        let end = loop {
            if n == HEADER {
                return Err(413);
            }
            let prev = n;
            n += read_more(input, &mut raw[n..HEADER], start)?;
            let offset = prev.saturating_sub(3);
            if let Some(i) = raw[offset..n].windows(4).position(|w| w == b"\r\n\r\n") {
                break offset + i + 4;
            }
        };
        let (head, body) = raw.split_at_mut(end);
        if !head.is_ascii()
            || head
                .windows(2)
                .any(|p| (p[1] == b'\n' && p[0] != b'\r') || (p[0] == b'\r' && p[1] != b'\n'))
        {
            return Err(400);
        }
        let mut fields = [httparse::EMPTY_HEADER; 40];
        let mut req = httparse::Request::new(&mut fields);
        if req.parse(head) != Ok(httparse::Status::Complete(end))
            || req.version != Some(1)
            || req.path != Some("/mcp")
        {
            return Err(404);
        }
        for (i, h) in req.headers.iter().enumerate() {
            let name = h.name.to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "origin"
                    | "cookie"
                    | "forwarded"
                    | "transfer-encoding"
                    | "content-encoding"
                    | "expect"
                    | "upgrade"
                    | "proxy-authorization"
            ) || name.starts_with("x-forwarded-")
                || name.starts_with("sec-fetch-")
            {
                return Err(403);
            }
            if name != "accept"
                && req.headers[..i]
                    .iter()
                    .any(|prev| prev.name.eq_ignore_ascii_case(&name))
            {
                return Err(400);
            }
        }
        let header = |key: &str| {
            req.headers
                .iter()
                .find(|h| h.name.eq_ignore_ascii_case(key))
                .and_then(|h| std::str::from_utf8(h.value).ok())
        };
        if header("host") != Some(self.host.as_str()) {
            return Err(403);
        }
        let token = header("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(401u16)?;
        if !bool::from(self.bearer.as_slice().ct_eq(token.as_bytes())) {
            return Err(401);
        }
        let sid = header("mcp-session-id");
        let version = header("mcp-protocol-version");
        let len = header("content-length");
        match req.method {
            Some("DELETE") if n == end && matches!(len, None | Some("0")) => {
                let i = self.channel(sid, version)?;
                self.channels.swap_remove(i);
                return Ok(response(200, None, None));
            }
            Some("POST") => (),
            _ => return Err(405),
        }
        let mime = header("content-type").unwrap_or_default();
        if !["application/json", "application/json; charset=utf-8"]
            .iter()
            .any(|m| mime.eq_ignore_ascii_case(m))
        {
            return Err(400);
        }
        let size = len
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|v| *v > 0 && *v <= LIMIT)
            .ok_or(413u16)?;
        let mut have = n - end;
        if have > size || len != Some(&size.to_string()) {
            return Err(400);
        }
        while have < size {
            have += read_more(input, &mut body[have..size], start)?;
        }
        let raw = &body[..size];
        let rpc: Value = serde_json::from_slice(raw).map_err(|_| 400u16)?;
        if !rpc.is_object() || members(&rpc) != count_keys(raw) || !self.live() {
            return Err(400);
        }
        self.dispatch(rpc, sid, version)
    }

    fn channel(&self, sid: Option<&str>, version: Option<&str>) -> Http<usize> {
        let id = sid.ok_or(400u16)?;
        let i = self
            .channels
            .iter()
            .position(|c| c.id.as_str() == id)
            .ok_or(404u16)?;
        if version.is_some_and(|v| v != self.channels[i].version) {
            return Err(400);
        }
        Ok(i)
    }

    fn dispatch(&mut self, rpc: Value, sid: Option<&str>, version: Option<&str>) -> Http<String> {
        if rpc["method"] == "initialize" {
            if sid.is_some() {
                return Err(400);
            }
            if self.channels.len() >= 8 {
                return Err(429);
            }
            let mut phase = 0;
            let reply = self.backend.handle(rpc, &mut phase).ok_or(400u16)?;
            let negotiated = reply["result"]["protocolVersion"].as_str().ok_or(400u16)?;
            if version.is_some_and(|v| v != negotiated)
                || !matches!(negotiated, "2025-03-26" | "2025-06-18" | "2025-11-25")
            {
                return Err(400);
            }
            let id = random().map_err(|_| 503u16)?;
            let out = response(200, Some(&id), Some(&reply));
            self.channels.push(Channel {
                id,
                phase,
                version: negotiated.to_string(),
                guard: None,
                review: None,
                probe: probe::Channel::Idle,
            });
            return Ok(out);
        }
        let i = self.channel(sid, version)?;
        let c = &mut self.channels[i];
        let notify =
            rpc.get("id").is_none() && rpc["method"] == "notifications/initialized" && c.phase == 1;
        // Bind both the request guard and its private lookup to this channel.
        // The attempt counter and polling budget remain process-wide.
        self.backend.guard = c.guard.take();
        self.backend.review = c.review.take();
        if let Some(gate) = &mut self.backend.probe {
            gate.channel = std::mem::take(&mut c.probe);
        }
        let reply = self.backend.handle(rpc, &mut c.phase);
        if let Some(gate) = &mut self.backend.probe {
            c.probe = std::mem::take(&mut gate.channel);
        }
        c.guard = self.backend.guard.take();
        c.review = self.backend.review.take();
        match reply {
            Some(value) => Ok(response(200, None, Some(&value))),
            None if notify && c.phase == 2 => Ok(response(202, None, None)),
            _ => Err(400),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_scope_and_port() {
        for args in [
            "0",
            "80",
            "01024",
            "65536",
            "0.0.0.0:1234",
            "4000 --allow-request",
            "4000 --allow-request --require-wag",
            "4000 --allow-watch --allow-watch",
            "4000 --require-probe --require-probe",
            "4000 --allow-request --exchange-wag --allow-model-read",
            "4000 --gateway",
            "4000 --gateway --allow-health",
            "4000 --allow-window-status --allow-window-status",
            "4000 --require-probe --allow-window-status",
            "4000 --allow-window-status --allow-request --exchange-wag",
            "4000 --allow-window-status --allow-window-read",
            "4000 --allow-window-status --allow-model-read",
            "4000 --exchange-wag",
        ] {
            assert!(
                options(
                    &args
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                )
                .is_err()
            );
        }
        assert_eq!(options(&["4000".into()]).unwrap(), (4000, Scope::default()));
        for watch in [false, true] {
            let mut args = vec!["4000".into(), "--allow-window-status".into()];
            if watch {
                args.push("--allow-watch".into());
            }
            let (port, scope) = options(&args).unwrap();
            assert_eq!(port, 4000);
            assert_eq!(
                scope,
                Scope {
                    window: true,
                    watch,
                    ..Scope::default()
                }
            );
            let s = scope.backend(Path::new("/unused"), "", read::Transport::default());
            assert_eq!(s.window_checks, Some(4));
            assert_eq!(s.watch, watch);
            assert!(!s.allow && !s.exchange && !s.window_read && !s.model_read);
        }
    }

    #[test]
    fn only_one_complete_secret_on_stdin() {
        let line = "af".repeat(32) + "\n";
        assert_eq!(credential(line.as_bytes()).unwrap().len(), 64);
        for bad in [
            line.trim().to_owned(),
            line.to_uppercase(),
            line.repeat(2),
            line.replace('f', " "),
            line.replace('a', "g"),
            "\n".into(),
        ] {
            assert!(credential(bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn deadline_and_session_limits_are_shared() {
        let mut s = Server {
            backend: Session::new(
                Path::new("/unused"),
                "",
                false,
                false,
                read::Transport::default(),
            ),
            host: String::new(),
            bearer: Zeroizing::new(Vec::new()),
            channels: Vec::new(),
            start: Instant::now(),
            wall: SystemTime::now(),
        };
        let init = json!({"method":"initialize","id":1,"jsonrpc":"2.0","params":{"protocolVersion":"2025-06-18"}});
        for _ in 0..8 {
            assert!(s.dispatch(init.clone(), None, None).is_ok());
        }
        assert!(s.live());
        assert_eq!(s.dispatch(init, None, None), Err(429));
        s.wall = SystemTime::now() + TTL;
        assert!(!s.live());
        s.wall = SystemTime::now() - TTL;
        assert!(!s.live());
        s.wall = SystemTime::now();
        s.start -= TTL;
        assert!(!s.live());
    }
}
