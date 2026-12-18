//! Read-only keyset pagination for redeemed invitations. The cursor is
//! public and confers no authority. Revocation still requires Command.
use super::{Deserialize, Record, Serialize, State, Target, invite_key};

pub const LIMIT: usize = 4;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Browse {
    pub devices_after: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub owner: String,
    pub session_id: String,
    pub target: Target,
    pub devices_after: String,
    pub devices: Vec<Record>,
    pub more: bool,
}

impl Browse {
    pub fn valid(&self) -> bool {
        self.devices_after.is_empty() || invite_key(&self.devices_after)
    }
}
impl Page {
    pub fn valid_rows(&self, now: u64, anchor: Option<&Record>) -> bool {
        if self.devices.len() > LIMIT
            || (self.more && self.devices.len() != LIMIT)
            || self.devices_after != anchor.map_or("", |r| r.invite.as_str())
            || (anchor.is_some() && self.devices.is_empty())
        {
            return false;
        }
        let mut previous = anchor;
        for (i, r) in self.devices.iter().enumerate() {
            if !matches!(r.state, State::Used | State::Revoked)
                || !r.valid(now)
                || previous.is_some_and(|p| (p.issued, &p.invite) <= (r.issued, &r.invite))
                || self.devices[..i]
                    .iter()
                    .chain(anchor)
                    .any(|p| p.invite == r.invite || p.device == r.device)
            {
                return false;
            }
            previous = Some(r);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    fn record(n: u8) -> Record {
        let key = ed25519_dalek::SigningKey::from_bytes(&[n; 32]);
        Record {
            device: B64.encode([n + 10; 32]),
            invite: B64.encode(key.verifying_key().as_bytes()),
            issued: 100,
            expires: 700,
            state: State::Used,
        }
    }
    fn fixture() -> Page {
        let mut devices: Vec<_> = (1..=4).map(record).collect();
        devices.sort_by(|a, b| b.invite.cmp(&a.invite));
        devices[1].state = State::Revoked;
        Page {
            owner: B64.encode([1; 32]),
            session_id: B64.encode([2; 16]),
            target: Target {
                provider: "openrouter".into(),
                environment: "a".repeat(48),
                gateway: "a".repeat(253),
                issuer: B64.encode([4; 32]),
            },
            devices_after: String::new(),
            devices,
            more: true,
        }
    }
    #[test]
    fn device_pages_are_bounded_and_sorted_across_equal_timestamps() {
        let p = fixture();
        assert!(p.valid_rows(101, None));
        let mut prev = record(8);
        prev.issued += 1;
        prev.expires += 1;
        let mut next = p.clone();
        next.devices_after = prev.invite.clone();
        assert!(next.valid_rows(101, Some(&prev)));
        assert!(!next.valid_rows(101, None));
        assert!(!p.valid_rows(101, Some(&prev)));
        prev.issued -= 1;
        prev.expires -= 1;
        prev.invite = p.devices[2].invite.clone();
        next.devices_after = prev.invite.clone();
        assert!(!next.valid_rows(101, Some(&prev)));
        for i in 0..8 {
            let mut bad = p.clone();
            match i {
                0 => bad.devices.reverse(),
                1 => bad.devices[1].device = bad.devices[0].device.clone(),
                2 => bad.devices[2].invite = bad.devices[1].invite.clone(),
                3 => bad.devices[2].state = State::Pending,
                4 => bad.devices[2].expires += 1,
                5 => {
                    bad.devices.pop();
                }
                6 => bad.devices.push(record(6)),
                _ => bad.devices[1].device.clear(),
            }
            assert!(!bad.valid_rows(101, None));
        }
        let mut empty = p;
        empty.devices.clear();
        empty.more = false;
        assert!(empty.valid_rows(101, None));
    }
    #[test]
    fn device_page_fits_the_phone_response_limit() {
        let mut page = fixture();
        page.devices_after = record(9).invite;
        for r in &mut page.devices {
            r.issued = u64::MAX - 600;
            r.expires = u64::MAX;
            r.state = State::Revoked;
        }
        assert!(serde_json::to_vec(&page).unwrap().len() <= 2048);
    }
}
