//! Offline inventory of explicitly selected project files. Neither variable
//! names, user paths nor values are serializable parts of the report.
use anyhow::{Result, bail, ensure};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
};
use zeroize::Zeroizing;

mod project;
pub(super) use project::vault::run as vault;
mod providers;

const LIMIT: usize = 128 * 1024;
const MAX_ROWS: usize = 1024;
const USAGE: &str = "scan [--check] [--compare] FILE... (local .env or .dev.vars files only)";

fn allowed_name(name: &str) -> bool {
    name.len() <= 255
        && [".env", ".dev.vars"].iter().any(|base| {
            name == *base
                || name
                    .strip_prefix(base)
                    .and_then(|v| v.strip_prefix('.'))
                    .is_some_and(|v| {
                        !v.is_empty()
                            && v.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    })
        })
}
fn template(name: &str) -> bool {
    name.split('.').any(|v| matches!(v, "example" | "template"))
}

struct Input {
    bytes: Zeroizing<Vec<u8>>,
    mode: u32,
}
fn load(name: &str) -> std::io::Result<Input> {
    use std::io::{Error, ErrorKind};
    let invalid = || Error::from(ErrorKind::InvalidData);
    let metadata = |m: fs::Metadata| {
        if !m.is_file() || m.uid() != super::uid() || m.nlink() != 1 || m.len() > LIMIT as u64 {
            return Err(invalid());
        }
        Ok((
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
            m.mode(),
        ))
    };
    let before = metadata(fs::symlink_metadata(name)?)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(name)?;
    if metadata(file.metadata()?)? != before {
        return Err(invalid());
    }
    let mut buf = Zeroizing::new(Vec::with_capacity(before.2 as usize + 1));
    (&file).take(before.2 + 1).read_to_end(&mut buf)?;
    if buf.len() != before.2 as usize
        || metadata(file.metadata()?)? != before
        || metadata(fs::symlink_metadata(name)?)? != before
    {
        return Err(invalid());
    }
    Ok(Input {
        bytes: buf,
        mode: before.7 & 0o7777,
    })
}

#[derive(Serialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Empty,
    ReferenceLike,
    Literal,
}
fn classify(value: &str) -> Kind {
    if value.is_empty() {
        return Kind::Empty;
    }
    if let Some(path) = value.strip_prefix("op://") {
        let mut fields = 0;
        for field in path.split('/') {
            // The vault and item components emitted by vault refs/select
            // can contain interior ASCII spaces. Never allow trailing text
            // after the section or field to look like a reference.
            if field.is_empty()
                || field.trim() != field
                || matches!(field, "." | "..")
                || !field.bytes().all(|c| {
                    c.is_ascii_alphanumeric() || b"._-".contains(&c) || (fields < 2 && c == b' ')
                })
            {
                return Kind::Literal;
            }
            fields += 1;
        }
        if matches!(fields, 3 | 4) {
            return Kind::ReferenceLike;
        }
    }
    Kind::Literal
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    line: usize,
    provider: &'static str,
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicate_of: Option<usize>,
}
#[derive(Serialize)]
struct Inventory {
    index: usize,
    template: bool,
    #[serde(rename = "groupOrOtherReadBit")]
    shared_read: bool,
    rows: Vec<Row>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Difference {
    missing_template_lines: Vec<usize>,
    extra_local_lines: Vec<usize>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    files: Vec<Inventory>,
    difference: Option<Difference>,
    literal_count: usize,
    duplicate_count: usize,
    check_passed: bool,
}

// Return offsets and a borrowed value only. Unsupported syntax stops the
// entire scan. In particular a malformed multiline string must not produce
// apparent declarations from the interior of the value.
fn split_value(tail: &str) -> Option<(&str, usize)> {
    let line = tail.split_once('\n').map_or(tail, |p| p.0);
    let start = line.len() - line.trim_start_matches([' ', '\t']).len();
    let text = &tail[start..];
    if let Some(&quote @ (b'\'' | b'"')) = text.as_bytes().first() {
        let mut escaped = false;
        for (pos, &c) in text.as_bytes().iter().enumerate().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            if c == b'\\' && quote == b'"' {
                escaped = true;
                continue;
            }
            if c == quote {
                let end = start + pos + 1;
                let suffix = tail[end..].split('\n').next()?.trim();
                if !suffix.is_empty() && !suffix.starts_with('#') {
                    return None;
                }
                return Some((&text[1..pos], end));
            }
        }
        return None;
    }
    let stop = line
        .as_bytes()
        .windows(2)
        .position(|pair| pair[0].is_ascii_whitespace() && pair[1] == b'#')
        .unwrap_or(line.len());
    let value = line[..stop].trim_matches([' ', '\t', '\r']);
    if value.starts_with('`') || value.ends_with('\\') {
        return None;
    }
    Some((value, line.len()))
}

type Keys<'a> = HashMap<&'a str, usize>;
fn parse(bytes: &[u8]) -> std::result::Result<(Vec<Row>, Keys<'_>), usize> {
    parse_with(bytes, |_, _, _| {})
}

// Pass borrowed slices to the local reference checker. Never retain values
// in Row, serialized reports or an error, even for unsupported references.
fn parse_with<'a>(
    bytes: &'a [u8],
    mut visit: impl FnMut(usize, &'a str, &'a str),
) -> std::result::Result<(Vec<Row>, Keys<'a>), usize> {
    let text = std::str::from_utf8(bytes).map_err(|_| 0usize)?;
    let mut input = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\0')
        || text
            .as_bytes()
            .iter()
            .enumerate()
            .any(|(i, c)| *c == b'\r' && text.as_bytes().get(i + 1) != Some(&b'\n'))
    {
        return Err(0);
    }
    let mut number = 1;
    let mut keys = Keys::new();
    let mut rows = Vec::new();
    while !input.is_empty() {
        let raw = input.split('\n').next().unwrap();
        let line = raw.trim_start_matches([' ', '\t']);
        let mut end = raw.len();
        if !line.trim().is_empty() && !line.starts_with('#') {
            let (name, _) = line.split_once('=').ok_or(number)?;
            let name = name
                .strip_prefix("export")
                .filter(|s| s.starts_with([' ', '\t']))
                .unwrap_or(name)
                .trim_matches([' ', '\t']);
            if rows.len() >= MAX_ROWS
                || name.len() > 256
                || !name
                    .as_bytes()
                    .first()
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            {
                return Err(number);
            }
            let pos = raw.find('=').unwrap() + 1;
            let (value, len) = split_value(&input[pos..]).ok_or(number)?;
            let stop = pos + len;
            end = stop + input[stop..].find('\n').unwrap_or(input.len() - stop);
            visit(number, name, value);
            let previous = *keys.entry(name).or_insert(number);
            rows.push(Row {
                line: number,
                provider: providers::guess(name),
                kind: classify(value),
                duplicate_of: (previous != number).then_some(previous),
            });
        }
        let consumed = (end + 1).min(input.len());
        number += input.as_bytes()[..consumed]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        input = &input[consumed..];
    }
    Ok((rows, keys))
}

fn inventory(names: &[String], compare: bool) -> Result<Report> {
    ensure!(
        (1..=16).contains(&names.len())
            && names.iter().all(|v| allowed_name(v))
            && names.iter().collect::<HashSet<_>>().len() == names.len(),
        USAGE
    );
    ensure!(
        !compare || (names.len() == 2 && template(&names[0]) && !template(&names[1])),
        "expected one template followed by one local file"
    );
    let buffers = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            load(name).map_err(|_| {
                anyhow::anyhow!("input {} unavailable, unsafe, changed or too large", i + 1)
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut files = Vec::new();
    let mut keys = Vec::new();
    let mut literal_count = 0;
    let mut duplicate_count = 0;
    for (i, buf) in buffers.iter().enumerate() {
        let (rows, names_seen) = parse(&buf.bytes)
            .map_err(|line| anyhow::anyhow!("unsupported input {} at line {}", i + 1, line))?;
        literal_count += rows.iter().filter(|r| r.kind == Kind::Literal).count();
        duplicate_count += rows.iter().filter(|r| r.duplicate_of.is_some()).count();
        files.push(Inventory {
            index: i + 1,
            template: template(&names[i]),
            shared_read: buf.mode & 0o044 != 0,
            rows,
        });
        keys.push(names_seen);
    }
    let difference = compare.then(|| {
        let missing = |a: usize, b: usize| {
            let mut lines: Vec<_> = keys[a]
                .iter()
                .filter(|(key, _)| !keys[b].contains_key(*key))
                .map(|(_, v)| *v)
                .collect();
            lines.sort_unstable();
            lines
        };
        Difference {
            missing_template_lines: missing(0, 1),
            extra_local_lines: missing(1, 0),
        }
    });
    let check_passed = literal_count == 0
        && duplicate_count == 0
        && files.iter().all(|f| !f.rows.is_empty())
        && difference
            .as_ref()
            .is_none_or(|d| d.missing_template_lines.is_empty() && d.extra_local_lines.is_empty());
    Ok(Report {
        files,
        difference,
        literal_count,
        duplicate_count,
        check_passed,
    })
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let flag = |v: &[String], s: &str| v.first().is_some_and(|a| a == s);
    let check = flag(args, "--check");
    let args = &args[usize::from(check)..];
    if flag(args, "--project") {
        return match &args[1..] {
            [] => project::run(check, None, false),
            [flag] if flag == "--git" => project::run(check, None, true),
            [flag, name, extra @ ..] if flag == "--draft" && !check => {
                project::run(false, Some((name, extra)), false)
            }
            _ => bail!(
                "scan [--check] --project [--git] or scan --project --draft PROJECT [--github OWNER/REPO | --github-origin] [--github-source ENV] [(--worker NAME | --worker-env ENV NAME | --worker-env-at DIR ENV NAME) [--worker-pin CF_ACCOUNT SCRIPT_TAG]]..."
            ),
        };
    }
    let compare = flag(args, "--compare");
    let report = inventory(&args[usize::from(compare)..], compare)?;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &report)?;
    writeln!(out)?;
    if check && !report.check_passed {
        bail!("local inventory requires review")
    }
    Ok(())
}
