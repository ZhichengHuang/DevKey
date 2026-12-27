//! Shared consent, locking and source checks for single-item destinations.
//! Never resubmit when a write or its subsequent verification fails.
use super::*;

pub(super) trait Destination {
    type State: PartialEq;
    const BEFORE: &'static str;
    const AFTER: &'static str;
    fn observe(&self) -> Result<Self::State>;
    fn fingerprint(&self, state: &Self::State) -> Result<String>;
    fn exists(&self, state: &Self::State) -> bool;
    fn has_capacity(&self, _state: &Self::State) -> bool {
        true
    }
    fn label(&self) -> String;
    fn confirmation(&self, action: &str, state: &Self::State) -> (String, String);
    fn submit(&self, value: &str) -> Result<()>;
    fn confirmed(&self, before: &Self::State, after: &Self::State) -> bool;
    fn report(&self) -> Value;
}

pub(super) fn execute<D: Destination>(
    dest: &D,
    action: &str,
    (t, item_id): (&Target, &str),
    op: &impl Editor,
    tracking: batch::Tracking,
    mut unchanged: impl FnMut() -> bool,
    mut prompt: impl FnMut(&str) -> Result<Zeroizing<Vec<u8>>>,
) -> Result<Value> {
    let run = tracking.existing();
    if action != "check" {
        batch::available(run)?;
    }
    let mut prepare = || -> Result<_> {
        ensure!(unchanged(), D::BEFORE);
        let before = dest.observe()?;
        let identity = locate(op, t, item_id)?;
        ensure!(unchanged(), D::BEFORE);
        if action == "check" {
            return Ok((before, identity, None));
        }
        ensure!(dest.has_capacity(&before), D::BEFORE);
        ensure!(
            action
                == if dest.exists(&before) {
                    "replace"
                } else {
                    "create"
                },
            D::BEFORE
        );
        if let Some(j) = run {
            j.verify(&identity, &dest.fingerprint(&before)?)?;
        }
        let suffix = &item_id[20..];
        let read = format!("REVIEW {suffix} {}", identity.version);
        let mut label = dest.label();
        label.push_str(&tracking.position());
        let answer = prompt(&format!(
            "1Password account {} / vault {} ({}) / {} ({}) v{} / {} / {}\nRequested {action} at {label}. Read the entire dedicated test item twice. Type {read} (hidden): ",
            t.account, t.vault, t.vault_id, t.item, item_id, identity.version, t.section, t.field
        ))?;
        ensure!(
            answer.as_slice() == read.as_bytes() && unchanged(),
            D::BEFORE
        );
        let (first, index) = snapshot(op, t, item_id, &identity)?;
        let (warning, confirm) = dest.confirmation(action, &before);
        let answer = prompt(&format!(
            "Send one long-lived secret to {label}. {warning} A concurrent edit may be overwritten. No automatic rollback. Type {confirm} (hidden): "
        ))?;
        ensure!(
            answer.as_slice() == confirm.as_bytes() && unchanged(),
            D::BEFORE
        );
        let lock = if matches!(tracking, batch::Tracking::Record(_)) {
            batch::lock()?
        } else {
            let dir = File::open(".")?;
            dir.try_lock()?;
            dir
        };
        let (last, _) = snapshot(op, t, item_id, &identity)?;
        ensure!(
            first == last && dest.observe()? == before && unchanged(),
            D::BEFORE
        );
        let secret = first.fields[index].value.as_ref().context(D::BEFORE)?;
        ensure!(valid_secret(secret.0.as_bytes()), D::BEFORE);
        Ok((before, identity, Some((lock, first, index))))
    };
    let (before, identity, write) = prepare().map_err(|_| anyhow::anyhow!(D::BEFORE))?;
    let mut report = dest.report();
    report["itemVersion"] = json!(identity.version);
    report["valuesVerified"] = json!(false);
    report["submitted"] = json!(write.is_some());
    report["valuesRead"] = json!(write.is_some());
    let Some((_lock, source, index)) = write else {
        report["exists"] = json!(dest.exists(&before));
        return Ok(report);
    };
    let value = source.fields[index].value.as_ref().context(D::BEFORE)?;
    // The directory lock remains held through the durable intent and receipt.
    let pending = tracking
        .prepare(&identity, || dest.fingerprint(&before))
        .map_err(|_| anyhow::anyhow!(batch::STOP))?;
    let uncertain = || {
        if matches!(tracking, batch::Tracking::Record(_)) {
            anyhow::anyhow!(
                "{} Check vault sync-run status. Do not replay an uncertain submission.",
                D::AFTER
            )
        } else {
            anyhow::anyhow!(D::AFTER)
        }
    };
    dest.submit(value.0.as_str()).map_err(|_| uncertain())?;
    drop(source);
    let after = dest.observe().map_err(|_| uncertain())?;
    ensure!(dest.confirmed(&before, &after) && unchanged(), uncertain());
    if let Some(pending) = pending {
        let receipt = dest.fingerprint(&after).map_err(|_| uncertain())?;
        return pending.complete(receipt).map_err(|_| uncertain());
    }
    report["previouslyPresent"] = json!(dest.exists(&before));
    report["metadataConfirmed"] = json!(true);
    report["vaultChanged"] = json!(false);
    Ok(report)
}
