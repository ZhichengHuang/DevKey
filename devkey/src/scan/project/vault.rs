//! Local adapter for ShipKey 5f0f7d6 packages/core/src/backends.
//! MIT, Copyright (c) 2026 chekusu, Inc. See LICENSE.
//! Inspect local files and reference metadata. Only the explicit interactive
//! vault mutation commands can write an item. Never run project-selected tools.
use super::*;
use serde_json::json;
use std::io::IsTerminal;

mod bw;
pub(super) mod destination;
mod envrc;
mod exchange;
#[cfg(any(test, target_os = "macos"))]
mod op;
#[cfg(any(test, target_os = "macos"))]
mod pending;
mod pull;
mod push;
mod reference;
mod review;
mod transport;

const ERROR: &str = "Check the active shipkey.json, environment, file permissions and field mappings. A previous reference file will never be replaced.";
const STATUS: &str = "Pipe only op whoami --format=json or bw status for the configured backend. Check the CLI login separately.";
const USAGE: &str = "vault sync-run history [--scope [--single] ENV FIELD OP_ACCOUNT VAULT_ID ITEM_ID TARGETS...] | vault sync-run status [RUN] | vault sync-run start-rotation ROTATION [--manual] [--single] ENV FIELD OP_ACCOUNT VAULT_ID ITEM_ID TARGETS... | vault sync-run record-rotation ROTATION RUN [--single] ENV FIELD OP_ACCOUNT VAULT_ID ITEM_ID TARGETS... | vault sync-run review RUN [--single] ENV FIELD OP_ACCOUNT VAULT_ID ITEM_ID TARGETS... | vault sync-run start [--single] ENV FIELD OP_ACCOUNT VAULT_ID ITEM_ID TARGETS... | vault sync-run send RUN POSITION [--single] ENV FIELD OP_ACCOUNT VAULT_ID ITEM_ID TARGETS... | vault sync-run archive|abandon RUN | vault sync-worker (check | [--record] create|replace) ENV WORKER CF_ACCOUNT SCRIPT_TAG NAME FIELD OP_ACCOUNT VAULT_ID ITEM_ID | vault sync-github (check | [--record] create|replace) ENV REPO REPO_ID NAME FIELD ACCOUNT_ID VAULT_ID ITEM_ID GH_SHA256 | vault bw-list|bw-ledger-status ENV USER_ID FOLDER_ID BW_SHA256 | vault bw-create|bw-recover ENV FIELD USER_ID FOLDER_ID BW_SHA256 | vault bw-create-fields|bw-verify-create ENV FILE USER_ID FOLDER_ID BW_SHA256 FIELD... | vault bw-add-field|bw-update-field|bw-verify-edit ENV FIELD USER_ID FOLDER_ID ITEM_ID BW_SHA256 | vault bw-push-many|bw-verify-many ENV FILE USER_ID FOLDER_ID BW_SHA256 --item ITEM_ID add:FIELD|update:FIELD ... --item ... | vault bw-push|bw-verify-push ENV FILE USER_ID FOLDER_ID ITEM_ID BW_SHA256 add:FIELD|update:FIELD ... | vault op-create-many|op-verify-create ENV FILE ACCOUNT_ID VAULT_ID FIELD... | vault op-push-mixed|op-verify-mixed ENV FILE ACCOUNT_ID VAULT_ID --item ITEM_ID add:FIELD|update:FIELD ... [--preserve ENV...] --create FIELD... | vault op-push-many|op-verify-many ENV FILE ACCOUNT_ID VAULT_ID --item ITEM_ID add:FIELD|update:FIELD ... [--preserve ENV...] --item ... | vault op-push|op-verify-push ENV FILE ACCOUNT_ID VAULT_ID ITEM_ID add:FIELD|update:FIELD ... [--preserve ENV...] | vault op-ledger-many ENV ACCOUNT_ID VAULT_ID --item FIELD ITEM_ID [--include ENV...] --item ... | vault op-ledger-status ENV FIELD ACCOUNT_ID VAULT_ID ITEM_ID [--include ENV...] | vault op-list ENV ACCOUNT_ID VAULT_ID [--show-items] | vault op-check|op-create ENV FIELD ACCOUNT_ID VAULT_ID | vault op-replace ENV FIELD ACCOUNT_ID VAULT_ID ITEM_ID | vault op-add-field|op-update-field ENV FIELD ACCOUNT_ID VAULT_ID ITEM_ID [--preserve ENV...] | vault reference-plan ENV FIELD FILE [--also FIELD...] | vault op-reference|op-undo-reference ENV FIELD FILE ACCOUNT_ID VAULT_ID ITEM_ID RECOVERY_DIR [--also FIELD...] | vault reference-plan-many ENV FILE --item FIELD... --item FIELD... | vault op-reference-many|op-undo-reference-many ENV FILE ACCOUNT_ID VAULT_ID RECOVERY_DIR --item ITEM_ID FIELD... --item ITEM_ID FIELD... | vault rotation ENV FIELD [--manual] [start | record RUN STEP | archive RUN] | vault plan|refs|check ENV | vault push-plan|push-stage|push-check ENV FILE... | vault envrc-plan ENV FIELD... [--shipkey-list] | vault envrc-create ENV SHA256 FIELD... [--shipkey-list] | vault envrc-check ENV FIELD... | vault pull-merge-plan ENV TARGET [--template FILE | --fields FIELD... | --refresh-refs FIELD...] [--from PRIMARY] [--shipkey-list] | vault pull-merge ENV TARGET RECOVERY_DIR [--template FILE SHA256 | --fields FIELD... --sha256 SHA256 | --refresh-refs FIELD... --sha256 SHA256] [--from PRIMARY] [--shipkey-list] | vault pull-merge-check|pull-undo ENV TARGET RECOVERY_DIR [--template FILE | --fields FIELD... | --refresh-refs FIELD...] [--from PRIMARY] | vault pull-update-plan ENV RECOVERY_DIR (FIELD... | --template FILE) [--with-dev-vars [--no-envrc]] [--shipkey-list] | vault pull-update|pull-update-status|pull-update-undo ENV SHA256 RECOVERY_DIR (FIELD... | --template FILE) [--with-dev-vars [--no-envrc]] [--shipkey-list] | vault pull-set-plan ENV (FIELD... | --template FILE) [--no-envrc] [--shipkey-list] | vault pull-set|pull-set-check ENV SHA256 (FIELD... | --template FILE) [--no-envrc] [--shipkey-list] | vault pull-plan ENV [--shipkey-list] | vault pull-refs|pull-check ENV TARGET [--shipkey-list] | vault project-status ENV [--ledger /absolute/path/to/synced.json [--compare FILE]] | vault ledger-status ENV /absolute/path/to/synced.json [--peer /other/path/to/synced.json] [--compare FILE] | vault inventory ENV [--shipkey-list] | vault inventory-all ENV... [--shipkey-list] | vault inspect ENV FILE | vault select|select-check ENV TEMPLATE, vault status or vault target|audit ENV github|cloudflare DESTINATION [--worker-pin CF_ACCOUNT SCRIPT_TAG]";
const CONFIG: &str = "shipkey.json";

#[derive(PartialEq, Eq, Clone, Copy)]
enum Backend {
    Op,
    Bw,
}
impl Backend {
    fn read(config: &Value) -> Result<Self> {
        match config
            .get("backend")
            .and_then(Value::as_str)
            .unwrap_or("1password")
        {
            "1password" => Ok(Self::Op),
            "bitwarden" => Ok(Self::Bw),
            _ => bail!(ERROR),
        }
    }
    fn name(self) -> Label {
        match self {
            Self::Op => "1password",
            Self::Bw => "bitwarden",
        }
    }
    fn path(self, env: &str) -> String {
        match self {
            Self::Op => format!(".devkey-{env}.refs"),
            Self::Bw => format!(".devkey-{env}.fields.json"),
        }
    }
}

fn active() -> Result<(Value, Backend)> {
    let dir = fs::metadata(".")?;
    ensure!(dir.uid() == crate::uid() && dir.mode() & 0o022 == 0, ERROR);
    let input = load(CONFIG)?;
    ensure!(input.mode & 0o022 == 0, ERROR);
    let config = draft::existing(&input.bytes)?;
    let backend = Backend::read(&config)?;
    ensure!(
        config["project"].as_str().is_some_and(draft::valid_name),
        ERROR
    );
    Ok((config, backend))
}

fn component(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.trim() == s
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
}

fn item_title(name: &str, backend: Backend) -> Result<String> {
    ensure!(!name.chars().any(char::is_control), ERROR);
    let item = match backend {
        Backend::Op => name
            .replace(['(', ')', '[', ']', '{', '}'], "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
        Backend::Bw => name.to_owned(),
    };
    ensure!(
        component(&item)
            || (backend == Backend::Bw
                && (1..=128).contains(&item.len())
                && item.trim() == item
                && item
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-()[]{}".contains(&b))),
        ERROR
    );
    Ok(item)
}

fn field_name(name: &str) -> bool {
    (1..=256).contains(&name.len())
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

struct Plan<'a> {
    // Keep the validated field-to-item assignment for target review. It is
    // never serialized as part of a command's stdout or an error message.
    assignments: BTreeMap<&'a str, String>,
    bytes: Zeroizing<Vec<u8>>,
    items: usize,
}
pub(super) fn valid_env(env: &str) -> bool {
    (1..=32).contains(&env.len())
        && env
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn plan<'a>(config: &'a Value, backend: Backend, env: &str) -> Result<Plan<'a>> {
    // ShipKey splits the Bitwarden section at its first dot and last dash.
    // A dot in the project or a dash in the environment loses identity.
    let project = config["project"].as_str().context(ERROR)?;
    let vault = config["vault"].as_str().context(ERROR)?;
    ensure!(
        component(vault) && valid_env(env) && (backend != Backend::Bw || !project.contains('.')),
        ERROR
    );

    let mut items = BTreeSet::new();
    let mut fields = BTreeMap::new();
    let mut normalized = BTreeSet::new();
    for (provider, entry) in config["providers"].as_object().context(ERROR)? {
        let title = item_title(provider, backend)?;
        ensure!(items.insert(title.to_ascii_lowercase()), ERROR);
        let names = entry["fields"].as_array().context(ERROR)?;
        ensure!(!names.is_empty(), ERROR);
        for field in names {
            let key = field.as_str().context(ERROR)?;
            ensure!(
                field_name(key)
                    && normalized.insert(key.to_ascii_uppercase())
                    && fields.len() < MAX_ROWS,
                ERROR
            );
            fields.insert(key, title.clone());
        }
    }
    ensure!(!fields.is_empty(), ERROR);
    let bytes = render(vault, project, env, backend, &fields)?;
    Ok(Plan {
        bytes,
        assignments: fields,
        items: items.len(),
    })
}

fn render(
    vault: &str,
    project: &str,
    env: &str,
    backend: Backend,
    fields: &BTreeMap<&str, String>,
) -> Result<Zeroizing<Vec<u8>>> {
    let section = format!("{project}-{env}");
    let mut bytes = Zeroizing::new(Vec::new());
    match backend {
        Backend::Op => {
            for (field, title) in fields {
                writeln!(
                    &mut *bytes,
                    "{field}=\"op://{vault}/{title}/{section}/{field}\""
                )?;
            }
        }
        Backend::Bw => {
            // Unlike 1Password there is no upstream inline reference syntax.
            let rows: Vec<_> = fields.iter().map(|(key,item)| {
                json!({"field":key,"item":item,"customField":format!("{section}.{key}")})
            }).collect();
            serde_json::to_writer_pretty(
                &mut *bytes,
                &json!({"version":1,"backend":"bitwarden","folder":vault,"fields":rows}),
            )?;
            bytes.push(b'\n');
        }
    }
    ensure!(bytes.len() <= LIMIT, ERROR);
    Ok(bytes)
}

fn local(action: &str, env: &str) -> Result<()> {
    let (config, backend) = active()?;
    let expected = plan(&config, backend, env)?;
    let path = backend.path(env);
    match action {
        "plan" => (),
        "refs" => {
            let (current, _) = active()?;
            ensure!(current == config, ERROR);
            publish_private(&path, &expected.bytes)?;
        }
        "check" => {
            let input = load(&path)?;
            ensure!(
                input.bytes == expected.bytes && input.mode == 0o600 && active()?.0 == config,
                ERROR
            );
        }
        _ => bail!(USAGE),
    }
    println!(
        "{}",
        json!({"backend":backend.name(),"inlineReferences":backend==Backend::Op,
        "items":expected.items,"fields":expected.assignments.len(),"created":action=="refs","checked":action=="check",
        "vaultAccessed":false})
    );
    Ok(())
}

fn reported(backend: Backend, input: &[u8]) -> Result<Label> {
    let value = draft::unique_json(input)?;
    let present = |key: &str| value[key].as_str().is_some_and(|v| !v.trim().is_empty());
    match backend {
        Backend::Bw if value.get("account_uuid").is_none() && value.get("user_uuid").is_none() => {
            match value["status"].as_str() {
                Some("unlocked") => Ok("unlocked"),
                Some("locked") => Ok("locked"),
                Some("unauthenticated") => Ok("unauthenticated"),
                _ => bail!(STATUS),
            }
        }
        Backend::Op
            if value.get("status").is_none()
                && present("account_uuid")
                && present("user_uuid")
                && present("url") =>
        {
            Ok("signedIn")
        }
        _ => bail!(STATUS),
    }
}

fn status() -> Result<Label> {
    let (_, backend) = active()?;
    let stdin = std::io::stdin();
    ensure!(!stdin.is_terminal(), STATUS);
    let mut buf = Zeroizing::new(Vec::new());
    stdin.lock().take(16385).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 16384, STATUS);
    let state = reported(backend, &buf)?;
    println!(
        "{}",
        json!({"backend":backend.name(),"reported":state,"verifiedFields":false})
    );
    Ok(state)
}

fn interactive() -> Result<()> {
    ensure!(
        std::io::stdin().is_terminal()
            && std::io::stdout().is_terminal()
            && std::io::stderr().is_terminal(),
        "A local interactive macOS terminal is required."
    );
    Ok(())
}

pub(crate) fn run(args: &[String]) -> Result<()> {
    match args {
        [action, rest @ ..] if action == "sync-run" => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::batch::run(rest);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = rest;
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, rest @ ..] if action == "sync-worker" => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::worker::run(rest);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = rest;
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, rest @ ..] if action == "sync-github" => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::github::run(rest);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = rest;
                bail!("Requires macOS, the signed 1Password CLI and GitHub CLI")
            }
        }
        [action, env, field, file, extra @ ..] if action == "reference-plan" => {
            reference::review(env, &[reference::single(None, field, extra)?], file)
        }
        [action, env, file, extra @ ..] if action == "reference-plan-many" => {
            reference::review(env, &reference::many(extra, false)?, file)
        }
        [action, env, file, account, vault, recovery, extra @ ..]
            if matches!(
                action.as_str(),
                "op-reference-many" | "op-undo-reference-many"
            ) =>
        {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::migration::run(
                action == "op-undo-reference-many",
                [env, file, account, vault, recovery],
                reference::many(extra, true)?,
            );
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (env, file, account, vault, recovery, extra);
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [
            action,
            env,
            field,
            file,
            account,
            vault,
            item,
            recovery,
            extra @ ..,
        ] if matches!(action.as_str(), "op-reference" | "op-undo-reference") => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::migration::run(
                action == "op-undo-reference",
                [env, file, account, vault, recovery],
                vec![reference::single(Some(item), field, extra)?],
            );
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (env, field, file, account, vault, item, recovery, extra);
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, args @ ..] if matches!(action.as_str(), "op-create-many" | "op-verify-create") => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::batch_push::create::run(action == "op-verify-create", args);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = args;
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, args @ ..] if matches!(action.as_str(), "op-push-mixed" | "op-verify-mixed") => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::batch_push::many::mixed::run(action == "op-verify-mixed", args);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = args;
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, args @ ..] if matches!(action.as_str(), "op-push-many" | "op-verify-many") => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::batch_push::many::run(action == "op-verify-many", args);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = args;
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, args @ ..] if matches!(action.as_str(), "op-push" | "op-verify-push") => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::batch_push::run(action == "op-verify-push", args);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = args;
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, env, field, account, vault, item, extra @ ..]
            if matches!(action.as_str(), "op-add-field" | "op-update-field") =>
        {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::fields::run(
                action == "op-add-field",
                [env, field, account, vault, item],
                extra,
            );
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (env, field, account, vault, item, extra);
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, args @ ..] if action == "op-ledger-many" => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::ledger::many::run(args);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = args;
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, env, field, account, vault, item, extra @ ..] if action == "op-ledger-status" => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::ledger::run([env, field, account, vault, item], extra);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (env, field, account, vault, item, extra);
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, env, field, account, vault, item] if action == "op-replace" => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::replace::run(env, field, account, vault, item);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (env, field, account, vault, item);
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, rest @ ..]
            if matches!(action.as_str(), "bw-create-fields" | "bw-verify-create") =>
        {
            interactive()?;
            #[cfg(target_os = "macos")]
            return bw::create::fields::run(action == "bw-verify-create", rest);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = rest;
                bail!("Bitwarden creation from a file requires macOS.")
            }
        }
        [action, rest @ ..] if matches!(action.as_str(), "bw-push-many" | "bw-verify-many") => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return bw::edit::batch::many::run(action == "bw-verify-many", rest);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = rest;
                bail!("Bitwarden multi-note push and verification require macOS.")
            }
        }
        [action, rest @ ..] if matches!(action.as_str(), "bw-push" | "bw-verify-push") => {
            interactive()?;
            #[cfg(target_os = "macos")]
            return bw::edit::batch::run(action == "bw-verify-push", rest);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = rest;
                bail!("Bitwarden batch push and verification require macOS.")
            }
        }
        [action, stage, field, user, folder, item, sha]
            if matches!(
                action.as_str(),
                "bw-add-field" | "bw-update-field" | "bw-verify-edit"
            ) =>
        {
            interactive()?;
            #[cfg(target_os = "macos")]
            return bw::edit::run(action, stage, field, user, folder, item, sha);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (stage, field, user, folder, item, sha);
                bail!("Bitwarden editing and verification require macOS.")
            }
        }
        [action, stage, field, user, folder, sha]
            if matches!(action.as_str(), "bw-create" | "bw-recover") =>
        {
            interactive()?;
            #[cfg(target_os = "macos")]
            return bw::create::run(action == "bw-recover", stage, field, user, folder, sha);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (stage, field, user, folder, sha);
                bail!("Bitwarden creation and recovery require macOS.")
            }
        }
        [action, env, user, folder, sha] if action == "bw-ledger-status" => {
            interactive()?;
            bw::ledger::run(env, user, folder, sha)
        }
        [action, env, user, folder, sha] if action == "bw-list" => {
            interactive()?;
            bw::run(env, user, folder, sha)
        }
        [action, env, account, vault, extra @ ..] if action == "op-list" => {
            ensure!(extra.is_empty() || extra == ["--show-items"], USAGE);
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::listing::run(env, account, vault, !extra.is_empty());
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (env, account, vault);
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, env, field, account, vault]
            if matches!(action.as_str(), "op-check" | "op-create") =>
        {
            interactive()?;
            #[cfg(target_os = "macos")]
            return op::run(action == "op-create", env, field, account, vault);
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (env, field, account, vault);
                bail!("Requires macOS and the signed 1Password CLI")
            }
        }
        [action, env, field, rest @ ..] if action == "rotation" => {
            destination::rotation(env, field, rest)
        }
        [action, env, rest @ ..]
            if matches!(
                action.as_str(),
                "envrc-plan" | "envrc-create" | "envrc-check"
            ) =>
        {
            envrc::run(action, env, rest)
        }
        [action, env, files @ ..]
            if matches!(action.as_str(), "push-plan" | "push-stage" | "push-check") =>
        {
            push::run(action, env, files)
        }
        [action, env, file, rest @ ..]
            if matches!(
                action.as_str(),
                "pull-merge-plan" | "pull-merge" | "pull-merge-check" | "pull-undo"
            ) =>
        {
            pull::merge::run(action, env, file, rest)
        }
        [action, env, rest @ ..]
            if matches!(
                action.as_str(),
                "pull-plan"
                    | "pull-refs"
                    | "pull-check"
                    | "pull-update-plan"
                    | "pull-update"
                    | "pull-update-status"
                    | "pull-update-undo"
                    | "pull-set-plan"
                    | "pull-set"
                    | "pull-set-check"
            ) =>
        {
            pull::run(action, env, rest)
        }
        [action, env, ledger, rest @ ..] if action == "ledger-status" => {
            destination::ledger_status(env, ledger, rest)
        }
        [action, env, args @ ..] if action == "project-status" => {
            destination::project_status(env, args)
        }
        [action, args @ ..] if action == "inventory-all" => review::inventory_all(args),
        [action, env] if action == "inventory" => review::inventory(env, false),
        [action, env, flag] if action == "inventory" && flag == "--shipkey-list" => {
            review::inventory(env, true)
        }
        [action, env, file] if matches!(action.as_str(), "inspect" | "select" | "select-check") => {
            review::file(action, env, file)
        }
        [action, env, kind, dest] if matches!(action.as_str(), "target" | "audit") => {
            destination::run(action == "audit", env, kind, dest, None)
        }
        [action, env, kind, dest, flag, account, tag]
            if matches!(action.as_str(), "target" | "audit")
                && kind == "cloudflare"
                && flag == "--worker-pin" =>
        {
            destination::run(action == "audit", env, kind, dest, Some((account, tag)))
        }
        [flag] if flag == "status" => {
            let state = status().map_err(|_| anyhow::anyhow!(STATUS))?;
            ensure!(
                matches!(state, "unlocked" | "signedIn"),
                "CLI reports that the vault is locked or signed out."
            );
            Ok(())
        }
        [action, env] if matches!(action.as_str(), "plan" | "refs" | "check") => {
            local(action, env).map_err(|_| anyhow::anyhow!(ERROR))
        }
        _ => bail!(USAGE),
    }
}
