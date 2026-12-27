//! The deliberate desktop stop and the next start share the role lifecycle.

use std::io::{Read, Seek, SeekFrom};

use crate::{
    store::{
        StoreError,
        window_close::{RestoreList, RestoreRole, StopState},
    },
    wire::{
        accounts::{
            Account, AccountKind, AccountOverage, LimitVerdict, PaidElsewhere,
            parse_limit_timestamp,
        },
        agents::{AdapterBinding, AdapterLimit, AdapterState},
        session::{RestoreOutcome, UnavailableReason},
    },
};

use super::super::moves::{billing_environment, paid_elsewhere};
use super::*;

const REST_WAIT_MS: u32 = 5_000;
const INTERRUPT_WAIT_MS: u32 = 8_000;
const CLAUDE_QUIET_MS: i64 = 2_000;
const INTERRUPT_TAIL_BYTES: u64 = 64 * 1024;

pub(crate) fn active_limit(binding: &AdapterBinding) -> Option<AdapterLimit> {
    (binding.state == AdapterState::AtLimit)
        .then(|| binding.limit.clone())
        .flatten()
}

/// What adehq knows of who pays for an agent that comes back with the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Payer {
    /// The close was cancelled, and the agent worked a moment ago.
    Same,
    /// The client has not been asked since the window was opened.
    Unasked,
    /// The client has just said that the plan pays.
    Plan,
}

/// What became of one agent of the list.
pub(crate) enum Returned {
    Told(RestoreOutcome),
    /// The close has changed nothing for it, or the person has started it since.
    Untouched,
    /// Its client has to say first who pays.
    Waits,
}

/// What adehq knows of who pays for an agent, without a question.
pub(crate) enum Known {
    /// The person has said themself that the account can cost money, or no client names a payer there.
    Agreed,
    Key,
    /// Something hides who pays, and it is no key.
    Hidden(PaidElsewhere),
    /// Only the client can say it.
    Unasked,
}

/// Whether the client of this account can name another payer than the plan that the person gave the
/// account. Where the person themself has said that the account can cost money, nothing changes for
/// them. A key that only the client has named is not their word.
fn can_name_a_payer(account: &Account) -> bool {
    matches!(
        account.client,
        AccountClient::ClaudeCode | AccountClient::Codex
    ) && account.kind == AccountKind::Subscription
        && account.overage == AccountOverage::None
}

struct CloseInterrupt {
    sent_at: i64,
    transcript: Option<(PathBuf, u64)>,
}

impl CloseInterrupt {
    fn recorded_by_claude(&self, adapter: &crate::claude::Generation) -> bool {
        let Some((path, before)) = &self.transcript else {
            return false;
        };
        let read = || -> std::io::Result<Vec<u8>> {
            adapter.profile.require_current()?;
            let mut file = ade_platform::open_regular_nofollow(path)?;
            let start = file.metadata()?.len().saturating_sub(INTERRUPT_TAIL_BYTES);
            file.seek(SeekFrom::Start(start.max(*before)))?;
            let mut bytes = Vec::new();
            file.take(INTERRUPT_TAIL_BYTES).read_to_end(&mut bytes)?;
            adapter.profile.require_current()?;
            Ok(bytes)
        };
        read().is_ok_and(|bytes| {
            bytes.split_inclusive(|byte| *byte == b'\n').any(|line| {
                if !line.ends_with(b"\n") {
                    return false;
                }
                let Ok(row) = serde_json::from_slice::<serde_json::Value>(line) else {
                    return false;
                };
                let interrupted = |text: &serde_json::Value| {
                    matches!(
                        text.as_str(),
                        Some(
                            "[Request interrupted by user]"
                                | "[Request interrupted by user for tool use]"
                        )
                    )
                };
                let content = &row["message"]["content"];
                row["type"] == "user"
                    && row["isSidechain"] != true
                    && (interrupted(content)
                        || content.as_array().is_some_and(|blocks| {
                            blocks
                                .iter()
                                .any(|block| block["type"] == "text" && interrupted(&block["text"]))
                        }))
            })
        })
    }
}

/// The agents that run now. One that was stopped for its successor counts as well: its successor
/// gets no start any more, so only this list brings the agent back.
pub(crate) fn capture(
    manager: &Manager,
    store: &Store,
) -> std::result::Result<RestoreList, StoreError> {
    let roles = store
        .roles(None, false)?
        .into_iter()
        .filter_map(|role| Some((role.terminal_id.clone()?, role)))
        .collect::<std::collections::HashMap<_, _>>();
    let mut list = RestoreList {
        tabs: Vec::new(),
        roles: Vec::new(),
        committed: false,
        opening: None,
    };
    for row in store.terminals(None, false)? {
        list.tabs.push(row.id.clone());
        let Some(role) = roles.get(&row.id) else {
            continue;
        };
        // The window close stops local agents too. Only explicit resume may start them again.
        let stopped = if matches!(row.state, State::Running | State::Starting) {
            None
        } else if let Some(rested) = manager.replaced(&row.id, row.generation) {
            Some(if rested {
                StopState::AtRest
            } else {
                StopState::Interrupted
            })
        } else {
            continue;
        };
        let adapter =
            store
                .claude_generation(&row.id, row.generation)?
                .ok_or(StoreError::InvalidData(
                    "live role tab has no adapter generation",
                ))?;
        let account_id = store
            .claude_account(&row.id, row.generation)?
            .map(|binding| binding.account_id);
        let binding = adapter.binding;
        list.roles.push(RestoreRole {
            role_id: role.id.clone(),
            project_id: role.project_id.clone(),
            title: role.shown_title().into(),
            terminal_id: row.id,
            generation: row.generation,
            client: binding.client,
            limit: active_limit(&binding),
            session: binding.session,
            can_resume: !binding.notes.contains(&AdapterNote::UnsupportedVersion),
            model: binding.model,
            effort: binding.effort,
            account_id,
            worktree_id: row.worktree_id,
            cwd: row.cwd,
            stopped,
            escape_sent: false,
            problem: None,
            waits: false,
        });
    }
    // Those that still wait since the last opening come back at the next one.
    if let Some(earlier) = store.restore_list()?.filter(|list| list.committed) {
        for role in earlier.roles.into_iter().filter(|role| role.waits) {
            if !list.roles.iter().any(|one| one.role_id == role.role_id) {
                list.roles.push(role);
            }
        }
    }
    Ok(list)
}

fn waits(adapter: &crate::agents::claude::Generation) -> bool {
    adapter.binding.state == AdapterState::WaitingInput || adapter.carried().is_some()
}

/// The agent has waited for its person since the last write to its tab.
fn waiting_since(adapter: &crate::agents::claude::Generation, last_write: Option<i64>) -> bool {
    waits(adapter)
        && last_write.is_some_and(|write| {
            parse_limit_timestamp(&adapter.binding.state_since).is_some_and(|since| since >= write)
        })
}

impl crate::pty::Running {
    fn ordinary_idle(
        &self,
        adapter: &crate::agents::claude::Generation,
        last_write: Option<i64>,
    ) -> bool {
        adapter.confirmed_idle(last_write)
            || self.turn_ended(last_write, &adapter.binding.session)
            || adapter.quiet_since_limit(last_write)
            || waits(adapter) && last_write.is_none()
    }

    /// Whether a stop now cuts off no work.
    pub(in crate::pty) fn at_rest(
        &self,
        adapter: &crate::agents::claude::Generation,
        last_write: Option<i64>,
    ) -> bool {
        self.ordinary_idle(adapter, last_write)
            || adapter.binding.client == AccountClient::ClaudeCode
                && waiting_since(adapter, last_write)
    }
}

impl Manager {
    /// Whether the agent of `generation` was at rest when it was stopped for a successor that is
    /// not stored yet. `None` when it was not stopped for one.
    fn replaced(&self, terminal: &str, generation: u64) -> Option<bool> {
        let session = self.get(terminal)?;
        let replaced = *session.replaced.lock().expect("PTY successor poisoned");
        replaced
            .filter(|(stopped, _)| *stopped == generation)
            .map(|(_, rested)| rested)
    }

    /// Whether an agent runs now.
    pub(crate) fn agents_run(&self, store: &Store) -> bool {
        self.all().iter().any(|session| {
            session.running().is_some() && matches!(store.role_id(&session.id), Ok(Some(_)))
        })
    }

    pub(crate) fn stop_for_window_close(
        &self,
        service: &Service,
        store: &SharedStore,
        entry: &mut RestoreRole,
    ) {
        match self.stop_for_window_close_inner(service, store, entry) {
            Ok(outcome) => entry.stopped = Some(outcome),
            Err(failure) => {
                entry.stopped = Some(StopState::Failed);
                entry.problem = Some(
                    failure
                        .details
                        .get("reason")
                        .cloned()
                        .or_else(|| serde_json::to_value(failure.code).ok())
                        .and_then(|value| value.as_str().map(str::to_owned))
                        .unwrap_or_else(|| "stop_failed".into()),
                );
            }
        }
    }

    fn stop_for_window_close_inner(
        &self,
        service: &Service,
        store: &SharedStore,
        entry: &mut RestoreRole,
    ) -> Result<StopState> {
        let row = {
            let store = store.lock().expect("store poisoned");
            let row = terminal(&store, &entry.terminal_id)?;
            expect_generation(row.generation, Some(entry.generation))?;
            row
        };
        let session = self.session(&row)?;
        session.refuse_moving()?;
        let not_idle = || {
            error(
                ErrorCode::NotIdle,
                "The agent did not stop its turn",
                true,
                json!({}),
            )
        };
        let (fence, outcome) =
            if let Some(fence) = self.window_stop_fence(store, &session, REST_WAIT_MS, None)? {
                (fence, StopState::AtRest)
            } else {
                // Capture the verified transcript's length before Escape so
                // a marker from an earlier turn cannot settle this one.
                let transcript = if entry.client == AccountClient::ClaudeCode {
                    let adapter = store
                        .lock()
                        .expect("store poisoned")
                        .claude_generation(&entry.terminal_id, entry.generation)
                        .map_err(store_failure)?;
                    adapter.and_then(|adapter| {
                        let transcript = adapter.transcript().ok().flatten()?;
                        let len = std::fs::metadata(&transcript.path).ok()?.len();
                        adapter.profile.current().then_some((transcript.path, len))
                    })
                } else {
                    None
                };
                let interrupt = CloseInterrupt {
                    sent_at: now(),
                    transcript,
                };
                {
                    // A pending return stop does not send keystrokes. If the owner
                    // closes anyway, the explicit core shutdown handles this process.
                    let store = store.lock().expect("store poisoned");
                    if store
                        .return_stop(&entry.terminal_id, entry.generation)
                        .map_err(store_failure)?
                        .is_some()
                    {
                        return Err(not_idle());
                    }
                    if let Some(process) = session.running() {
                        // Escape interrupts a regular window-close turn.
                        process.writer.priority(vec![0x1b])?;
                        entry.escape_sent = true;
                    }
                }
                let fence = self
                    .window_stop_fence(store, &session, INTERRUPT_WAIT_MS, Some(&interrupt))?
                    .ok_or_else(not_idle)?;
                (fence, StopState::Interrupted)
            };
        if let Some(adapter) = store
            .lock()
            .expect("store poisoned")
            .claude_generation(&entry.terminal_id, entry.generation)
            .map_err(store_failure)?
        {
            entry.limit = active_limit(&adapter.binding).or(entry.limit.take());
        }
        self.stop_role_process(service, store, &session, None, None)?;
        drop(fence);

        let store = store.lock().expect("store poisoned");
        let ended = store
            .generation(&entry.terminal_id, entry.generation)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        if ended.ended_at.is_none() || ended.survivors != Survivors::None {
            return Ok(StopState::Failed);
        }
        // The client can bind or transition its session while finishing the turn.
        if let Some(adapter) = store
            .claude_generation(&entry.terminal_id, entry.generation)
            .map_err(store_failure)?
        {
            entry.session = adapter.binding.session;
        }
        Ok(outcome)
    }

    fn window_stop_fence<'a>(
        &self,
        store: &SharedStore,
        session: &'a Session,
        wait_ms: u32,
        interrupt: Option<&CloseInterrupt>,
    ) -> Result<Option<MutexGuard<'a, ()>>> {
        let _pending = session.pending_stop();
        let deadline = Instant::now() + Duration::from_millis(wait_ms.into());
        loop {
            self.check_stopping()?;
            if let Ok(fence) = session.lifecycle.try_lock() {
                let Some(process) = session.running() else {
                    return Ok(Some(fence));
                };
                let adapter = store
                    .lock()
                    .expect("store poisoned")
                    .claude_generation(&session.id, process.generation)
                    .map_err(store_failure)?;
                if let Some(adapter) = adapter {
                    // The person closes the window without looking into each tab, so they are
                    // asked about an unsent line before anything reaches it (control.md 7.1).
                    if adapter.binding.client == AccountClient::ClaudeCode
                        && process.writer.line_stands()
                    {
                        return Err(crate::pty::rest::refused(true));
                    }
                    let last_write = process.writer.last_write();
                    let waiting_since_write = waiting_since(&adapter, last_write);
                    let ordinary_idle = process.ordinary_idle(&adapter, last_write);
                    let idle = match interrupt {
                        Some(interrupt) if adapter.binding.client == AccountClient::ClaudeCode => {
                            last_write.is_some_and(|write| {
                                write >= interrupt.sent_at
                                    && (interrupt.recorded_by_claude(&adapter)
                                        || now().saturating_sub(
                                            write.max(session.ring.last_output().unwrap_or(write)),
                                        ) >= CLAUDE_QUIET_MS)
                            })
                        }
                        Some(interrupt) => {
                            ordinary_idle
                                || waiting_since_write
                                    && last_write.is_some_and(|write| write >= interrupt.sent_at)
                        }
                        None => process.at_rest(&adapter, last_write),
                    };
                    if idle && process.writer.stop_if_unchanged(last_write) {
                        return Ok(Some(fence));
                    }
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(remaining.min(MONITOR_INTERVAL));
        }
    }

    /// `None` when the successor for which the agent was stopped has come after all.
    pub(crate) fn restore_role_from_close(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        entry: &RestoreRole,
        payer: Payer,
    ) -> Result<Returned> {
        let told = |outcome| Ok(Returned::Told(outcome));
        if entry.client == AccountClient::ClaudeCode {
            crate::pty::managed::prepare_inherited(
                service,
                store,
                &entry.terminal_id,
                entry.generation,
            )?;
        }
        let operations = self.project_role_operations(&entry.project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let (mut role, row, location, project, resume) = {
            let store = store.lock().expect("store poisoned");
            let Some(mut role) = store
                .role(&entry.role_id)
                .map_err(store_failure)?
                .filter(|role| role.removed_at.is_none())
            else {
                return told(RestoreOutcome::Removed);
            };
            if role.local.is_some() {
                return Ok(Returned::Untouched);
            }
            let Some(project) = store
                .project(&entry.project_id)
                .map_err(store_failure)?
                .filter(|project| project.removed_at.is_none())
            else {
                return told(RestoreOutcome::Removed);
            };
            let row = role_terminal(&store, &role)?;
            if row.id == entry.terminal_id
                && row.generation > entry.generation
                && matches!(row.state, State::Running | State::Starting)
            {
                return Ok(Returned::Untouched);
            }
            // The person has started it by hand meanwhile, whatever has come of that.
            if entry.waits && row.id == entry.terminal_id && row.generation > entry.generation {
                return Ok(Returned::Untouched);
            }
            if row.id != entry.terminal_id
                || row.generation != entry.generation
                || row.cwd != entry.cwd
                || row.worktree_id != entry.worktree_id
            {
                return told(RestoreOutcome::Unavailable { reason: None });
            }
            // It has begun since the look was made, and it holds the project's turn only at times.
            if entry.waits && store.is_taken_on(&role.id).map_err(store_failure)? {
                return Ok(Returned::Waits);
            }
            let location = role_location(service, &store, &project.id, &role_cwd(&row))?;
            if location.cwd != row.cwd_canonical {
                return told(RestoreOutcome::Unavailable { reason: None });
            }
            if let Some(reset) = waiting_limit(service, &store, entry)? {
                return told(RestoreOutcome::WaitingLimit { resets_at: reset });
            }
            let resume = if entry.can_resume {
                let binding = verified_binding(&role)?;
                if binding.client != entry.session.client || binding.id != entry.session.id {
                    return told(RestoreOutcome::Unavailable { reason: None });
                }
                check_lease(&store, &role, &row, binding, false)?;
                Some(binding.clone())
            } else {
                None
            };
            if payer != Payer::Same
                && let Some(id) = &entry.account_id
                && let Some(account) = store.account(id).map_err(store_failure)?
                && can_name_a_payer(&account.account)
            {
                let (session, cwd) = (entry.session.id.as_deref(), row.cwd_canonical.as_path());
                if let Some(named) = paid_elsewhere(service, &account, session, cwd) {
                    return told(if named.is_key() {
                        let reason = Some(UnavailableReason::Key);
                        RestoreOutcome::Unavailable { reason }
                    } else {
                        RestoreOutcome::PayerHidden {
                            paid_elsewhere: named,
                        }
                    });
                }
                if payer == Payer::Unasked {
                    return Ok(Returned::Waits);
                }
            }
            select_client(
                &mut role,
                entry.client,
                entry.model.clone(),
                entry.effort.clone(),
            );
            (role, row, location, project, resume)
        };
        // An unset recorded selection is meaningful too.
        role.model.clone_from(&entry.model);
        role.effort.clone_from(&entry.effort);
        let turn = repository_turn(service, store, &entry.project_id)?;
        let session = self.session(&row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        // The person's own start can have come first while this one waited for its turn.
        {
            let store = store.lock().expect("store poisoned");
            if terminal(&store, &entry.terminal_id)?.generation != entry.generation {
                return Ok(Returned::Untouched);
            }
        }
        let mut launch = plan_role(
            service,
            role,
            row,
            location,
            &project,
            LaunchOptions {
                managed: None,
                account_id: entry.account_id.as_deref(),
                registered_role: true,
                prompt: None,
                resume: resume.as_ref(),
                gated: true,
                gates_judged: false,
                gates: Gates::Strict,
                codex_rights: None,
            },
        )?;
        // Reusing the actual account need not change the role's saved preference.
        launch.saves_account = false;
        // The person closed the window with this agent in it and has opened it again.
        launch.by_person = true;
        // Nobody has asked this agent for anything yet.
        launch.plan.generation.brought_back = true;
        self.launch_role(service, store, None, &session, (launch, turn), false)?;
        told(if resume.is_none() {
            RestoreOutcome::StartedNew
        } else if entry.stopped == Some(StopState::AtRest) {
            RestoreOutcome::Continued
        } else {
            RestoreOutcome::Interrupted
        })
    }

    /// Called with no store lock held.
    pub(crate) fn known_payer(
        &self,
        service: &Service,
        store: &SharedStore,
        entry: &RestoreRole,
    ) -> Result<Known> {
        let (account, cwd) = {
            let store = store.lock().expect("store poisoned");
            let Some(id) = entry.account_id.as_deref() else {
                return Ok(Known::Agreed);
            };
            let account = (store.account(id).map_err(store_failure)?)
                .ok_or_else(|| not_found("account", id))?;
            (account, terminal(&store, &entry.terminal_id)?.cwd_canonical)
        };
        if !can_name_a_payer(&account.account) {
            return Ok(Known::Agreed);
        }
        let named = paid_elsewhere(
            service,
            &account,
            entry.session.id.as_deref(),
            cwd.as_path(),
        );
        Ok(match named {
            Some(named) if named.is_key() => Known::Key,
            Some(named) => Known::Hidden(named),
            None => Known::Unasked,
        })
    }

    /// Asks the client of this agent's account who pays, for all the agents of the account that wait.
    /// A key that it names is remembered, and `paid_elsewhere` tells it before each agent's start.
    /// `Err` with `no_answer`: the client said nothing. Called with no store lock held.
    pub(crate) fn ask_who_pays(
        &self,
        service: &Service,
        store: &SharedStore,
        entry: &RestoreRole,
    ) -> Result<()> {
        let (account, cwd) = {
            let store = store.lock().expect("store poisoned");
            let id = entry.account_id.as_deref().unwrap_or_default();
            let account = (store.account(id).map_err(store_failure)?)
                .ok_or_else(|| not_found("account", id))?;
            (account, terminal(&store, &entry.terminal_id)?.cwd_canonical)
        };
        let env = billing_environment(service, account.account.client)?;
        service.ask_agents_payer(&account, cwd.as_path(), &env)
    }
}

pub(in crate::pty::lifecycle) fn check_resume_limit(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
) -> Result<()> {
    let Some(reset) = store
        .restore_limit(&row.id, row.generation)
        .map_err(store_failure)?
    else {
        return Ok(());
    };
    match reset.as_deref().and_then(parse_limit_timestamp) {
        Some(reset) if reset <= now() => return Ok(()),
        None => {
            let account = match store
                .claude_account(&row.id, row.generation)
                .map_err(store_failure)?
            {
                Some(binding) => store.account(&binding.account_id).map_err(store_failure)?,
                None => None,
            };
            let reading = account.and_then(|row| row.account.limits);
            if service
                .accounts
                .limits
                .start_verdict(reading.as_ref(), now())
                != LimitVerdict::Full
            {
                return Ok(());
            }
        }
        _ => {}
    }
    Err(error(
        ErrorCode::AccountUnusable,
        "The restored role is waiting for its account limit to reset",
        false,
        json!({"reason": "restore_limit", "resets_at": reset}),
    ))
}

fn waiting_limit(
    service: &Service,
    store: &Store,
    entry: &RestoreRole,
) -> Result<Option<Option<String>>> {
    let future = |reset: Option<&str>| {
        reset
            .and_then(parse_limit_timestamp)
            .is_some_and(|reset| reset > now())
    };
    if let Some(account_id) = &entry.account_id
        && let Some(account) = store.account(account_id).map_err(store_failure)?
    {
        let limits = &service.accounts.limits;
        match limits.start_verdict(account.account.limits.as_ref(), now()) {
            LimitVerdict::Room => return Ok(None),
            LimitVerdict::Full => {
                let reading = account.account.limits.as_ref();
                let reset = reading.and_then(|reading| limits.closed_until(reading));
                return Ok(Some(reset.map(timestamp)));
            }
            _ => {}
        }
    }
    Ok(entry
        .limit
        .as_ref()
        .filter(|limit| future(limit.resets_at.as_deref()))
        .map(|limit| limit.resets_at.clone()))
}
