//! Anonymous rejection checks on a verified plan's public host. No account or D1 credentials.
use super::Result;
use std::time::Duration;
use ureq::{
    Agent, Proxy,
    tls::{RootCerts, TlsConfig},
};

const TRANSPORT: &str = "Account HTTPS request failed. Check DNS, TLS and connectivity.";
const UNEXPECTED: &str =
    "Unexpected account response. Check site routes, access policy and cache headers.";
#[derive(Clone, Copy)]
pub(super) enum Routes {
    Basic,
    All,
}

type Rejection = (&'static str, u16, &'static [u8]);
const DENIED: &[u8] = b"Account or session unavailable";
const ROUTES: [Rejection; 8] = [
    ("/v1/session", 400, b"Bad login"),
    ("/v1/sessions", 403, DENIED),
    ("/v1/register", 400, b"Bad registration"),
    ("/v1/me", 403, DENIED),
    ("/v1/revoke-session", 403, DENIED),
    ("/v1/logout-others", 403, DENIED),
    ("/v1/logout", 403, DENIED),
    ("/v1/logout-all", 403, DENIED),
];

impl Routes {
    fn paths(self) -> &'static [Rejection] {
        match self {
            Self::Basic => &ROUTES[..2],
            Self::All => &ROUTES,
        }
    }
}

fn agent(https_only: bool, proxy: Option<Proxy>) -> Agent {
    Agent::new_with_config(
        Agent::config_builder()
            .https_only(https_only)
            .proxy(proxy)
            .tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::PlatformVerifier)
                    .build(),
            )
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(8192)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(12)))
            .build(),
    )
}

pub(super) fn check(host: &str, routes: Routes, recheck: impl FnMut() -> Result<()>) -> Result<()> {
    let proxy = Proxy::try_from_env();
    if proxy
        .as_ref()
        .is_some_and(|p| p.username().is_some() || p.password().is_some())
    {
        return Err("Public checks do not accept proxy credentials.");
    }
    probe(
        &agent(true, proxy),
        &format!("https://{host}"),
        routes,
        recheck,
    )
}

fn probe(
    client: &Agent,
    origin: &str,
    routes: Routes,
    mut recheck: impl FnMut() -> Result<()>,
) -> Result<()> {
    recheck()?;
    for &route in routes.paths() {
        check_route(client, origin, route).inspect_err(|_| {
            eprintln!("Failed account route: {}", route.0);
        })?;
        // Also serves as the preflight for the next path.
        recheck()?;
    }
    Ok(())
}

fn check_route(client: &Agent, origin: &str, (path, expected, body): Rejection) -> Result<()> {
    let mut res = client
        .post(format!("{origin}{path}"))
        .header("Content-Type", "application/json")
        .header("Accept-Encoding", "identity")
        .header("Cache-Control", "no-store")
        .send(b"{}")
        .map_err(|_| TRANSPORT)?;
    match res.status().as_u16() {
        429 => return Err("Account site rate limited. Wait before checking again."),
        404 if path == "/v1/sessions" => {
            return Err("Session inventory unavailable. Check routes and Worker version.");
        }
        code if code != expected => return Err(UNEXPECTED),
        _ => {}
    }
    let h = res.headers();
    let mut cache = h.get_all("cache-control").iter();
    if !cache
        .next()
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"no-store"))
        || cache.next().is_some()
        || [
            "location",
            "set-cookie",
            "content-encoding",
            "www-authenticate",
        ]
        .iter()
        .any(|k| h.contains_key(*k))
        || res
            .body_mut()
            .with_config()
            .limit(128)
            .read_to_vec()
            .map_err(|_| UNEXPECTED)?
            != body
    {
        return Err(UNEXPECTED);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, ErrorKind, Read, Write},
        net::TcpListener,
        thread,
    };

    const LOGIN: (u16, &str, &str) = (400, "Cache-Control: no-store", "Bad login");
    const SESSIONS: (u16, &str, &str) = (
        403,
        "Cache-Control: no-store",
        "Account or session unavailable",
    );

    // Serve exactly the expected requests. An extra retry, redirect, or request
    // after a failed plan check fails the test even if the client returns Err.
    fn run(replies: &[(u16, &str, &str)], changed_at: usize) -> Result<()> {
        serve(Routes::Basic, replies, changed_at)
    }

    fn serve(routes: Routes, replies: &[(u16, &str, &str)], changed_at: usize) -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = thread::spawn(move || {
            let mut checks = 0;
            let result = probe(&agent(false, None), &origin, routes, || {
                checks += 1;
                if checks == changed_at {
                    Err("changed")
                } else {
                    Ok(())
                }
            });
            (result, checks)
        });
        let mut requests = 0;
        while !task.is_finished() {
            let (mut socket, _) = match listener.accept() {
                Ok(s) => s,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            let (status, headers, body) = replies[requests];
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = routes.paths()[requests].0;
            assert_eq!(line, format!("POST {path} HTTP/1.1\r\n"));
            let mut fields = Vec::new();
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                let field = line.trim().to_ascii_lowercase();
                assert!(
                    !field.starts_with("authorization:")
                        && !field.starts_with("cookie:")
                        && !field.starts_with("proxy-authorization:")
                );
                fields.push(field);
            }
            for required in [
                "content-type: application/json",
                "cache-control: no-store",
                "content-length: 2",
                "accept-encoding: identity",
            ] {
                assert!(fields.iter().any(|v| v == required));
            }
            let mut payload = [0; 2];
            reader.read_exact(&mut payload).unwrap();
            assert_eq!(&payload, b"{}");
            write!(socket, "HTTP/1.1 {status} Test\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n\r\n{body}",body.len()).unwrap();
            requests += 1;
        }
        let (result, checks) = task.join().unwrap();
        assert_eq!(requests, replies.len());
        if changed_at != 0 {
            assert_eq!(checks, changed_at);
        }
        result
    }

    #[test]
    fn public_paths_require_two_exact_anonymous_rejections() {
        assert_eq!(run(&[LOGIN, SESSIONS], 0), Ok(()));
        for bad in [
            (200, LOGIN.1, LOGIN.2),
            (302, "Location: /do-not-follow", "redirect"),
            (400, "Cache-Control: public", LOGIN.2),
            (400, "X-Cache: no-store", LOGIN.2),
            (
                400,
                "Cache-Control: no-store\r\nCache-Control: public",
                LOGIN.2,
            ),
            (
                400,
                "Cache-Control: no-store\r\nSet-Cookie: x=secret",
                LOGIN.2,
            ),
            (400, LOGIN.1, "Bad login\n"),
            (400, LOGIN.1, &"a".repeat(129)),
        ] {
            assert_eq!(run(&[bad], 0), Err(UNEXPECTED));
        }
        assert_eq!(
            run(&[LOGIN, (403, SESSIONS.1, "other")], 0),
            Err(UNEXPECTED)
        );
        assert!(
            run(&[LOGIN, (404, LOGIN.1, "private")], 0)
                .unwrap_err()
                .contains("Worker version")
        );
        assert!(
            run(&[(429, LOGIN.1, "private")], 0)
                .unwrap_err()
                .contains("rate limited")
        );
    }

    #[test]
    fn all_routes_cover_the_firewall_and_stop_on_the_first_mismatch() {
        let mut paths: Vec<_> = Routes::All.paths().iter().map(|v| v.0).collect();
        let mut expected = devkey_site::ACCOUNT_ROUTES.to_vec();
        paths.sort_unstable();
        expected.sort_unstable();
        assert_eq!(paths, expected);
        let mut replies = [SESSIONS; 8];
        replies[0] = LOGIN;
        replies[2] = (400, LOGIN.1, "Bad registration");
        assert_eq!(serve(Routes::All, &replies, 0), Ok(()));
        for count in 0..=replies.len() {
            assert_eq!(
                serve(Routes::All, &replies[..count], count + 1),
                Err("changed")
            );
        }
        for i in 2..replies.len() {
            let mut blocked = replies;
            blocked[i] = (403, LOGIN.1, "private firewall challenge");
            assert_eq!(serve(Routes::All, &blocked[..=i], 0), Err(UNEXPECTED));
        }
    }

    #[test]
    fn changed_plan_stops_before_between_and_after_public_requests() {
        for count in 0..=2 {
            assert_eq!(run(&[LOGIN, SESSIONS][..count], count + 1), Err("changed"));
        }
    }
}
