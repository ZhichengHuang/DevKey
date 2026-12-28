//! Exercise the HTTP parser and per-process limits with a disposable device
//! and the packaged local account Worker. Only built into the test binary.
use super::*;

pub(in crate::mcp) fn exercise(dir: &Path, pin: &str, http: read::Transport) {
    assert!(http.loopback.is_some());
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = socket.local_addr().unwrap();
    let token = "cd".repeat(32);
    let (_, scope) = options(&["4000".into(), "--allow-window-status".into()]).unwrap();
    let mut server = Server {
        backend: scope.backend(dir, pin, http),
        channels: Vec::new(),
        host: addr.to_string(),
        bearer: Zeroizing::new(token.as_bytes().to_vec()),
        start: Instant::now(),
        wall: SystemTime::now(),
    };
    let mut request = |sid: Option<&str>, payload: Option<Value>| {
        let mut client = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).unwrap();
        let (mut peer, _) = socket.accept().unwrap();
        let session = sid
            .map(|s| format!("Mcp-Session-Id: {s}\r\n"))
            .unwrap_or_default();
        let method = if payload.is_some() { "POST" } else { "DELETE" };
        let body = payload.map(|v| v.to_string()).unwrap_or_default();
        write!(client,"{method} /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n{session}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let reply = server.request(&mut peer).unwrap();
        let (headers, data) = reply.split_once("\r\n\r\n").unwrap();
        assert!(headers.contains("Cache-Control: no-store"));
        let id = headers
            .lines()
            .find_map(|s| s.strip_prefix("Mcp-Session-Id: "))
            .map(str::to_owned);
        for hidden in [
            pin,
            &token,
            "windowGuard",
            "client.key",
            "signature",
            "public_key",
            "sk1.",
            "\"device\"",
            "\"owner\"",
        ] {
            assert!(!data.contains(hidden));
        }
        let value: Value = if data.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(data).unwrap()
        };
        (id, value["result"].clone())
    };
    // Two checks per channel, then no new allowance on a third connection.
    for channel in 0..3 {
        let (id, _) = request(
            None,
            Some(
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
            ),
        );
        let sid = Some(id.as_deref().unwrap());
        request(
            sid,
            Some(json!({"jsonrpc":"2.0","method":"notifications/initialized"})),
        );
        let mut call = |name: &str, args: Value, denied: bool| {
            let (_, result) = request(
                sid,
                Some(
                    json!({"jsonrpc":"2.0","method":"tools/call","id":2,"params":{"name":name,"arguments":args}}),
                ),
            );
            assert_eq!(result["isError"], denied);
            result["structuredContent"].clone()
        };
        call("get_window_status", json!({"device":"other"}), true);
        call("read_window_models", json!({}), true);
        call("request_grant", json!({}), true);
        let summary = call("get_status", json!({"summaryOnly":true}), false);
        assert_eq!(
            summary["processBudget"]["windowChecksRemaining"],
            4 - channel * 2
        );
        assert_eq!(summary["processBudget"]["windowReadAttemptsRemaining"], 0);
        assert!(summary.get("remainingUses").is_none());
        if channel < 2 {
            for _ in 0..2 {
                let report = call("get_window_status", json!({}), false);
                assert_eq!(report["windowState"], "available");
                assert_eq!(report["remainingUses"], 2);
                assert_eq!(report["grantRequested"], false);
                assert_eq!(report["readPerformed"], false);
            }
        } else {
            call("get_window_status", json!({}), true);
        }
        request(sid, None);
    }
    assert_eq!(server.backend.window_checks, Some(0));
    assert!(server.backend.window_permit.is_none());
    assert!(!dir.join("catalog-request.json").exists());
    println!(
        "Verified four HTTP window checks across sessions without spending or refreshing the budget."
    );
}
