use super::{
    AdapterSession, AdapterSessionMode, LaunchPlan, RelaunchArgs, Result, Store, TerminalRecord,
    not_resumable, resume_source, store_failure,
};
use std::path::PathBuf;

pub(super) const MAX_WAIT_MS: u32 = 5000;

pub(super) enum Stop<'a> {
    Ordinary,
    Pristine,
    ModeSwitch { model: Option<&'a str> },
}

/// A mode choice without a request to replace any part of the launch.
pub(super) fn requested(args: &RelaunchArgs) -> bool {
    args.session == AdapterSessionMode::Resume
        && args.managed.is_some()
        && !args.by_plan
        && args.local.is_none()
        && args.sandbox.is_none()
        && args.profile.is_none()
        && args.model.is_none()
        && args.effort.is_none()
        && args.prompt.is_none()
        && args.handover.is_none()
        && args.go_on.is_none()
        && args.recovery_revision.is_none()
}

pub(super) struct Source {
    account: Option<String>,
    home: PathBuf,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
}

impl Source {
    pub(super) fn read(
        store: &Store,
        row: &TerminalRecord,
        binding: &AdapterSession,
    ) -> Result<Self> {
        let generation = store
            .conversation_generation(
                &row.id,
                row.generation,
                binding.client,
                binding.id.as_deref(),
            )
            .map_err(store_failure)?;
        let source = store
            .claude_generation(&row.id, generation)
            .map_err(store_failure)?
            .filter(|source| {
                source.binding.session.client == binding.client
                    && source.binding.session.id == binding.id
            })
            .ok_or_else(|| not_resumable("unverified"))?;
        Ok(Self {
            account: resume_source(store, row, binding)?,
            home: source.home,
            model: source.observed_model.or(source.binding.model),
            effort: source.binding.effort,
        })
    }

    pub(super) fn check(&self, plan: &LaunchPlan) -> Result<()> {
        let account = plan.recorded["account_id"]
            .as_str()
            .filter(|id| !id.is_empty());
        if account != self.account.as_deref() || plan.generation.home != self.home {
            return Err(not_resumable("account_mismatch"));
        }
        if self
            .model
            .as_ref()
            .is_some_and(|model| plan.generation.binding.model.as_ref() != Some(model))
            || self
                .effort
                .as_ref()
                .is_some_and(|effort| plan.generation.binding.effort.as_ref() != Some(effort))
        {
            return Err(not_resumable("model_changed"));
        }
        Ok(())
    }
}
