//! Managed turns share the role tab's generation and lifecycle fence.

use std::{path::Path, sync::Mutex};

use ade_platform::Paths;
use serde_json::json;
use uuid::Uuid;

use super::{
    Manager, Result, Running, Session, Store, TerminalRecord, ensure_open, expect_generation,
    terminal,
};
use crate::{
    agents::{
        claude::{LaunchPlan, MIN_VERSION, version_at_least},
        managed::{Queue, conflict, queue_path},
    },
    ipc::{error, internal},
    supervisor::Service,
    wire::{
        agents::{
            AccountClient, AdapterNote, AdapterVerification, DialogueTurnAction, DialogueTurnArgs,
            DialogueTurnResult,
        },
        common::{ErrorCode, Principal},
    },
};

const MANAGED_CLAUDE_VERSION: &str = "2.1.345";

pub(super) fn launch_mode(
    service: &Service,
    row: &TerminalRecord,
    client: AccountClient,
    requested: Option<bool>,
) -> Result<bool> {
    if let Some(requested) = requested {
        return Ok(requested);
    }
    if client != AccountClient::ClaudeCode || row.generation == 0 {
        return Ok(false);
    }
    Ok(service
        .store_handle()
        .ok_or_else(internal)?
        .lock()
        .expect("store poisoned")
        .claude_generation(&row.id, row.generation)
        .map_err(super::store_failure)?
        .is_some_and(|old| old.binding.notes.contains(&AdapterNote::ManagedDialogue)))
}

pub(super) fn check_launch_version(
    client: AccountClient,
    client_version: Option<&str>,
    replay: bool,
) -> Result<()> {
    if client != AccountClient::ClaudeCode || replay {
        return Err(managed_unsupported());
    }
    let installed = client_version.and_then(|version| version.split_whitespace().next());
    if installed != Some(MANAGED_CLAUDE_VERSION) {
        return Err(error(
            ErrorCode::Unsupported,
            &format!("Managed dialogue requires Claude Code {MANAGED_CLAUDE_VERSION}"),
            false,
            json!({
                "what": "managed_dialogue",
                "reason": "client_version",
                "installed_version": installed,
                "supported_version": MANAGED_CLAUDE_VERSION,
                "terminal_resume_supported": installed.is_some_and(|version| version_at_least(version, MIN_VERSION)),
            }),
        ));
    }
    Ok(())
}

fn managed_unsupported() -> crate::wire::common::Error<ErrorCode> {
    error(
        ErrorCode::Unsupported,
        &format!(
            "Managed dialogue requires Claude Code {MANAGED_CLAUDE_VERSION} with hooks enabled"
        ),
        false,
        json!({"what": "managed_dialogue"}),
    )
}

pub(super) fn prepare_launch(
    paths: &dyn Paths,
    project: &Path,
    plan: &mut LaunchPlan,
    skip_trust: bool,
    prompt: Option<&str>,
) -> Result<()> {
    if plan.settings.is_none() {
        return Err(managed_unsupported());
    }
    if !skip_trust && !crate::agents::folder_trust::claude_trusted(paths, &plan.spec, project) {
        return Err(error(
            ErrorCode::PermissionDenied,
            "Trust this workspace in Claude Code before using the ADE composer",
            false,
            json!({"reason": "managed_dialogue_folder_trust"}),
        ));
    }
    plan.use_managed_dialogue(prompt).map_err(|_| internal())
}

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
    use std::{fs, sync::Arc, time::Duration};

    use ade_platform::{CanonicalPath, Environment, LaunchSpec, PtySize, fake};

    use super::*;
    use crate::{
        agents::{
            claude::{LaunchAccount, LaunchRequest},
            managed::Runtime,
        },
        pty::Writer,
        store::{Change, EndReason, GenerationRecord, GenerationState, UnitKind},
        wire::{
            accounts::{AccountKind, ResolvedBy},
            agents::ManagedTurnState,
            common::{AuthScheme, PrincipalKind, Size},
            terminals::{InputArgs, Mode, Shell, State, Survivors},
        },
    };

    fn principal(kind: PrincipalKind, via: AuthScheme) -> Principal {
        Principal {
            kind,
            via,
            role_id: None,
            project_id: None,
            generation: None,
            device_id: (kind == PrincipalKind::Phone).then(|| Uuid::now_v7().to_string()),
            set: None,
            session: None,
        }
    }

    fn terminal_row(cwd: CanonicalPath, state: State) -> TerminalRecord {
        TerminalRecord {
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
            state,
            generation: 1,
            position: 1,
            created_at: 0,
            updated_at: 0,
            closed_at: None,
        }
    }

    fn claude_plan(row: &TerminalRecord, home: &Path) -> LaunchPlan {
        let root = row.cwd_canonical.as_path();
        let account = LaunchAccount {
            account_id: "01a254bc-f780-7004-8004-5eed00000004".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: root.join("claude"),
            home: Some(home.to_owned()),
            client_version: Some("2.1.345".into()),
        };
        LaunchPlan::build(
            LaunchRequest {
                terminal_id: &row.id,
                role_id: "01a254bc-f780-7009-8009-5eed00000009",
                generation: row.generation,
                cwd: root,
                owner_home: home,
                account: &account,
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "Managed role",
                forwarder: &root.join("ade-core"),
                generation_dir: &root.join("generation"),
            },
            Environment::new(),
            0,
        )
        .unwrap()
    }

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
        let row = terminal_row(cwd, State::Running);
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
        for (connection, kind, via) in [
            (1, PrincipalKind::Owner, AuthScheme::Peer),
            (2, PrincipalKind::Phone, AuthScheme::PhoneSession),
        ] {
            let principal = principal(kind, via);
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

    #[test]
    fn managed_launch_refuses_the_wrong_client_version_hooks_and_trust() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(&root)).unwrap();
        let paths = platform.paths.as_ref();
        let row = terminal_row(paths.canonicalize(&root).unwrap(), State::Exited);
        let home = paths.home();
        fs::create_dir_all(home).unwrap();

        for (client, replay) in [
            (AccountClient::Codex, false),
            (AccountClient::ClaudeCode, true),
        ] {
            let refused = check_launch_version(client, Some("2.1.345"), replay).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Unsupported);
            assert_eq!(refused.details["what"], "managed_dialogue");
            assert!(refused.details.get("reason").is_none());
        }
        for (detected, version, resume) in [
            (Some("2.1.346 (Claude Code)"), Some("2.1.346"), true),
            (Some("2.1.233"), Some("2.1.233"), false),
            (None, None, false),
        ] {
            let refused =
                check_launch_version(AccountClient::ClaudeCode, detected, false).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Unsupported);
            assert_eq!(refused.details["what"], "managed_dialogue");
            assert_eq!(refused.details["reason"], "client_version");
            assert_eq!(refused.details["installed_version"], json!(version));
            assert_eq!(refused.details["supported_version"], "2.1.345");
            assert_eq!(refused.details["terminal_resume_supported"], resume);
        }
        check_launch_version(
            AccountClient::ClaudeCode,
            Some("2.1.345 (Claude Code)"),
            false,
        )
        .unwrap();

        let mut plan = claude_plan(&row, home);
        plan.settings = None;
        let refused = prepare_launch(paths, &root, &mut plan, true, None).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unsupported);
        assert!(refused.details.get("reason").is_none());
        plan.settings = Some(json!({}));
        let configure = |plan: &mut LaunchPlan| prepare_launch(paths, &root, plan, false, None);
        let refused = configure(&mut plan).unwrap_err();
        assert_eq!(refused.code, ErrorCode::PermissionDenied);
        assert_eq!(refused.details["reason"], "managed_dialogue_folder_trust");

        fs::write(
            home.join(".claude.json"),
            json!({"projects": {root.to_str().unwrap(): {"hasTrustDialogAccepted": true}}})
                .to_string(),
        )
        .unwrap();
        configure(&mut plan).unwrap();
        assert!(
            plan.generation
                .binding
                .notes
                .contains(&AdapterNote::ManagedDialogue)
        );
    }

    #[test]
    fn stopped_managed_generation_preserves_mode_and_reports_unconfirmed_turn_offline() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(&root)).unwrap();
        let cwd = platform.paths.canonicalize(&root).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let row = terminal_row(cwd.clone(), State::Exited);
        let generation = GenerationRecord {
            terminal_id: row.id.clone(),
            n: row.generation,
            op_id: None,
            state: GenerationState::Ended,
            boot: platform.processes.boot_id(),
            process: None,
            tree: None,
            unit_kind: UnitKind::Session,
            cwd_canonical: cwd.clone(),
            core_instance: Uuid::now_v7().to_string(),
            started_at: 0,
            ended_at: Some(1),
            end_reason: Some(EndReason::Exited),
            exit_status: None,
            forced: None,
            final_seq: Some(0),
            survivors: Survivors::None,
        };
        store
            .apply(&[
                Change::PutTerminal(&row),
                Change::PutGeneration(&generation),
            ])
            .unwrap();
        let mut plan = claude_plan(&row, platform.paths.home());
        plan.use_managed_dialogue(None).unwrap();
        store.put_claude_plan(&row.id, &plan).unwrap();
        let vendor =
            Uuid::parse_str(plan.generation.binding.session.id.as_deref().unwrap()).unwrap();
        let id = Uuid::parse_str("1f799c76-62a4-4bdf-8005-2d18e62a4b06").unwrap();
        let path = queue_path(platform.paths.as_ref(), &row.id, vendor);
        let queue: Queue = serde_json::from_value(json!([{
            "view": {"id": id, "state": "submitting", "mail": false},
            "text": "send once", "digest": vec![0u8; 32],
        }]))
        .unwrap();
        queue.save(platform.paths.as_ref(), &path).unwrap();
        let service = Service::new(
            platform,
            guard,
            cwd,
            crate::ipc::default_limits(),
            Manager::new(4096, 10, Duration::from_secs(1)),
        )
        .unwrap();
        *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));

        // Relaunch, queued dispatch and window-close restore use this same mode lookup.
        assert!(launch_mode(&service, &row, AccountClient::ClaudeCode, None).unwrap());
        assert!(!launch_mode(&service, &row, AccountClient::Codex, None).unwrap());
        assert!(!launch_mode(&service, &row, AccountClient::ClaudeCode, Some(false)).unwrap());

        let principal = principal(PrincipalKind::Owner, AuthScheme::Peer);
        let mut args = DialogueTurnArgs {
            terminal_id: row.id,
            expect_generation: generation.n,
            action: DialogueTurnAction::Status { id: Some(id) },
        };
        let result = service
            .pty
            .dialogue_turn(&service, &principal, &args)
            .unwrap();
        assert!(!result.online);
        assert_eq!(result.submission.unwrap().state, ManagedTurnState::Unknown);
        assert_eq!(
            Queue::load(&path)
                .unwrap()
                .view(Some(id), false)
                .submission
                .unwrap()
                .state,
            ManagedTurnState::Submitting
        );
        args.action = DialogueTurnAction::Submit {
            id,
            text: "send once".into(),
        };
        let refused = service
            .pty
            .dialogue_turn(&service, &principal, &args)
            .err()
            .unwrap();
        assert_eq!(refused.details["reason"], "managed_dialogue_offline");
    }
}
