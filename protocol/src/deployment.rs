//! Offline release review for exactly the DevKey accounts Worker artifact.
//! No general purpose signing, provider credential or deployment command.
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use sha2::{Digest, Sha256};

pub mod inbox;

pub const WORKFLOW: &str = ".github/workflows/accounts.yml";
pub const BRANCH: &str = "refs/heads/main";
pub const PENDING: u64 = 900;
pub const APPROVED: u64 = 300;
pub const LIMIT: usize = 1024;

pub fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub fn public_key(bytes: &[u8]) -> Result<String> {
    ensure!(bytes.len() == 65 && bytes[0] == 4, "bad deployment key");
    Ok(format!("dk-review-1.{}", B64.encode(bytes)))
}
pub fn decode_key(value: &str) -> Result<Vec<u8>> {
    ensure!(value.len() <= 128, "bad deployment key");
    let bytes = B64.decode(value.strip_prefix("dk-review-1.").unwrap_or(""))?;
    ensure!(public_key(&bytes)? == value, "noncanonical key");
    Ok(bytes)
}
fn label(value: &str, max: usize, extra: &[u8]) -> bool {
    (1..=max).contains(&value.len())
        && !value.starts_with('-')
        && !value.ends_with('-')
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}
fn hex(s: &str, size: usize) -> bool {
    s.len() == size
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && s.bytes().any(|b| b != b'0')
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rule {
    pub repository: String,
    pub host: String,
    pub worker: String,
    pub reviewer: String,
}
impl Rule {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.repository
                .split_once('/')
                .is_some_and(|(owner, repo)| label(owner, 39, b"-") && label(repo, 100, b"-._"))
                && self.host.len() <= 253
                && self.host.contains('.')
                && self
                    .host
                    .split('.')
                    .all(|part| label(part, 63, b"-") && !part.starts_with("xn--"))
                && self.host.rsplit('.').next().is_some_and(
                    |tld| tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_lowercase())
                )
                && !self.host.bytes().any(|b| b.is_ascii_uppercase())
                && label(&self.worker, 63, b"-")
                && !self.worker.bytes().any(|b| b.is_ascii_uppercase())
                && hex(&self.reviewer, 64),
            "invalid accounts release rule"
        );
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Request {
    pub rule: Rule,
    pub id: String,
    pub sha: String,
    pub run: u64,
    pub attempt: u32,
    pub artifact: String,
    pub created: u64,
}

pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("ca-").is_some_and(|value| hex(value, 24))
}
impl Request {
    pub fn encode(&self) -> Result<String> {
        self.rule.validate()?;
        ensure!(
            valid_id(&self.id)
                && hex(&self.sha, 40)
                && self.run != 0
                && self.attempt != 0
                && hex(&self.artifact, 64)
                && (1..=253402299799 - PENDING).contains(&self.created),
            "invalid release request"
        );
        let Rule {
            repository,
            host,
            worker,
            reviewer,
        } = &self.rule;
        Ok(format!(
            "dk-accounts-1:{repository}:{host}:{worker}:{reviewer}:{}:{}:{}:{}:{}:{}",
            self.id, self.sha, self.run, self.attempt, self.artifact, self.created
        ))
    }
    pub fn parse(input: &str) -> Result<Self> {
        ensure!(input.len() <= LIMIT, "oversized release request");
        let fields = input.split(':').collect::<Vec<_>>();
        let [
            "dk-accounts-1",
            repository,
            host,
            worker,
            reviewer,
            id,
            sha,
            run,
            attempt,
            artifact,
            created,
        ] = fields.as_slice()
        else {
            bail!("invalid release request")
        };
        let value = Self {
            rule: Rule {
                repository: repository.to_string(),
                host: host.to_string(),
                worker: worker.to_string(),
                reviewer: reviewer.to_string(),
            },
            id: id.to_string(),
            sha: sha.to_string(),
            run: run.parse()?,
            attempt: attempt.parse()?,
            artifact: artifact.to_string(),
            created: created.parse()?,
        };
        ensure!(value.encode()? == input, "noncanonical release request");
        Ok(value)
    }
    pub fn expires(&self) -> u64 {
        self.created.saturating_add(PENDING)
    }
    pub fn pending_at(&self, at: u64) -> bool {
        (self.created..self.expires()).contains(&at)
    }
    pub fn message(&self, decision: Decision, at: u64) -> Result<String> {
        ensure!(self.pending_at(at), "invalid decision time");
        Ok(format!(
            "devkey.deployment.v1\nreview-accounts-zip\n{BRANCH}\n{WORKFLOW}\n{}\n{}\n{at}",
            self.encode()?,
            decision.action()
        ))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Reject,
}
impl Decision {
    pub fn action(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }
}
pub struct Receipt {
    pub id: String,
    pub decision: Decision,
    pub at: u64,
    pub signature: Vec<u8>,
}
impl Receipt {
    pub fn encode(&self) -> Result<String> {
        ensure!(
            valid_id(&self.id) && (8..=72).contains(&self.signature.len()),
            "invalid release decision"
        );
        Ok(format!(
            "dk-decision-1:{}:{}:{}:{}",
            self.id,
            self.decision.action(),
            self.at,
            B64.encode(&self.signature)
        ))
    }
    pub fn parse(value: &str) -> Result<Self> {
        ensure!(value.len() <= 256, "oversized release decision");
        let fields = value.split(':').collect::<Vec<_>>();
        let ["dk-decision-1", id, action, at, sig] = fields.as_slice() else {
            bail!("invalid decision")
        };
        let decision = match *action {
            "approve" => Decision::Approve,
            "reject" => Decision::Reject,
            _ => bail!("unknown action"),
        };
        let row = Self {
            id: id.to_string(),
            decision,
            at: at.parse()?,
            signature: B64.decode(sig)?,
        };
        ensure!(row.encode()? == value, "noncanonical decision");
        Ok(row)
    }
}

/// Separate consent for one inactive version of a closed accounts Worker.
/// No account-wide role, inherited bindings, migrations, deployment or DNS.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub account: String,
    pub script: String,
    pub database: String,
    pub namespace: String,
}
impl Stage {
    pub fn validate(&self) -> Result<()> {
        let db = uuid::Uuid::parse_str(&self.database)?;
        let ns: u32 = self.namespace.parse()?;
        ensure!(
            hex(&self.account, 32)
                && hex(&self.script, 32)
                && self.account != self.script
                && !db.is_nil()
                && db.to_string() == self.database
                && ns > 0
                && ns.to_string() == self.namespace,
            "invalid staging scope"
        );
        Ok(())
    }
    pub fn encode(&self, req: &Request) -> Result<String> {
        self.validate()?;
        ensure!(req.attempt == 1, "first build required");
        let value = format!(
            "dk-stage-1:{}:{}:{}:{}:{}",
            self.account,
            self.script,
            self.database,
            self.namespace,
            req.encode()?
        );
        ensure!(value.len() <= LIMIT, "oversized request");
        Ok(value)
    }
    pub fn parse(text: &str) -> Result<(Self, Request)> {
        ensure!(text.len() <= LIMIT, "oversized request");
        let parts = text.splitn(6, ':').collect::<Vec<_>>();
        let ["dk-stage-1", account, script, database, namespace, value] = parts.as_slice() else {
            bail!("unexpected format")
        };
        let stage = Self {
            account: account.to_string(),
            script: script.to_string(),
            database: database.to_string(),
            namespace: namespace.to_string(),
        };
        let req = Request::parse(value)?;
        ensure!(stage.encode(&req)? == text, "unexpected scope");
        Ok((stage, req))
    }
    pub fn message(&self, request: &Request, decision: Decision, at: u64) -> Result<String> {
        ensure!(request.pending_at(at), "invalid decision time");
        Ok(format!(
            "devkey.deployment.v1\nstage-accounts-version\n{BRANCH}\n{WORKFLOW}\nindividual-workers-editor-120s\nclosed-no-traffic\n{}\n{}\n{at}",
            self.encode(request)?,
            decision.action()
        ))
    }
}
