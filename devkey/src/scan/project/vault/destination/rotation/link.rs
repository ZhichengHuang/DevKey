//! Correlate a saved manual rotation with one new, fully scoped sync run.
//! Only its destination checklist can advance. Never roll or retire a key.
use super::*;

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub(in crate::scan::project::vault) struct Link {
    pub(in crate::scan::project::vault) run: String,
    manual: bool,
    saved: String,
}

impl Link {
    pub(in crate::scan::project::vault) fn valid(&self) -> bool {
        uuid::Uuid::parse_str(&self.run).is_ok_and(|u| u.to_string() == self.run)
            && self.saved.len() == 64
            && self
                .saved
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    }

    // Called again under the sync submit lock immediately before arming.
    pub(in crate::scan::project::vault) fn unchanged(&self) -> Result<()> {
        let data = load(JOURNAL)?;
        ensure!(
            self.valid() && data.mode == 0o600 && digest(&data.bytes) == self.saved,
            STALE
        );
        Ok(())
    }

    pub(in crate::scan::project::vault) fn prepare(
        config: &Value,
        env: &str,
        field: &str,
        run: &str,
        manual: bool,
        targets: &BTreeSet<(&str, &str, &str)>,
    ) -> Result<Self> {
        let (link, _, _) = Self::checked(config, env, field, run, manual, targets)?;
        Ok(link)
    }

    fn checked(
        config: &Value,
        env: &str,
        field: &str,
        run: &str,
        manual: bool,
        targets: &BTreeSet<(&str, &str, &str)>,
    ) -> Result<(Self, Scope, Journal)> {
        let backend = Backend::read(config)?;
        let plan = scope(config, backend, env, field, manual)?;
        ensure!(
            backend == Backend::Op
                && !plan.immediate
                && (2..=8).contains(&targets.len())
                && targets.len() == plan.targets.len(),
            STEP
        );
        for t in &plan.targets {
            let kind = match t.kind {
                Target::GitHub => "github",
                Target::Worker => "cloudflare",
            };
            let [name] = t.names.as_slice() else {
                bail!(STEP)
            };
            ensure!(
                targets.contains(&(kind, t.dest.as_str(), name.as_str())),
                STEP
            );
        }
        let data = load(JOURNAL)?;
        let link = Self {
            run: run.to_owned(),
            manual,
            saved: digest(&data.bytes),
        };
        let j = plan.journal()?.context(STALE)?;
        ensure!(
            j.run == run && j.steps == ["saved"] && j.reviewed_sync.is_none(),
            STEP
        );
        link.unchanged()?;
        Ok((link, plan, j))
    }

    // The caller has already compared *every* live receipt, revalidated both
    // journals and locked the project. One atomic update, no per-target writes.
    pub(in crate::scan::project::vault) fn record(
        &self,
        config: &Value,
        env: &str,
        field: &str,
        sync_run: &str,
        targets: &BTreeSet<(&str, &str, &str)>,
    ) -> Result<()> {
        let (checked, plan, mut j) =
            Self::checked(config, env, field, &self.run, self.manual, targets)?;
        ensure!(
            checked == *self && uuid::Uuid::parse_str(sync_run)?.to_string() == sync_run,
            STALE
        );
        j.steps
            .extend((1..=plan.targets.len()).map(|n| format!("target-{n}")));
        j.reviewed_sync = Some(sync_run.to_owned());
        self.unchanged()?;
        persist(j, false)?;
        let confirmed = plan.journal()?.context(STALE)?;
        ensure!(
            confirmed.run == self.run
                && confirmed.reviewed_sync.as_deref() == Some(sync_run)
                && plan.next(&confirmed.steps) == ["tested"],
            STALE
        );
        Ok(())
    }
}
