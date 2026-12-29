//! Storage protection for the short-lived paid review queue. No storage key,
//! clear prompt, unkeyed prompt hash or prompt length belongs in D1.
use crate::grants::{Claim, Generation};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use devkey_catalog_routes::stream::REVIEW_BLOCK_BYTES as SIZE;
const NONCE: usize = 24;
const TAG: usize = 16;
const VERSION: &str = "dk1.";
type Key = Zeroizing<[u8; 32]>;

fn mac(key: &Key, parts: &[&[u8]]) -> Key {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&key[..]).expect("32-byte HMAC key");
    for part in parts {
        m.update(part)
    }
    Zeroizing::new(m.finalize().into_bytes().into())
}

pub(crate) struct Inbox {
    cipher: XChaCha20Poly1305,
    index: Key,
}
impl Inbox {
    pub(crate) fn new(encoded: &str) -> Option<Self> {
        if encoded.len() != 43 {
            return None;
        }
        let mut key = Zeroizing::new([0u8; 32]);
        if B64.decode_slice(encoded, &mut key[..]).ok()? != 32 || key.iter().all(|b| *b == 0) {
            return None;
        }
        // Independent subkeys from a uniformly random 256-bit Worker secret.
        let seal = mac(&key, &[b"devkey.inbox.seal.v1"]);
        let index = mac(&key, &[b"devkey.inbox.index.v1"]);
        Some(Self {
            cipher: XChaCha20Poly1305::new_from_slice(&seal[..]).ok()?,
            index,
        })
    }
    fn context(site: &str, c: &Claim) -> Option<Vec<u8>> {
        serde_json::to_vec(&(
            "devkey.inbox.row.v1",
            site,
            &c.owner,
            &c.device,
            &c.ticket,
            c.issued,
            &c.target,
        ))
        .ok()
    }
    // Bind the lookup to one ticket. Equal prompts do not share a lookup value.
    pub(crate) fn resource(&self, site: &str, c: &Claim) -> Option<String> {
        let tag = mac(
            &self.index,
            &[
                &Self::context(site, c)?,
                b"\0",
                c.stream_resource(site)?.as_bytes(),
            ],
        );
        Some(B64.encode(&tag[..]))
    }
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn seal(&self, site: &str, c: &Claim) -> Option<String> {
        let mut nonce = [0; NONCE];
        getrandom::getrandom(&mut nonce).ok()?;
        self.seal_with_nonce(site, c, nonce)
    }
    fn seal_with_nonce(&self, site: &str, c: &Claim, nonce: [u8; NONCE]) -> Option<String> {
        let json = Zeroizing::new(serde_json::to_vec(c.generation.as_ref()?).ok()?);
        if json.len() > SIZE - 2 {
            return None;
        }
        let mut block = Zeroizing::new([0; SIZE]);
        block[..2].copy_from_slice(&(json.len() as u16).to_be_bytes());
        block[2..2 + json.len()].copy_from_slice(&json);
        let sealed = self
            .cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &block[..],
                    aad: &Self::context(site, c)?,
                },
            )
            .ok()?;
        let bytes = [&nonce[..], &sealed].concat();
        Some(format!("{VERSION}{}", B64.encode(bytes)))
    }
    pub(crate) fn open(&self, site: &str, c: &Claim, stored: &str) -> Option<Generation> {
        let data = stored.strip_prefix(VERSION)?;
        if data.len() != ((SIZE + NONCE + TAG) * 8).div_ceil(6) {
            return None;
        }
        let bytes = B64.decode(data).ok()?;
        if bytes.len() != NONCE + SIZE + TAG {
            return None;
        }
        let nonce: [u8; NONCE] = bytes[..NONCE].try_into().ok()?;
        let block = Zeroizing::new(
            self.cipher
                .decrypt(
                    &XNonce::from(nonce),
                    Payload {
                        msg: &bytes[NONCE..],
                        aad: &Self::context(site, c)?,
                    },
                )
                .ok()?,
        );
        let n = u16::from_be_bytes([block[0], block[1]]) as usize;
        serde_json::from_slice(block.get(2..2 + n)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grants::Target;
    const SITE: &str = "https://account.example.org";
    fn claim() -> Claim {
        Claim {
            owner: B64.encode([1; 32]),
            device: B64.encode([2; 32]),
            ticket: B64.encode([3; 32]),
            issued: 12345,
            target: Target {
                gateway: "private.example.org".into(),
                provider: "openai".into(),
                environment: "demo".into(),
                issuer: B64.encode([4; 32]),
            },
            generation: Some(Generation {
                details: None,
                model: "example-text".into(),
                text: "test prompt".into(),
                max_tokens: 32,
            }),
        }
    }
    #[test]
    fn sealed_review_binds_site_row_target_and_key() {
        let a = Inbox::new(&B64.encode([8; 32])).unwrap();
        let b = Inbox::new(&B64.encode([9; 32])).unwrap();
        for bad in [
            "",
            &B64.encode([0; 32]),
            &B64.encode([7; 31]),
            &"x".repeat(43),
        ] {
            assert!(Inbox::new(bad).is_none());
        }
        let c = claim();
        let record = a.seal_with_nonce(SITE, &c, [5; 24]).unwrap();
        assert_eq!(a.open(SITE, &c, &record), c.generation);
        assert!(b.open(SITE, &c, &record).is_none());
        assert!(a.open("https://other.example.org", &c, &record).is_none());
        for i in 0..6 {
            let mut other = c.clone();
            match i {
                0 => other.owner = B64.encode([11; 32]),
                1 => other.device = B64.encode([11; 32]),
                2 => other.ticket = B64.encode([11; 32]),
                3 => other.issued += 1,
                4 => other.target.issuer = B64.encode([11; 32]),
                _ => other.target.environment = "other".into(),
            }
            assert!(a.open(SITE, &other, &record).is_none());
            assert_ne!(a.resource(SITE, &other), a.resource(SITE, &c));
        }
        let mut altered = record.clone();
        altered.replace_range(90..91, if &record[90..91] == "A" { "B" } else { "A" });
        for bad in [
            &altered[..],
            &record[..record.len() - 1],
            r#"{"text":"legacy"}"#,
            "dk1.",
        ] {
            assert!(a.open(SITE, &c, bad).is_none());
        }
    }
    #[test]
    fn review_storage_hides_length_and_plain_hash() {
        let a = Inbox::new(&B64.encode([8; 32])).unwrap();
        let c = claim();
        let record = a.seal_with_nonce(SITE, &c, [5; 24]).unwrap();
        assert_ne!(record, a.seal_with_nonce(SITE, &c, [6; 24]).unwrap());
        assert_ne!(
            a.resource(SITE, &c).unwrap(),
            c.stream_resource(SITE).unwrap()
        );
        let mut max = c.clone();
        let g = max.generation.as_mut().unwrap();
        g.text = "\"".repeat(240);
        g.model = "a".repeat(128);
        let full = a.seal_with_nonce(SITE, &max, [7; 24]).unwrap();
        assert_eq!(record.len(), full.len());
        assert_eq!(a.open(SITE, &max, &full), max.generation);
        assert_ne!(a.resource(SITE, &c), a.resource(SITE, &max));
    }
}
