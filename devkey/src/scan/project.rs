//! Read-only project review inspired by ShipKey 5f0f7d6 src/scanner.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! All traversal is relative to pinned directory descriptors, one component
//! at a time. Never spawn git, node, wrangler or a project script.
use super::*;
use anyhow::Context;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
};

mod draft;
mod git;
mod signals;
mod targets;
pub(in crate::scan) mod vault;

fn publish_private(output: &str, buf: &[u8]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    ensure!(buf.len() <= LIMIT, INVALID);
    let tmp = format!(".devkey-{}.tmp", devkey::random());
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| -> Result<()> {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(buf)?;
        file.sync_all()?;
        fs::hard_link(&tmp, output)?;
        Ok(())
    })();
    fs::remove_file(tmp)?;
    result?;
    File::open(".")?.sync_all()?;
    Ok(())
}

const INVALID: &str = "Project input unavailable, unsafe, changed, unsupported or over budget";
const SKIP: &[&str] = &[
    "node_modules",
    ".git",
    "dist",
    "build",
    ".next",
    ".turbo",
    ".cache",
    ".wrangler",
    ".vercel",
    ".venv",
    "vendor",
    "coverage",
    "target",
];
const FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOCTTY);
type Label = &'static str;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    #[serde(skip)]
    draft_fields: Option<BTreeSet<String>>,
    #[serde(skip)]
    targets: targets::Targets,
    env_files: Vec<Inventory>,
    #[serde(skip_serializing_if = "Option::is_none")]
    git: Option<git::Review>,
    workflow_files: usize,
    package_files: usize,
    wrangler_files: usize,
    workflow_references: BTreeMap<Label, usize>,
    unresolved_workflow_references: usize,
    providers: BTreeSet<Label>,
    hints: BTreeSet<Hint>,
    literal_count: usize,
    duplicate_count: usize,
    check_passed: bool,
    #[serde(skip)]
    entries: usize,
    #[serde(skip)]
    bytes: usize,
    #[serde(skip)]
    rows: usize,
}

#[derive(Serialize, Eq, PartialEq, Ord, PartialOrd)]
struct Hint {
    provider: Label,
    permission: Label,
    source: Label,
}

impl Project {
    fn inspect(&mut self, prefix: &str, name: &str, workflow: bool, buf: Input) -> Result<()> {
        self.bytes += buf.bytes.len();
        ensure!(self.bytes <= 4 * 1024 * 1024, INVALID);
        let text = std::str::from_utf8(&buf.bytes).ok().context(INVALID)?;
        let text = text.trim_start_matches('\u{feff}');
        if workflow {
            self.workflow_files += 1;
            self.workflow(text)?;
        } else if name == "package.json" {
            self.package_files += 1;
            let v: Value = serde_json::from_str(text).ok().context(INVALID)?;
            self.dependencies(&v)?;
        } else if name.starts_with("wrangler.") {
            self.wrangler_files += 1;
            self.wrangler(name, text, prefix.is_empty())?;
        } else {
            let (rows, keys) = parse(&buf.bytes).ok().context(INVALID)?;
            if let Some(fields) = self.draft_fields.as_mut() {
                if prefix.is_empty() && name == ".dev.vars" && self.targets.worker.is_some() {
                    self.targets
                        .bindings
                        .extend(keys.keys().map(|k| k.to_string()));
                }
                fields.extend(keys.into_keys().map(str::to_owned));
            }
            self.rows += rows.len();
            ensure!(self.rows <= 8192, INVALID);
            for row in &rows {
                self.providers.insert(row.provider);
                self.literal_count += usize::from(row.kind == Kind::Literal);
                self.duplicate_count += usize::from(row.duplicate_of.is_some());
            }
            let entry = Inventory {
                index: self.env_files.len() + 1,
                template: template(name),
                shared_read: buf.mode & 0o044 != 0,
                rows,
            };
            if let Some(git) = &mut self.git {
                git.record(&format!("{prefix}{name}"), &entry)?;
            }
            self.env_files.push(entry);
        }
        Ok(())
    }

    fn walk(
        &mut self,
        dir: &File,
        prefix: &str,
        depth: usize,
        github: bool,
        workflows: bool,
        device: u64,
    ) -> Result<()> {
        let meta = dir.metadata()?;
        ensure!(
            depth <= 16 && meta.uid() == crate::uid() && meta.dev() == device,
            INVALID
        );
        let mut names = Vec::new();
        for entry in Dir::read_from(dir)? {
            let e = entry?;
            let name = e.file_name().to_str()?;
            if matches!(name, "." | "..") {
                continue;
            }
            self.entries += 1;
            ensure!(self.entries <= 32768, INVALID);
            names.push(name.to_owned());
        }
        names.sort_unstable();
        if depth == 0 {
            ensure!(
                names.iter().any(|n| matches!(
                    n.as_str(),
                    ".git"
                        | "Cargo.toml"
                        | "package.json"
                        | "pyproject.toml"
                        | "go.mod"
                        | "wrangler.toml"
                        | "wrangler.json"
                        | "wrangler.jsonc"
                )),
                "Run in a project root with a supported manifest or .git"
            );
        }
        for n in names {
            let name = n.as_str();
            if SKIP.contains(&name) || (github && name != "workflows") {
                continue;
            }
            let workflow = workflows && (name.ends_with(".yaml") || name.ends_with(".yml"));
            let candidate = workflow
                || (!workflows
                    && (allowed_name(name)
                        || matches!(
                            name,
                            "package.json" | "wrangler.toml" | "wrangler.json" | "wrangler.jsonc"
                        )));
            let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
            let kind = FileType::from_raw_mode(stat.st_mode);
            if kind == FileType::Directory && !candidate {
                // Only GitHub workflows need a hidden directory. Other hidden
                // trees can contain unrelated private data or tool caches.
                let gh = depth == 0 && name == ".github";
                if (name.starts_with('.') && !gh) || workflows {
                    continue;
                }
                let child =
                    File::from(openat(dir, name, FLAGS | OFlags::DIRECTORY, Mode::empty())?);
                ensure!(child.metadata()?.ino() == stat.st_ino, INVALID);
                self.walk(
                    &child,
                    &format!("{prefix}{name}/"),
                    depth + 1,
                    gh,
                    github && name == "workflows",
                    device,
                )?;
                let after = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
                ensure!(
                    after.st_dev == stat.st_dev && after.st_ino == stat.st_ino,
                    INVALID
                );
            } else if candidate {
                ensure!(
                    kind == FileType::RegularFile
                        && self.workflow_files
                            + self.wrangler_files
                            + self.package_files
                            + self.env_files.len()
                            < 128,
                    INVALID
                );
                let file = File::from(openat(dir, name, FLAGS, Mode::empty())?);
                let m = file.metadata()?;
                ensure!(
                    m.is_file()
                        && m.dev() == device
                        && m.ino() == stat.st_ino
                        && m.uid() == crate::uid()
                        && m.nlink() == 1
                        && m.len() <= LIMIT as u64,
                    INVALID
                );
                let mut bytes = Zeroizing::new(Vec::with_capacity(m.len() as usize + 1));
                (&file).take(m.len() + 1).read_to_end(&mut bytes)?;
                let stamp = |m: &fs::Metadata| {
                    (
                        m.len(),
                        m.mtime(),
                        m.mtime_nsec(),
                        m.ctime(),
                        m.ctime_nsec(),
                        m.mode(),
                        m.nlink(),
                        m.uid(),
                    )
                };
                let after = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
                ensure!(
                    after.st_dev == stat.st_dev
                        && after.st_ino == stat.st_ino
                        && bytes.len() == m.len() as usize
                        && stamp(&file.metadata()?) == stamp(&m),
                    INVALID
                );
                self.inspect(
                    prefix,
                    name,
                    workflow,
                    Input {
                        bytes,
                        mode: m.mode() & 0o7777,
                    },
                )?;
            } else if (depth == 0 && name == ".github") || (github && name == "workflows") {
                bail!(INVALID)
            }
        }
        let after = dir.metadata()?;
        ensure!(
            (
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec()
            ) == (
                after.mtime(),
                after.mtime_nsec(),
                after.ctime(),
                after.ctime_nsec()
            ),
            INVALID
        );
        Ok(())
    }
}

pub(super) fn run(check: bool, draft: Option<(&str, &[String])>, git: bool) -> Result<()> {
    let root = File::open(".")?;
    let mut p = Project {
        git: git.then(git::Review::read).transpose()?,
        draft_fields: draft.map(|_| BTreeSet::new()),
        targets: targets::Targets::parse(draft.map_or(&[][..], |(_, args)| args))?,
        ..Default::default()
    };
    p.walk(&root, "", 0, false, false, root.metadata()?.dev())
        .map_err(|_| anyhow::anyhow!(INVALID))?;
    p.hints.retain(|h| p.providers.contains(h.provider));
    p.check_passed = p.git.as_ref().is_none_or(git::Review::complete)
        && p.literal_count == 0
        && p.duplicate_count == 0
        && p.unresolved_workflow_references == 0
        && p.env_files.iter().all(|f| !f.rows.is_empty())
        && (p.rows > 0 || !p.workflow_references.is_empty());
    if let Some((name, _)) = draft {
        return draft::publish(&p, name);
    }
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &p)?;
    writeln!(out)?;
    if check && !p.check_passed {
        bail!("project inventory requires review")
    }
    Ok(())
}
