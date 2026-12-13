use super::*;
use crate::{
    github::Origin,
    now,
    state::{Build, Gate},
};
use devkey_protocol::deployment::{Decision, Receipt, Request, public_key};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use ring::{
    rand::SystemRandom,
    signature::{RSA_PKCS1_SHA256, RsaKeyPair},
};
use serde_json::{Value, json};
use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    process::{Command, Stdio},
};

// Disposable local keys. Never check in a reusable private test key.
fn openssl(args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("/usr/bin/openssl")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    result.stdout
}

struct Issuer {
    key: RsaKeyPair,
    keys: Value,
}
impl Issuer {
    fn new() -> Self {
        let pem = openssl(&["genrsa", "2048"], &[]);
        let der = openssl(&["pkcs8", "-topk8", "-nocrypt", "-outform", "DER"], &pem);
        let key = RsaKeyPair::from_pkcs8(&der).unwrap();
        let n = openssl(&["rsa", "-modulus", "-noout"], &pem);
        let hex = std::str::from_utf8(&n)
            .unwrap()
            .trim()
            .strip_prefix("Modulus=")
            .unwrap();
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>();
        let keys = json!({"keys":[{"kid":"test","use":"sig","alg":"RS256","kty":"RSA","e":"AQAB","n":B64.encode(bytes)}]});
        Self { key, keys }
    }
    fn sign(&self, header: &str, payload: &str) -> String {
        let body = format!("{}.{}", B64.encode(header), B64.encode(payload));
        let mut sig = vec![0u8; 256];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                body.as_bytes(),
                &mut sig,
            )
            .unwrap();
        format!("{body}.{}", B64.encode(sig))
    }
}
const HEADER: &str = r#"{"kid":"test","typ":"JWT","alg":"RS256"}"#;
const RECEIVER: &str = "receiver.example.org";
fn claims(c: &Challenge) -> Value {
    let t = &c.target;
    json!({
        "iss":ISSUER,"aud":c.audience(),"iat":c.issued,"nbf":c.issued-600,"exp":c.issued+120,"jti":"unique",
        "repository":t.repository,"repository_id":t.repository_id.to_string(),"repository_owner":"owner","repository_visibility":"public",
        "sha":t.sha,"workflow_sha":t.sha,"workflow_ref":format!("{}/{WORKFLOW}@{BRANCH}",t.repository),
        "ref":BRANCH,"ref_type":"branch","event_name":"workflow_dispatch","run_attempt":"1","run_id":"572",
        "runner_environment":"github-hosted","environment":ENVIRONMENT
    })
}

fn approved(at: u64) -> Result<(Gate, Request, Build, Challenge)> {
    let key = SigningKey::from_slice(&[13; 32])?;
    let public = public_key(key.verifying_key().to_encoded_point(false).as_bytes())?;
    let mut gate = Gate::new("owner/project", "accounts.example.org", "test", public, at)?
        .require_github(71)?
        .require_oidc(RECEIVER)?;
    let origin: Origin =
        serde_json::from_value(json!({"repositoryId":71,"workflowId":8,"artifactId":2,
        "archiveSha256":digest(b"zip"),"expires":at+800}))?;
    let r = Request {
        rule: gate.rule(),
        id: format!("ca-{}", "ab".repeat(12)),
        sha: "af".repeat(20),
        run: 19,
        attempt: 1,
        artifact: digest(b"inner"),
        created: at,
    };
    gate.add(r.clone(), Some(origin.clone()))?;
    assert!(gate.target(&r.id, r.run, &origin.archive_sha256).is_err());
    let sig: Signature = key.sign(r.message(Decision::Approve, at)?.as_bytes());
    gate.record(
        Receipt {
            id: r.id.clone(),
            decision: Decision::Approve,
            at,
            signature: sig.to_der().as_bytes().to_vec(),
        }
        .encode()?,
    )?;
    assert!(gate.target(&r.id, r.run, &digest(b"other")).is_err());
    let c = Challenge::new(gate.target(&r.id, r.run, &origin.archive_sha256)?, at)?;
    let b = Build {
        sha: r.sha.clone(),
        run: r.run,
        attempt: r.attempt,
        artifact: r.artifact.clone(),
        origin: Some(origin),
    };
    Ok((gate, r, b, c))
}

#[test]
fn oidc_rejects_wrong_keys_claims_and_replayed_challenges() -> Result<()> {
    let issuer = Issuer::new();
    let at = 1_800_000_000;
    let (_, _, _, c) = approved(at)?;
    let body = claims(&c);
    let token = issuer.sign(HEADER, &body.to_string());
    let jwks = serde_json::to_vec(&issuer.keys)?;
    let check = |t: &str| verify(c.clone(), t.as_bytes(), &jwks, at);
    let proof = check(&token)?;
    assert_eq!(proof.run(&c.target, at)?, 572);
    assert!(proof.run(&c.target, at - 1).is_err());
    assert!(proof.run(&c.target, at + 120).is_err());
    assert!(verify(c.clone(), token.as_bytes(), &jwks, at + 120).is_err());
    assert!(
        verify(
            Challenge::new(c.target.clone(), at)?,
            token.as_bytes(),
            &jwks,
            at
        )
        .is_err()
    );
    let mut tampered = token.as_bytes().to_vec();
    let i = token.rfind('.').unwrap() + 1;
    tampered[i] = if tampered[i] == b'A' { b'B' } else { b'A' };
    assert!(verify(c.clone(), &tampered, &jwks, at).is_err());
    for bad in [
        HEADER.replace("RS256", "none"),
        HEADER.replace("test", "other"),
        HEADER.replace("JWT", "JWS"),
        HEADER.replace("}", r#","jku":"https://other.example.org"}"#),
    ] {
        assert!(check(&issuer.sign(&bad, &body.to_string())).is_err());
    }
    for bad in [
        json!({"keys":[]}),
        json!({"keys":[issuer.keys["keys"][0],issuer.keys["keys"][0]]}),
        Issuer::new().keys,
    ] {
        assert!(verify(c.clone(), token.as_bytes(), &serde_json::to_vec(&bad)?, at).is_err());
    }
    let changes = json!({
        "iss":"https://another.example.org","aud":[c.audience()],"iat":at-1,"nbf":at+1,"exp":at+601,"jti":"",
        "repository":"owner/fork","repository_id":"072","repository_owner":"another","repository_visibility":"private",
        "sha":"ac".repeat(20),"workflow_sha":"ab".repeat(20),"workflow_ref":"owner/project/.github/workflows/other.yml@refs/heads/main",
        "job_workflow_ref":"other","job_workflow_sha":"ac".repeat(20),"ref":"refs/heads/test","ref_type":"tag",
        "event_name":"pull_request_target","run_attempt":"2","run_id":"19","environment":"other","runner_environment":"self-hosted"
    });
    for (name, value) in changes.as_object().unwrap() {
        let mut altered = body.clone();
        altered[name] = value.clone();
        assert!(
            check(&issuer.sign(HEADER, &altered.to_string())).is_err(),
            "{name}"
        );
    }
    assert!(
        check(&issuer.sign(
            HEADER,
            &body.to_string().replacen('{', "{\"sha\":\"other\",", 1)
        ))
        .is_err()
    );
    Ok(())
}

#[test]
fn loopback_proof_requires_live_approval_and_exact_export() -> Result<()> {
    let issuer = Issuer::new();
    let at = now()?;
    let (mut gate, r, b, c) = approved(at)?;
    assert!(gate.consume(&r.id, &b).is_err());
    let token = issuer.sign(HEADER, &claims(&c).to_string());
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut peer = TcpStream::connect(listener.local_addr()?)?;
    let (mut socket, _) = listener.accept()?;
    write!(
        peer,
        "POST /v1/devkey/export HTTP/1.1\r\nHost: {RECEIVER}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\n\r\n"
    )?;
    let proof = callback::receive(&mut socket, c, || Ok(serde_json::to_vec(&issuer.keys)?))?;
    gate.last = now()?;
    let saved = serde_json::to_vec(&gate)?;
    let mut cancelled: Gate = serde_json::from_slice(&saved)?;
    cancelled.cancel(&r.id)?;
    assert!(cancelled.consume_with(&r.id, &b, Some(&proof)).is_err());
    let mut expired: Gate = serde_json::from_slice(&saved)?;
    expired.last = at + 120;
    assert!(expired.consume_with(&r.id, &b, Some(&proof)).is_err());
    let mut swapped = b.clone();
    swapped.artifact = digest(b"replacement");
    assert!(gate.consume_with(&r.id, &swapped, Some(&proof)).is_err());
    gate.consume_with(&r.id, &b, Some(&proof))?;
    let persisted = serde_json::to_string(&gate)?;
    assert!(!persisted.contains(&token));
    let mut reloaded: Gate = serde_json::from_str(&persisted)?;
    reloaded.validate(gate.last)?;
    assert_eq!(reloaded.view(&r.id)?["oidc"]["exportRun"], 572);
    assert!(reloaded.consume_with(&r.id, &b, Some(&proof)).is_err());
    Ok(())
}

#[test]
fn export_acknowledges_only_a_durable_copy_and_respects_concurrent_cancel() -> Result<()> {
    use std::{fs, io::Read, os::unix::fs::PermissionsExt};
    let issuer = Issuer::new();
    for cancel in [true, false] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        fs::write(dir.join("lock"), [])?;
        fs::set_permissions(dir.join("lock"), fs::Permissions::from_mode(0o600))?;
        let (gate, r, b, _) = approved(now()?)?;
        crate::save(&dir, &gate)?;
        let archive = dir.join("input.zip");
        fs::write(&archive, b"zip")?;
        let args = vec![
            "export-oidc".to_owned(),
            dir.to_str().unwrap().into(),
            r.id.clone(),
            r.run.to_string(),
            archive.to_str().unwrap().into(),
        ];
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let mut client = TcpStream::connect(listener.local_addr()?)?;
        client.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
        let verified = |rule: &devkey_protocol::deployment::Rule, repo, run, bytes: &[u8]| {
            assert_eq!(rule, &gate.rule());
            assert_eq!((repo, run, bytes), (71u64, 19u64, b"zip".as_slice()));
            Ok((b.clone(), b"inner".to_vec()))
        };
        let result = crate::execute(&args, verified, |target| {
            let (mut socket, _) = listener.accept()?;
            let challenge = Challenge::new(target, now()?)?;
            let jwt = issuer.sign(HEADER, &claims(&challenge).to_string());
            write!(
                client,
                "POST /v1/devkey/export HTTP/1.1\r\nHost: {RECEIVER}\r\nAuthorization: Bearer {jwt}\r\nContent-Length: 0\r\n\r\n"
            )?;
            let proof = callback::receive(&mut socket, challenge, || {
                Ok(serde_json::to_vec(&issuer.keys)?)
            })?;
            // Exercise the same lock and state transitions while the other
            // invocation is waiting outside the lock.
            if cancel {
                let command = vec!["cancel".to_owned(), args[1].clone(), r.id.clone()];
                crate::execute(&command, |_, _, _, _| unreachable!(), |_| unreachable!())?;
            }
            Ok(Exchange { socket, proof })
        });
        let mut reply = String::new();
        client.read_to_string(&mut reply)?;
        let output = dir.join(format!("{}.zip", r.id));
        let state = crate::load(&dir)?.view(&r.id)?;
        if cancel {
            assert!(result.is_err() && !output.exists() && reply.is_empty());
            assert_eq!(state["status"], "cancelled");
        } else {
            result?;
            assert_eq!(fs::read(output)?, b"inner");
            assert_eq!(state["status"], "used");
            assert_eq!(state["oidc"]["exportRun"], 572);
            assert!(reply.starts_with("HTTP/1.1 204 ") && !reply.contains("Bearer"));
        }
        assert!(crate::execute(&args, |_, _, _, _| unreachable!(), |_| unreachable!()).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "requires the packaged accounts ZIP and Native Shell test executable"]
fn phone_stages_only_reviewed_bytes_after_durable_consumption() -> Result<()> {
    stage_roundtrip(false)?;
    stage_roundtrip(true)
}
fn stage_roundtrip(interrupt: bool) -> Result<()> {
    use crate::cloudflare::{
        recovery,
        tests::{CHILD, Mock, scope},
    };
    use std::{
        fs,
        io::{Cursor, Read},
        os::unix::fs::PermissionsExt,
    };
    let issuer = Issuer::new();
    let bytes = fs::read(std::env::var("DEVKEY_REVIEW_ZIP")?)?;
    let sha = std::env::var("DEVKEY_REVIEW_SHA")?;
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.as_slice()))?;
    let mut modules = vec![];
    for name in ["index.js", "index_bg.wasm"] {
        let mut part = vec![];
        zip.by_name(&format!("build/{name}"))?
            .read_to_end(&mut part)?;
        modules.push(part);
    }
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    fs::write(dir.join("lock"), [])?;
    fs::set_permissions(dir.join("lock"), fs::Permissions::from_mode(0o600))?;
    let key = SigningKey::from_slice(&[19; 32])?;
    let public = public_key(key.verifying_key().to_encoded_point(false).as_bytes())?;
    let at = now()?;
    let mut gate = Gate::new("owner/project", "accounts.example.org", "test", public, at)?
        .require_github(71)?
        .require_oidc(RECEIVER)?
        .require_stage(scope())?;
    let (_, mut r, mut b, _) = approved(at)?;
    r.rule = gate.rule();
    r.sha = sha.clone();
    r.artifact = digest(&bytes);
    b.sha = sha;
    b.artifact = r.artifact.clone();
    let wire = gate.add(r.clone(), b.origin.clone())?;
    assert_eq!(gate.open_reviews()?[0]["request"], wire);
    let sig: Signature = key.sign(r.message(Decision::Approve, at)?.as_bytes());
    assert!(
        gate.record(
            Receipt {
                id: r.id.clone(),
                decision: Decision::Approve,
                at,
                signature: sig.to_der().as_bytes().to_vec()
            }
            .encode()?
        )
        .is_err()
    );
    let result = Command::new(std::env::var("DEVKEY_TEST_STAGE_PHONE")?)
        .env("DEVKEY_TEST_STAGE_MESSAGE", wire)
        .args([
            "--exact",
            "release::tests::stage_fixture_with_private_cli",
            "--ignored",
            "--nocapture",
        ])
        .output()?;
    ensure!(result.status.success(), "Native Shell test failed");
    let receipt = std::str::from_utf8(&result.stdout)?
        .lines()
        .find_map(|line| line.strip_prefix("TEST_STAGE_RECEIPT="))
        .context("missing signature")?;
    gate.last = now()?;
    gate.record(receipt.to_owned())?;
    let mut altered = serde_json::to_value(&gate)?;
    altered["stage"]["namespace"] = json!("9932");
    assert!(
        serde_json::from_value::<Gate>(altered)?
            .view(&r.id)
            .is_err()
    );
    crate::save(&dir, &gate)?;
    let archive = dir.join("input.zip");
    fs::write(&archive, b"zip")?;
    let mut args = vec![
        "export-oidc".to_owned(),
        dir.to_str().unwrap().into(),
        r.id.clone(),
        r.run.to_string(),
        archive.to_str().unwrap().into(),
    ];
    let refused = |args: &[String]| {
        crate::execute_with::<Mock>(
            args,
            |_, _, _, _| unreachable!(),
            |_| unreachable!(),
            |_| unreachable!(),
        )
        .is_err()
    };
    assert!(refused(&args));
    let mut audit = args[..3].to_vec();
    audit[0] = "stage-audit".into();
    assert!(refused(&audit)); // no access before the approval is spent
    args[0] = "stage-worker".into();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut client = TcpStream::connect(listener.local_addr()?)?;
    client.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
    let api = Mock {
        dir: Some(dir.clone()),
        modules,
        fault: if interrupt { "delete" } else { "" },
        ..Default::default()
    };
    let trace = api.trace.clone();
    let result = crate::execute_with(
        &args,
        |_, _, _, _| Ok((b, bytes)),
        |target| {
            let (socket, _) = listener.accept()?;
            let c = Challenge::new(target, now()?)?;
            let jwt = issuer.sign(HEADER, &claims(&c).to_string());
            let proof = verify(
                c,
                jwt.as_bytes(),
                &serde_json::to_vec(&issuer.keys)?,
                now()?,
            )?;
            Ok(Exchange { socket, proof })
        },
        |s| {
            assert_eq!(s, &scope());
            Ok(api)
        },
    );
    assert_eq!(
        trace.borrow().as_slice(),
        [
            "groups", "issue", "read", "read", "upload", "read", "delete"
        ]
    );
    let mut reply = String::new();
    client.read_to_string(&mut reply)?;
    if interrupt {
        assert!(result.is_err() && reply.is_empty());
        let state = fs::read(dir.join("state.json"))?;
        let guard = recovery::lock(&dir, &r.id)?;
        assert!(refused(&audit));
        drop(guard);
        assert_eq!(
            recovery::pending(&dir, crate::load(&dir)?.staged()?)?[0]["result"]["upload"],
            "verified"
        );
        trace.borrow_mut().clear();
        let run = |args: &[String]| {
            crate::execute_with(
                args,
                |_, _, _, _| unreachable!(),
                |_| unreachable!(),
                |_| {
                    Ok(Mock {
                        dir: Some(dir.clone()),
                        trace: trace.clone(),
                        fault: "repair",
                        ..Default::default()
                    })
                },
            )
        };
        run(&audit)?;
        assert_eq!(trace.borrow().as_slice(), ["list", "groups", "detail"]);
        audit[0] = "stage-revoke".into();
        audit.push(CHILD.to_owned());
        trace.borrow_mut().clear();
        run(&audit)?;
        assert_eq!(
            trace.borrow().as_slice(),
            ["list", "groups", "detail", "delete"]
        );
        assert!(refused(&audit));
        let gate = crate::load(&dir)?;
        assert_eq!(recovery::pending(&dir, gate.staged()?)?, json!([]));
        let previous: Gate = serde_json::from_slice(&state)?;
        assert_eq!(gate.view(&r.id)?, previous.view(&r.id)?);
    } else {
        result?;
        assert!(reply.starts_with("HTTP/1.1 204 "));
    }
    assert!(refused(&args));
    assert!(!dir.join(format!("{}.zip", r.id)).exists());
    assert_eq!(
        crate::cloudflare::status(&dir, &r.id)?["cleanup"],
        "confirmed"
    );
    Ok(())
}
