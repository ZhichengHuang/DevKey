//! Bounded transport for independent offline release requests. No signature
//! is defined over an inbox. The checksum only catches copying mistakes.
use super::{LIMIT, Request, Stage, digest};
use anyhow::{Result, ensure};

pub const MAX: usize = 8;
const PREFIX: &str = "dk-review-list-1";

pub fn item(line: &str) -> Result<(Request, Option<Stage>)> {
    if line.starts_with("dk-stage-1:") {
        let (stage, request) = Stage::parse(line)?;
        Ok((request, Some(stage)))
    } else {
        Ok((Request::parse(line)?, None))
    }
}

fn checked<'a>(
    lines: impl Iterator<Item = &'a str>,
    at: u64,
) -> Result<Vec<(Request, Option<Stage>)>> {
    let mut rows: Vec<(Request, Option<Stage>)> = Vec::new();
    for line in lines {
        ensure!(rows.len() < MAX, "too many requests");
        let (r, stage) = item(line)?;
        ensure!(r.pending_at(at), "outside review window");
        for (other, scope) in &rows {
            ensure!(
                r.id != other.id && r.rule.reviewer == other.rule.reviewer,
                "duplicate request or mixed reviewers"
            );
            if r.rule.host == other.rule.host {
                ensure!(
                    r.rule == other.rule && stage == *scope && r.sha != other.sha,
                    "ambiguous site or commit"
                );
            }
        }
        rows.push((r, stage));
    }
    ensure!(!rows.is_empty(), "empty list");
    Ok(rows)
}

fn header(count: usize, body: &str) -> String {
    format!("{PREFIX}:{count}:{}", digest(body.as_bytes()))
}

pub fn encode(lines: &[String], at: u64) -> Result<String> {
    let rows = checked(lines.iter().map(String::as_str), at)?;
    let body = lines.join("\n");
    Ok(format!("{}\n{body}", header(rows.len(), &body)))
}

pub fn parse(text: &str, at: u64) -> Result<Vec<(Request, Option<Stage>)>> {
    ensure!(text.len() <= 100 + (LIMIT + 1) * MAX, "oversized list");
    let Some((first, body)) = text.strip_suffix('\n').unwrap_or(text).split_once('\n') else {
        anyhow::bail!("missing list header")
    };
    let rows = checked(body.split('\n'), at)?;
    ensure!(header(rows.len(), body) == first, "mismatched list");
    Ok(rows)
}
