//! The nudge (tasks.md 3.3): one fixed line that tells a role at rest to read
//! its inbox. Nothing of a message goes into it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use uuid::Uuid;

use crate::{
    pty::Submission,
    store::{Millis, Store, tasks::Inbox},
    supervisor::Service,
    wire::{
        agents::AccountClient,
        tasks::{TaskHolder, TaskMailDeliveryNudgeResult as Outcome},
    },
};

/// The least time between two nudges of a role.
const APART_MS: Millis = 60_000;
/// How long the line waits for its prompt report.
const PROOF_MS: Millis = 15_000;

#[derive(Default)]
pub(crate) struct Nudges {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// By role id.
    last: HashMap<String, Last>,
    pending: Vec<Pending>,
}

struct Last {
    at: Millis,
    terminal: String,
    generation: u64,
}

struct Pending {
    ids: Vec<String>,
    at: Millis,
    terminal: String,
    generation: u64,
    proof: Arc<Submission>,
}

/// Whether a role that was nudged at `last` may be nudged again: not within a
/// minute, and only after its agent was active since, or as a new generation.
fn due(last: Option<(Millis, bool)>, active: Option<Millis>, at: Millis) -> bool {
    last.is_none_or(|(nudged, same_generation)| {
        at.saturating_sub(nudged) >= APART_MS
            && (!same_generation || active.is_some_and(|active| active > nudged))
    })
}

fn line(id: &str, count: usize) -> String {
    format!("[adehq mail {id}] You have {count} new message(s). Run: ade mail inbox")
}

/// Settle the lines that wait for proof, then nudge whoever is due.
pub(crate) fn tick(service: &Service, store: &mut Store, at: Millis) {
    settle(service, store, at);
    let Ok(candidates) = store.mail_to_nudge() else {
        service.trace("mail.nudge_unreadable");
        return;
    };
    for (project, role) in candidates {
        if nudge(service, store, &project, &role, at).is_none() {
            service.trace("mail.nudge_failed");
        }
    }
}

fn settle(service: &Service, store: &mut Store, at: Millis) {
    let mut state = service.mail.nudges.state.lock().expect("nudges poisoned");
    state.pending.retain(|pending| {
        let live = store
            .generation(&pending.terminal, pending.generation)
            .ok()
            .flatten()
            .is_some_and(|generation| generation.ended_at.is_none());
        let outcome = if pending.proof.confirmed() {
            Outcome::Confirmed
        } else if !live || at.saturating_sub(pending.at) >= PROOF_MS {
            Outcome::Unconfirmed
        } else {
            return true;
        };
        // Kept for the next tick when the store does not take it.
        store
            .set_mail_nudge(&pending.ids, pending.at, outcome)
            .is_err()
    });
}

/// `None` only when the store could not be used.
fn nudge(
    service: &Service,
    store: &mut Store,
    project: &str,
    role: &str,
    at: Millis,
) -> Option<()> {
    let holder = TaskHolder::Role {
        role_id: role.into(),
    };
    let Some((terminal, generation)) = store.live_generation(role).ok()? else {
        return Some(());
    };
    let Some(adapter) = store.claude_generation(&terminal, generation).ok()? else {
        return Some(());
    };
    if adapter.binding.client != AccountClient::ClaudeCode {
        return Some(());
    }
    let mut state = service.mail.nudges.state.lock().expect("nudges poisoned");
    let last = state.last.get(role).map(|last| {
        (
            last.at,
            last.terminal == terminal && last.generation == generation,
        )
    });
    if !due(last, adapter.last_turn(), at) {
        return Some(());
    }
    let inbox = Inbox {
        project_id: project,
        holder: &holder,
        task_id: None,
    };
    // Mail an answer is being written with needs no line.
    let held = service.mail.claims.held(store, inbox).ok()?;
    let messages = store.mail_open(inbox, true, u64::MAX, &held).ok()?;
    // An open wait hands over what it takes by itself.
    if messages
        .iter()
        .all(|message| service.mail.waits.takes(project, &holder, message))
    {
        return Some(());
    }
    let ids: Vec<String> = messages.into_iter().map(|message| message.id).collect();
    let new = Uuid::now_v7().simple().to_string();
    let id = &new[new.len() - 12..];
    let Some(proof) = service.pty.type_line(
        &terminal,
        &adapter,
        &line(id, ids.len()),
        format!("[adehq mail {id}"),
    ) else {
        return Some(());
    };
    state.last.insert(
        role.into(),
        Last {
            at,
            terminal: terminal.clone(),
            generation,
        },
    );
    let outcome = if proof.has_source() {
        state.pending.push(Pending {
            ids: ids.clone(),
            at,
            terminal,
            generation,
            proof,
        });
        Outcome::Pending
    } else {
        Outcome::NoSource
    };
    // `no_source` is final at once, so it must pass the same guard as `pending`.
    store.set_mail_nudge(&ids, at, Outcome::Pending).ok()?;
    if outcome == Outcome::NoSource {
        store.set_mail_nudge(&ids, at, outcome).ok()?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_nudged_again_only_after_it_was_active_and_a_minute_passed() {
        let at = 1_000_000;
        assert!(due(None, None, at));
        let nudged = Some((at, true));
        assert!(!due(nudged, Some(at + 1), at + APART_MS - 1));
        assert!(!due(nudged, None, at + APART_MS));
        assert!(!due(nudged, Some(at), at + APART_MS));
        assert!(due(nudged, Some(at + 1), at + APART_MS));
        // A new generation has nothing of the earlier line in its tab.
        assert!(!due(Some((at, false)), None, at + APART_MS - 1));
        assert!(due(Some((at, false)), None, at + APART_MS));
    }

    #[test]
    fn the_typed_line_is_fixed_and_carries_no_message() {
        assert_eq!(
            line("0123456789ab", 5),
            "[adehq mail 0123456789ab] You have 5 new message(s). Run: ade mail inbox"
        );
    }
}
