//! GitHub Actions proof of a separate, manual export job. A token can
//! satisfy one outstanding challenge only. It is never persisted or logged.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use devkey_protocol::deployment::{BRANCH, digest};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;

mod callback;
pub use callback::Exchange;

const ISSUER: &str = "https://token.actions.githubusercontent.com";
pub const WORKFLOW: &str = ".github/workflows/devkey-export.yml";
const ENVIRONMENT: &str = "devkey-export";
const MAX_TOKEN: usize = 16384;

#[cfg_attr(test, derive(Clone))]
#[derive(PartialEq, Eq)]
pub struct Target {
    pub repository: String,
    pub repository_id: u64,
    pub receiver: String,
    pub sha: String,
    pub build_run: u64,
    pub review_hash: String,
    pub expires: u64,
}

#[cfg_attr(test, derive(Clone))]
struct Challenge {
    target: Target,
    code: String,
    issued: u64,
}
impl Challenge {
    fn new(target: Target, issued: u64) -> Result<Self> {
        ensure!(target.expires > issued, "review expired");
        let mut entropy = [0u8; 32];
        getrandom::getrandom(&mut entropy)
            .map_err(|_| anyhow::anyhow!("randomness unavailable"))?;
        let code = digest(
            format!(
                "devkey.export.v1\n{}\n{}\n{}\n{}",
                target.review_hash,
                target.receiver,
                issued,
                B64.encode(entropy)
            )
            .as_bytes(),
        );
        Ok(Self {
            target,
            code,
            issued,
        })
    }
    fn audience(&self) -> String {
        format!("urn:devkey:accounts-export:v1:{}", self.code)
    }
}

pub struct Proof {
    target: Target,
    run: u64,
    checked: u64,
    expires: u64,
}
impl Proof {
    pub fn deadline(&self) -> u64 {
        self.expires
    }
    pub fn run(&self, target: &Target, at: u64) -> Result<u64> {
        ensure!(
            &self.target == target && (self.checked..self.expires).contains(&at),
            "export proof no longer matches"
        );
        Ok(self.run)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    alg: String,
    kid: String,
    typ: String,
    #[serde(default, rename = "x5t")]
    _thumbprint: Option<String>,
}

#[derive(Deserialize)]
struct Keys {
    keys: Vec<Jwk>,
}
#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: String,
    alg: String,
    r#use: String,
    n: String,
    e: String,
}
fn key_bytes(key: &Jwk) -> Result<Vec<u8>> {
    ensure!(
        key.kty == "RSA"
            && key.alg == "RS256"
            && key.r#use == "sig"
            && key.e == "AQAB"
            && (1..=128).contains(&key.kid.len())
            && key.kid.is_ascii(),
        "unsupported verification key"
    );
    let bytes = B64.decode(&key.n)?;
    ensure!(
        matches!(bytes.len(), 256 | 384 | 512)
            && bytes[0] >= 128
            && bytes[bytes.len() - 1] & 1 == 1,
        "bad RSA modulus"
    );
    Ok(bytes)
}

fn keys(raw: &[u8]) -> Result<Keys> {
    let set: Keys = serde_json::from_slice(raw)?;
    let mut seen = std::collections::HashSet::new();
    ensure!(
        (1..=64).contains(&set.keys.len()) && set.keys.iter().all(|k| seen.insert(&k.kid)),
        "ambiguous key set"
    );
    Ok(set)
}

pub fn probe() -> Result<usize> {
    let set = keys(&crate::github::keys()?)?;
    let n = set.keys.iter().filter(|k| key_bytes(k).is_ok()).count();
    ensure!(n > 0, "no supported keys");
    Ok(n)
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: String,
    iat: u64,
    exp: u64,
    nbf: u64,
    jti: String,
    repository: String,
    repository_id: String,
    repository_owner: String,
    repository_visibility: String,
    sha: String,
    workflow_sha: String,
    workflow_ref: String,
    event_name: String,
    #[serde(rename = "ref")]
    branch: String,
    ref_type: String,
    environment: String,
    runner_environment: String,
    run_attempt: String,
    run_id: String,
    // Deliberately accept only direct workflow jobs. Some direct jobs
    // explicitly repeat the caller in these fields.
    job_workflow_ref: Option<String>,
    job_workflow_sha: Option<String>,
}

fn verify(challenge: Challenge, token: &[u8], jwks: &[u8], at: u64) -> Result<Proof> {
    ensure!(token.len() <= MAX_TOKEN, "oversized token");
    let mut parts = token.split(|c| *c == b'.');
    let header = parts.next().context("header")?;
    let payload = parts.next().context("payload")?;
    let sig = parts.next().context("signature")?;
    ensure!(
        parts.next().is_none() && header.len() <= 2048,
        "malformed JWT"
    );
    let h: Header = serde_json::from_slice(&B64.decode(header)?)?;
    ensure!(h.alg == "RS256" && h.typ == "JWT", "unsupported header");
    let set = keys(jwks)?;
    let key = set
        .keys
        .iter()
        .find(|k| k.kid == h.kid)
        .context("unknown key")?;
    let rsa = RsaPublicKeyComponents {
        n: key_bytes(key)?,
        e: vec![1, 0, 1],
    };
    rsa.verify(
        &RSA_PKCS1_2048_8192_SHA256,
        &token[..header.len() + 1 + payload.len()],
        &B64.decode(sig)?,
    )
    .map_err(|_| anyhow::anyhow!("invalid signature"))?;
    let claims: Claims = serde_json::from_slice(&B64.decode(payload)?)?;
    ensure!(
        claims.iss == ISSUER
            && claims.aud == challenge.audience()
            && (1..=128).contains(&claims.jti.len())
            && challenge.issued <= claims.iat
            && claims.iat <= at
            && claims.nbf <= at
            && at < claims.exp
            && claims.exp - claims.iat <= 600
            && at < challenge.target.expires,
        "issuer, audience or time mismatch"
    );
    let target = challenge.target;
    let workflow = format!("{}/{WORKFLOW}@{BRANCH}", target.repository);
    let run = crate::number(&claims.run_id)?;
    ensure!(
        claims.repository == target.repository
            && claims.repository_id == target.repository_id.to_string()
            && claims.repository_owner == target.repository.split_once('/').context("owner")?.0
            && claims.repository_visibility == "public"
            && claims.sha == target.sha
            && claims.workflow_sha == target.sha
            && claims.workflow_ref == workflow
            && claims
                .job_workflow_ref
                .as_ref()
                .is_none_or(|r| *r == workflow)
            && claims
                .job_workflow_sha
                .as_ref()
                .is_none_or(|sha| *sha == target.sha)
            && claims.event_name == "workflow_dispatch"
            && claims.branch == BRANCH
            && claims.ref_type == "branch"
            && claims.environment == ENVIRONMENT
            && claims.runner_environment == "github-hosted"
            && claims.run_attempt == "1"
            && run != target.build_run,
        "workflow identity mismatch"
    );
    Ok(Proof {
        expires: target.expires.min(claims.exp),
        target,
        run,
        checked: at,
    })
}

#[cfg(test)]
mod tests;
