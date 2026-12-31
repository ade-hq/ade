//! What a verified interactive prompt hook adds to the person's words: a coarse owner-mail signal
//! and the notice of a changed step.

use super::{Manager, State};
use crate::{
    homes::codex_process::{self, Admission, ProcessStamp},
    supervisor::{Service, now},
    tasks::mail::{self, Delivery},
    wire::agents::{AccountClient, AdapterNote, AdapterVerification, PromptContextArgs},
};

const RECENT_MAIL_MS: i64 = 5 * 60 * 1000;

#[derive(Default)]
pub(crate) struct PromptContext {
    pub(crate) phone: bool,
    /// The text of the notice, and what to record once the hook has it.
    pub(crate) step: Option<(String, Delivery)>,
}

impl Manager {
    /// `knows_step`: the hook hands on the notice of a changed step.
    pub(crate) fn prompt_context(
        &self,
        service: &Service,
        args: &PromptContextArgs,
        peer_parent: Option<ProcessStamp>,
        knows_step: bool,
    ) -> PromptContext {
        self.read_prompt_context(service, args, peer_parent, knows_step)
            .unwrap_or_default()
    }

    fn read_prompt_context(
        &self,
        service: &Service,
        args: &PromptContextArgs,
        peer_parent: Option<ProcessStamp>,
        knows_step: bool,
    ) -> Option<PromptContext> {
        let session = self.get(&args.terminal_id)?;
        let _lifecycle = session.lifecycle.lock().ok()?;
        let process = session
            .running()
            .filter(|p| p.generation == args.generation)?;
        let store = service.store_handle()?;
        let store = store.lock().ok()?;
        let row = store.terminal(&args.terminal_id).ok()??;
        if row.state != State::Running || row.generation != args.generation {
            return None;
        }
        let generation = store.generation(&row.id, row.generation).ok()??;
        let adapter = store.claude_generation(&row.id, row.generation).ok()??;
        let binding = &adapter.binding;
        if binding.session.verification != AdapterVerification::Verified
            || binding.session.id.as_deref() != Some(args.session_id.as_str())
            || binding.notes.contains(&AdapterNote::ManagedDialogue)
        {
            return None;
        }
        match binding.client {
            AccountClient::ClaudeCode => {}
            AccountClient::Codex
                if adapter.codex_prompt_context_hook
                    && codex_process::admit(process.codex_native.get().copied(), peer_parent)
                        == Admission::Admitted => {}
            _ => return None,
        }
        let role = store.role(&binding.role_id).ok()??;
        if role.removed_at.is_some()
            || role.terminal_id.as_ref() != Some(&row.id)
            || row.project_id.as_deref() != Some(role.project_id.as_str())
        {
            return None;
        }
        let at = now();
        let phone = store.recent_owner_phone_mail(
            &role.project_id,
            &role.id,
            generation.started_at.max(at.saturating_sub(RECENT_MAIL_MS)),
            at,
        );
        let step = knows_step
            .then(|| mail::step_for_prompt(service, &store, &role, (row.id, row.generation)))
            .flatten();
        Some(PromptContext {
            phone: phone.unwrap_or(false),
            step,
        })
    }
}

#[cfg(test)]
impl Manager {
    pub(crate) fn test_prompt_codex_host(&self, terminal: &str) -> Option<codex_process::Recorded> {
        self.get(terminal)?.running()?.codex_native.get().copied()
    }

    pub(crate) fn test_set_prompt_codex_host(
        &self,
        terminal: &str,
        host: codex_process::Recorded,
    ) -> bool {
        self.get(terminal)
            .and_then(|session| session.running())
            .is_some_and(|process| process.codex_native.set(host).is_ok())
    }

    pub(crate) fn test_prompt_last_write(&self, terminal: &str) -> Option<i64> {
        self.get(terminal)?.running()?.writer.last_write()
    }
}
