//! The owner's rules about models, asked of one client, model and effort. The picker asks them of
//! the accounts it weighs, a launch on a named or chosen account asks them by itself
//! (docs/contracts/pick.md, "Calling from role and worker starts").

use serde::{Deserialize, Serialize};

use super::{
    evaluate::{encoded, is_fable},
    policy::{Effort, OwnerPolicy, Policy},
};
use crate::wire::agents::AccountClient;

/// A rule of the owner that keeps a model or an effort out of a new session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Ban {
    ModelPaused,
    FableNotAllowed,
    EffortAboveCeiling,
}

impl Ban {
    /// The reason as the picker names it.
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::ModelPaused => "model_paused",
            Self::FableNotAllowed => "fable_not_allowed",
            Self::EffortAboveCeiling => "effort_above_ceiling",
        }
    }
}

/// What a session runs on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Runs {
    pub client: AccountClient,
    /// `None`: the client's own default, which ADE cannot read.
    pub model: Option<String>,
    /// As the client names it. `None`: nobody named one, and no ceiling is asked about it.
    pub effort: Option<String>,
}

impl Runs {
    fn level(&self) -> Option<Effort> {
        let named = self.effort.as_deref().and_then(Effort::level);
        let coded = (self.model.as_deref()).and_then(|model| encoded(self.client, model).1);
        named.max(coded)
    }

    /// The other one has the same client and model, at this effort or a lower one.
    pub(crate) fn covers(&self, other: &Self) -> bool {
        self.client == other.client && self.model == other.model && other.level() <= self.level()
    }
}

/// What a person started past the owner's rules. The launches of the role keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Allowed {
    pub runs: Runs,
    pub past: Vec<Ban>,
}

impl OwnerPolicy {
    pub(super) fn forbids(&self, model: &str) -> bool {
        is_fable(model) && !self.allow_fable
    }

    pub(crate) fn ceiling(&self, client: AccountClient, model: &str) -> Effort {
        let mut ceiling = self.effort_ceiling;
        if let Some(by_client) = self.effort_by_client.get(&client) {
            ceiling = ceiling.min(*by_client);
        }
        if is_fable(model) {
            ceiling = ceiling.min(self.fable_effort_ceiling);
        }
        ceiling
    }
}

impl Policy {
    /// The rules that a new session of the project would break.
    pub(crate) fn bans(&self, project: &str, runs: &Runs) -> Vec<Ban> {
        let model = runs.model.as_deref();
        let paused = model.is_some_and(|model| self.model_paused(project, runs.client, model));
        let forbidden = model.is_some_and(|model| self.owner.forbids(model));
        let ceiling = self.owner.ceiling(runs.client, model.unwrap_or_default());
        [
            (paused, Ban::ModelPaused),
            (forbidden, Ban::FableNotAllowed),
            (
                runs.level().is_some_and(|level| level > ceiling),
                Ban::EffortAboveCeiling,
            ),
        ]
        .into_iter()
        .filter_map(|(broken, ban)| broken.then_some(ban))
        .collect()
    }
}
