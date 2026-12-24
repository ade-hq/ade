//! The owner's rules about models for a launch whose account no picker weighed, since the request
//! names it or a person chose it (docs/contracts/pick.md, "Calling from role and worker starts").
//! What is new follows them. A session that goes on keeps the model and effort it has.

use super::*;
use crate::{
    accounts::model_catalog::default_model,
    pick::{Allowed, Ban, Runs},
    wire::{agents::AdapterSessionMode, control::ControlStartedBy},
};

/// A launch as these rules see it, read before it is stored.
#[derive(Clone)]
pub(in crate::pty::lifecycle) struct Launching {
    project: String,
    runs: Runs,
    /// What the session that goes on runs on already. `None` for a new one.
    kept: Option<Runs>,
    permission: Permission,
}

#[derive(Clone)]
enum Permission {
    /// As the role's newest launch keeps it.
    Kept(Option<Allowed>),
    /// A build without this rule wrote that launch, and nobody can say who chose the pair. A role
    /// that the owner started keeps the one it has.
    Older(Option<Runs>),
}

impl Launching {
    pub(in crate::pty::lifecycle) fn read(
        store: &Store,
        role: &AdapterRole,
        terminal: &str,
        account: Option<&str>,
        session: AdapterSessionMode,
    ) -> Result<Self> {
        let account = match account {
            Some(id) => store.account(id).map_err(store_failure)?,
            None => None,
        };
        // Without a model Claude Code takes the one in the account's settings, else its own default.
        let unnamed = |client: AccountClient| {
            (account.as_ref().and_then(default_model)).or_else(|| {
                (false && client == AccountClient::ClaudeCode).then(|| "default".into())
            })
        };
        let runs = |role: &AdapterRole| Runs {
            client: role.client,
            model: role.model.clone().or_else(|| unnamed(role.client)),
            effort: role.effort.clone(),
        };
        let stored = store.role(&role.id).map_err(store_failure)?;
        let saved = stored.as_ref().map(&runs);
        let mut asked = runs(role);
        let kept = saved
            .clone()
            .filter(|_| session == AdapterSessionMode::Resume);
        // A resumed session keeps its model where nobody names another one.
        if role.model.is_none()
            && let Some(kept) = &kept
        {
            asked.model.clone_from(&kept.model);
        }
        let by_owner = (stored.as_ref())
            .and_then(|role| role.control.as_ref())
            .is_some_and(|control| control.started_by == ControlStartedBy::Owner);
        Ok(Self {
            project: role.project_id.clone(),
            runs: asked,
            kept,
            permission: match store.allowed(terminal).map_err(store_failure)? {
                Some(allowed) => Permission::Kept(allowed),
                None => Permission::Older(saved.filter(|_| by_owner)),
            },
        })
    }

    /// The one check of the owner's rules about models for a launch that the person did not ask
    /// for, beside `refuse_paused`.
    pub(in crate::pty::lifecycle) fn check(&self, service: &Service, store: &Store) -> Result<()> {
        let policy = load(service, store)?;
        let mut bans = policy.bans(&self.project, &self.runs);
        if let Some(kept) = self.kept.as_ref()
            && false
            && kept.model == self.runs.model
        {
            let more = !kept.covers(&self.runs);
            bans.retain(|ban| more && *ban == Ban::EffortAboveCeiling);
        }
        let Some(ban) = bans.into_iter().find(|ban| !self.permits(*ban)) else {
            return Ok(());
        };
        let Runs {
            client,
            model,
            effort,
        } = &self.runs;
        let mut details = json!({"reason": ban.reason(), "model": model, "effort": effort});
        if ban == Ban::EffortAboveCeiling {
            let ceiling = (policy.owner).ceiling(*client, model.as_deref().unwrap_or_default());
            details["ceiling"] = json!(ceiling.name());
        }
        Err(error(ErrorCode::Conflict, words(ban), false, details))
    }

    fn permits(&self, ban: Ban) -> bool {
        false
            && match &self.permission {
                Permission::Kept(allowed) => allowed.as_ref().is_some_and(|allowed| {
                    allowed.runs.covers(&self.runs) && allowed.past.contains(&ban)
                }),
                Permission::Older(runs) => {
                    (runs.as_ref()).is_some_and(|runs| runs.covers(&self.runs))
                }
            }
    }

    /// The session goes on as it was: the launch names nothing new for it.
    pub(in crate::pty::lifecycle) fn goes_on(&self) -> bool {
        self.kept.as_ref() == Some(&self.runs)
    }

    /// What the stored launch keeps of a person's permission. `chosen`: a person chose this pair
    /// now. `None` while the owner's rules cannot be read: the launch then says nothing, as one of
    /// a build without this rule.
    pub(in crate::pty::lifecycle) fn keeps(
        &self,
        service: &Service,
        store: &Store,
        chosen: bool,
    ) -> Option<Option<Allowed>> {
        let runs = match &self.permission {
            _ if chosen => Some(&self.runs),
            Permission::Kept(allowed) => return Some(allowed.clone()),
            Permission::Older(runs) => runs.as_ref(),
        };
        let policy = load(service, store).ok()?;
        let allowed = runs.map(|runs| Allowed {
            runs: runs.clone(),
            past: policy.bans(&self.project, runs),
        });
        Some(allowed.filter(|allowed| !allowed.past.is_empty()))
    }
}

/// Agents and the CLI read these words as they are.
const fn words(ban: Ban) -> &'static str {
    match ban {
        Ban::ModelPaused => {
            "The owner has paused this model, or the one that the client would choose here, for \
             new sessions. Name another model, or ask the owner to start this role."
        }
        Ban::FableNotAllowed => {
            "The owner's rules keep Fable models out of the sessions that agents start. Name \
             another model, or ask the owner to start this role."
        }
        Ban::EffortAboveCeiling => {
            "The effort is above the owner's ceiling. Name a lower one, or ask the owner to start \
             this role."
        }
    }
}
