use devkey_edge::cooldown::{Scope, seconds};
const NOW: u64 = 1_700_000_000_000;
#[test]
fn pool_verdict_status_and_quota_boundaries() {
    let check = |status, body: &[u8]| seconds(status, [], body, NOW);
    assert_eq!(check(401, b""), Some(3600));
    assert_eq!(check(402, b""), Some(21600));
    for body in [
        "Insufficient_Quota",
        "INSUFFICIENT_BALANCE",
        "Insufficient Balance",
        "credit balance is TOO low",
        "exceeded your current quota",
        "Out Of Credits",
    ] {
        for status in [400, 403, 429] {
            assert_eq!(check(status, body.as_bytes()), Some(21600));
        }
        for status in [200, 302, 404, 500, 503] {
            assert_eq!(check(status, body.as_bytes()), None);
        }
    }
    assert_eq!(check(403, b"permission denied"), None);
    assert_eq!(check(429, b"slow down"), Some(60));
    let mut bytes = vec![0; 4096];
    bytes.extend_from_slice(b"insufficient_quota");
    assert_eq!(check(429, &bytes), Some(60));
}
#[test]
fn pool_verdict_retry_dates_and_precedence() {
    let check = |value: &str| {
        seconds(
            429,
            [("retry-after".to_string(), value.to_string())],
            b"",
            NOW,
        )
    };
    for (value, expected) in [
        ("0", 1),
        ("0.1", 1),
        ("1.1", 2),
        (" 10 ", 10),
        ("60000", 21600),
        ("-8", 60),
        ("NaN", 60),
        ("invalid", 60),
        ("Tue, 14 Nov 2023 22:13:25 GMT", 5),
        ("2023-11-14T22:13:19Z", 1),
        ("2023-11-14T22:13:22.001Z", 3),
    ] {
        assert_eq!(check(value), Some(expected), "{value}");
    }
    let mut headers = vec![
        (
            "anthropic-ratelimit-requests-reset".into(),
            "2023-11-14T22:13:29Z".into(),
        ),
        (
            "anthropic-ratelimit-tokens-reset".into(),
            "2023-11-14T22:13:26Z".into(),
        ),
    ];
    assert_eq!(seconds(429, headers.clone(), b"", NOW), Some(9));
    headers.push(("retry-after".into(), "2".into()));
    assert_eq!(seconds(429, headers, b"", NOW), Some(2));
}
#[test]
fn pool_cooldown_separates_slot_scope_and_revision() {
    let scope = Scope::new([1; 32], &["ab", "c"]);
    let tag = scope.slot("one");
    tag.record(NOW, 10);
    assert!(tag.cooling(NOW + 9999));
    assert!(!scope.slot("two").cooling(NOW));
    assert!(!Scope::new([1; 32], &["a", "bc"]).slot("one").cooling(NOW));
    assert!(!Scope::new([2; 32], &["ab", "c"]).slot("one").cooling(NOW));
    assert!(!tag.cooling(NOW + 10000));
}
