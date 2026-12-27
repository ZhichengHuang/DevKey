//! One or more dedicated items in one local file. Use the same borrowed parser as scan and
//! push-plan. Preserve all bytes except the value token and its quotes.
use super::*;
use std::ops::Range;

pub(super) const INVALID: &str = "Cannot plan references. Check the active 1Password mapping, selected environment, field, unique assignments, literal syntax and private 0600 file.";

#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(super) struct Assignment {
    pub line: usize,
    pub literal: Range<usize>,
}

#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(super) struct Change {
    items: usize,
    pub assignments: Vec<Assignment>,
    pub output: Zeroizing<Vec<u8>>,
    pub other_literals: usize,
}

pub(super) fn scoped(env: &str, file: &str) -> Result<()> {
    ensure!(
        !matches!(
            env,
            "development" | "production" | "local" | "example" | "template"
        ) && !template(file)
            && push::scope(file, env)? != push::Scope::Other,
        INVALID
    );
    Ok(())
}

pub(super) struct Group<'a> {
    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    pub id: Option<&'a str>,
    pub fields: Vec<&'a str>,
}

pub(super) fn many(args: &[String], with_ids: bool) -> Result<Vec<Group<'_>>> {
    let [flag, rest @ ..] = args else {
        bail!(INVALID)
    };
    // Up to eight groups, each containing a marker, optional ID and eight fields.
    ensure!(flag == "--item" && rest.len() < 80, INVALID);
    let mut groups = Vec::new();
    for chunk in rest.split(|s| s == "--item") {
        let (id, fields) = if with_ids {
            let (id, fields) = chunk.split_first().context(INVALID)?;
            (Some(id.as_str()), fields)
        } else {
            (None, chunk)
        };
        ensure!(groups.len() < 8 && (1..=8).contains(&fields.len()), INVALID);
        groups.push(Group {
            id,
            fields: fields.iter().map(String::as_str).collect(),
        });
    }
    ensure!(groups.len() >= 2, INVALID);
    Ok(groups)
}

pub(super) fn single<'a>(
    id: Option<&'a str>,
    field: &'a str,
    extra: &'a [String],
) -> Result<Group<'a>> {
    let rest = match extra {
        [] => &[][..],
        [flag, rest @ ..] if flag == "--also" && (1..8).contains(&rest.len()) => rest,
        _ => bail!(INVALID),
    };
    Ok(Group {
        id,
        fields: std::iter::once(field)
            .chain(rest.iter().map(String::as_str))
            .collect(),
    })
}

fn literal_range(source: &[u8], value: &str) -> Result<Range<usize>> {
    // No expansion, escapes, multiline content, adjacent comments or
    // pre-existing references. Only compare unambiguous literal bytes.
    ensure!(
        (1..=512).contains(&value.len())
            && !value
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("op://"))
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./:+~=-".contains(&b)),
        INVALID
    );
    // parse_with borrows this exact slice from source, including with a BOM.
    let start = (value.as_ptr() as usize)
        .checked_sub(source.as_ptr() as usize)
        .context(INVALID)?;
    let literal = start..start + value.len();
    ensure!(
        start > 0 && source.get(literal.clone()) == Some(value.as_bytes()),
        INVALID
    );
    Ok(literal)
}

#[cfg(test)]
fn prepare(config: &Value, env: &str, fields: &[&str], source: &[u8]) -> Result<Change> {
    prepare_groups(
        config,
        env,
        &[Group {
            id: None,
            fields: fields.to_vec(),
        }],
        source,
    )
}

pub(super) fn prepare_groups(
    config: &Value,
    env: &str,
    groups: &[Group<'_>],
    source: &[u8],
) -> Result<Change> {
    ensure!(
        Backend::read(config)? == Backend::Op && (1..=8).contains(&groups.len()),
        INVALID
    );
    let plan = plan(config, Backend::Op, env)?;
    let mut titles = BTreeSet::new();
    let project = config["project"].as_str().context(INVALID)?;
    let vault = config["vault"].as_str().context(INVALID)?;
    let mut names = BTreeSet::new();
    let mut references = BTreeMap::new();
    for group in groups {
        ensure!((1..=8).contains(&group.fields.len()), INVALID);
        let item = plan.assignments.get(group.fields[0]).context(INVALID)?;
        ensure!(titles.insert(item.to_ascii_lowercase()), INVALID);
        for &field in &group.fields {
            ensure!(
                names.insert(field.to_ascii_lowercase())
                    && plan.assignments.get(field) == Some(item),
                INVALID
            );
            references.insert(
                field,
                format!("op://{vault}/{item}/{project}-{env}/{field}"),
            );
        }
    }
    let fields = || groups.iter().flat_map(|group| &group.fields);
    let mut matches = BTreeMap::new();
    let mut unique = BTreeSet::new();
    let mut ambiguous = false;
    let mut other_literals = 0;
    let (rows, keys) = parse_with(source, |line, name, value| {
        if !unique.insert(name.to_ascii_lowercase()) {
            ambiguous = true;
        }
        if references.contains_key(name) {
            matches.insert(name, (line, value));
        } else if classify(value) == Kind::Literal {
            other_literals += 1;
        }
    })
    .map_err(|_| anyhow::anyhow!(INVALID))?;
    ensure!(!ambiguous && rows.len() == keys.len(), INVALID);

    // Keep review and undo in caller order, but splice only from the original
    // buffer in file order. Never construct partially migrated plaintext files.
    let mut assignments = Vec::new();
    let mut edits = Vec::new();
    let mut capacity = source.len();
    for &field in fields() {
        let (line, value) = matches.remove(field).context(INVALID)?;
        let literal = literal_range(source, value)?;
        let quote = usize::from(matches!(source.get(literal.start - 1), Some(b'\'' | b'"')));
        let reference = &references[field];
        edits.push((literal.start - quote, literal.end + quote, reference));
        capacity += reference.len() + 2;
        assignments.push(Assignment { line, literal });
    }
    edits.sort_unstable_by_key(|edit| edit.0);
    let mut output = Zeroizing::new(Vec::with_capacity(capacity));
    let mut cursor = 0;
    for (left, right, reference) in edits {
        output.extend_from_slice(source.get(cursor..left).context(INVALID)?);
        write!(&mut *output, "\"{reference}\"")?;
        cursor = right;
    }
    output.extend_from_slice(source.get(cursor..).context(INVALID)?);
    ensure!(output.len() <= LIMIT, INVALID);
    let mut found = BTreeSet::new();
    let (_, new_keys) = parse_with(&output, |n, k, v| {
        if references.get(k).is_some_and(|r| r == v) {
            found.insert((n, k));
        }
    })
    .map_err(|_| anyhow::anyhow!(INVALID))?;
    ensure!(
        new_keys == keys
            && assignments
                .iter()
                .zip(fields())
                .all(|(a, &k)| found.contains(&(a.line, k))),
        INVALID
    );
    Ok(Change {
        items: groups.len(),
        assignments,
        output,
        other_literals,
    })
}

impl Change {
    pub(super) fn report(&self, mut result: Value) -> Value {
        if self.items > 1 {
            result["items"] = json!(self.items);
        }
        result["otherLiterals"] = json!(self.other_literals);
        if let [one] = self.assignments.as_slice() {
            result["line"] = json!(one.line);
        } else {
            result["selected"] = json!(self.assignments.len());
            result["lines"] = json!(self.assignments.iter().map(|a| a.line).collect::<Vec<_>>());
        }
        result
    }
}

pub(super) fn review(env: &str, groups: &[Group<'_>], file: &str) -> Result<()> {
    let check = || -> Result<Value> {
        scoped(env, file)?;
        let (config, _) = active()?;
        let source = load(file)?;
        ensure!(source.mode == 0o600, INVALID);
        let change = prepare_groups(&config, env, groups, &source.bytes)?;
        let current = load(file)?;
        ensure!(
            current.mode == 0o600 && current.bytes == source.bytes && active()?.0 == config,
            INVALID
        );
        Ok(
            change.report(json!({"changed":false,"vaultChecked":false,"sharedFile":push::scope(file,env)?==push::Scope::Shared})),
        )
    };
    println!("{}", check().map_err(|_| anyhow::anyhow!(INVALID))?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Value {
        json!({"project":"demo","vault":"Demo Vault","providers":{"Test Provider":{"fields":["KEY_NAME"]}}})
    }
    #[test]
    fn reference_preserves_all_other_bytes_and_borrows_only_the_literal() {
        for token in ["EXAMPLE_42", "'EXAMPLE_42'", "\"EXAMPLE_42\""] {
            let data = format!(
                "\u{feff}# Header\r\nX=\"a\r\nKEY_NAME=not-a-key\"\r\n  export KEY_NAME  =  {token} \t# retained\r\nY="
            );
            let c = prepare(&config(), "dev", &["KEY_NAME"], data.as_bytes()).unwrap();
            assert_eq!(c.assignments[0].line, 4);
            assert_eq!(c.other_literals, 1);
            assert_eq!(
                &data.as_bytes()[c.assignments[0].literal.clone()],
                b"EXAMPLE_42"
            );
            assert_eq!(
                c.output.as_slice(),
                data.replace(token, "\"op://Demo Vault/Test Provider/demo-dev/KEY_NAME\"")
                    .as_bytes()
            );
        }
    }
    #[test]
    fn reference_batch_matches_all_seven_shipkey_groups_with_quoted_values() {
        // Same synthetic inputs and canonical reference paths as checks/reference.py.
        let mut names = vec!["KEY_NAME".to_owned()];
        for n in 2..=8 {
            names.push(format!("EXTRA_KEY_{}", n - 1));
            let mut cfg = config();
            cfg["providers"]["Test Provider"]["fields"] = json!(names);
            let mut source = String::new();
            let mut expected = String::new();
            for (i, name) in names.iter().enumerate() {
                source.push_str(&format!("{name}=SYNTHETIC_{i}\n"));
                expected.push_str(&format!(
                    "{name}=\"op://Demo Vault/Test Provider/demo-dev/{name}\"\n"
                ));
            }
            let fields = names.iter().map(String::as_str).collect::<Vec<_>>();
            let change = prepare(&cfg, "dev", &fields, source.as_bytes()).unwrap();
            assert_eq!(change.output.as_slice(), expected.as_bytes());
            assert_eq!(change.other_literals, 0);
            for (i, a) in change.assignments.iter().enumerate() {
                assert_eq!(a.line, i + 1);
                assert_eq!(&source[a.literal.clone()], format!("SYNTHETIC_{i}"));
            }
        }
    }

    #[test]
    fn reference_rejects_ambiguous_literals_references_and_duplicate_keys() {
        for token in [
            "",
            "''",
            "a$B",
            "$VALUE",
            "b#c",
            "a b",
            "\"a\\nb\"",
            "'a\nb'",
            "op://a/b/c",
            "OP://a/b/c",
            "x\nKEY_NAME=y",
            "x\nkey_name=y",
            "x\nA=1\nA=2",
            "x\nBAD",
        ] {
            assert!(
                prepare(
                    &config(),
                    "dev",
                    &["KEY_NAME"],
                    format!("KEY_NAME={token}").as_bytes()
                )
                .is_err()
            );
        }
    }
}
