use anyhow::Result;
use devkey_protocol::deployment::{
    PENDING, Request, Rule,
    inbox::{MAX, encode, parse},
};
fn request(n: usize) -> Request {
    Request {
        id: format!("ca-{n:024x}"),
        rule: Rule {
            repository: "owner/project".into(),
            host: format!("site{n}.example.org"),
            worker: "accounts".into(),
            reviewer: "42".repeat(32),
        },
        sha: "ab".repeat(20),
        run: 44,
        attempt: 1,
        artifact: "cc".repeat(32),
        created: 1000,
    }
}

#[test]
fn offline_list_rejects_ambiguous_sites_mixed_keys_and_incomplete_copies() -> Result<()> {
    let mut lines = (1..=MAX)
        .map(|i| request(i).encode())
        .collect::<Result<Vec<_>>>()?;
    let text = encode(&lines, 1000)?;
    assert_eq!(parse(&format!("{text}\n"), 1000)?.len(), MAX);
    assert!(parse(&text, 999).is_err());
    assert!(parse(&text, 1000 + PENDING).is_err());
    let (first, body) = text.split_once('\n').unwrap();
    for bad in [
        body.to_string(),
        format!("{text}\n\n"),
        text.replace('\n', "\r\n"),
        text.replace("site2.", "other."),
        text.replace(":8:", ":08:"),
        text.rsplit_once('\n').unwrap().0.to_owned(),
        format!(
            "{first}\n{}",
            lines.iter().rev().cloned().collect::<Vec<_>>().join("\n")
        ),
    ] {
        assert!(parse(&bad, 1000).is_err());
    }
    assert!(encode(&[], 1000).is_err());
    lines.push(request(9).encode()?);
    assert!(encode(&lines, 1000).is_err());
    for field in ["id", "key", "sha", "rule"] {
        let mut bad = request(2);
        match field {
            "id" => bad.id = request(1).id,
            "key" => bad.rule.reviewer = "4a".repeat(32),
            "sha" => bad.rule.host = request(1).rule.host,
            _ => {
                bad.rule.host = request(1).rule.host;
                bad.sha = "ea".repeat(20);
                bad.rule.worker = "other".into();
            }
        }
        assert!(encode(&[lines[0].clone(), bad.encode()?], 1000).is_err());
    }
    Ok(())
}
