//! Explicit reference-only variant of ShipKey 5f0f7d6 pull's .envrc.
//! The generated file is static. Never source it, approve it or run a vault client.
use super::*;
use sha2::{Digest, Sha256};
use std::io::ErrorKind;

pub(super) const FILE: &str = ".envrc";
const FAIL: &str = "Cannot verify .envrc. Check the selected fields, environment, 1Password inventory, expected digest and file safety. Existing files are never replaced.";

fn exportable(name: &str) -> bool {
    // Positive selection is required even for a one-field project. Keep
    // process control, shell state and 1Password configuration out of scope.
    field_name(name)
        && name.as_bytes()[0].is_ascii_uppercase()
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !matches!(
            name,
            "PATH"
                | "HOME"
                | "SHELL"
                | "ENV"
                | "IFS"
                | "CDPATH"
                | "FPATH"
                | "PWD"
                | "OLDPWD"
                | "SHLVL"
                | "TMPDIR"
                | "SHELLOPTS"
                | "PS4"
                | "ZDOTDIR"
                | "GLOBIGNORE"
                | "PROMPT_COMMAND"
                | "RANDOM"
                | "SECONDS"
                | "UID"
                | "EUID"
                | "LANG"
                | "TERM"
                | "USER"
                | "LOGNAME"
                | "RUSTC"
                | "RUSTFLAGS"
                | "NODE_OPTIONS"
        )
        && ![
            "OP_", "DIRENV_", "BASH", "ZSH", "LD_", "DYLD_", "GIT_", "SSH_", "PYTHON", "XDG_",
            "LC_", "DEVKEY_", "CODEX_", "BUNDLE_", "CARGO_", "RUBYOPT", "PERL5",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

pub(super) fn script(expected: &Plan<'_>, fields: &[String]) -> Result<Vec<u8>> {
    let selected: BTreeSet<_> = fields.iter().map(String::as_str).collect();
    ensure!(!selected.is_empty() && selected.len() == fields.len(), FAIL);
    for name in &selected {
        ensure!(
            exportable(name) && expected.assignments.contains_key(name),
            FAIL
        );
    }
    // Use the canonical renderer for paths, with a separate, fail-closed
    // grammar for embedding them in single-quoted shell literals.
    let mut out = b"# DevKey references only. Review before direnv allow.\n".to_vec();
    let mut count = 0;
    for line in std::str::from_utf8(&expected.bytes)?.lines() {
        let (name, quoted) = line.split_once('=').context(FAIL)?;
        if selected.contains(name) {
            let uri = quoted
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .context(FAIL)?;
            ensure!(
                uri.starts_with("op://")
                    && uri
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" :/._-".contains(&b)),
                FAIL
            );
            writeln!(out, "export {name}='{uri}'")?;
            count += 1;
        }
    }
    ensure!(count == selected.len() && out.len() <= LIMIT, FAIL);
    Ok(out)
}

fn process(action: &str, env: &str, args: &[String]) -> Result<Value> {
    let create = action == "envrc-create";
    let check = action == "envrc-check";
    let (args, from_cli) = match args {
        [rest @ .., flag] if !check && flag == "--shipkey-list" => (rest, true),
        _ => (args, false),
    };
    let (pin, fields) = if create {
        let (first, rest) = args.split_first().context(FAIL)?;
        (Some(first), rest)
    } else {
        (None, args)
    };
    let (config, backend) = active()?;
    ensure!(backend == Backend::Op, FAIL);
    let expected = plan(&config, backend, env)?;
    let bytes = script(&expected, fields)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    ensure!(pin.is_none_or(|s| s == &digest), FAIL);
    if !check {
        let list = review::read_inventory(&config, backend, env, &expected, from_cli)?;
        ensure!(
            list.unmatched.is_empty() && list.report["additionalEntries"] == 0,
            FAIL
        );
        // Even an empty, unapproved or dangling .envrc belongs to the user.
        ensure!(
            matches!(fs::symlink_metadata(FILE), Err(e) if e.kind()==ErrorKind::NotFound),
            FAIL
        );
    }
    ensure!(active()?.0 == config, FAIL);
    if create {
        publish_private(FILE, &bytes)?;
    }
    if create || check {
        let actual = load(FILE)?;
        ensure!(
            actual.mode == 0o600 && actual.bytes.as_slice() == bytes && active()?.0 == config,
            FAIL
        );
    }
    Ok(
        json!({"target":FILE, "sha256":digest, "fields":fields.len(),
        "created":create,"checked":check,"inventoryChecked":!check,
        "vaultNameCompared":!check && !from_cli,"referencesOnly":true,
        "vaultAccessed":false,"valuesVerified":false,"direnvInvoked":false}),
    )
}

pub(super) fn run(action: &str, env: &str, args: &[String]) -> Result<()> {
    let report = process(action, env, args).map_err(|_| anyhow::anyhow!(FAIL))?;
    println!("{report}");
    Ok(())
}
