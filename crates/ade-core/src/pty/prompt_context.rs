//! Read a coarse owner-mail signal for a verified interactive prompt hook.

use super::{Manager, State};
use crate::{
    homes::codex_process::{self, Admission, ProcessStamp},
    supervisor::{Service, now},
    wire::agents::{AccountClient, AdapterNote, AdapterVerification, PromptContextArgs},
};

const RECENT_MAIL_MS: i64 = 5 * 60 * 1000;

impl Manager {
    pub(crate) fn prompt_phone_hint(
        &self,
        service: &Service,
        args: &PromptContextArgs,
        peer_parent: Option<ProcessStamp>,
    ) -> bool {
        self.read_prompt_phone_hint(service, args, peer_parent)
            .unwrap_or(false)
    }

    fn read_prompt_phone_hint(
        &self,
        service: &Service,
        args: &PromptContextArgs,
        peer_parent: Option<ProcessStamp>,
    ) -> Option<bool> {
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
        store
            .recent_owner_phone_mail(
                &role.project_id,
                &role.id,
                generation.started_at.max(at.saturating_sub(RECENT_MAIL_MS)),
                at,
            )
            .ok()
    }
}

#[cfg(test)]
impl Manager {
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
