use super::*;
use serde_json::{Value, json};
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

#[path = "../../tests/common/mod.rs"]
mod common;
const SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";
const BASE: &str = "https://api.github.com/repos/owner/project/actions/runs/993";
fn rule() -> Rule {
    Rule {
        repository: "owner/project".into(),
        host: "staging.example.org".into(),
        worker: "stage".into(),
        reviewer: "ab".repeat(32),
    }
}
fn archive(inner: &[u8], manifest: &str, extra: bool) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default();
    zip.start_file("DevKey-accounts.zip", opts).unwrap();
    zip.write_all(inner).unwrap();
    zip.start_file("SHA256SUMS", opts).unwrap();
    zip.write_all(manifest.as_bytes()).unwrap();
    if extra {
        zip.start_file("extra", opts).unwrap();
        zip.write_all(b"other").unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn run() -> Value {
    let repo = json!({"id":71,"full_name":"owner/project","private":false});
    json!({"id":993,"workflow_id":111,"event":"push","path":WORKFLOW,"status":"completed","conclusion":"success","head_branch":"main",
        "head_sha":SHA,"run_attempt":1,"repository":repo,"head_repository":repo,
        "run_started_at":"2024-01-01T11:00:00Z","updated_at":"2024-01-01T11:01:00Z"})
}
fn index(outer: &[u8]) -> Value {
    json!({"total_count":1,"artifacts":[{"id":12,"name":format!("DevKey-accounts-{SHA}"),"expired":false,
        "digest":format!("sha256:{}",digest(outer)),"size_in_bytes":outer.len(),
        "created_at":"2024-01-01T11:00:59Z","expires_at":"2099-01-02T11:00:59Z",
        "workflow_run":{"id":993,"repository_id":71,"head_repository_id":71,"head_branch":"main","head_sha":SHA}}]})
}
fn outer() -> Vec<u8> {
    let inner = common::package(SHA, "original", false);
    archive(
        &inner,
        &format!("{}  DevKey-accounts.zip\n", digest(&inner)),
        false,
    )
}
fn verify_with(raw: &[u8], first: &Value, list: &Value, last: &Value) -> Result<(Build, Vec<u8>)> {
    let mut messages = [first, list, last].into_iter();
    let got = from_api(&rule(), 71, 993, raw, |target| {
        assert_eq!(
            target,
            if messages.len() == 2 {
                format!("{BASE}/artifacts")
            } else {
                BASE.into()
            }
        );
        Ok(serde_json::to_vec(messages.next().unwrap())?)
    });
    if got.is_ok() {
        assert_eq!(messages.len(), 0);
    }
    got
}

#[test]
fn verified_package_uses_two_matching_run_snapshots_and_the_inner_digest() -> Result<()> {
    let raw = outer();
    let (b, bytes) = verify_with(&raw, &run(), &index(&raw), &run())?;
    assert_eq!(b.sha, SHA);
    assert_eq!(b.run, 993);
    assert_eq!(b.attempt, 1);
    assert_eq!(bytes, common::package(SHA, "original", false));
    assert_eq!(b.artifact, digest(&bytes));
    let source = b.origin.unwrap();
    assert_eq!(source.archive_sha256, digest(&raw));
    assert_eq!(source.repository_id, 71);
    assert_eq!(source.workflow_id, 111);
    assert_eq!(source.artifact_id, 12);
    assert!(!source.valid_at(source.expires));
    Ok(())
}

#[test]
fn changed_run_fork_rerun_and_non_main_sources_are_refused() {
    let raw = outer();
    for (field, replacement) in [
        ("/id", json!(994)),
        ("/workflow_id", json!(0)),
        ("/event", json!("pull_request_target")),
        ("/path", json!(".github/workflows/other.yml")),
        ("/status", json!("in_progress")),
        ("/conclusion", json!("cancelled")),
        ("/head_branch", json!("develop")),
        ("/head_sha", json!("ab".repeat(20))),
        ("/run_attempt", json!(2)),
        ("/repository/private", json!(true)),
        ("/head_repository/id", json!(87)),
        ("/head_repository/full_name", json!("fork/project")),
        ("/run_started_at", json!("2024-01-01T11:01:00Z")),
        ("/updated_at", json!("2024-01-01T11:00:57Z")),
    ] {
        let mut other = run();
        other.pointer_mut(field).unwrap().clone_from(&replacement);
        assert!(
            verify_with(&raw, &other, &index(&raw), &other).is_err(),
            "{field}"
        );
        assert!(
            verify_with(&raw, &run(), &index(&raw), &other).is_err(),
            "{field}"
        );
    }
    let mut other = run();
    other["workflow_id"] = json!(112);
    assert!(verify_with(&raw, &run(), &index(&raw), &other).is_err());
    let mut invalid = rule();
    invalid.repository = "owner/project?extra".into();
    assert!(from_api(&invalid, 71, 993, &raw, |_| panic!("network")).is_err());
    assert!(
        from_api(&rule(), 72, 993, &raw, |target| {
            assert_eq!(target, BASE);
            Ok(serde_json::to_vec(&run())?)
        })
        .is_err()
    );
}

#[test]
fn artifact_identity_expiration_and_run_are_bound_before_unpacking() {
    let raw = outer();
    for (field, replacement) in [
        ("/id", json!(0)),
        ("/name", json!("lookalike")),
        ("/expired", json!(true)),
        ("/digest", json!(format!("sha256:{}", "ab".repeat(32)))),
        ("/size_in_bytes", json!(1)),
        ("/created_at", json!("2024-01-01T10:59:59Z")),
        ("/expires_at", json!("2024-01-01T11:02:00Z")),
        ("/workflow_run/id", json!(22)),
        ("/workflow_run/repository_id", json!(9)),
        ("/workflow_run/head_repository_id", json!(11)),
        ("/workflow_run/head_sha", json!("ab".repeat(20))),
        ("/workflow_run/head_branch", json!("tag")),
    ] {
        let mut bad = index(&raw);
        bad["artifacts"][0]
            .pointer_mut(field)
            .unwrap()
            .clone_from(&replacement);
        assert!(verify_with(&raw, &run(), &bad, &run()).is_err(), "{field}");
    }
    let mut list = index(&raw);
    list["total_count"] = json!(3);
    assert!(verify_with(&raw, &run(), &list, &run()).is_err());
    list["total_count"] = json!(1);
    let copy = list["artifacts"][0].clone();
    list["artifacts"].as_array_mut().unwrap().push(copy);
    assert!(verify_with(&raw, &run(), &list, &run()).is_err());
    let mut swapped = raw.clone();
    swapped[100] ^= 1;
    assert!(verify_with(&swapped, &run(), &index(&raw), &run()).is_err());
}

#[test]
fn exact_github_digest_alone_cannot_authorize_other_contents() {
    let bytes = common::package(SHA, "original", false);
    let wrong = common::package(&"cd".repeat(20), "unrelated", false);
    let manifest = |data: &[u8]| format!("{}  DevKey-accounts.zip\n", digest(data));
    for raw in [
        bytes.clone(),
        archive(&bytes, &manifest(&wrong), false),
        archive(&wrong, &manifest(&wrong), false),
        archive(&bytes, &manifest(&bytes), true),
        archive(b"unrelated", &manifest(b"unrelated"), false),
    ] {
        assert!(verify_with(&raw, &run(), &index(&raw), &run()).is_err());
    }
}

#[test]
fn incomplete_or_unavailable_api_never_counts_as_a_match() {
    let raw = outer();
    for stage in 0..3 {
        for failure in ["", "null", "{}", "{\"id\":1,\"id\":2}", "offline"] {
            let mut count = 0;
            assert!(
                from_api(&rule(), 71, 993, &raw, |_| {
                    let n = count;
                    count += 1;
                    if n == stage {
                        if failure == "offline" {
                            anyhow::bail!("offline")
                        }
                        return Ok(failure.as_bytes().to_vec());
                    }
                    Ok(serde_json::to_vec(&if n == 1 {
                        index(&raw)
                    } else {
                        run()
                    })?)
                })
                .is_err()
            );
            assert_eq!(count, stage + 1);
        }
    }
}

#[test]
fn pinned_gate_cannot_downgrade_or_export_a_different_origin() -> Result<()> {
    use crate::state::Gate;
    use devkey_protocol::deployment::{Decision, Receipt, Request, public_key};
    use p256::ecdsa::{Signature, SigningKey, signature::Signer};
    let raw = outer();
    let (verified, _) = verify_with(&raw, &run(), &index(&raw), &run())?;
    let reviewer = SigningKey::from_slice(&[21; 32])?;
    let public = public_key(reviewer.verifying_key().to_encoded_point(false).as_bytes())?;
    let at = now()?;
    let mut gate = Gate::new("owner/project", "test.example.org", "staging", public, at)?
        .require_github(71)?;
    let r = Request {
        rule: gate.rule(),
        id: format!("ca-{}", "ab".repeat(12)),
        sha: verified.sha.clone(),
        run: verified.run,
        attempt: verified.attempt,
        artifact: verified.artifact.clone(),
        created: at,
    };
    assert!(gate.add(r.clone(), None).is_err());
    gate.add(r.clone(), verified.origin.clone())?;
    let sig: Signature = reviewer.sign(r.message(Decision::Approve, at)?.as_bytes());
    gate.record(
        Receipt {
            id: r.id.clone(),
            decision: Decision::Approve,
            at,
            signature: sig.to_der().as_bytes().to_vec(),
        }
        .encode()?,
    )?;
    let persisted = serde_json::to_value(&gate)?;
    assert_eq!(persisted["version"], 2);
    assert_eq!(gate.view(&r.id)?["githubAtRequest"]["artifactId"], 12);
    for field in ["/version", "/github_repository_id", "/rows/0/origin"] {
        let mut broken = persisted.clone();
        *broken.pointer_mut(field).unwrap() = if field == "/version" {
            json!(1)
        } else {
            Value::Null
        };
        let loaded: Gate = serde_json::from_value(broken)?;
        assert!(loaded.validate(at).is_err());
    }
    let mut gate: Gate = serde_json::from_value(persisted)?;
    gate.validate(at)?;
    for field in 0..6 {
        let mut altered = verified.clone();
        let source = altered.origin.as_mut().unwrap();
        match field {
            0 => source.repository_id += 1,
            1 => source.workflow_id += 1,
            2 => source.artifact_id += 1,
            3 => source.archive_sha256 = "de".repeat(32),
            4 => source.expires += 1,
            _ => altered.origin = None,
        }
        assert!(gate.consume(&r.id, &altered).is_err());
        assert_eq!(gate.view(&r.id)?["status"], "approved");
    }
    gate.consume(&r.id, &verified)?;
    assert!(gate.consume(&r.id, &verified).is_err());
    Ok(())
}

#[test]
fn bounded_metadata_get_refuses_stale_redirected_encoded_and_large_replies() -> Result<()> {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    let agent = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(4)))
        .build()
        .new_agent();
    let date = httpdate::fmt_http_date(std::time::SystemTime::now());
    for (status, when, extra, body, allowed) in [
        ("200 OK", date.as_str(), "", "{}".to_owned(), true),
        (
            "200 OK",
            "Tue, 01 Jan 2019 00:00:00 GMT",
            "",
            "{}".to_owned(),
            false,
        ),
        (
            "302 Found",
            date.as_str(),
            "Location: /other\r\n",
            "{}".to_owned(),
            false,
        ),
        (
            "200 OK",
            date.as_str(),
            "Content-Encoding: gzip\r\n",
            "{}".to_owned(),
            false,
        ),
        (
            "200 OK",
            date.as_str(),
            "",
            "x".repeat(256 * 1024 + 1),
            false,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/expected", listener.local_addr()?);
        let headers = format!(
            "HTTP/1.1 {status}\r\nDate: {when}\r\nContent-Type: application/json; charset=utf-8\r\n{extra}Connection: close\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let peer = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let lines = BufReader::new(&conn)
                .lines()
                .map(|v| v.unwrap().to_ascii_lowercase())
                .take_while(|s| !s.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(lines[0], "get /expected http/1.1");
            assert!(
                lines
                    .iter()
                    .all(|h| !h.contains("authorization:") && !h.starts_with("cookie:"))
            );
            assert!(lines.iter().any(|h| h == "accept-encoding: identity"));
            conn.write_all(headers.as_bytes()).unwrap();
            let _ = conn.write_all(body.as_bytes());
        });
        let result = fetch(&agent, &url);
        peer.join().unwrap();
        assert_eq!(result.is_ok(), allowed);
    }
    Ok(())
}
