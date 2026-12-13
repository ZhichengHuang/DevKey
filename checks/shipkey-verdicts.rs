//! Integration test staged in a temporary copy of the locked edge crate.
use devkey_edge::cooldown::seconds;
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    now: u64,
    expected: Option<u64>,
}

#[test]
fn compare_provider_deadlines() {
    let rows: Vec<Case> = serde_json::from_str(include_str!("cases.json")).unwrap();
    assert_eq!(rows.len(), 240);
    for (index, row) in rows.into_iter().enumerate() {
        let actual = seconds(row.status, row.headers, row.body.as_bytes(), row.now);
        assert_eq!(actual, row.expected, "synthetic verdict {index}");
    }
}
