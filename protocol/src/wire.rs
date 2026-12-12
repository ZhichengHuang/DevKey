//! One Noise NK handshake per HTTP exchange. The phone pins the Mac's static
//! public key out of band. Encrypted requests still require independent phone
//! signatures and freshness checks. Responses are bound to a single request.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use curve25519_dalek::montgomery::MontgomeryPoint;
use serde::{Deserialize, Serialize};
use snow::{Builder, HandshakeState};
use zeroize::{Zeroize, Zeroizing};
const PROLOGUE: &[u8] = b"devkey.bridge.v2";
const REQUEST_MAX: usize = 2048;
const RESPONSE_MAX: usize = 65535;
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    noise: String,
}

pub struct Identity(Zeroizing<[u8; 32]>);
pub struct Pending(HandshakeState);
pub struct Reply(HandshakeState);

fn builder<'a>() -> Result<Builder<'a>> {
    Ok(Builder::new("Noise_NK_25519_ChaChaPoly_BLAKE2s".parse()?).prologue(PROLOGUE)?)
}
fn encode(state: &mut HandshakeState, data: &[u8], max: usize) -> Result<Envelope> {
    ensure!(data.len() + 48 <= max, "message too large");
    let mut output = vec![0u8; data.len() + 48];
    let n = state.write_message(data, &mut output)?;
    Ok(Envelope {
        noise: B64.encode(&output[..n]),
    })
}
fn decode(state: &mut HandshakeState, body: &Envelope, max: usize) -> Result<Vec<u8>> {
    ensure!(body.noise.len() <= max.div_ceil(3) * 4, "oversize");
    let cipher = B64.decode(&body.noise)?;
    ensure!((48..=max).contains(&cipher.len()), "invalid length");
    let mut plain = vec![0u8; cipher.len()];
    let n = state.read_message(&cipher, &mut plain)?;
    plain.truncate(n);
    Ok(plain)
}
impl Identity {
    pub fn generate() -> Result<Self> {
        let mut pair = builder()?.generate_keypair()?;
        let result = Self::load(&pair.private);
        pair.private.zeroize();
        result
    }
    pub fn read(input: &mut impl std::io::Read) -> Result<Self> {
        let mut key = Zeroizing::new([0u8; 32]);
        input.read_exact(key.as_mut())?;
        Self::load(key.as_ref())
    }
    pub fn load(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() == 32 && bytes.iter().any(|b| *b != 0),
            "bad identity file"
        );
        let mut key = Zeroizing::new([0; 32]);
        key.copy_from_slice(bytes);
        Ok(Self(key))
    }
    pub fn private_bytes(&self) -> &[u8] {
        self.0.as_ref()
    }
    pub fn public(&self) -> String {
        B64.encode(MontgomeryPoint::mul_base_clamped(*self.0).to_bytes())
    }
    pub fn open(&self, envelope: &Envelope) -> Result<(Vec<u8>, Reply)> {
        let mut channel = builder()?
            .local_private_key(self.private_bytes())?
            .build_responder()?;
        let request = decode(&mut channel, envelope, REQUEST_MAX)?;
        Ok((request, Reply(channel)))
    }
}
impl Reply {
    pub fn seal(mut self, data: &[u8]) -> Result<Envelope> {
        encode(&mut self.0, data, RESPONSE_MAX)
    }
}
pub fn pin(text: &str) -> Result<[u8; 32]> {
    ensure!(text.len() == 43, "bad public key length");
    let key: [u8; 32] = B64.decode(text)?.try_into().ok().context("invalid key")?;
    ensure!(
        MontgomeryPoint(key).mul_clamped([9; 32]).to_bytes() != [0; 32],
        "invalid point"
    );
    Ok(key)
}
pub fn start(public: &str, data: &[u8]) -> Result<(Envelope, Pending)> {
    let key = pin(public)?;
    let mut channel = builder()?.remote_public_key(&key)?.build_initiator()?;
    let envelope = encode(&mut channel, data, REQUEST_MAX)?;
    Ok((envelope, Pending(channel)))
}
impl Pending {
    pub fn finish(mut self, body: &Envelope) -> Result<Vec<u8>> {
        decode(&mut self.0, body, RESPONSE_MAX)
    }
}
