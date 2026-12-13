//! One private, fixed rule. The trusted operator owns the directory and
//! clock. A signature never authorizes a release against another rule.
use crate::{github::Origin, oidc};
use anyhow::{Context, Result, ensure};
use devkey_protocol::deployment::{
    APPROVED, BRANCH, Decision, Receipt, Request, Rule, Stage, WORKFLOW, decode_key, digest,
};
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gate {
    version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_repository_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receiver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stage: Option<Stage>,
    public: String,
    repository: String,
    host: String,
    worker: String,
    pub last: u64,
    rows: Vec<Row>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    request: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<Origin>,
    signed: Option<String>,
    used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    export_run: Option<u64>,
    cancelled: Option<u64>,
}
pub(crate) struct SpentStage {
    pub id: String,
    pub used: u64,
    pub expires: u64,
}
struct Check {
    request: Request,
    status: &'static str,
    expires: u64,
}
impl Gate {
    pub fn new(
        repository: &str,
        host: &str,
        worker: &str,
        public: String,
        at: u64,
    ) -> Result<Self> {
        let gate = Self {
            version: 1,
            github_repository_id: None,
            receiver: None,
            stage: None,
            public,
            repository: repository.into(),
            host: host.into(),
            worker: worker.into(),
            last: at,
            rows: Vec::new(),
        };
        gate.validate(at)?;
        Ok(gate)
    }
    pub fn require_github(mut self, id: u64) -> Result<Self> {
        ensure!(
            id > 0 && self.rows.is_empty() && self.version == 1,
            "cannot change gate"
        );
        self.version = 2;
        self.github_repository_id = Some(id);
        Ok(self)
    }
    pub fn require_oidc(mut self, receiver: &str) -> Result<Self> {
        ensure!(
            self.version == 2 && self.rows.is_empty(),
            "requires a new GitHub gate"
        );
        self.version = 3;
        self.receiver = Some(receiver.into());
        self.validate(self.last)?;
        Ok(self)
    }
    pub fn require_stage(mut self, scope: Stage) -> Result<Self> {
        ensure!(
            self.version == 3 && self.rows.is_empty(),
            "requires a fresh OIDC gate"
        );
        scope.validate()?;
        self.version = 4;
        self.stage = Some(scope);
        Ok(self)
    }
    pub fn stage(&self) -> Option<&Stage> {
        self.stage.as_ref()
    }
    fn present(&self, request: &Request) -> Result<String> {
        match &self.stage {
            Some(scope) => scope.encode(request),
            None => request.encode(),
        }
    }
    pub fn oidc(&self) -> bool {
        matches!(self.version, 3 | 4)
    }
    pub fn rule(&self) -> Rule {
        Rule {
            repository: self.repository.clone(),
            host: self.host.clone(),
            worker: self.worker.clone(),
            reviewer: digest(self.public.as_bytes()),
        }
    }
    pub fn validate(&self, at: u64) -> Result<()> {
        ensure!(
            matches!(
                (
                    self.version,
                    self.github_repository_id,
                    self.receiver.as_ref()
                ),
                (1, None, None) | (2, Some(1..), None) | (3 | 4, Some(1..), Some(_))
            ) && (self.version == 4) == self.stage.is_some()
                && self.last <= at
                && self.rows.len() <= 4096,
            "unsupported gate, state limit or clock rollback"
        );
        self.rule().validate()?;
        if let Some(scope) = &self.stage {
            scope.validate()?;
        }
        if let Some(receiver) = &self.receiver {
            ensure!(receiver != &self.host, "dedicated callback host required");
            Rule {
                host: receiver.clone(),
                ..self.rule()
            }
            .validate()?;
        }
        self.key()?;
        let mut ids = std::collections::HashSet::new();
        for row in &self.rows {
            let request = Request::parse(&row.request)?;
            ensure!(
                request.rule == self.rule()
                    && request.created <= self.last
                    && self.github_repository_id == row.origin.as_ref().map(|v| v.repository_id)
                    && row.export_run.is_some() == (self.oidc() && row.used.is_some())
                    && row.export_run.is_none_or(|id| id > 0 && id != request.run)
                    && ids.insert(request.id),
                "inconsistent history"
            );
        }
        Ok(())
    }
    fn key(&self) -> Result<VerifyingKey> {
        Ok(VerifyingKey::from_sec1_bytes(&decode_key(&self.public)?)?)
    }
    fn verify(&self, request: &Request, value: &str, at: u64) -> Result<Receipt> {
        let receipt = Receipt::parse(value)?;
        ensure!(
            receipt.id == request.id && receipt.at <= at && request.rule == self.rule(),
            "wrong request or clock"
        );
        let msg = match &self.stage {
            Some(scope) => scope.message(request, receipt.decision, receipt.at)?,
            None => request.message(receipt.decision, receipt.at)?,
        };
        self.key()?
            .verify(msg.as_bytes(), &Signature::from_der(&receipt.signature)?)?;
        Ok(receipt)
    }
    fn check(&self, row: &Row, at: u64) -> Result<Check> {
        let request = Request::parse(&row.request)?;
        ensure!(
            request.rule == self.rule() && request.created <= at,
            "wrong rule or clock"
        );
        let mut expires = request.expires();
        let mut status = "pending";
        if let Some(encoded) = &row.signed {
            let receipt = self.verify(&request, encoded, at)?;
            match receipt.decision {
                Decision::Reject => status = "rejected",
                Decision::Approve => {
                    expires = expires.min(receipt.at + APPROVED);
                    status = "approved";
                    if let Some(used) = row.used {
                        ensure!(
                            used >= receipt.at && used < expires && used <= at,
                            "bad usage time"
                        );
                        status = "used";
                    }
                }
            }
        }
        ensure!(row.used.is_none() || status == "used", "unexpected use");
        if let Some(cancelled) = row.cancelled {
            ensure!(
                matches!(status, "pending" | "approved")
                    && (request.created..expires).contains(&cancelled)
                    && cancelled <= at,
                "bad cancellation"
            );
            status = "cancelled";
        } else if matches!(status, "pending" | "approved") && at >= expires {
            status = "lapsed";
        }
        Ok(Check {
            request,
            status,
            expires,
        })
    }
    fn index(&self, id: &str) -> Result<usize> {
        self.rows
            .iter()
            .position(|row| Request::parse(&row.request).is_ok_and(|r| r.id == id))
            .context("unknown review")
    }
    #[cfg(test)]
    pub fn request(&mut self, request: Request) -> Result<String> {
        self.add(request, None)
    }
    pub fn add(&mut self, request: Request, origin: Option<Origin>) -> Result<String> {
        ensure!(
            self.github_repository_id == origin.as_ref().map(|v| v.repository_id)
                && origin
                    .as_ref()
                    .is_none_or(|v| v.valid_at(self.last) && request.attempt == 1),
            "source mismatch"
        );
        ensure!(self.rows.len() < 4096, "history full");
        let value = self.present(&request)?;
        ensure!(
            request.created == self.last && request.rule == self.rule(),
            "invalid request"
        );
        let mut waiting = 0;
        for row in &self.rows {
            let other = Request::parse(&row.request)?;
            ensure!(other.id != request.id, "duplicate ID");
            if other.sha == request.sha || other.expires() > self.last {
                let checked = self.check(row, self.last)?;
                let active = matches!(checked.status, "pending" | "approved");
                ensure!(
                    other.sha != request.sha || (!active && checked.status != "rejected"),
                    "commit already pending, approved or rejected"
                );
                waiting += usize::from(active);
            }
        }
        ensure!(waiting < 5, "too many open requests");
        self.rows.push(Row {
            request: request.encode()?,
            origin,
            signed: None,
            used: None,
            export_run: None,
            cancelled: None,
        });
        Ok(value)
    }
    pub fn record(&mut self, value: String) -> Result<String> {
        let id = Receipt::parse(&value)?.id;
        let i = self.index(&id)?;
        let current = self.check(&self.rows[i], self.last)?;
        ensure!(current.status == "pending", "not pending");
        let receipt = self.verify(&current.request, &value, self.last)?;
        ensure!(
            receipt.decision == Decision::Reject || self.last < receipt.at + APPROVED,
            "approval expired"
        );
        self.rows[i].signed = Some(value);
        Ok(id)
    }
    pub fn cancel(&mut self, id: &str) -> Result<()> {
        let i = self.index(id)?;
        let current = self.check(&self.rows[i], self.last)?;
        ensure!(matches!(current.status, "pending" | "approved"), "not open");
        self.rows[i].cancelled = Some(self.last);
        Ok(())
    }
    pub fn target(&self, id: &str, run: u64, archive_hash: &str) -> Result<oidc::Target> {
        let row = &self.rows[self.index(id)?];
        let checked = self.check(row, self.last)?;
        let origin = row.origin.as_ref().context("no origin")?;
        ensure!(
            self.oidc()
                && checked.status == "approved"
                && checked.request.run == run
                && origin.archive_sha256 == archive_hash
                && origin.valid_at(self.last),
            "no live approval"
        );
        let hash = digest(
            format!(
                "{}\n{}\n{}",
                self.present(&checked.request)?,
                row.signed.as_ref().context("no decision")?,
                serde_json::to_string(origin)?
            )
            .as_bytes(),
        );
        Ok(oidc::Target {
            repository: self.repository.clone(),
            repository_id: origin.repository_id,
            receiver: self.receiver.clone().context("missing receiver")?,
            sha: checked.request.sha,
            build_run: run,
            review_hash: hash,
            expires: checked.expires.min(origin.expires),
        })
    }
    pub fn consume(&mut self, id: &str, expected: &Build) -> Result<()> {
        self.consume_with(id, expected, None)
    }
    pub fn consume_with(
        &mut self,
        id: &str,
        expected: &Build,
        proof: Option<&oidc::Proof>,
    ) -> Result<()> {
        ensure!(self.oidc() == proof.is_some(), "wrong export mode");
        let run = if let Some(proof) = proof {
            let origin = expected.origin.as_ref().context("no source")?;
            Some(proof.run(
                &self.target(id, expected.run, &origin.archive_sha256)?,
                self.last,
            )?)
        } else {
            None
        };
        let i = self.index(id)?;
        let checked = self.check(&self.rows[i], self.last)?;
        let r = checked.request;
        ensure!(
            checked.status == "approved"
                && r.sha == expected.sha
                && r.run == expected.run
                && r.attempt == expected.attempt
                && r.artifact == expected.artifact
                && self.rows[i].origin == expected.origin
                && self.github_repository_id == expected.origin.as_ref().map(|v| v.repository_id)
                && expected
                    .origin
                    .as_ref()
                    .is_none_or(|v| v.valid_at(self.last)),
            "no matching live approval"
        );
        self.rows[i].export_run = run;
        self.rows[i].used = Some(self.last);
        Ok(())
    }
    fn spent_stage(&self, row: &Row) -> Result<SpentStage> {
        ensure!(self.stage.is_some(), "stage directory required");
        let checked = self.check(row, self.last)?;
        ensure!(
            checked.status == "used" && row.export_run.is_some(),
            "unspent approval"
        );
        let origin = row.origin.as_ref().context("missing origin")?;
        Ok(SpentStage {
            id: checked.request.id,
            used: row.used.context("not used")?,
            expires: checked.expires.min(origin.expires),
        })
    }
    pub fn spent(&self, id: &str) -> Result<SpentStage> {
        self.spent_stage(&self.rows[self.index(id)?])
    }
    pub fn staged(&self) -> Result<Vec<SpentStage>> {
        ensure!(self.stage.is_some(), "stage directory required");
        self.rows
            .iter()
            .filter(|row| row.used.is_some())
            .map(|row| self.spent_stage(row))
            .collect()
    }
    pub fn open_reviews(&self) -> Result<Vec<Value>> {
        let mut open = Vec::new();
        for row in &self.rows {
            if Request::parse(&row.request)?.expires() <= self.last {
                continue;
            }
            let checked = self.check(row, self.last)?;
            if matches!(checked.status, "pending" | "approved") {
                let mut value = self.view(&checked.request.id)?;
                if checked.status == "pending" {
                    value["request"] = json!(self.present(&checked.request)?);
                }
                open.push(value);
            }
        }
        Ok(open)
    }
    pub fn view(&self, id: &str) -> Result<Value> {
        let row = &self.rows[self.index(id)?];
        let Check {
            request: r,
            status,
            expires,
        } = self.check(row, self.last)?;
        let expiry = OffsetDateTime::from_unix_timestamp(expires.try_into()?)?.format(&Rfc3339)?;
        let mut view = json!({"id":r.id,"repository":r.rule.repository,"sha":r.sha,"workflow":WORKFLOW,"ref":BRANCH,
        "status":status,"ruleCurrent":true,"expiresAt":expiry,"run":r.run,"attempt":r.attempt,
        "artifactSha256":r.artifact,"host":r.rule.host,"worker":r.rule.worker,"reviewer":r.rule.reviewer,
        "created":r.created,"consumed":row.used,"cancelled":row.cancelled,"offlineReviewOnly":true});
        if let Some(source) = &row.origin {
            view["githubAtRequest"] = json!(source);
        }
        if let Some(receiver) = &self.receiver {
            view["offlineReviewOnly"] = json!(false);
            view["oidc"] =
                json!({"receiver":receiver,"workflow":oidc::WORKFLOW,"exportRun":row.export_run});
        }
        if let Some(scope) = &self.stage {
            view["stage"] = json!(scope);
            view["action"] = json!("stage-accounts-version");
            view["tokenName"] = json!(format!("devkey-stage-{id}"));
        }
        Ok(view)
    }
}

#[derive(Clone)]
pub struct Build {
    pub sha: String,
    pub run: u64,
    pub attempt: u32,
    pub artifact: String,
    pub origin: Option<Origin>,
}

#[cfg(test)]
mod tests;
