//! Advisory, isolate-local health for a signed pool. Only non-secret
//! deployment identifiers and a reviewed slot contribute to the fingerprint.
use chrono::DateTime;
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap};

const LIMIT: u64 = 6 * 3600;
const CAPACITY: usize = 128;

fn retry(value: &str, now: u64) -> Option<u64> {
    let value = value.trim();
    if value.is_empty() || value.len() > 128 {
        return None;
    }
    if value.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && let Ok(n) = value.parse::<f64>()
        && n.is_finite()
    {
        return Some(n.ceil() as u64);
    }
    let date = DateTime::parse_from_rfc2822(value)
        .or_else(|_| DateTime::parse_from_rfc3339(value))
        .ok()?;
    let ms = date.timestamp_millis().max(0) as u64;
    Some(ms.saturating_sub(now).div_ceil(1000))
}

fn quota(body: &[u8]) -> bool {
    const PHRASES: [&[u8]; 6] = [
        b"insufficient_quota",
        b"insufficient_balance",
        b"insufficient balance",
        b"credit balance is too low",
        b"exceeded your current quota",
        b"out of credits",
    ];
    PHRASES
        .iter()
        .any(|p| body.windows(p.len()).any(|w| w.eq_ignore_ascii_case(p)))
}

/// Mirrors ShipKey's verdicts for bounded, uncompressed error prefixes.
/// A verdict never authorizes a retry of the failed request.
pub fn seconds(
    status: u16,
    headers: impl IntoIterator<Item = (String, String)>,
    body: &[u8],
    now: u64,
) -> Option<u64> {
    match status {
        401 => Some(3600),
        402 => Some(LIMIT),
        400 | 403 | 429 if quota(&body[..body.len().min(4096)]) => Some(LIMIT),
        429 => {
            let mut reset = 0;
            for (name, value) in headers {
                if name.eq_ignore_ascii_case("retry-after")
                    && let Some(n) = retry(&value, now)
                {
                    return Some(n.clamp(1, LIMIT));
                }
                if name.starts_with("anthropic-ratelimit-")
                    && name.ends_with("-reset")
                    && value.len() <= 128
                    && let Ok(d) = DateTime::parse_from_rfc3339(&value)
                {
                    reset = reset.max(
                        (d.timestamp_millis().max(0) as u64)
                            .saturating_sub(now)
                            .div_ceil(1000),
                    );
                }
            }
            Some(if reset > 0 { reset.min(LIMIT) } else { 60 })
        }
        _ => None,
    }
}

pub struct Scope(Sha256);
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Tag([u8; 32]);
impl Scope {
    pub fn new(revision: [u8; 32], parts: &[&str]) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"devkey.pool-health:v1.");
        hash.update(revision);
        for part in parts {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        Self(hash)
    }
    pub fn slot(&self, name: &str) -> Tag {
        Tag(self
            .0
            .clone()
            .chain_update(name.as_bytes())
            .finalize()
            .into())
    }
}

thread_local! {
    static DEADLINES:RefCell<BTreeMap<Tag,u64>>=const { RefCell::new(BTreeMap::new()) };
}
impl Tag {
    pub fn cooling(self, now: u64) -> bool {
        DEADLINES.with_borrow(|d| d.get(&self).is_some_and(|until| *until > now))
    }
    pub fn record(self, now: u64, seconds: u64) {
        let until = now.saturating_add(seconds.clamp(1, LIMIT) * 1000);
        DEADLINES.with_borrow_mut(|d| {
            d.retain(|_, end| *end > now);
            if let Some(end) = d.get_mut(&self) {
                *end = (*end).max(until);
                return;
            }
            // Bound stale revisions in a long-lived isolate. Health is advisory.
            if d.len() >= CAPACITY
                && let Some(tag) = d.iter().min_by_key(|(_, end)| **end).map(|(tag, _)| *tag)
            {
                d.remove(&tag);
            }
            d.insert(self, until);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cooldown_never_shortens_and_is_bounded() {
        let s = Scope::new([21; 32], &["x"]);
        let t = s.slot("slot1");
        t.record(100, 60);
        t.record(500, 1);
        assert!(t.cooling(60099));
        assert!(!t.cooling(60100));
        for i in 0..200 {
            s.slot(&i.to_string()).record(100000, 1);
        }
        DEADLINES.with_borrow(|d| assert_eq!(d.len(), CAPACITY));
        t.record(101000, 1);
        DEADLINES.with_borrow(|d| assert_eq!(d.len(), 1));
    }
}
