//! Managed turns share the role tab's generation and lifecycle fence.

use std::sync::Mutex;

use uuid::Uuid;

use super::{Manager, Result, Running, Session, Store, ensure_open, expect_generation, terminal};
use crate::{
    agents::managed::{Queue, conflict, queue_path},
    ipc::internal,
    supervisor::Service,
    wire::{
        agents::{
            AdapterNote, AdapterVerification, DialogueTurnAction, DialogueTurnArgs,
            DialogueTurnResult,
        },
        common::Principal,
    },
};

impl Manager {
    pub(crate) fn dialogue_turn(
        &self,
        service: &Service,
        principal: &Principal,
        args: &DialogueTurnArgs,
    ) -> Result<DialogueTurnResult> {
        let shared = service.store_handle().ok_or_else(internal)?;
        let row = terminal(&shared.lock().expect("store poisoned"), &args.terminal_id)?;
        let session = self.session(&row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let _pass = super::enter(&service.lan.fence, principal)?;
        let (adapter, lease_ended) = {
            let store = shared.lock().expect("store poisoned");
            let row = terminal(&store, &args.terminal_id)?;
            ensure_open(&row)?;
            expect_generation(row.generation, Some(args.expect_generation))?;
            let ended = store
                .generation(&row.id, row.generation)
                .map_err(super::store_failure)?
                .is_some_and(|generation| {
                    generation.survivors == crate::wire::terminals::Survivors::None
                });
            let adapter = store
                .claude_generation(&row.id, row.generation)
                .map_err(super::store_failure)?
                .filter(|adapter| {
                    adapter
                        .binding
                        .notes
                        .contains(&AdapterNote::ManagedDialogue)
                })
                .ok_or_else(|| conflict("managed_dialogue_unavailable"))?;
            (adapter, ended)
        };
        if let Some(process) = session
            .running()
            .filter(|process| process.generation == args.expect_generation)
            && let Some(runtime) = process
                .managed
                .lock()
                .expect("managed transport poisoned")
                .as_mut()
        {
            if !matches!(args.action, DialogueTurnAction::Status { .. }) {
                session.refuse_moving()?;
                if process.writer.handover_held() {
                    return Err(super::input::handover_conflict());
                }
            }
            return runtime.action(&args.action);
        }
        let DialogueTurnAction::Status { id } = args.action else {
            return Err(conflict("managed_dialogue_offline"));
        };
        let vendor = adapter
            .binding
            .session
            .id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| conflict("managed_dialogue_unavailable"))?;
        let paths = service.platform.paths.as_ref();
        let mut queue =
            Queue::load(&queue_path(paths, &args.terminal_id, vendor)).map_err(|_| internal())?;
        // Check for a recorded admission only after the existing lease is gone.
        if lease_ended {
            let transcript = adapter.transcript().ok().flatten();
            queue.recover(transcript.as_ref().map(|record| record.path.as_path()));
        }
        Ok(queue.view(id, false))
    }
}

pub(super) fn tick(service: &Service, store: &Mutex<Store>, session: &Session, process: &Running) {
    let noticed = {
        let runtime = process.managed.lock().expect("managed transport poisoned");
        let Some(runtime) = runtime.as_ref() else {
            return;
        };
        runtime.idle().then(|| runtime.noticed())
    };
    let held = process.writer.handover_held() || session.moving().is_some();
    let mail = noticed.filter(|_| !held).and_then(|noticed| {
        let store = store.lock().expect("store poisoned");
        let row = store.terminal(&session.id).ok()??;
        let adapter = store
            .claude_generation(&session.id, process.generation)
            .ok()??;
        if adapter.binding.session.verification != AdapterVerification::Verified
            || adapter.binding.state != crate::wire::agents::AdapterState::WaitingInput
        {
            return None;
        }
        store
            .managed_mail_notice(
                row.project_id.as_deref()?,
                &adapter.binding.role_id,
                &noticed,
            )
            .ok()
            .flatten()
            .and_then(|id| Uuid::parse_str(&id).ok())
    });
    if let Some(runtime) = process
        .managed
        .lock()
        .expect("managed transport poisoned")
        .as_mut()
        && runtime.tick(mail, held).is_err()
    {
        service.trace("managed_turn.update_failed");
    }
}
