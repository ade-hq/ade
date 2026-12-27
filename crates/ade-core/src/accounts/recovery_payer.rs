//! Which already waiting attempts can use one macOS payer answer (accounts.md 1.5, rule 9).

use std::{collections::HashSet, path::PathBuf};

use ade_platform::{HostOs, host_os};

use super::sign_in_mark::Mark;
use crate::{
    store::{Episode, EpisodeState, Store},
    supervisor::now,
    wire::{accounts::AccountClient, agents::RecoveryAuthority},
};

pub(crate) fn scoped() -> bool {
    host_os() == HostOs::Macos
}

/// The writer handles these starts one at a time across passes. An episode that stands again
/// at another generation, or uses another try of its budget, is a different start.
#[derive(Hash, Eq, PartialEq)]
struct Attempt {
    episode: String,
    generation: u64,
    tries: u32,
    revision: u64,
}

impl From<&Episode> for Attempt {
    fn from(episode: &Episode) -> Self {
        Self {
            episode: episode.id.clone(),
            generation: episode.current_generation,
            tries: episode.attempts,
            revision: episode.revision,
        }
    }
}

pub(crate) struct Waiting {
    pub(super) account: String,
    attempts: HashSet<Attempt>,
}

impl Waiting {
    pub(crate) fn before_question(
        store: &Store,
        episode: &Episode,
        account: &str,
        share: bool,
    ) -> Self {
        let at = now();
        let mut attempts = HashSet::from([Attempt::from(episode)]);
        #[cfg(test)]
        let share = share && std::env::var_os("ADE_1073_ONE_START").is_none();
        if share && let Ok(episodes) = store.open_episodes() {
            attempts.extend(
                episodes
                    .iter()
                    .filter(|other| {
                        other.project_id == episode.project_id
                            && other.account_id.as_deref() == Some(account)
                            && other.state == EpisodeState::Waiting
                            && other.due_at.is_none_or(|due| due <= at)
                            && other.deadline_at > at
                            && other
                                .session
                                .as_ref()
                                .is_some_and(|(client, _)| *client == AccountClient::ClaudeCode)
                            && store
                                .recovery_policy(&other.role_id)
                                .ok()
                                .flatten()
                                .is_some_and(|policy| policy.authority == RecoveryAuthority::Ade)
                    })
                    .map(Attempt::from),
            );
        }
        Self {
            account: account.to_owned(),
            attempts,
        }
    }

    pub(crate) fn take(&mut self, episode: &Episode) -> bool {
        #[cfg(test)]
        if std::env::var_os("ADE_1073_ALLOW_LATE").is_some() {
            return true;
        }
        self.attempts.remove(&Attempt::from(episode))
    }
}

pub(super) struct Answer {
    pub waiting: Waiting,
    /// The usage question runs in the account's home. A status check also reads its project.
    pub cwd: Option<PathBuf>,
    pub asked_at: i64,
    pub mark: Mark,
}
