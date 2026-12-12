use devkey_protocol::wire::{self, Identity};
use serde_json::json;

#[test]
fn only_pinned_peer_and_matching_exchange_can_open_messages() {
    let mac = Identity::generate().unwrap();
    let other = Identity::generate().unwrap();
    let pin = mac.public();
    let bytes = b"request with sensitive text";
    let (a, pending_a) = wire::start(&pin, bytes).unwrap();
    let (b, pending_b) = wire::start(&pin, bytes).unwrap();
    assert_ne!(
        serde_json::to_string(&a).unwrap(),
        serde_json::to_string(&b).unwrap()
    );
    assert!(other.open(&a).is_err());
    let (plain, channel) = mac.open(&a).unwrap();
    assert_eq!(plain, bytes);
    let response = channel.seal(b"approved for a").unwrap();
    assert!(pending_b.finish(&response).is_err());
    assert_eq!(pending_a.finish(&response).unwrap(), b"approved for a");
}
#[test]
fn rejects_tampering_and_oversize() {
    let mac = Identity::generate().unwrap();
    let pin = mac.public();
    assert!(wire::start(&pin, &[1; 2049]).is_err());
    assert!(wire::start(&"A".repeat(43), b"test").is_err());
    assert!(wire::start("bad key", b"test").is_err());
    let (a, pending) = wire::start(&pin, b"test").unwrap();
    let corrupt = |e: &wire::Envelope| {
        let mut value = serde_json::to_value(e).unwrap();
        let mut noise = value["noise"].as_str().unwrap().to_owned();
        let new = if noise.starts_with('A') { "B" } else { "A" };
        noise.replace_range(0..1, new);
        value["noise"] = json!(noise);
        serde_json::from_value(value).unwrap()
    };
    assert!(mac.open(&corrupt(&a)).is_err());
    let (_, reply) = mac.open(&a).unwrap();
    let result = reply.seal(&vec![0u8; 62000]).unwrap();
    assert!(pending.finish(&corrupt(&result)).is_err());
}
#[test]
fn static_identity_survives_restart() {
    let first = Identity::generate().unwrap();
    let mut file = first.private_bytes();
    let second = Identity::read(&mut file).unwrap();
    assert_eq!(first.public(), second.public());
    assert!(Identity::load(&[0; 32]).is_err());
    assert!(Identity::read(&mut &[1u8; 31][..]).is_err());
}
