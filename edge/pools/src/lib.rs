//! Validation of the ShipKey v1 signed pool document. This module
//! handles symbolic binding names only. It never grants access to a member.
pub mod registry;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, MapAccess, Visitor},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fmt};

pub const MAX_INPUT: usize = 131072;
const DAY: u64 = 86_400_000;
const DOMAIN: &[u8] = b"shipkey-pools:v1.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    doc: String,
    sig: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    v: u8,
    at: u64,
    #[serde(deserialize_with = "pools")]
    pools: Vec<Pool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pool {
    provider: String,
    origin: String,
    members: Vec<Member>,
}

#[derive(Deserialize, PartialOrd, Ord, PartialEq, Eq, Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Plan,
    Credit,
    Paid,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Member {
    id: String,
    secret: String,
    kind: Kind,
    #[serde(default, deserialize_with = "present")]
    account: Option<String>,
    #[serde(default, deserialize_with = "present")]
    weight: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    credit_expires: Option<String>,
    #[serde(default)]
    paused: bool,
}

fn name(s: &str, member: bool) -> bool {
    let first = s.as_bytes().first();
    (1..=41).contains(&s.len())
        && first.is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || b == b'-'
                || member && b"._".contains(&b)
        })
}
fn binding(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_uppercase()
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}
// Don't let a map implementation silently collapse duplicate signed pool names.
fn pools<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Pool>, D::Error> {
    struct Unique;
    impl<'de> Visitor<'de> for Unique {
        type Value = Vec<Pool>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("distinct pools")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Vec<Pool>, A::Error> {
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            while let Some(id) = a.next_key::<String>()? {
                if out.len() >= 4 || !name(&id, false) || !seen.insert(id) {
                    return Err(A::Error::custom("invalid pool"));
                }
                out.push(a.next_value()?);
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique)
}

// Gregorian calendar day since Unix epoch. A credit is usable through
// the entire UTC date written on its member, including leap days.
fn day(date: &str) -> Option<u64> {
    if date.len() != 10
        || !date.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
    {
        return None;
    }
    let year = date[..4].parse::<u64>().ok()?;
    let month = date[5..7].parse::<usize>().ok()?;
    let d = date[8..].parse::<u64>().ok()?;
    if year < 1970 || !(1..=12).contains(&month) {
        return None;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let months = [
        31u64,
        28 + u64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if d == 0 || d > months[month - 1] {
        return None;
    }
    let before = |y: u64| y * 365 + y / 4 - y / 100 + y / 400;
    Some(before(year - 1) - before(1969) + months[..month - 1].iter().sum::<u64>() + d - 1)
}

fn document(input: &[u8], public: &str, now: u64, floor: u64) -> Option<Document> {
    if input.len() > MAX_INPUT
        || public.len() != 43
        || floor == 0
        || !serde_json::from_slice::<Value>(input).ok()?.is_object()
    {
        return None;
    }
    let envelope: Envelope = serde_json::from_slice(input).ok()?;
    let key = VerifyingKey::from_bytes(&B64.decode(public).ok()?.try_into().ok()?).ok()?;
    let sig = Signature::from_slice(&B64.decode(&envelope.sig).ok()?).ok()?;
    let encoded = envelope.doc.as_bytes();
    key.verify_strict(&[DOMAIN, encoded].concat(), &sig).ok()?;
    let body = B64.decode(encoded).ok()?;
    let shape: Value = serde_json::from_slice(&body).ok()?;
    // Serde structures also accept positional arrays. The wire format does not.
    for val in shape.get("pools")?.as_object()?.values() {
        if !val
            .get("members")?
            .as_array()?
            .iter()
            .all(|m| m.get("kind").is_some_and(Value::is_string))
        {
            return None;
        }
    }
    let doc: Document = serde_json::from_slice(&body).ok()?;
    if doc.v != 1 || doc.at < floor || now.checked_sub(doc.at)? >= DAY {
        return None;
    }
    let mut routes = BTreeSet::new();
    let mut bindings = BTreeSet::new();
    for pool in &doc.pools {
        if devkey_catalog_routes::Provider::parse(&pool.provider).is_none()
            || !matches!(pool.origin.as_str(), "test" | "prod")
            || !routes.insert((&pool.provider, &pool.origin))
            || !(1..=64).contains(&pool.members.len())
        {
            return None;
        }
        let mut ids = BTreeSet::new();
        for m in &pool.members {
            if !name(&m.id, true)
                || !ids.insert(&m.id)
                || !binding(&m.secret)
                || !bindings.insert(&m.secret)
                || m.weight.is_some_and(|w| !(w > 0.0 && w <= 1000.0))
                || m.account.as_ref().is_some_and(|a| {
                    a.encode_utf16().count() > 80 || a.chars().any(char::is_control)
                })
            {
                return None;
            }
            if let Some(date) = &m.credit_expires {
                if m.kind != Kind::Credit {
                    return None;
                }
                day(date)?;
            }
        }
    }
    Some(doc)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scenario {
    gid: String,
    available: Vec<usize>,
    cooling: Vec<usize>,
}
#[derive(Serialize)]
struct Candidate {
    position: usize,
    kind: Kind,
}
#[derive(Serialize)]
pub struct Report {
    provider: String,
    origin: String,
    at: u64,
    members: usize,
    paused: usize,
    expired: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<Vec<Candidate>>,
}

fn positions(list: &[usize], count: usize) -> Option<BTreeSet<usize>> {
    let mut set = BTreeSet::new();
    for &i in list {
        if !(1..=count).contains(&i) || !set.insert(i) {
            return None;
        }
    }
    Some(set)
}
fn score(gid: &str, m: &Member) -> f64 {
    let hash = Sha256::digest(format!("{gid}\n{}", m.id));
    let n = hash[..6].iter().fold(0u64, |v, &b| (v << 8) + u64::from(b));
    let u = (n + 1) as f64 / ((1u64 << 48) + 2) as f64;
    -m.weight.unwrap_or(1.0) / u.ln()
}

/// Inputs are independently chosen by the operator. An origin in a request
/// must never be used to turn this offline simulation into authorization.
pub fn inspect(
    input: &[u8],
    public: &str,
    provider: &str,
    origin: &str,
    now: u64,
    floor: u64,
    scenario: Option<&[u8]>,
) -> Option<Report> {
    let doc = document(input, public, now, floor)?;
    let pool = doc
        .pools
        .iter()
        .find(|p| p.provider == provider && p.origin == origin)?;
    let count = pool.members.len();
    let order = if let Some(bytes) = scenario {
        if bytes.len() > 4096 || !serde_json::from_slice::<Value>(bytes).ok()?.is_object() {
            return None;
        }
        let ctx: Scenario = serde_json::from_slice(bytes).ok()?;
        if !valid_gid(&ctx.gid) {
            return None;
        }
        let available = positions(&ctx.available, count)?;
        let cooling = positions(&ctx.cooling, count)?;
        Some(rank(pool, &ctx.gid, now, |pos, _| {
            available.contains(&pos) && !cooling.contains(&pos)
        }))
    } else {
        None
    };
    Some(Report {
        provider: pool.provider.clone(),
        origin: pool.origin.clone(),
        at: doc.at,
        members: count,
        paused: pool.members.iter().filter(|m| m.paused).count(),
        expired: pool.members.iter().filter(|m| expired(m, now)).count(),
        order,
    })
}

fn expired(m: &Member, now: u64) -> bool {
    m.credit_expires
        .as_deref()
        .and_then(day)
        .is_some_and(|d| d < now / DAY)
}

fn valid_gid(gid: &str) -> bool {
    (1..=128).contains(&gid.len())
        && gid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn rank(
    pool: &Pool,
    gid: &str,
    now: u64,
    mut eligible: impl FnMut(usize, &Member) -> bool,
) -> Vec<Candidate> {
    let mut ranked = Vec::new();
    for (index, m) in pool.members.iter().enumerate() {
        let pos = index + 1;
        if m.paused || expired(m, now) || !eligible(pos, m) {
            continue;
        }
        let until = m.credit_expires.as_deref().unwrap_or("9999-12-31");
        ranked.push((m.kind, until, score(gid, m), pos));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(b.1)).then(b.2.total_cmp(&a.2)));
    ranked
        .into_iter()
        .map(|(kind, _, _, position)| Candidate { position, kind })
        .collect()
}

/// A deployment pins one exact signed envelope. A valid signature alone
/// cannot replace its contents, select a different route or name another secret.
pub struct Pinned {
    pool: Pool,
    digest: [u8; 32],
    at: u64,
    checked: u64,
    paid: bool,
}

impl Pinned {
    pub fn revision(&self) -> [u8; 32] {
        self.digest
    }
    pub fn timestamp(&self) -> u64 {
        self.at
    }
    pub fn same_revision(&self, other: &Self) -> bool {
        self.digest == other.digest
    }
    pub fn load(
        input: &[u8],
        public: &str,
        pin: &str,
        provider: &str,
        origin: &str,
        now: u64,
        paid: bool,
    ) -> Option<Self> {
        if input.len() > MAX_INPUT || pin.len() != 64 {
            return None;
        }
        let digest = Sha256::digest(input);
        if format!("{digest:x}") != pin {
            return None;
        }
        let doc = document(input, public, now, 1)?;
        let pool = doc
            .pools
            .into_iter()
            .find(|p| p.provider == provider && p.origin == origin)?;
        let prefix = format!(
            "DEVKEY_{}_{}_SLOT_",
            provider.to_ascii_uppercase(),
            origin.to_ascii_uppercase()
        );
        for m in &pool.members {
            let suffix = m.secret.strip_prefix(&prefix)?;
            if !matches!(suffix.as_bytes(), [b'1'..=b'8']) {
                return None;
            }
        }
        Some(Self {
            pool,
            digest: digest.into(),
            at: doc.at,
            checked: now,
            paid,
        })
    }

    pub fn unchanged(&self, input: &[u8]) -> bool {
        input.len() <= MAX_INPUT && <[u8; 32]>::from(Sha256::digest(input)) == self.digest
    }

    /// Expose only reviewed binding names. The caller must independently
    /// authorize each operation and never return a binding or secret to the client.
    pub fn candidates(&self, gid: &str, now: u64) -> Option<Vec<&str>> {
        if now < self.checked || now.checked_sub(self.at)? >= DAY || !valid_gid(gid) {
            return None;
        }
        Some(
            rank(&self.pool, gid, now, |_, m| {
                self.paid || m.kind != Kind::Paid
            })
            .into_iter()
            .map(|item| self.pool.members[item.position - 1].secret.as_str())
            .collect(),
        )
    }
}
