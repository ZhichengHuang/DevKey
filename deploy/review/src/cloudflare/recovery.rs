//! Operator-initiated recovery after an interrupted stage. Only approach
//! tokens traceable to a signed, consumed review and a pre-mint checkpoint.
use super::{
    Api, Call, Cleanup, Stage, Upload, editor, exact_policy, hex, read_report, resource, valid_id,
};
use crate::state::SpentStage;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

// The global gate lock is released before any network or credential I/O.
// Hold this distinct, stable inode across all checkpoint replacements.
pub(crate) fn lock(dir: &Path, id: &str) -> Result<File> {
    ensure!(valid_id(id), "invalid review");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .mode(0o600)
        .open(dir.join(format!("{id}.stage.lock")))?;
    crate::private(&file.metadata()?, false)?;
    file.try_lock()?;
    Ok(file)
}

pub(crate) fn pending(dir: &Path, reviews: Vec<SpentStage>) -> Result<Value> {
    let mut pending = vec![];
    for review in reviews {
        let id = review.id;
        let report = read_report(dir, &id)?;
        if report
            .as_ref()
            .is_some_and(|r| matches!(r.cleanup, Cleanup::Confirmed) && r.upload != Upload::Unknown)
        {
            continue;
        }
        pending.push(json!({"id":id,"consumed":review.used,"tokenName":format!("devkey-stage-{id}"),"result":report}));
    }
    Ok(Value::Array(pending))
}

const PER_PAGE: u64 = 50;
const MAX_PAGES: u8 = 20;

// Require every page, including pages after an apparent match. A partial
// inventory or two tokens using the same name cannot authorize deletion.
fn candidate(api: &mut impl Api, name: &str, known: Option<&str>) -> Result<Option<String>> {
    let mut seen = HashSet::new();
    let mut candidate = None;
    let mut total = None;
    for page in 1..=MAX_PAGES {
        let data = api.call(Call::List(page))?;
        let info = &data["result_info"];
        let rows = data["result"].as_array().context("missing inventory")?;
        let count = info["total_count"].as_u64().context("missing total")?;
        let received = rows.len() as u64;
        ensure!(
            count <= PER_PAGE * u64::from(MAX_PAGES)
                && total.is_none_or(|n| n == count)
                && info["page"] == page
                && info["per_page"] == PER_PAGE
                && info["count"] == received
                && info
                    .get("total_pages")
                    .is_none_or(|v| v == count.div_ceil(PER_PAGE) || (count == 0 && v == 1))
                && received == count.saturating_sub(seen.len() as u64).min(PER_PAGE),
            "inconsistent inventory"
        );
        total = Some(count);
        for row in rows {
            let id = row["id"]
                .as_str()
                .filter(|v| hex(v))
                .context("invalid ID")?;
            let label = row["name"].as_str().context("invalid name")?;
            ensure!(seen.insert(id.to_owned()), "unstable inventory");
            if label == name {
                ensure!(
                    candidate.is_none() && known.is_none_or(|expected| expected == id),
                    "ambiguous token"
                );
                candidate = Some(id.to_owned());
            } else {
                ensure!(known != Some(id), "token renamed");
            }
        }
        if seen.len() as u64 == count {
            return Ok(candidate);
        }
    }
    anyhow::bail!("truncated inventory")
}

fn stamp(value: &str) -> Result<OffsetDateTime> {
    Ok(OffsetDateTime::parse(value, &Rfc3339)?)
}

pub(crate) fn inspect<C: Api>(
    dir: &Path,
    scope: &Stage,
    spent: &SpentStage,
    revoke: Option<&str>,
    connect: impl FnOnce() -> Result<C>,
) -> Result<Value> {
    scope.validate()?;
    let id = &spent.id;
    let mut report = read_report(dir, id)?.context("no issuance checkpoint")?;
    let expires = stamp(&report.expires_on)?;
    let until = u64::try_from(expires.unix_timestamp())?;
    ensure!(
        !matches!(report.cleanup, Cleanup::Confirmed)
            && report.recovered_at.is_none()
            && expires.nanosecond() == 0
            && (spent.used + 45..=spent.expires).contains(&until)
            && revoke
                .is_none_or(|v| hex(v) && report.token_id.as_deref().is_none_or(|old| old == v)),
        "wrong checkpoint or token"
    );
    let mut api = connect()?;
    let start = api.clock()?;
    ensure!(start >= spent.used, "clock rollback");
    let Some(child) = candidate(&mut api, &report.token_name, report.token_id.as_deref())? else {
        // Propagation delay, previous deletion or an expired token can all
        // look like absence. Never turn that observation into a receipt.
        ensure!(revoke.is_none(), "token not found");
        return Ok(json!({"id":id,"observation":"not-found","revoked":false}));
    };
    ensure!(revoke.is_none_or(|v| v == child), "wrong confirmation");
    let group = editor(&mut api)?;
    let detail = api.call(Call::Details(&child))?;
    let at = api.clock()?;
    let issued = stamp(
        detail["issued_on"]
            .as_str()
            .context("missing issuance time")?,
    )?;
    let issued_at = u64::try_from(issued.unix_timestamp())?;
    ensure!(
        (start..=start + 60).contains(&at)
            && detail["id"] == child
            && detail["name"] == report.token_name
            && stamp(detail["expires_on"].as_str().context("missing expiry")?)? == expires
            && issued_at + 10 >= spent.used
            && issued_at <= at + 10
            && issued < expires
            && until - issued_at <= 130
            && exact_policy(&detail["policies"], &group, &resource(scope)),
        "token identity mismatch"
    );
    let mut output = json!({"id":id,"observation":"matched","account":scope.account,"script":scope.script,
        "tokenName":report.token_name,"tokenId":child,"issuedAt":issued_at,"expiresOn":report.expires_on,
        "revoked":false});
    if revoke.is_some() {
        // Save an ID learned after a lost mint reply *before* DELETE.
        // Do not overwrite the independent upload outcome or re-arm a review.
        report.token_id = Some(child.clone());
        report.cleanup = Cleanup::Unknown;
        report.save(dir, id, false)?;
        let before = api.clock()?;
        ensure!((at..=start + 60).contains(&before), "stale verification");
        let response = api.call(Call::Delete(&child))?;
        if response.is_null() {
            report.cleanup = Cleanup::Absent;
            report.save(dir, id, false)?;
            anyhow::bail!("not confirmed");
        }
        ensure!(response["id"] == child, "deletion not acknowledged");
        let finished = api.clock()?;
        ensure!(finished >= before, "clock rollback");
        report.recovered_at = Some(finished);
        report.cleanup = Cleanup::Confirmed;
        report.save(dir, id, false)?;
        output["revoked"] = json!(true);
        output["recoveredAt"] = json!(finished);
    }
    Ok(output)
}

#[cfg(test)]
mod tests;
