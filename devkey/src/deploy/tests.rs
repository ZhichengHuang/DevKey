use super::*;
use crate::{Mcp, serve_mcp};
use std::{
    io::{BufRead, Read, Write},
    net::TcpListener,
    thread,
};

const BASE: &str = "https://example.org/issuer";
const REPO: &str = "owner/project";
const PAGE: &str = "https://review.example.org/team/release";
const FORGE: &str = "https://git.example.org/team";
const PROJECT: &str = "forgejo:owner/project";
const ID: &str = "ca-0123456789abcdef01234567";

fn configured(args: &[&str]) -> Result<Site> {
    Site::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

fn site() -> Site {
    configured(&[BASE, REPO]).unwrap()
}
fn hayabuild() -> Site {
    configured(&[
        BASE,
        PROJECT,
        "--hayabuild",
        FORGE,
        "deploy",
        "--approval-page",
        PAGE,
    ])
    .unwrap()
}

fn params(link: &str) -> Value {
    json!({"name":"check_deploy","arguments":{"link":link}})
}
fn view() -> Value {
    json!({"id":ID,"status":"pending","ruleCurrent":true,"repository":REPO,
        "sha":"a".repeat(40),"workflow":".github/workflows/release.yml",
        "expiresAt":(OffsetDateTime::now_utc()+time::Duration::minutes(10)).replace_nanosecond(0).unwrap().format(&Rfc3339).unwrap(),"cloudflare":["provider-secret"],
        "actor":"provider-secret","link":"https://untrusted.example.org/"})
}

#[test]
fn only_exact_configured_issuer_and_unique_id_are_accepted() {
    for base in [
        "http://example.org",
        "https://user@example.org",
        "https://example.org:8080",
        "https://example.org/../a",
        "https://example.org//a",
        "https://example.org/%2F",
        "https://example.org/issuer?test",
        "https://example.org/#fragment",
        "https://127.0.0.1",
        "https://localhost",
    ] {
        assert!(configured(&[base, REPO]).is_err(), "{base}");
    }
    for repo in [
        "owner/",
        "owner/project/action",
        "../repo",
        "owner/repo#x",
        "owner repo/test",
    ] {
        assert!(configured(&[BASE, repo]).is_err());
    }
    let site = site();
    let link = format!("{BASE}/deploy#{ID}");
    for text in [ID.to_owned(), link.clone(), format!("{WAITING}{link}")] {
        assert_eq!(site.id(&params(&text)), Some(ID));
    }
    for text in [
        format!("{BASE}2/deploy#{ID}"),
        format!("https://other.example.org/deploy#{ID}"),
        format!("{ID}/approve"),
        format!("{ID} {ID}"),
        format!("log {ID}"),
        format!("{link}0"),
        format!("{link}?x"),
        format!("{link}\n"),
        ID.to_ascii_uppercase(),
    ] {
        assert!(site.id(&params(&text)).is_none(), "{text}");
    }
    let mut wrong = params(ID);
    wrong["arguments"]["issuer"] = BASE.into();
    assert!(site.id(&wrong).is_none());
}

#[test]
fn only_sane_matching_snapshots_can_report_an_approval() {
    let site = site();
    let at = OffsetDateTime::now_utc();
    let snapshot = |v: &Value| site.snapshot(ID, &serde_json::to_vec(v).unwrap(), at);
    for state in [
        "pending", "approved", "used", "rejected", "lapsed", "expired",
    ] {
        let mut data = view();
        data["status"] = state.into();
        let out = snapshot(&data).unwrap();
        assert_eq!(out["state"], state);
        assert_eq!(out["link"], format!("{BASE}/deploy#{ID}"));
        assert!(!out.to_string().contains("provider-secret"));
    }
    for (key, bad) in [
        ("id", "ca-123"),
        ("sha", "unverified"),
        ("repository", "someone/project"),
        ("status", "unknown"),
        ("workflow", ".github/workflows/../submit.yml"),
        ("expiresAt", "1970-01-01T00:00:00.000Z"),
        ("expiresAt", "2099-02-30T00:00:00Z"),
        ("expiresAt", "2099-01-01T00:00:00Z"),
    ] {
        let mut data = view();
        data["status"] = "approved".into();
        data[key] = bad.into();
        assert!(snapshot(&data).is_none(), "{key}");
    }
    let mut data = view();
    data["ruleCurrent"] = false.into();
    for state in ["approved", "pending"] {
        data["status"] = state.into();
        assert!(snapshot(&data).is_none());
    }
    data["status"] = "used".into();
    data["expiresAt"] = "1970-01-01T00:00:00.000Z".into();
    assert_eq!(snapshot(&data).unwrap()["state"], "used");
}

// Exercise the production JSON-RPC dispatcher and HTTP encoding together.
// The loopback override exists only in unit-test builds.
async fn exercise(status: &str, headers: &str, body: &str) -> Value {
    serve_view(site(), status, headers, body).await
}

async fn serve_view(mut site: Site, status: &str, headers: &str, body: &str) -> Value {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    site.local = Some(listener.local_addr().unwrap());
    let response = format!(
        "HTTP/1.1 {status}\r\n{headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let worker = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = std::io::BufReader::new(&socket);
        let mut header = String::new();
        while !header.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut header).unwrap() > 0);
            assert!(header.len() < 4096);
        }
        assert_eq!(
            header.lines().next().unwrap(),
            format!("POST /issuer/ci/approvals/{ID} HTTP/1.1")
        );
        let lower = header.to_ascii_lowercase();
        assert!(
            !lower.contains("authorization") && !lower.contains("cookie") && !lower.contains(REPO)
        );
        for unrelated in [
            PAGE,
            FORGE,
            "review.example.org",
            "git.example.org",
            "forgejo:",
        ] {
            assert!(!lower.contains(unrelated));
        }
        assert!(lower.contains("content-length: 2\r\n"));
        let mut payload = [0; 2];
        reader.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"{}");
        let _ = socket.write_all(response.as_bytes());
        listener
    });
    let requests = [
        ("initialize", json!({})),
        ("tools/list", json!({})),
        ("tools/call", json!({"name":"mac_perform","arguments":{}})),
        ("tools/call", params(&format!("{ID}/approve"))),
        (
            "tools/call",
            params(&format!("{WAITING}{}#{ID}", site.page)),
        ),
    ];
    let mut input = Vec::new();
    for (id, (method, params)) in requests.into_iter().enumerate() {
        writeln!(
            &mut input,
            "{}",
            json!({"id":id,"method":method,"params":params,"jsonrpc":"2.0"})
        )
        .unwrap();
    }
    let mut out = Vec::new();
    serve_mcp(Mcp::Deploy(site), input.as_slice(), &mut out)
        .await
        .unwrap();
    let listener = worker.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    let out = String::from_utf8(out).unwrap();
    assert!(!out.contains("provider-secret"));
    let lines: Vec<Value> = out
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["result"].clone())
        .collect();
    assert_eq!(lines.len(), 5);
    assert_eq!(lines[0]["serverInfo"]["name"], "devkey-deploy");
    assert_eq!(lines[1]["tools"], json!([tool()]));
    assert_eq!(lines[2]["isError"], true);
    assert_eq!(lines[3]["isError"], true);
    lines[4].clone()
}

#[tokio::test]
async fn mcp_can_only_read_the_public_view_and_never_follows_redirects() {
    let body = view().to_string();
    let header = "Content-Type: application/json; charset=UTF-8";
    let result = exercise("200 OK", header, &body).await;
    assert_eq!(result["isError"], false);
    let out = &result["structuredContent"];
    assert_eq!(out["state"], "pending");
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
        *out
    );
    for (code, fields, data) in [
        ("307 Temporary Redirect", "Location: /approve", &body),
        ("429 Too Many Requests", header, &body),
        ("200 OK", "Content-Type: text/html", &body),
        (
            "200 OK",
            "Content-Type: application/json\r\nContent-Encoding: gzip",
            &body,
        ),
        ("200 OK", header, &format!("{body}{}", " ".repeat(65536))),
        ("200 OK", header, &"provider-secret".to_string()),
    ] {
        let error = exercise(code, fields, data).await;
        assert_eq!(error["isError"], true);
        assert!(error.get("structuredContent").is_none());
    }
}

// Public query responses from ShipKey 5f0f7d6 with synthetic approval
// rows and its original 0008 schema, no real accounts or credentials.
#[test]
fn reads_shipkey_worker_snapshots_and_strips_unrelated_fields() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("views.json")).unwrap();
    let states = ["pending", "approved", "used", "rejected", "lapsed"];
    let now = OffsetDateTime::parse("2098-12-31T23:55:00Z", &Rfc3339).unwrap();
    assert_eq!(cases.len(), states.len());
    for (row, state) in cases.iter().zip(states) {
        let projected = site()
            .snapshot(ID, &serde_json::to_vec(row).unwrap(), now)
            .unwrap();
        assert_eq!(projected["state"], state);
        assert_eq!(projected["repository"], REPO);
        assert_eq!(projected["workflow"], row["workflow"]);
        assert_eq!(projected["sha"], row["sha"]);
        for extra in ["actor", "cloudflare", "permissions", "decidedBy"] {
            assert!(projected.get(extra).is_none());
        }
    }
}

#[test]
fn approval_pages_are_pinned_independently_of_the_issuer() {
    for base in [
        "http://other.example",
        "https://me@other.example",
        "https://127.0.0.1",
        "https://other.example/path//",
        "https://other.example/#x",
        "https://other.example/x?next=y",
        "https://other.example/%23",
        "https://other.example/../x",
        "https://other.example:443",
    ] {
        assert!(configured(&[BASE, REPO, "--approval-page", base]).is_err());
        assert!(configured(&[BASE, PROJECT, "--hayabuild", base, "deploy"]).is_err());
    }
    for args in [
        vec![BASE, PROJECT],
        vec![BASE, PROJECT, "--hayabuild", FORGE],
        vec![BASE, REPO, "--approval-page"],
        vec![BASE, REPO, "--approval-page", PAGE, "--approval-page", PAGE],
        vec![BASE, REPO, "--other", PAGE],
        vec![
            BASE,
            REPO,
            "--approval-page",
            PAGE,
            "--hayabuild",
            FORGE,
            "deploy",
        ],
    ] {
        assert!(configured(&args).is_err());
    }
    for (page, canonical) in [
        (PAGE, PAGE),
        ("https://review.example.org", "https://review.example.org/"),
        (
            "https://review.example.org/team/",
            "https://review.example.org/team/",
        ),
    ] {
        let site = configured(&[BASE, REPO, "--approval-page", page]).unwrap();
        let link = format!("{canonical}#{ID}");
        for input in [ID.to_owned(), link.clone(), format!("{WAITING}{link}")] {
            assert_eq!(site.id(&params(&input)), Some(ID));
        }
        let out = site
            .snapshot(
                ID,
                &serde_json::to_vec(&view()).unwrap(),
                OffsetDateTime::now_utc(),
            )
            .unwrap();
        assert_eq!(out["link"], link);
        assert_eq!(site.base, BASE);
        for input in [
            format!("{BASE}/deploy#{ID}"),
            format!("{canonical}extra#{ID}"),
            format!("{canonical}?x#{ID}"),
            format!("{canonical}#{ID}#{ID}"),
            format!("{WAITING}{link}/approve"),
        ] {
            assert!(site.id(&params(&input)).is_none());
        }
        for key in [
            "page",
            "approvalPage",
            "issuer",
            "gitServer",
            "check",
            "source",
        ] {
            let mut p = params(ID);
            p["arguments"][key] = PAGE.into();
            assert!(site.id(&p).is_none());
        }
    }
}

#[test]
fn hayabuild_requires_exact_source_forge_repository_check_and_current_rule() {
    for name in [
        ":owner/project",
        "Forgejo:owner/project",
        "0:owner/project",
        "a:b:owner/project",
        "forgejo:../project",
        "a/b/c",
        "owner/repo#x",
        &format!("{}:owner/project", "a".repeat(32)),
    ] {
        assert!(
            configured(&[BASE, name, "--hayabuild", FORGE, "deploy"]).is_err(),
            "{name}"
        );
    }
    for check in [
        "",
        "..",
        "build/release",
        "deploy#dev",
        "release test",
        &"x".repeat(41),
    ] {
        assert!(configured(&[BASE, PROJECT, "--hayabuild", FORGE, check]).is_err());
    }
    let at = OffsetDateTime::now_utc();
    let read =
        |site: &Site, data: &Value| site.snapshot(ID, &serde_json::to_vec(data).unwrap(), at);
    let mut row = view();
    row["status"] = "approved".into();
    row["repoUrl"] = format!("{FORGE}/{REPO}").into();
    assert!(read(&site(), &row).is_none());
    row["workflow"] = "hayabuild.json#deploy".into();
    let plain = configured(&[BASE, REPO, "--hayabuild", FORGE, "deploy"]).unwrap();
    assert!(read(&plain, &row).is_some());
    assert!(read(&site(), &row).is_none());
    row["repository"] = PROJECT.into();
    assert!(read(&plain, &row).is_none());
    assert!(read(&hayabuild(), &row).is_some());
    for (key, bad) in [
        ("repository", json!("other:owner/project")),
        ("repository", json!("forgejo:Owner/project")),
        ("repoUrl", Value::Null),
        (
            "repoUrl",
            json!("https://git.example.org/other/owner/project"),
        ),
        (
            "repoUrl",
            json!("https://alternate.example.org/team/owner/project"),
        ),
        ("repoUrl", json!(format!("{FORGE}/{REPO}?next=evil"))),
        ("workflow", json!(".github/workflows/deploy.yml")),
        ("workflow", json!("hayabuild.json#Deploy")),
        ("workflow", json!("hayabuild.json#test")),
        ("workflow", json!("hayabuild.json#deploy/extra")),
        ("ruleCurrent", json!(false)),
        ("expiresAt", json!("1970-01-01T00:00:00Z")),
    ] {
        let mut invalid = row.clone();
        invalid[key] = bad;
        assert!(read(&hayabuild(), &invalid).is_none(), "{key}");
    }
    row["status"] = "used".into();
    row["ruleCurrent"] = false.into();
    assert!(read(&hayabuild(), &row).is_none());
}

#[test]
fn reads_five_hayabuild_views_from_the_pinned_shipkey_issuer() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("hayabuild.json")).unwrap();
    let states = ["pending", "approved", "used", "rejected", "lapsed"];
    let now = OffsetDateTime::parse("2098-12-31T23:55:00Z", &Rfc3339).unwrap();
    assert_eq!(cases.len(), states.len());
    for (row, state) in cases.into_iter().zip(states) {
        let body = serde_json::to_vec(&row).unwrap();
        assert!(site().snapshot(ID, &body, now).is_none());
        assert_eq!(
            hayabuild().snapshot(ID, &body, now).unwrap(),
            json!({
                "id":ID,"state":state,"repository":PROJECT,"sha":"a".repeat(40),
                "workflow":"hayabuild.json#deploy","link":format!("{PAGE}#{ID}"),
                "expiresAt":row["expiresAt"], "ruleCurrent":true
            })
        );
    }
}

#[tokio::test]
async fn split_page_mcp_only_queries_the_issuer_and_never_uses_returned_links() {
    let mut data = view();
    data["repoUrl"] = format!("{FORGE}/{REPO}").into();
    data["repository"] = PROJECT.into();
    data["workflow"] = "hayabuild.json#deploy".into();
    data["approveUrl"] = "https://untrusted.example.org/".into();
    let header = "Content-Type: application/json";
    let result = serve_view(hayabuild(), "200 OK", header, &data.to_string()).await;
    assert_eq!(result["isError"], false);
    assert_eq!(result["structuredContent"]["link"], format!("{PAGE}#{ID}"));
    assert_eq!(
        result["structuredContent"]["workflow"],
        "hayabuild.json#deploy"
    );
    for hidden in [
        "untrusted.example.org",
        "git.example.org",
        "provider-secret",
    ] {
        assert!(!result.to_string().contains(hidden));
    }
    data["repoUrl"] = format!("{FORGE}/owner/other").into();
    let error = serve_view(hayabuild(), "200 OK", header, &data.to_string()).await;
    assert_eq!(error["isError"], true);
    assert!(error.get("structuredContent").is_none());
    assert!(!error.to_string().contains(PROJECT));
}

#[tokio::test]
async fn deployment_inspection_is_explicit_offline_and_not_a_decision() {
    let inspect = json!({"name":"get_deployment","arguments":{}});
    for hidden in [
        site(),
        hayabuild(),
        configured(&[BASE, PROJECT, "--hayabuild", FORGE, "--show-target"]).unwrap(),
    ] {
        assert_eq!(hidden.tools(), json!({"tools":[tool()]}));
        let response = hidden.call(&inspect).await;
        assert_eq!(response["isError"], true);
        assert!(!response.to_string().contains(BASE));
    }
    assert!(configured(&[BASE, REPO, "--show-target", "--show-target"]).is_err());
    assert!(configured(&[BASE, REPO, "--show-target", "--approval-page", PAGE]).is_err());

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    for (mut site, forge, page, repo, url, workflow) in [
        (
            configured(&[BASE, REPO, "--show-target"]).unwrap(),
            "github",
            format!("{BASE}/deploy"),
            REPO,
            Value::Null,
            Value::Null,
        ),
        (
            configured(&[
                BASE,
                PROJECT,
                "--hayabuild",
                FORGE,
                "deploy",
                "--approval-page",
                PAGE,
                "--show-target",
            ])
            .unwrap(),
            "hayabuild",
            PAGE.to_string(),
            PROJECT,
            json!(format!("{FORGE}/{REPO}")),
            json!("hayabuild.json#deploy"),
        ),
    ] {
        site.local = Some(listener.local_addr().unwrap());
        let tools = site.tools();
        assert_eq!(tools["tools"].as_array().unwrap().len(), 2);
        assert_eq!(tools["tools"][0], tool());
        assert_eq!(tools["tools"][1]["name"], "get_deployment");
        assert_eq!(tools["tools"][1]["annotations"]["openWorldHint"], false);
        for invalid in [
            json!({"name":"get_deployment","arguments":{"link":ID}}),
            json!({"name":"get_deployment","arguments":[]}),
            json!({"name":"get_deployment","arguments":null}),
            json!({"name":"get_deployment","issuer":BASE}),
        ] {
            let result = site.call(&invalid).await;
            assert_eq!(result["isError"], true);
            assert!(!result.to_string().contains(BASE));
        }
        let state = site.call(&inspect).await;
        assert_eq!(state["isError"], false);
        let expected = json!({"scope":"externalDeployLookup","localOnly":true,"remoteChecked":false,
            "issuer":BASE,"deployApprovalPage":page,"repository":repo,"forge":forge,
            "repoUrl":url,"workflow":workflow,"canApprove":false,"canDeploy":false});
        assert_eq!(state["structuredContent"], expected);
        assert_eq!(state["content"][0]["text"], expected.to_string());
        assert_eq!(site.call(&json!({"name":"get_deployment"})).await, state);
        assert_eq!(site.id(&params(&format!("{page}#{ID}"))), Some(ID));
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}
