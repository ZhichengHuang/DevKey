//! Create one personal Secure Note from explicitly named entries. ShipKey
//! BitwardenBackend.write layout (MIT, Copyright (c) 2026 chekusu, Inc.).
//! Source and CLI values are borrowed in memory, never part of the receipt.
use super::*;

const INVALID: &str = "Bitwarden creation stopped. Check the private environment file, one mapped title, 1 to 8 distinct fields, CLI, folder, existing notes and confirmations.";

pub(in super::super) struct Group<'a> {
    pub(in super::super) config: &'a Value,
    pub(in super::super) stage: &'a str,
    pub(in super::super) first: &'a str,
    pub(super) file: &'a str,
    pub(in super::super) fields: Vec<Hidden<'a>>,
    pub(super) review: String,
}

pub(super) fn execute_fields(
    cli: &Local,
    config: &Value,
    args: &[String],
    verify: bool,
    read: impl Fn(&str) -> Result<Input>,
    stable: impl Fn() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let [stage, file, user, folder, _, keys @ ..] = args else {
        bail!(INVALID)
    };
    ensure!(
        (1..=8).contains(&keys.len()) && valid_id(user) && valid_id(folder) && user != folder,
        INVALID
    );
    reference::scoped(stage, file)?;
    ensure!(push::scope(file, stage)? == push::Scope::Specific, INVALID);
    let t = Target::new(config, stage, &keys[0], user, folder)?;
    let scope = plan(config, Backend::Bw, stage)?;
    let project = config["project"].as_str().context(INVALID)?;
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    for key in keys {
        ensure!(
            scope.assignments.get(key.as_str()) == Some(&t.title)
                && seen.insert(key.to_ascii_lowercase()),
            INVALID
        );
        names.push(format!("{project}-{stage}.{key}"));
    }
    let phrase = format!("READ {}", &folder[30..]);
    let purpose = if verify {
        "verify an existing receipt without submitting"
    } else {
        "review a new personal Secure Note"
    };
    let answer = prompt(&format!(
        "Bitwarden user {user}\nFolder {} ({folder})\nTitle {}\nSource {file}\nHidden fields [{}]\nRead this file and the personal folder including values to {purpose}. Type {phrase} (hidden): ",
        t.vault,
        t.title,
        names.join(", ")
    ))?;
    ensure!(answer.as_slice() == phrase.as_bytes() && stable(), INVALID);
    let source = read(file)?;
    let entries = push::batch_entries(&source)?;
    let mut fields = Vec::new();
    let mut review = String::new();
    for (key, name) in keys.iter().zip(&names) {
        let &(line, value) = entries.get(key.as_str()).context(INVALID)?;
        push::check_literal(value)?;
        fields.push(Hidden {
            kind: 1,
            name,
            value,
        });
        review.push_str(&format!("Line {line}: ADD {name}\n"));
    }
    review.push_str(&format!("Leave {file} unchanged. "));
    let group = Group {
        config,
        stage,
        first: &keys[0],
        file,
        fields,
        review,
    };
    let unchanged =
        || stable() && read(file).is_ok_and(|f| f.mode == source.mode && f.bytes == source.bytes);
    ensure!(unchanged(), INVALID);
    submit(cli, &t, Some(&group), verify, unchanged, prompt)
}

#[cfg(target_os = "macos")]
pub(in crate::scan::project::vault) fn run(verify: bool, args: &[String]) -> Result<()> {
    let inspect = || -> Result<Value> {
        let [_, _, user, folder, sha, ..] = args else {
            bail!(INVALID)
        };
        let cli = local(user, folder, sha)?;
        let (config, _) = active()?;
        execute_fields(
            &cli,
            &config,
            args,
            verify,
            |file| Ok(load(file)?),
            || active().is_ok_and(|c| c.0 == config),
            crate::model_key::hidden_prompt,
        )
    };
    let report = inspect().map_err(|e| {
        if e.to_string() == EDIT_PENDING {
            e
        } else if verify || e.to_string() == PENDING {
            anyhow::anyhow!(PENDING)
        } else {
            anyhow::anyhow!(INVALID)
        }
    })?;
    println!("{report}");
    Ok(())
}
