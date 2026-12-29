//! Fill empty or missing references, or explicitly refresh a known mapping. The original file
//! stays intact in a private recovery directory until the operator retires it.
use super::*;
use crate::scan::project::vault::exchange::{COPY, Locations, inode, read};
use sha2::{Digest, Sha256};
use std::path::Path;

const FAIL: &str = "Pull merge not confirmed. Check the exact target, unique fields, optional field or template selection and digest, shipkey.json and (for --refresh-refs) private shipkey.previous.json, 0600 file and separate 0700 recovery directory. For .envrc use --refresh-refs with every original export and --from PRIMARY. Inspect both files before retrying.";

struct Change {
    bytes: Zeroizing<Vec<u8>>,
    filled: Vec<usize>,
    refreshed: Vec<usize>,
    added: Vec<usize>,
    conflicts: Vec<usize>,
    matched: usize,
}

struct Selection<'a> {
    template: Option<&'a str>,
    fields: Vec<String>,
    positions: Vec<usize>,
    previous: Option<Previous>,
}

// A refresh can replace only exact references rendered from an independently
// supplied prior configuration. Never infer old locations from local values.
pub(super) struct Previous {
    config: Value,
    refs: BTreeMap<String, String>,
}

impl Previous {
    pub(super) fn read() -> Result<Value> {
        let input = load("shipkey.previous.json")?;
        ensure!(input.mode == 0o600, FAIL);
        let config = draft::existing(&input.bytes)?;
        ensure!(Backend::read(&config)? == Backend::Op, FAIL);
        Ok(config)
    }

    fn for_fields(current: &Value, env: &str, fields: &[String]) -> Result<Self> {
        let config = Self::read()?;
        ensure!(config["project"] == current["project"], FAIL);
        let old = plan(&config, Backend::Op, env)?;
        let mut refs = BTreeMap::new();
        parse_with(&old.bytes, |_, key, value| {
            if fields
                .binary_search_by(|name| name.as_str().cmp(key))
                .is_ok()
            {
                refs.insert(key.to_owned(), value.to_owned());
            }
        })
        .ok()
        .context(FAIL)?;
        ensure!(refs.len() == fields.len(), FAIL);
        Ok(Self { config, refs })
    }
}

impl<'a> Selection<'a> {
    fn load(
        template: Option<&'a str>,
        mut fields: Vec<String>,
        expected: &Plan<'_>,
    ) -> Result<Self> {
        fields.sort();
        // Use the same static export restrictions as a new paired pull.
        envrc::script(expected, &fields)?;
        let positions = expected
            .assignments
            .keys()
            .enumerate()
            .filter_map(|(i, key)| {
                fields
                    .binary_search_by(|v| v.as_str().cmp(key))
                    .is_ok()
                    .then_some(i + 1)
            })
            .collect::<Vec<_>>();
        ensure!(positions.len() == fields.len(), FAIL);
        Ok(Self {
            template,
            fields,
            positions,
            previous: None,
        })
    }

    fn current(&self, env: &str) -> bool {
        self.previous
            .as_ref()
            .is_none_or(|p| Previous::read().is_ok_and(|config| p.config == config))
            && self.template.is_none_or(|name| {
                review::template_fields(env, name).is_ok_and(|v| v == self.fields)
            })
    }

    // Public review digest binds the layout and planned effects, never a
    // hash of possible secret values from the user's file or template.
    fn digest(
        &self,
        env: &str,
        file: &str,
        primary: &str,
        expected: &Plan<'_>,
        change: &Change,
        from_cli: bool,
    ) -> Result<String> {
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&json!([
            if self.template.is_some() {
                "devkey.pull.merge.selection.v1"
            } else {
                "devkey.pull.merge.fields.v1"
            },
            env,
            file,
            primary,
            self.template,
            from_cli,
            self.positions,
            change.filled,
            change.added
        ]))?);
        if let Some(previous) = &self.previous {
            hash.update(serde_json::to_vec(&json!([
                "devkey.pull.refresh.v1",
                previous.refs,
                change.refreshed
            ]))?);
        }
        if file == envrc::FILE {
            // The shell renderer is independent of the primary's quoting.
            hash.update(b"devkey.pull.envrc.v1\0");
            hash.update(Sha256::digest(change.bytes.as_slice()));
        }
        hash.update(expected.bytes.as_slice());
        Ok(format!("{:x}", hash.finalize()))
    }
}

fn prepare(
    source: &[u8],
    expected: &Plan<'_>,
    selection: Option<&Selection<'_>>,
) -> Result<Change> {
    // Borrow exact reference strings from the normal pull renderer.
    let mut refs = BTreeMap::new();
    parse_with(&expected.bytes, |_, key, value| {
        refs.insert(key, value);
    })
    .ok()
    .context(FAIL)?;
    ensure!(refs.len() == expected.assignments.len(), FAIL);
    // Preserve the full inventory numbering, even for sparse selections.
    let mut positions = Vec::new();
    let mut position = 0;
    refs.retain(|_, _| {
        position += 1;
        let keep = selection.is_none_or(|s| s.positions.binary_search(&position).is_ok());
        if keep {
            positions.push(position);
        }
        keep
    });
    let mut existing = BTreeMap::new();
    let mut folded = BTreeSet::new();
    let mut unique = true;
    parse_with(source, |line, key, value| {
        unique &= folded.insert(key.to_ascii_lowercase());
        existing.insert(key, (line, value));
    })
    .ok()
    .context(FAIL)?;
    ensure!(unique, FAIL);
    let mut change = Change {
        bytes: Zeroizing::new(Vec::with_capacity(source.len() + expected.bytes.len())),
        filled: Vec::new(),
        refreshed: Vec::new(),
        added: Vec::new(),
        conflicts: Vec::new(),
        matched: 0,
    };
    let previous = selection.and_then(|s| s.previous.as_ref());
    let mut fill = BTreeMap::new();
    let mut append = Vec::new();
    for (position, (&key, &reference)) in positions.into_iter().zip(&refs) {
        match existing.get(key).copied() {
            Some((_, value)) if value == reference => change.matched += 1,
            Some((line, value))
                if previous
                    .and_then(|p| p.refs.get(key))
                    .is_some_and(|v| v == value) =>
            {
                change.refreshed.push(position);
                fill.insert(line, (reference, Some(value)));
            }
            _ if previous.is_some() => change.conflicts.push(position),
            Some((line, "")) => {
                change.filled.push(position);
                fill.insert(line, (reference, None));
            }
            None if !folded.contains(&key.to_ascii_lowercase()) => {
                change.added.push(position);
                append.push((key, reference));
            }
            _ => change.conflicts.push(position),
        }
    }
    if !change.conflicts.is_empty() {
        return Ok(change);
    }
    ensure!(existing.len() + append.len() <= MAX_ROWS, FAIL);
    let output = &mut *change.bytes;
    let mut ending = "\n";
    for (index, line) in std::str::from_utf8(source)?
        .split_inclusive('\n')
        .enumerate()
    {
        if line.ends_with('\n') {
            ending = if line.ends_with("\r\n") { "\r\n" } else { "\n" };
        }
        let Some((reference, old)) = fill.remove(&(index + 1)) else {
            output.extend_from_slice(line.as_bytes());
            continue;
        };
        let (prefix, tail) = line.split_once('=').context(FAIL)?;
        let token = tail.trim_start_matches([' ', '\t']);
        if let Some(old) = old {
            // Both old and new locations come from the strict renderer.
            // Locate only the assignment token, even if comments repeat it.
            let before = &tail[..tail.len() - token.len()];
            let quote = token.chars().next().filter(|q| matches!(q, '\'' | '"'));
            let (wrapper, after) = if let Some(q) = quote {
                let end = token
                    .strip_prefix(q)
                    .and_then(|s| s.strip_prefix(old))
                    .and_then(|s| s.strip_prefix(q))
                    .context(FAIL)?;
                (q, end)
            } else {
                ('"', token.strip_prefix(old).context(FAIL)?)
            };
            write!(
                output,
                "{prefix}={before}{wrapper}{reference}{wrapper}{after}"
            )?;
            continue;
        }
        // Preserve spaces before an inline comment, including the separator
        // after '=' in an unquoted empty assignment.
        let (before, after) = if token.starts_with("\"\"") || token.starts_with("''") {
            (&tail[..tail.len() - token.len()], &token[2..])
        } else {
            ("", tail)
        };
        write!(output, "{prefix}={before}\"{reference}\"{after}")?;
    }
    ensure!(fill.is_empty(), FAIL);
    for (key, value) in append {
        if !output.is_empty()
            && !output.ends_with(b"\n")
            && output.as_slice() != "\u{feff}".as_bytes()
        {
            output.extend_from_slice(ending.as_bytes());
        }
        write!(output, "{key}=\"{value}\"{ending}")?;
    }
    ensure!(output.len() <= LIMIT, FAIL);
    // Parse the result independently. No change may hide another field or
    // alter the value of an assignment outside the configured set.
    let mut valid = true;
    let (rows, keys) = parse_with(output, |_, key, value| {
        valid &= refs
            .get(key)
            .copied()
            .or_else(|| existing.get(key).map(|v| v.1))
            == Some(value);
    })
    .ok()
    .context(FAIL)?;
    ensure!(
        valid && rows.len() == keys.len() && keys.len() == existing.len() + change.added.len(),
        FAIL
    );
    Ok(change)
}

// Never parse, splice or evaluate an existing shell program. Only a complete
// canonical export list from the previous mapping can be exchanged.
fn prepare_envrc(
    source: &[u8],
    env: &str,
    expected: &Plan<'_>,
    selected: &Selection<'_>,
) -> Result<Change> {
    let previous = selected.previous.as_ref().context(FAIL)?;
    let old = plan(&previous.config, Backend::Op, env)?;
    let original = envrc::script(&old, &selected.fields)?;
    ensure!(source == original, FAIL);
    let bytes = Zeroizing::new(envrc::script(expected, &selected.fields)?);
    // Both renderers emit a fixed header then one row per selected field
    // in key order. Preserve current inventory positions for sparse lists.
    let before = std::str::from_utf8(&original)?.lines().skip(1);
    let after = std::str::from_utf8(&bytes)?.lines().skip(1);
    let mut refreshed = Vec::new();
    let mut matched = 0;
    for ((a, b), &index) in before.zip(after).zip(&selected.positions) {
        if a == b {
            matched += 1;
        } else {
            refreshed.push(index);
        }
    }
    ensure!(refreshed.len() + matched == selected.fields.len(), FAIL);
    Ok(Change {
        bytes,
        refreshed,
        matched,
        filled: vec![],
        added: vec![],
        conflicts: vec![],
    })
}

fn process(action: &str, env: &str, file: &str, args: &[String]) -> Result<(Value, bool)> {
    let primary = target(env)?;
    let (config, backend) = active()?;
    ensure!(backend == Backend::Op, FAIL);
    let expected = plan(&config, backend, env)?;
    let undo = action == "pull-undo";
    let check = action == "pull-merge-check";
    let inspect = action == "pull-merge-plan";
    let (args, from_cli) = match args {
        [args @ .., flag] if !undo && !check && flag == "--shipkey-list" => (args, true),
        _ => (args, false),
    };
    // An existing .dev.vars can follow a non-Worker primary. A generated
    // .envrc can follow either kind. Never derive a second write implicitly.
    let (args, companion) = match args {
        [args @ .., flag, source] if flag == "--from" => {
            ensure!(
                *source == primary
                    && (file == envrc::FILE
                        || (file == ".dev.vars" && primary.starts_with(".env."))),
                FAIL
            );
            (args, true)
        }
        _ => {
            ensure!(primary == file, FAIL);
            (args, false)
        }
    };
    let (recovery, choice) = if inspect {
        (None, args)
    } else {
        let (dir, rest) = args.split_first().context(FAIL)?;
        ensure!(!dir.starts_with("--"), FAIL);
        (Some(Path::new(dir)), rest)
    };
    // Keep the legacy unfiltered and template grammars. A selected write
    // always needs its own review digest, even when every field was named.
    let apply = action == "pull-merge";
    let (selection, pin) = match choice {
        [] => (None, None),
        [flag, file, rest @ ..] if flag == "--template" => {
            let pin = match rest {
                [pin] if apply => Some(pin),
                [] if !apply => None,
                _ => bail!(FAIL),
            };
            let fields = review::template_fields(env, file)?;
            (Some(Selection::load(Some(file), fields, &expected)?), pin)
        }
        [flag, rest @ ..] if flag == "--fields" || flag == "--refresh-refs" => {
            let (fields, pin) = match rest {
                [fields @ .., option, pin] if apply && option == "--sha256" => (fields, Some(pin)),
                fields if !apply => (fields, None),
                _ => bail!(FAIL),
            };
            let mut selected = Selection::load(None, fields.to_vec(), &expected)?;
            if flag == "--refresh-refs" {
                selected.previous = Some(Previous::for_fields(&config, env, &selected.fields)?);
            }
            (Some(selected), pin)
        }
        _ => bail!(FAIL),
    };
    if file == envrc::FILE {
        ensure!(
            selection.as_ref().is_some_and(|s| s.previous.is_some()),
            FAIL
        );
    }
    let inventory = if undo || check {
        None
    } else {
        Some(review::read_inventory(
            &config, backend, env, &expected, from_cli,
        )?)
    };
    let exact = inventory
        .as_ref()
        .is_none_or(|list| list.unmatched.is_empty() && list.report["additionalEntries"] == 0);
    // Validate every selected reference, even if the primary already
    // contained unrelated local assignments. Never copy those assignments.
    // The recovery operation affects only the companion and must still work
    // after the primary has been moved or edited.
    let source = if companion && !check && !undo {
        let input = load(&primary)?;
        ensure!(input.mode == 0o600, FAIL);
        let main = prepare(&input.bytes, &expected, selection.as_ref())?;
        ensure!(
            main.matched
                == selection
                    .as_ref()
                    .map_or(expected.assignments.len(), |s| s.fields.len()),
            FAIL
        );
        Some(input.bytes)
    } else {
        None
    };
    let unchanged = || {
        target(env).is_ok_and(|s| s == primary)
            && active().is_ok_and(|v| v.0 == config)
            && selection.as_ref().is_none_or(|s| s.current(env))
            && source.as_ref().is_none_or(|bytes| {
                load(&primary).is_ok_and(|input| input.mode == 0o600 && input.bytes == *bytes)
            })
    };
    ensure!(unchanged(), FAIL);
    let paths = recovery
        .map(|dir| Locations::open(Path::new("."), dir, file))
        .transpose()?;
    let original = if let Some(p) = &paths {
        p.project.try_lock()?;
        p.recovery.try_lock()?;
        p.contents(check || undo)?;
        if check || undo {
            read(&p.recovery, COPY)?
        } else {
            read(&p.project, file)?
        }
    } else {
        let input = load(file)?;
        ensure!(input.mode == 0o600, FAIL);
        input.bytes
    };
    let change = if file == envrc::FILE {
        prepare_envrc(&original, env, &expected, selection.as_ref().context(FAIL)?)?
    } else {
        prepare(&original, &expected, selection.as_ref())?
    };
    let applicable = exact && change.conflicts.is_empty() && change.bytes != original;
    let digest = if let Some(s) = &selection
        && !check
        && !undo
        && applicable
    {
        let digest = s.digest(env, file, &primary, &expected, &change, from_cli)?;
        ensure!(inspect || pin == Some(&digest), FAIL);
        Some(digest)
    } else {
        None
    };
    // A spent, swapped or edited recovery file is not a trusted source
    // even for a positional report. Verify before exposing any counts.
    ensure!(!(undo || check) || applicable, FAIL);
    if let Some(p) = &paths {
        if applicable {
            let mut hash = Sha256::new();
            hash.update(serde_json::to_vec(&json!([
                if companion {
                    "devkey.pull.companion.v1"
                } else {
                    "devkey.pull.merge.v1"
                },
                inode(&p.project)?,
                inode(&p.recovery)?,
                file,
                env,
                config
            ]))?);
            if file == envrc::FILE {
                hash.update(serde_json::to_vec(&json!([
                    "devkey.pull.envrc.recovery.v1",
                    primary
                ]))?);
            }
            if let Some(s) = &selection {
                if let Some(previous) = &s.previous {
                    hash.update(serde_json::to_vec(&json!([
                        "devkey.pull.refresh.recovery.v1",
                        previous.config
                    ]))?);
                }
                // Preserve legacy recovery records and distinguish templates
                // even when the resulting bytes happen to be identical.
                hash.update(serde_json::to_vec(&json!([
                    if s.template.is_some() {
                        "devkey.pull.merge.template.v1"
                    } else {
                        "devkey.pull.merge.fields.recovery.v1"
                    },
                    s.template,
                    s.positions
                ]))?);
            }
            hash.update(Sha256::digest(original.as_slice()));
            hash.update(Sha256::digest(change.bytes.as_slice()));
            let seal = hash.finalize();
            ensure!(unchanged(), FAIL);
            if check || undo {
                p.verify(&change.bytes, &original, &seal)?;
                if undo {
                    p.exchange(true, &change.bytes, &original, &seal, unchanged)?;
                }
            } else {
                p.exchange(false, &original, &change.bytes, &seal, unchanged)?;
            }
        }
    } else {
        let current = load(file)?;
        ensure!(current.mode == 0o600 && current.bytes == original, FAIL);
    }
    ensure!(unchanged(), FAIL);
    let mut report = json!({"target":file,"inventory":inventory.map(|v|v.report),"ready":applicable,
        "fillPositions":change.filled,"appendPositions":change.added,"conflictPositions":change.conflicts,
        "matchedReferences":change.matched,"changed":applicable && !inspect && !check,
        "checked":applicable && check,"restored":applicable && undo,
        "vaultAccessed":false,"valuesVerified":false});
    if let Some(s) = selection {
        report["selectedPositions"] = json!(s.positions);
        if s.previous.is_some() {
            report["refreshPositions"] = json!(change.refreshed);
        }
        if let Some(digest) = digest {
            report["selectionSha256"] = json!(digest);
        }
    }
    if file == envrc::FILE {
        report["referencesOnly"] = json!(true);
        report["direnvInvoked"] = json!(false);
    }
    if companion {
        report["companionOf"] = json!(primary);
        report["primaryChecked"] = json!(source.is_some());
    }
    Ok((report, applicable))
}

pub(in crate::scan::project::vault) fn run(
    action: &str,
    env: &str,
    file: &str,
    args: &[String],
) -> Result<()> {
    let (report, ok) = process(action, env, file, args).map_err(|_| anyhow::anyhow!(FAIL))?;
    println!("{report}");
    ensure!(
        ok,
        "No applicable merge. Review the inventory, conflicts and already matching fields."
    );
    Ok(())
}
