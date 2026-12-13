//! One selected assignment. Use the same borrowed parser as scan and
//! push-plan. Preserve all bytes except the value token and its quotes.
use super::*;
use std::ops::Range;

pub(super) const INVALID: &str = "Cannot plan one reference. Check the active 1Password mapping, selected environment, field, unique assignments, literal syntax and private 0600 file.";

#[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
pub(super) struct Change {
    pub line: usize,
    pub literal: Range<usize>,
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

pub(super) fn prepare(config: &Value, env: &str, field: &str, source: &[u8]) -> Result<Change> {
    ensure!(Backend::read(config)? == Backend::Op, INVALID);
    let plan = plan(config, Backend::Op, env)?;
    let item = plan.assignments.get(field).context(INVALID)?;
    let project = config["project"].as_str().context(INVALID)?;
    let vault = config["vault"].as_str().context(INVALID)?;
    let reference = format!("op://{vault}/{item}/{project}-{env}/{field}");
    let mut selected = None;
    let mut unique = BTreeSet::new();
    let mut ambiguous = false;
    let mut other_literals = 0;
    let (rows, keys) = parse_with(source, |line, name, value| {
        if !unique.insert(name.to_ascii_lowercase()) {
            ambiguous = true;
        }
        if name == field {
            selected = Some((line, value));
        } else if classify(value) == Kind::Literal {
            other_literals += 1;
        }
    })
    .map_err(|_| anyhow::anyhow!(INVALID))?;
    ensure!(!ambiguous && rows.len() == keys.len(), INVALID);
    let (line, value) = selected.context(INVALID)?;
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
    let end = start + value.len();
    let literal = start..end;
    ensure!(
        source.get(literal.clone()) == Some(value.as_bytes()),
        INVALID
    );
    let quoted = matches!(source.get(start - 1), Some(b'\'' | b'"'));
    let left = start - usize::from(quoted);
    let right = end + usize::from(quoted);
    let mut output = Zeroizing::new(Vec::with_capacity(source.len() + reference.len() + 2));
    output.extend_from_slice(&source[..left]);
    write!(&mut *output, "\"{reference}\"")?;
    output.extend_from_slice(&source[right..]);
    ensure!(output.len() <= LIMIT, INVALID);
    let mut found = false;
    let (_, new_keys) = parse_with(&output, |n, k, v| {
        if n == line && k == field && v == reference {
            found = true;
        }
    })
    .map_err(|_| anyhow::anyhow!(INVALID))?;
    ensure!(found && new_keys == keys, INVALID);
    Ok(Change {
        line,
        literal,
        output,
        other_literals,
    })
}

pub(super) fn review(env: &str, field: &str, file: &str) -> Result<()> {
    let check = || -> Result<Value> {
        scoped(env, file)?;
        let (config, _) = active()?;
        let source = load(file)?;
        ensure!(source.mode == 0o600, INVALID);
        let change = prepare(&config, env, field, &source.bytes)?;
        let current = load(file)?;
        ensure!(
            current.mode == 0o600 && current.bytes == source.bytes && active()?.0 == config,
            INVALID
        );
        Ok(
            json!({"line":change.line,"otherLiterals":change.other_literals,
            "changed":false,"vaultChecked":false,"sharedFile":push::scope(file,env)?==push::Scope::Shared}),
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
            let c = prepare(&config(), "dev", "KEY_NAME", data.as_bytes()).unwrap();
            assert_eq!(c.line, 4);
            assert_eq!(c.other_literals, 1);
            assert_eq!(&data.as_bytes()[c.literal], b"EXAMPLE_42");
            assert_eq!(
                c.output.as_slice(),
                data.replace(token, "\"op://Demo Vault/Test Provider/demo-dev/KEY_NAME\"")
                    .as_bytes()
            );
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
                    "KEY_NAME",
                    format!("KEY_NAME={token}").as_bytes()
                )
                .is_err()
            );
        }
    }
}
