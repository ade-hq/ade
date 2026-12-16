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
        // A stopped tab can report the durable acknowledgment immediately. The
        // next launch checks the transcript once before sending any queued turn.
        if lease_ended {
            queue.recover(None);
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

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use ade_platform::{Environment, LaunchSpec, PtySize, fake};
    use serde_json::json;

    use super::*;
    use crate::{
        agents::managed::Runtime,
        pty::Writer,
        store::TerminalRecord,
        wire::{
            common::{ErrorCode, Size},
            terminals::{InputArgs, Mode, Shell, State},
        },
    };

    #[test]
    fn desktop_and_phone_cannot_enqueue_terminal_bytes_to_a_managed_generation() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let (platform, machine) = fake::platform(fake::FakeConfig::new(&root)).unwrap();
        let cwd = platform.paths.canonicalize(&root).unwrap();
        let program = root.join("managed-claude");
        machine.register_program(
            &program,
            Arc::new(|ctx, _| {
                assert_eq!(ctx.terminal_size(), None);
                while matches!(
                    ctx.next_event(true, Duration::from_secs(2)),
                    Ok(fake::Event::Input(_))
                ) {}
            }),
        );
        let spec = LaunchSpec {
            program,
            args: vec![],
            cwd: root.clone(),
            env: Environment::new(),
            tag: "managed-raw-input".into(),
            sandbox: None,
        };
        let (child, runtime) = Runtime::spawn(
            &platform,
            &spec,
            PtySize::new(80, 24, 0, 0).unwrap(),
            "603c3fbe-00b9-4f37-b4bd-6adae69ced0c".into(),
            root.join("queue.json"),
            Queue::default(),
            None,
        )
        .unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let service = Service::new(
            platform,
            guard,
            cwd.clone(),
            crate::ipc::default_limits(),
            Manager::new(4096, 10, Duration::from_secs(1)),
        )
        .unwrap();
        let manager = &service.pty;
        let row = TerminalRecord {
            id: "01a254bc-f780-7006-8006-5eed00000006".into(),
            project_id: None,
            worktree_id: None,
            cwd: cwd.as_str().into(),
            cwd_canonical: cwd,
            shell: Shell {
                program: "managed-claude".into(),
                args: vec![],
            },
            env_names: vec![],
            title_user: None,
            size: Size { cols: 80, rows: 24 },
            state: State::Running,
            generation: 1,
            position: 1,
            created_at: 0,
            updated_at: 0,
            closed_at: None,
        };
        let session = manager.session(&row).unwrap();
        let process = Arc::new(Running {
            opencode: Mutex::default(),
            managed: Mutex::new(Some(runtime)),
            codex_role: false,
            codex_native: Default::default(),
            sign_in_account: None,
            generation: 1,
            tag: spec.tag.clone(),
            control: child.control,
            writer: Writer::start(
                child.input,
                4096,
                spec.tag,
                service.platform.trace.clone(),
                manager.wait_changed.clone(),
            ),
            tree: child.tree,
            resize: Mutex::default(),
            resize_unsettled: false.into(),
            agent: None,
            adapter_dirty: false.into(),
            dialogue: Mutex::default(),
            turn_end: Mutex::default(),
            launch: Mutex::default(),
            last_task_report: Default::default(),
            return_stop: Mutex::default(),
        });
        *session.running.lock().unwrap() = Some(process.clone());
        for (connection, kind, via) in [(1, "owner", "peer"), (2, "phone", "phone_session")] {
            let principal = serde_json::from_value(json!({"kind": kind, "via": via})).unwrap();
            session.lock_streams().attach(
                &session.ring,
                (connection, 1),
                Mode::Control,
                None,
                4096,
                &principal,
            );
            let request = InputArgs {
                stream: 1,
                expect_generation: 1,
                data: "dW5maW5pc2hlZAo=".into(),
            };
            let refusal = manager
                .input(
                    &service,
                    connection,
                    &request,
                    &service.lan.fence,
                    &principal,
                )
                .unwrap_err();
            assert_eq!(refusal.code, ErrorCode::Conflict);
            assert_eq!(refusal.details["reason"], "managed_dialogue");
            assert_eq!(process.writer.last_write(), None);
        }
        process.writer.stop();
        process.control.close(Duration::ZERO).unwrap();
    }
}
