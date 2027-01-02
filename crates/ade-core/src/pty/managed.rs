//! Managed turns share the role tab's generation and lifecycle fence.

use std::{
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
};

use ade_platform::Paths;
use serde_json::json;
use uuid::Uuid;

use super::{
    Manager, Result, Running, Session, Store, TerminalRecord,
    brought_back::{answer_let_through, keeps_letters, may_begin},
    ensure_open, expect_generation, terminal,
};
use crate::{
    agents::{
        claude::{
            LaunchPlan,
            managed_package::{self, Fetch},
        },
        continuation::{self, Choice},
        managed::{GoOn, Permission, Queue, conflict, queue_path},
        opencode::monitor::Monitor,
        waits::{Asked, Reset},
    },
    claude::Generation,
    ipc::{error, internal},
    store::{Episode, account_plan::AccountPlanMode},
    supervisor::{Service, timestamp},
    wire::{
        agents::{
            AccountClient, AdapterNote, AdapterState, AdapterVerification, DialogueSender,
            DialogueTurnAction, DialogueTurnArgs, DialogueTurnResult, ManagedHold,
        },
        common::{ErrorCode, Principal, PrincipalKind},
        tasks::TaskActor,
    },
};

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
    let store = service.store_handle().ok_or_else(internal)?;
    inherited_mode(
        &store.lock().expect("store poisoned"),
        &row.id,
        row.generation,
    )
}

pub(super) fn inherited_mode(store: &Store, terminal: &str, generation: u64) -> Result<bool> {
    Ok(store
        .claude_generation(terminal, generation)
        .map_err(crate::store::dispatch_journal::at!())?
        .is_some_and(|old| old.binding.notes.contains(&AdapterNote::ManagedDialogue)))
}

pub(super) fn prepare_inherited(
    service: &Service,
    store: &Mutex<Store>,
    terminal: &str,
    generation: u64,
) -> Result<()> {
    let managed = inherited_mode(&store.lock().expect("store poisoned"), terminal, generation)?;
    if managed {
        crate::claude::managed_package::prepare(service)?;
    }
    Ok(())
}

/// The tab says that a restart downloads the dialogue's Claude Code. It ends with this value,
/// however the download ends.
struct Downloading<'a> {
    service: &'a Service,
    store: &'a Mutex<Store>,
    session: Arc<Session>,
}

impl<'a> Downloading<'a> {
    fn begin(service: &'a Service, store: &'a Mutex<Store>, row: &TerminalRecord) -> Result<Self> {
        let session = service.pty.session(row)?;
        session.downloads.fetch_add(1, Ordering::AcqRel);
        let shown = Self {
            service,
            store,
            session,
        };
        shown.publish();
        Ok(shown)
    }

    fn publish(&self) {
        if let Ok(store) = self.store.lock()
            && let Ok(Some(row)) = store.terminal(&self.session.id)
        {
            let _ = self.service.pty.publish_updated(self.service, &store, row);
        }
    }
}

impl Drop for Downloading<'_> {
    fn drop(&mut self) {
        self.session.downloads.fetch_sub(1, Ordering::AcqRel);
        self.publish();
    }
}

/// `prepare` for the restart of this tab, called before its locks.
pub(super) fn prepare_restart(
    service: &Service,
    store: &Mutex<Store>,
    row: &TerminalRecord,
) -> Result<()> {
    let _shown = managed_package::needs_download(service)
        .then(|| Downloading::begin(service, store, row))
        .transpose()?;
    managed_package::prepare(service)
}

/// What an attempt finds of the package that the agent needs on an account.
pub(super) enum Package {
    /// It is there, or the agent needs none.
    There,
    /// It has just been downloaded. That takes a while, so the account is chosen again.
    Fetched,
    /// It did not come, and this attempt does not ask again.
    Missing,
}

/// Fetches the package that is not there for an agent which adehq itself is about to start on an
/// account of this client: before the locks, and before a running agent is stopped. A package that
/// is there is left alone: another start that looks at it would make this one fail.
pub(super) fn fetch_missing(
    service: &Service,
    store: &Mutex<Store>,
    fetch: &mut Fetch,
    client: AccountClient,
    (terminal, generation): (&str, u64),
) -> Result<Package> {
    let managed = client == AccountClient::ClaudeCode
        && inherited_mode(&store.lock().expect("store poisoned"), terminal, generation)?;
    if !managed || managed_package::is_there(service) {
        return Ok(Package::There);
    }
    if !fetch.once(service) {
        return Ok(Package::Missing);
    }
    #[cfg(test)]
    service.pty.pass_gate(terminal);
    Ok(Package::Fetched)
}

pub(super) fn writes_in_dialogue(generation: &crate::claude::Generation) -> bool {
    generation
        .binding
        .notes
        .contains(&AdapterNote::ManagedDialogue)
}

/// Who wrote a launch prompt, when the person did not. `own` is adehq's text: a handover or
/// a recovery, like every launch that nobody asked for.
pub(super) fn prompt_from(own: bool, asker: Option<&Principal>) -> Option<TaskActor> {
    let Some(asker) = asker.filter(|_| !own) else {
        return Some(TaskActor::Core);
    };
    match asker.kind {
        PrincipalKind::Role | PrincipalKind::Duty => {
            asker.role_id.clone().map(|role_id| TaskActor::Role {
                role_id,
                terminal_id: None,
                generation: None,
            })
        }
        PrincipalKind::Cli => asker
            .session
            .clone()
            .map(|session| TaskActor::Cli { session }),
        _ => None,
    }
}

/// The one place that says which clients have the mode. Another client joins here and in the
/// interface's `writesInDialogue`.
pub(super) fn check_launch_client(client: AccountClient, replay: bool) -> Result<()> {
    if client != AccountClient::ClaudeCode || replay {
        return Err(managed_unsupported());
    }
    Ok(())
}

fn managed_unsupported() -> crate::wire::common::Error<ErrorCode> {
    error(
        ErrorCode::Unsupported,
        "Write in Dialogue works only with Claude Code while its hooks are on. Start this role in the terminal instead.",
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

/// The hold describes a possible move. Only the picker checks today's room.
fn may_move(store: &Store, row: &TerminalRecord) -> Result<bool> {
    let Some(project) = &row.project_id else {
        return Ok(false);
    };
    let saved = store
        .project_account_plan(project)
        .map_err(super::store_failure)?;
    if !saved.plan.auto_move
        || store
            .active_move_block(&row.id)
            .map_err(super::store_failure)?
            .is_some()
    {
        return Ok(false);
    }
    let Some(source) = store
        .claude_account(&row.id, row.generation)
        .map_err(super::store_failure)?
    else {
        return Ok(false);
    };
    let managed = saved.mode == AccountPlanMode::Managed;
    let client = if managed {
        store.chosen_client(&row.id).map_err(super::store_failure)?
    } else {
        Some(source.client)
    };
    let other = |id: &str, candidate: Option<AccountClient>| {
        id != source.account_id && client.is_none_or(|chosen| candidate == Some(chosen))
    };
    Ok(saved
        .plan
        .allowed
        .iter()
        .any(|entry| other(&entry.account.account_id, entry.account.client))
        || managed
            && saved
                .plan
                .overflow
                .iter()
                .any(|entry| other(&entry.account_id, entry.client)))
}

impl Manager {
    /// Who sent the messages of this session that the person did not write, by the id the
    /// client's record gives them (adapters.md 13.6).
    pub(crate) fn dialogue_senders(
        &self,
        service: &Service,
        terminal: &str,
        generation: &crate::claude::Generation,
    ) -> Result<crate::dialogue::Senders> {
        let mut senders = crate::dialogue::Senders::new();
        let session = &generation.binding.session;
        let Some(session) = session
            .id
            .as_deref()
            .filter(|_| generation.binding.client == AccountClient::ClaudeCode)
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            return Ok(senders);
        };
        let path = queue_path(service.platform.paths.as_ref(), terminal, session);
        let queue = Queue::load(&path).map_err(|_| internal())?;
        // The answer has the number from before its first read, not the one from before this.
        service.read_rows(&mut None, |store| {
            for (id, mail, from) in queue.sent_by_others() {
                let id = id.to_string();
                let from = if let Some(mail) = mail {
                    store
                        .mail(&mail.to_string())
                        .map_err(super::store_failure)?
                        .map(|message| message.from)
                } else {
                    from.cloned()
                };
                let role = match &from {
                    // A role removed since then keeps its name on what it sent.
                    Some(TaskActor::Role { role_id, .. }) => store
                        .role_record(role_id, true)
                        .map_err(super::store_failure)?,
                    _ => None,
                };
                senders.insert(
                    id,
                    match (from, role) {
                        (_, Some(role)) => DialogueSender::Role {
                            title: role.shown_title().into(),
                        },
                        (Some(TaskActor::Cli { session }), _) => {
                            DialogueSender::Session { session }
                        }
                        // The notice itself is adehq's, also when the person wrote the letter.
                        _ => DialogueSender::Core,
                    },
                );
            }
            Ok(senders)
        })
    }

    /// Gives a recovered managed dialogue the line that tells it to go on, as a turn of adehq's
    /// with the episode's id (recovery.md, going on with the work). `kept` is what the writer
    /// found against it. A generation that runs no more has nothing to give it to.
    pub(crate) fn go_on(
        &self,
        episode: &Episode,
        adapter: &crate::claude::Generation,
        kept: Option<&'static str>,
        unread_dispatch: bool,
    ) -> Result<GoOn> {
        let offline = || conflict("managed_dialogue_offline");
        let session = self.get(&episode.terminal_id).ok_or_else(offline)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let process = session
            .running()
            .filter(|process| process.generation == adapter.generation)
            .ok_or_else(offline)?;
        let kept = match adapter.binding.state {
            AdapterState::AtLimit => Some("waiting"),
            _ => kept,
        };
        let id = Uuid::parse_str(&episode.id).map_err(|_| internal())?;
        let text = continuation::launch_line(episode.cause);
        let text = if unread_dispatch {
            continuation::with_unread_dispatch(text)
        } else {
            text
        };
        let held = process.writer.handover_held() || session.moving().is_some();
        let mut runtime = process.managed.lock().expect("managed transport poisoned");
        runtime
            .as_mut()
            .ok_or_else(offline)?
            .go_on(id, &text, (held, adapter.began_turn()), kept)
    }

    /// Time alone can begin a wait or end it, with nothing else on the tab to publish.
    pub(crate) fn wait_changed(&self, terminal: &str, generation: u64) {
        if let Some(process) = self
            .get(terminal)
            .and_then(|session| session.running())
            .filter(|process| process.generation == generation)
        {
            process.adapter_dirty.store(true, Ordering::Release);
        }
    }

    /// The request or question that is open in this generation (docs/contracts/waiting.md).
    pub(crate) fn asked(&self, terminal: &str, generation: u64) -> Asked {
        let Some(process) = self
            .get(terminal)
            .and_then(|session| session.running())
            .filter(|process| process.generation == generation)
        else {
            return Asked::default();
        };
        let request = process
            .managed
            .lock()
            .expect("managed transport poisoned")
            .as_ref()
            .map(|runtime| {
                let request = runtime
                    .open_request()
                    .map(|(id, question)| (id.to_owned(), question));
                (request, runtime.addressed())
            });
        let mut asked = process
            .agent
            .as_ref()
            .map(crate::notifications::Agent::asked_in_terminal)
            .unwrap_or_default();
        asked.addressed = process.writer.owner_input().submissions > 0;
        let in_dialogue = request.is_some();
        if let Some((request, message)) = request {
            asked.addressed = message;
            if let Some((id, question)) = request {
                asked.request = Some(id);
                asked.question = question;
            }
        }
        let monitor = process.opencode.lock().expect("OpenCode monitor poisoned");
        if let Some(open) = monitor.as_ref().and_then(Monitor::unanswered) {
            asked.request = open.id;
            asked.question = open.question;
        }
        drop(monitor);
        asked.reset = self.limit_reset(terminal, &process).map(|reset| Reset {
            written: reset.written || in_dialogue && asked.addressed,
            ..reset
        });
        (asked.obstacle, asked.paid_elsewhere) = self.obstacle(terminal, generation);
        asked.letters_kept = process.letters_kept();
        asked.payer_changed = process.payer_changed();
        asked.by_room = self.by_room(terminal, generation);
        asked.limit_of = self.limit_of(terminal, generation);
        let open_wait = process.open_wait.lock().expect("open wait poisoned");
        asked.unwoken = open_wait.unwoken.idle();
        drop(open_wait);
        asked
    }

    pub(crate) fn dialogue_turn(
        &self,
        service: &Service,
        principal: &Principal,
        args: &DialogueTurnArgs,
    ) -> Result<DialogueTurnResult> {
        let shared = service.store_handle().ok_or_else(internal)?;
        let row = terminal(&shared.lock().expect("store poisoned"), &args.terminal_id)?;
        let session = self.session(&row)?;
        let lifecycle = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let (adapter, lease_ended, may_move, quota) = {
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
                });
            if adapter.is_none() {
                let _pass = super::enter(&service.lan.fence, principal)?;
                if store
                    .role_id(&row.id)
                    .map_err(super::store_failure)?
                    .is_none()
                {
                    return Err(conflict("managed_dialogue_unavailable"));
                }
                let paths = service.platform.paths.as_ref();
                // Outside managed Dialogue all the tab's sessions are previous.
                let path = queue_path(paths, &row.id, Uuid::nil());
                let mut queue = Queue::open(&path).map_err(|_| internal())?;
                let id = match args.action {
                    DialogueTurnAction::Status { id } => id,
                    DialogueTurnAction::ForgetWaiting { id } => {
                        session.refuse_moving()?;
                        queue.forget_waiting(paths, id)?;
                        None
                    }
                    _ => return Err(conflict("managed_dialogue_unavailable")),
                };
                return Ok(queue.view(id, false));
            }
            let adapter = adapter.ok_or_else(internal)?;
            let quota = if row.state == super::State::Running
                && matches!(principal.kind, PrincipalKind::Owner | PrincipalKind::Phone)
                && matches!(
                    args.action,
                    DialogueTurnAction::Submit { .. } | DialogueTurnAction::SendWaiting { .. }
                ) {
                super::message_limit_question(service, &store, &row.id, row.generation)
            } else {
                None
            };
            (adapter, ended, may_move(&store, &row)?, quota)
        };
        let pass = super::enter(&service.lan.fence, principal)?;
        if let Some(process) = session
            .running()
            .filter(|process| process.generation == args.expect_generation)
        {
            let mut managed = process.managed.lock().expect("managed transport poisoned");
            if let Some(runtime) = managed.as_mut() {
                if !matches!(
                    args.action,
                    DialogueTurnAction::Status { .. } | DialogueTurnAction::Input { .. }
                ) {
                    session.refuse_moving()?;
                    if process.writer.handover_held() {
                        return Err(super::input::handover_conflict());
                    }
                }
                let sends = quota.is_some() && runtime.sends_message(&args.action);
                let mut result = runtime.action(&args.action)?;
                result.hold = runtime.held_until().map(|until| ManagedHold {
                    until: timestamp(until),
                    may_move,
                });
                drop(managed);
                drop(pass);
                drop(lifecycle);
                if sends {
                    service.read_limits_after_message(quota);
                }
                return Ok(result);
            }
        }
        let vendor = adapter
            .binding
            .session
            .id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| conflict("managed_dialogue_unavailable"))?;
        let paths = service.platform.paths.as_ref();
        let path = queue_path(paths, &args.terminal_id, vendor);
        let mut queue = Queue::open(&path).map_err(|_| internal())?;
        let (id, withdrawn) = match args.action {
            DialogueTurnAction::Status { id } => (id, None),
            DialogueTurnAction::Withdraw { id } => {
                session.refuse_moving()?;
                let taken = queue.withdraw(id)?;
                queue.save(paths, &path)?;
                (None, Some(taken))
            }
            DialogueTurnAction::TakeWaiting { id, claim } => {
                session.refuse_moving()?;
                (None, Some(queue.take_waiting(paths, id, claim)?))
            }
            _ => return Err(conflict("managed_dialogue_offline")),
        };
        // A stopped tab can report the durable acknowledgment immediately. The
        // next launch checks the transcript once before sending any queued turn.
        if lease_ended {
            queue.recover(None);
        }
        Ok(DialogueTurnResult {
            withdrawn,
            ..queue.view(id, false)
        })
    }
}

/// The letter that a dialogue at rest is to be told of.
fn letter_for(
    service: &Service,
    store: &Store,
    session: &Session,
    process: &Running,
    adapter: &Generation,
    noticed: &[String],
) -> Option<Uuid> {
    let row = store.terminal(&session.id).ok()??;
    if adapter.binding.session.verification != AdapterVerification::Verified
        || adapter.binding.state != AdapterState::WaitingInput
        || adapter.continuation == Some(Choice::AfterProof)
            && service
                .recovery
                .holds_mail(store, &adapter.binding.role_id, process.generation)
    {
        return None;
    }
    store
        .managed_mail_notice(
            row.project_id.as_deref()?,
            &adapter.binding.role_id,
            noticed,
        )
        .ok()
        .flatten()
        .and_then(|id| Uuid::parse_str(&id).ok())
}

pub(super) fn tick(
    service: &Service,
    store: &Mutex<Store>,
    session: &Session,
    process: &Running,
) -> Option<Permission> {
    let (noticed, others, admitted_prompt, stands) = {
        let runtime = process.managed.lock().expect("managed transport poisoned");
        let runtime = runtime.as_ref()?;
        (
            runtime.idle().then(|| runtime.noticed()),
            runtime.others_wait(),
            runtime.has_admitted_prompt(),
            runtime.stands(),
        )
    };
    let held = process.writer.handover_held() || session.moving().is_some();
    let looked = (!held && (noticed.is_some() || others || admitted_prompt))
        .then(|| {
            let store = store.lock().expect("store poisoned");
            let adapter = store
                .claude_generation(&session.id, process.generation)
                .ok()??;
            let mail = noticed.as_ref().and_then(|noticed| {
                let mut noticed = noticed.clone();
                if let Some(turn) = adapter.key_sign_in_mail_turn
                    && !super::key_sign_in::held(&store, &adapter)
                    && let Some(letter) = process
                        .managed
                        .lock()
                        .expect("managed transport poisoned")
                        .as_ref()
                        .and_then(|runtime| runtime.retry_letter(turn))
                {
                    // Only the still-queued or returned letter of this failed turn can retry.
                    let letter = letter.to_string();
                    noticed.retain(|announced| *announced != letter);
                }
                letter_for(service, &store, session, process, &adapter, &noticed)
            });
            // Only something that would begin a turn is a reason to look who pays for it.
            let keeps = (mail.is_some() || others)
                && !may_begin(service, &store, &session.id, process, &adapter, stands);
            let mail = if keeps && mail.is_some() {
                // The person's own answer can go where they read what is not known.
                let noticed = noticed.as_deref().unwrap_or_default();
                answer_let_through(service, &store, &session.id, process, &adapter, noticed)
            } else {
                mail
            };
            let keeps_admitted = admitted_prompt
                && keeps_letters(service, &store, &session.id, process, &adapter).is_some();
            Some((mail, keeps, keeps_admitted))
        })
        .flatten();
    // Without the record what others wrote waits for the next look.
    let (mail, keeps, keeps_admitted) = looked.unwrap_or((None, true, true));
    let mut runtime = process.managed.lock().expect("managed transport poisoned");
    let runtime = runtime.as_mut()?;
    if !held {
        // One that came since the look above waits for the next.
        let keeps = keeps && runtime.others_wait();
        runtime.keep_others(keeps);
        runtime.keep_admitted_prompt(keeps_admitted);
    }
    if runtime.tick(mail, held).is_err() {
        service.trace("managed_turn.update_failed");
    }
    let permission = runtime.permission();
    if matches!(permission, Some(Permission::Asked | Permission::Settled)) {
        // The next request can wait in the same state, with only its id new.
        process.adapter_dirty.store(true, Ordering::Release);
    }
    permission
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
            common::{AuthScheme, Size},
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
    fn a_launch_prompt_names_its_author_unless_the_person_wrote_it() {
        let asker = |kind| Principal {
            role_id: Some("01a254bc-f780-7003-8003-5eed00000005".into()),
            session: Some("night-lead".into()),
            ..principal(kind, AuthScheme::Peer)
        };
        let role = Some(TaskActor::Role {
            role_id: "01a254bc-f780-7003-8003-5eed00000005".into(),
            terminal_id: None,
            generation: None,
        });
        let session = Some(TaskActor::Cli {
            session: "night-lead".into(),
        });
        for (kind, expected) in [
            (PrincipalKind::Owner, None),
            (PrincipalKind::Phone, None),
            (PrincipalKind::Role, role.clone()),
            (PrincipalKind::Duty, role),
            (PrincipalKind::Cli, session),
        ] {
            assert_eq!(prompt_from(false, Some(&asker(kind))), expected);
            assert_eq!(prompt_from(true, Some(&asker(kind))), Some(TaskActor::Core));
        }
        assert_eq!(prompt_from(false, None), Some(TaskActor::Core));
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
            server: Mutex::default(),
            managed: Mutex::new(Some(runtime)),
            codex_role: false,
            codex_native: Default::default(),
            sign_in_account: None,
            owned_key: None,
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
            claude_resume: false,
            ownership_dialog: Mutex::default(),
            adapter_dirty: false.into(),
            dialogue: Mutex::default(),
            hand_session: None,
            turn_end: Mutex::default(),
            launch: Mutex::default(),
            last_task_report: Default::default(),
            turn_processes: Default::default(),
            open_wait: Mutex::default(),
            mail_wake: Default::default(),
            payer: Default::default(),
            gate_pending: false.into(),
            start_bound_move: false.into(),
            end_started: false.into(),
            returns: Mutex::default(),
            ending: Mutex::default(),
            told: Mutex::default(),
            owed_reports: Mutex::default(),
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
    fn managed_launch_requires_claude_hooks_and_trust() {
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
            let refused = check_launch_client(client, replay).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Unsupported);
            assert_eq!(refused.details["what"], "managed_dialogue");
            assert!(refused.details.get("reason").is_none());
        }
        check_launch_client(AccountClient::ClaudeCode, false).unwrap();
        let refused =
            crate::claude::managed_package::check_launch_version(Some("0.0.0 (Claude Code)"))
                .unwrap_err();
        assert_eq!(
            serde_json::Value::Object(refused.details),
            json!({
                "what": "managed_dialogue",
                "reason": "client_version",
                "installed_version": "0.0.0",
                "supported_version": include_str!("../../runtime/claude-managed-version.txt").trim(),
            })
        );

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

        // A message that waits in a stopped agent's queue still comes back (ADE-741).
        let waiting = Uuid::parse_str("5e0d7a51-2c37-4f0a-9a43-0c5f8f0a6b11").unwrap();
        let queue: Queue = serde_json::from_value(json!([{
            "view": {"id": id, "state": "submitting", "mail": false},
            "text": "send once", "digest": vec![0u8; 32],
        }, {
            "view": {"id": waiting, "state": "queued", "mail": false},
            "text": "not yet", "digest": vec![0u8; 32],
        }]))
        .unwrap();
        queue.save(service.platform.paths.as_ref(), &path).unwrap();
        args.action = DialogueTurnAction::Withdraw { id: waiting };
        for _ in 0..2 {
            let result = service
                .pty
                .dialogue_turn(&service, &principal, &args)
                .unwrap();
            assert!(!result.online);
            assert_eq!(result.queued, 0);
            assert_eq!(result.withdrawn.unwrap().text, "not yet");
            // The turn before it still waits for the check of the next launch.
            assert_eq!(
                Queue::load(&path)
                    .unwrap()
                    .view(Some(id), false)
                    .submission
                    .unwrap()
                    .state,
                ManagedTurnState::Submitting
            );
        }
        args.action = DialogueTurnAction::Withdraw { id };
        let refused = service
            .pty
            .dialogue_turn(&service, &principal, &args)
            .err()
            .unwrap();
        assert_eq!(refused.details["reason"], "turn_changed");
    }
}
