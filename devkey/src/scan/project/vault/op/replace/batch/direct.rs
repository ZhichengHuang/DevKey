//! Opt-in v5 receipts for direct sync-github and sync-worker. Translate
//! the reviewed arguments into a --single scope, never into another command.
use super::*;

pub(in super::super) enum Tracking<'a> {
    Unrecorded,
    Step(&'a Journal),
    Record(Direct),
}

pub(in super::super) struct Direct {
    run: String,
    binding: String,
    kind: &'static str,
    action: String,
}

impl Tracking<'_> {
    pub(in super::super) fn parse<'a>(
        config: &Value,
        kind: &'static str,
        args: &'a [String],
    ) -> Result<(&'a [String], Self)> {
        let Some((flag, input)) = args.split_first() else {
            bail!(STOP)
        };
        if flag != "--record" {
            return Ok((args, Self::Unrecorded));
        }
        let single = String::from("--single");
        let params = match (kind, input) {
            (
                "github",
                [
                    action,
                    env,
                    repo,
                    id,
                    alias,
                    field,
                    account,
                    vault,
                    item,
                    pin,
                ],
            ) => [
                &single,
                env,
                field,
                account,
                vault,
                item,
                &String::from("--github"),
                action,
                repo,
                id,
                alias,
                pin,
            ]
            .map(Clone::clone),
            (
                "cloudflare",
                [
                    action,
                    env,
                    worker,
                    cf_account,
                    tag,
                    alias,
                    field,
                    account,
                    vault,
                    item,
                ],
            ) => [
                &single,
                env,
                field,
                account,
                vault,
                item,
                &String::from("--worker"),
                action,
                worker,
                cf_account,
                tag,
                alias,
            ]
            .map(Clone::clone),
            _ => bail!(STOP),
        };
        let scope = Scope::new(config, &params)?;
        // Round-trip through the existing target parsers including alias,
        // source, destination ID and executable checksum or script tag.
        let [entry] = scope.entries.as_slice() else {
            bail!(STOP)
        };
        ensure!(entry.kind == kind && entry.args == input, STOP);
        Ok((
            input,
            Self::Record(Direct {
                run: devkey::random(),
                binding: scope.binding,
                kind,
                action: entry.args[0].clone(),
            }),
        ))
    }

    pub(in super::super) fn existing(&self) -> Option<&Journal> {
        match self {
            Self::Step(j) => Some(j),
            _ => None,
        }
    }

    pub(in super::super) fn position(&self) -> String {
        match self {
            Self::Step(j) => j.position(),
            Self::Unrecorded => String::new(),
            Self::Record(d) => format!(" (record private sync run {} in .devkey-sync.json)", d.run),
        }
    }

    // Called under the directory lock after the final revalidation. There is
    // no resumable 'waiting' state for a direct submission. If publication
    // fails, the caller must not send. If the response is lost, keep pending.
    pub(in super::super) fn prepare(
        &self,
        id: &Identity,
        fingerprint: impl FnOnce() -> Result<String>,
    ) -> Result<Option<Journal>> {
        let Self::Record(d) = self else {
            return arm(self.existing());
        };
        let state = fingerprint()?;
        ensure!(valid_hash(&state), STOP);
        let pending = Journal {
            run: d.run.clone(),
            binding: d.binding.clone(),
            source: source(id)?,
            targets: vec![Entry {
                kind: d.kind.into(),
                action: d.action.clone(),
                state,
                receipt: None,
                previous_worker: None,
            }],
            completed: 0,
            pending: true,
            rotation: None,
        };
        pending.save(None)?;
        Ok(Some(pending))
    }
}
