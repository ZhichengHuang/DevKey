use super::*;
use devkey_protocol::deployment::{PENDING, public_key};
use p256::ecdsa::{SigningKey, signature::Signer};

const START: u64 = 1_800_000_000;
fn key() -> SigningKey {
    SigningKey::from_slice(&[17; 32]).unwrap()
}
fn gate() -> Gate {
    let public = public_key(key().verifying_key().to_encoded_point(false).as_bytes()).unwrap();
    Gate::new(
        "Example/Project",
        "accounts.example.org",
        "example",
        public,
        START,
    )
    .unwrap()
}
fn request(gate: &Gate, index: u64) -> Request {
    Request {
        rule: gate.rule(),
        id: format!("ca-{index:024x}"),
        sha: format!("{index:040x}"),
        run: 144,
        attempt: 3,
        artifact: "af".repeat(32),
        created: gate.last,
    }
}
fn build(r: &Request) -> Build {
    Build {
        sha: r.sha.clone(),
        run: r.run,
        attempt: r.attempt,
        artifact: r.artifact.clone(),
        origin: None,
    }
}
fn sign(r: &Request, decision: Decision, at: u64) -> String {
    let sig: Signature = key().sign(r.message(decision, at).unwrap().as_bytes());
    Receipt {
        id: r.id.clone(),
        decision,
        at,
        signature: sig.to_der().as_bytes().to_vec(),
    }
    .encode()
    .unwrap()
}
#[test]
fn signature_binds_every_review_field_and_decision() -> Result<()> {
    let mut g = gate();
    let r = request(&g, 1);
    let exact = g.request(r.clone())?;
    assert_eq!(Request::parse(&exact)?, r);
    g.last += 1;
    for i in 0..10 {
        let mut changed = r.clone();
        match i {
            0 => changed.rule.repository.push('a'),
            1 => changed.rule.host = "other.example.org".into(),
            2 => changed.rule.worker.push('a'),
            3 => changed.rule.reviewer = "b1".repeat(32),
            4 => changed.id = request(&g, 2).id,
            5 => changed.sha = request(&g, 2).sha,
            6 => changed.run += 1,
            7 => changed.attempt += 1,
            8 => changed.artifact = "ef".repeat(32),
            _ => changed.created -= 1,
        }
        let mut receipt = Receipt::parse(&sign(&changed, Decision::Approve, START))?;
        receipt.id = r.id.clone();
        assert!(g.record(receipt.encode()?).is_err(), "field {i}");
    }
    let receipt = sign(&r, Decision::Reject, START);
    assert!(g.record(receipt.replace(":reject:", ":approve:")).is_err());
    assert!(
        g.record(receipt.replace(&START.to_string(), &g.last.to_string()))
            .is_err()
    );
    let mut bad = Receipt::parse(&receipt)?;
    bad.signature[9] ^= 1;
    assert!(g.record(bad.encode()?).is_err());
    assert_eq!(g.view(&r.id)?["status"], "pending");
    g.record(receipt)?;
    assert_eq!(g.view(&r.id)?["status"], "rejected");
    assert!(g.cancel(&r.id).is_err());
    g.last += PENDING * 2;
    assert!(
        g.request(Request {
            sha: r.sha,
            ..request(&g, 2)
        })
        .is_err()
    );
    Ok(())
}

#[test]
fn expiry_is_bounded_by_both_windows_and_rejects_clock_rollback() -> Result<()> {
    for delay in [0, PENDING - 1] {
        let mut g = gate();
        let r = request(&g, 1);
        g.request(r.clone())?;
        let value = sign(&r, Decision::Approve, START + delay);
        if delay > 0 {
            assert!(g.record(value.clone()).is_err());
        }
        g.last += delay;
        g.record(value)?;
        g.last = (g.last + APPROVED).min(START + PENDING) - 1;
        assert_eq!(g.view(&r.id)?["status"], "approved");
        g.last += 1;
        assert_eq!(g.view(&r.id)?["status"], "lapsed");
        assert!(g.consume(&r.id, &build(&r)).is_err());
        assert!(g.validate(g.last - 1).is_err());
        g.request(Request {
            sha: r.sha,
            ..request(&g, 2)
        })?;
    }
    let mut g = gate();
    let r = request(&g, 1);
    g.request(r.clone())?;
    g.last += APPROVED;
    assert!(g.record(sign(&r, Decision::Approve, START)).is_err());
    g.last = START + PENDING;
    assert!(g.record(sign(&r, Decision::Reject, START)).is_err());
    assert_eq!(g.view(&r.id)?["status"], "lapsed");
    Ok(())
}

#[test]
fn only_open_reviews_count_and_cancel_invalidates_signed_copies() -> Result<()> {
    let mut g = gate();
    for i in 1..=5 {
        g.request(request(&g, i))?;
    }
    assert!(g.request(request(&g, 6)).is_err());
    let r = request(&g, 1);
    g.record(sign(&r, Decision::Approve, START))?;
    assert!(g.request(request(&g, 6)).is_err());
    assert!(
        g.request(Request {
            sha: r.sha.clone(),
            ..request(&g, 7)
        })
        .is_err()
    );
    g.cancel(&r.id)?;
    assert!(g.consume(&r.id, &build(&r)).is_err());
    g.request(Request {
        sha: r.sha.clone(),
        ..request(&g, 7)
    })?;
    assert!(g.record(sign(&r, Decision::Approve, START)).is_err());
    let p = request(&g, 2);
    g.cancel(&p.id)?;
    assert!(g.record(sign(&p, Decision::Approve, START)).is_err());
    assert_eq!(g.view(&p.id)?["status"], "cancelled");
    Ok(())
}

#[test]
fn export_reverifies_record_even_after_approval() -> Result<()> {
    let mut g = gate();
    let r = request(&g, 1);
    g.request(r.clone())?;
    g.record(sign(&r, Decision::Approve, START))?;
    let serialized = serde_json::to_vec(&g)?;
    for i in 0..4 {
        let mut changed: Gate = serde_json::from_slice(&serialized)?;
        match i {
            0 => changed.worker.push('b'),
            1 => changed.rows[0].signed = None,
            2 => changed.rows[0].request = changed.rows[0].request.replace(":144:", ":145:"),
            _ => {
                changed.rows[0].signed =
                    Some(sign(&r, Decision::Approve, START).replace(":approve:", ":reject:"))
            }
        }
        assert!(changed.consume(&r.id, &build(&r)).is_err());
    }
    g.consume(&r.id, &build(&r))?;
    assert!(g.consume(&r.id, &build(&r)).is_err());
    assert!(g.cancel(&r.id).is_err());
    g.last += PENDING;
    assert_eq!(g.view(&r.id)?["status"], "used");
    Ok(())
}

#[test]
fn malformed_review_never_reaches_signing_or_storage() -> Result<()> {
    let g = gate();
    let r = request(&g, 1);
    let text = r.encode()?;
    for bad in [
        text.replace("Example/Project", "a/../b"),
        text.replace("accounts.example.org", "localhost"),
        text.replace("accounts.example.org", "xn--ab.example.org"),
        text.replace("accounts.example.org", "a.127.0.0.1"),
        text.replace(":example:", ":example\n:"),
        text.replace(":144:", ":+144:"),
        text.replace(":3:", ":03:"),
        text.replace(&r.sha, &"a".repeat(7)),
        text.replace("dk-accounts-1", "dk-accounts-2"),
        text.repeat(3),
    ] {
        assert!(Request::parse(&bad).is_err());
    }
    assert!(Gate::new("a/b", "a.example.com", "a", public_key(&[4; 65])?, START).is_err());
    Ok(())
}
