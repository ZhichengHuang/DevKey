//! Site-separated, ephemeral counters for registration and session creation.
//! Only accept the edge-supplied address, never a user-supplied identity.
use super::*;
use std::net::IpAddr;

pub(super) fn key(site: &str, address: &str) -> Option<String> {
    let addr = address.parse::<IpAddr>().ok()?.to_canonical();
    let mut hash = Sha256::new();
    hash.update(b"devkey.auth-limit.v1\0");
    hash.update(site);
    hash.update([0]);
    match addr {
        IpAddr::V4(ip) => hash.update(ip.octets()),
        // A device may rotate the lower 64 bits for IPv6 privacy.
        IpAddr::V6(ip) => hash.update(&ip.octets()[..8]),
    }
    Some(URL_SAFE_NO_PAD.encode(hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separates_sites_and_networks_but_groups_mapped_ips_and_ipv6_privacy_addresses() {
        let a = "https://a.example";
        let first = key(a, "192.0.2.1").unwrap();
        assert_eq!(first.len(), 43);
        assert_eq!(first, key(a, "::ffff:192.0.2.1").unwrap());
        assert_ne!(first, key(a, "192.0.2.2").unwrap());
        assert_ne!(first, key("https://b.example", "192.0.2.1").unwrap());
        assert_eq!(
            key(a, "2001:db8::1").unwrap(),
            key(a, "2001:db8::1234:5").unwrap()
        );
        assert_ne!(
            key(a, "2001:db8::1").unwrap(),
            key(a, "2001:db8:0:1::1").unwrap()
        );
        for bad in ["", "192.0.2.1, 192.0.2.2", "127.0.0.1:123", "unknown"] {
            assert!(key(a, bad).is_none());
        }
    }
}
