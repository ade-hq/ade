//! The deliberate desktop stop and the next start share the role lifecycle.

use std::io::{Read, Seek, SeekFrom};

use serde_json::Value;

use crate::{
    accounts::billing_route::WindowAntigravityProof,
    store::{
        Episode, StoreError,
        window_close::{RestoreList, RestoreRole, StopState},
    },
    wire::{
        accounts::{LimitVerdict, parse_limit_timestamp},
        agents::{AdapterBinding, AdapterLimit, AdapterState},
        session::RestoreOutcome,
    },
};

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
        person_stop_operation: None,
    };
    for row in store.terminals(None, false)? {
        list.tabs.push(row.id.clone());
        let Some(role) = roles.get(&row.id) else {
            continue;
        };
        // The session can still look live until its end is committed. Its gate
        // continuation, if any, must not compete with a window restore.
        if manager
            .get(&row.id)
            .and_then(|session| session.running())
            .is_some_and(|process| {
                process.generation == row.generation
                    && process
                        .end_started
                        .load(std::sync::atomic::Ordering::Acquire)
            })
            && manager.replaced(&row.id, row.generation).is_none()
        {
            continue;
        }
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
        });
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
        !self.ownership_waits()
            && (self.ordinary_idle(adapter, last_write)
                || adapter.binding.client == AccountClient::ClaudeCode
                    && waiting_since(adapter, last_write))
    }
}

impl Manager {
    /// Whether the agent of `generation` was at rest when it was stopped for a successor that is
    /// not stored yet. `None` when it was not stopped for one.
    pub(crate) fn replaced(&self, terminal: &str, generation: u64) -> Option<bool> {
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

    /// `None` when the successor for which the agent was stopped has come after all. The flag says
    /// that the agent waits for a reset which another agent's stop on the account has named.
    pub(crate) fn restore_role_from_close(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        entry: &RestoreRole,
    ) -> Result<Option<(RestoreOutcome, bool)>> {
        let mut by_another = false;
        let outcome = self.restore_role(service, store, entry, &mut by_another, None, None)?;
        Ok(outcome.map(|outcome| (outcome, by_another)))
    }

    pub(crate) fn restore_window_retry(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        entry: &RestoreRole,
        episode: &Episode,
        antigravity: Option<&WindowAntigravityProof>,
    ) -> Result<Option<RestoreOutcome>> {
        let mut by_another = false;
        self.restore_role(
            service,
            store,
            entry,
            &mut by_another,
            Some(episode),
            antigravity,
        )
    }

    fn restore_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        entry: &RestoreRole,
        by_another: &mut bool,
        retry: Option<&Episode>,
        antigravity: Option<&WindowAntigravityProof>,
    ) -> Result<Option<RestoreOutcome>> {
        if store
            .lock()
            .expect("store poisoned")
            .person_stop(&entry.role_id)
            .map_err(store_failure)?
            .is_some()
        {
            return Ok(None);
        }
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
                return Ok(Some(RestoreOutcome::Removed));
            };
            if role.local.is_some() {
                return Ok(None);
            }
            let Some(project) = store
                .project(&entry.project_id)
                .map_err(store_failure)?
                .filter(|project| project.removed_at.is_none())
            else {
                return Ok(Some(RestoreOutcome::Removed));
            };
            let row = role_terminal(&store, &role)?;
            if row.id == entry.terminal_id
                && row.generation > entry.generation
                && matches!(row.state, State::Running | State::Starting)
            {
                return Ok(None);
            }
            if row.id != entry.terminal_id
                || row.generation != entry.generation
                || row.cwd != entry.cwd
                || row.worktree_id != entry.worktree_id
            {
                return Ok(Some(RestoreOutcome::Unavailable));
            }
            if let Some(retry) = retry
                && !service
                    .window_retry_valid(&store, retry)
                    .map_err(store_failure)?
            {
                return Ok(None);
            }
            let location = role_location(service, &store, &project.id, &role_cwd(&row))?;
            if location.cwd != row.cwd_canonical {
                return Ok(Some(RestoreOutcome::Unavailable));
            }
            if let Some(reset) = waiting_limit(service, &store, entry)? {
                return Ok(Some(RestoreOutcome::WaitingLimit { resets_at: reset }));
            }
            let resume = if entry.can_resume {
                let binding = verified_binding(&role)?;
                if binding.client != entry.session.client || binding.id != entry.session.id {
                    return Ok(Some(RestoreOutcome::Unavailable));
                }
                check_lease(&store, &role, &row, binding, false)?;
                Some(binding.clone())
            } else {
                None
            };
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
        let mut waits = |cause: Failure| {
            if !super::super::queued_dispatch::held_by_vendor_limit(&cause) {
                return Err(cause);
            }
            let own = waiting_limit(service, &store.lock().expect("store poisoned"), entry)?;
            if let Some(resets_at) = own {
                return Ok(Some(RestoreOutcome::WaitingLimit { resets_at }));
            }
            let detail = |key| cause.details.get(key).and_then(Value::as_str);
            let named = detail("resets_at").map(str::to_owned);
            *by_another = named.is_some();
            Ok(Some(
                if named.is_none()
                    && detail("reason") == Some(crate::accounts::gate::VENDOR_UNKNOWN)
                {
                    RestoreOutcome::LimitUnknown
                } else {
                    RestoreOutcome::WaitingLimit { resets_at: named }
                },
            ))
        };
        // Reuse Antigravity's preflight version. Before a named reset the gate also uses stored room.
        let limit_check = retry
            .filter(|episode| {
                antigravity.is_some() || episode.wait_due_at.is_some_and(|reset| reset > now())
            })
            .map(|episode| gate::StartLimitCheck {
                account: episode.account_id.as_deref(),
                antigravity_version: antigravity.map(|proof| Some(&proof.version)),
                ..Default::default()
            });
        let planned = plan_role(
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
                mail: super::LaunchMail::None,
                resume: resume.as_ref(),
                gated: true,
                gates_judged: false,
                start_bound: crate::accounts::gate::start_bound::StartBound::Open,
                limit_check,
                gates: Gates::StrictRestore,
                codex_rights: None,
            },
        );
        let mut launch = match planned {
            Ok(launch) => launch,
            Err(cause) => return waits(cause),
        };
        #[cfg(test)]
        if retry.is_some() {
            crate::pty::tests_hook::passes(
                "after the window retry launch plan",
                &entry.terminal_id,
            );
        }
        // Reusing the actual account need not change the role's saved preference.
        launch.saves_account = false;
        // The opening restore belongs to the person. A later check is unattended.
        launch.by_person = retry.is_none();
        if let Some(episode) = retry {
            let (admission, account) = {
                let db = store.lock().expect("store poisoned");
                let admission = super::recovery::Admission::window_restore(&db, episode)?;
                let id = admission.account_id();
                let account = db
                    .account(id)
                    .map_err(store_failure)?
                    .ok_or_else(|| not_found("account", id))?;
                (admission, account)
            };
            let id = &account.account.id;
            let billing_refused = || super::super::managed_plan::billing_unverified(id);
            if account.account.has_no_plan() {
                return Err(billing_refused());
            }
            if account.account.client == AccountClient::Antigravity {
                let proof = antigravity
                    .ok_or_else(|| AntigravityRefusal::SubscriptionUnverified.error(id))?;
                billing_route::pin_antigravity_subscription(
                    service,
                    &account,
                    &mut launch.plan,
                    Some(&proof.reading),
                )
                .map_err(|cause| cause.error(id))?;
            } else {
                let codex = super::recovery::continuation_billing(
                    service,
                    &account,
                    resume.as_ref().and_then(|binding| binding.id.as_deref()),
                )
                .ok_or_else(billing_refused)?;
                if !super::super::moves::pin_window_retry_billing_route(
                    service,
                    &account,
                    &mut launch.plan,
                    codex,
                ) {
                    return Err(billing_refused());
                }
            }
            launch.recovery = Some(admission);
            launch.plan.generation.continuation =
                Some(crate::agents::continuation::Choice::NothingOpen);
        }
        // Nobody has asked this agent for anything yet.
        launch.plan.generation.brought_back = true;
        if let Err(cause) = self.launch_role(service, store, None, &session, (launch, turn), false)
        {
            if retry.is_some() {
                return Err(cause);
            }
            return waits(cause);
        }
        Ok(Some(if resume.is_none() {
            RestoreOutcome::StartedNew
        } else if entry.stopped == Some(StopState::AtRest) {
            RestoreOutcome::Continued
        } else {
            RestoreOutcome::Interrupted
        }))
    }
}

pub(in crate::pty::lifecycle) fn check_resume_limit(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
) -> Result<()> {
    check_pressed_resume_limit(service, store, row, crate::accounts::gate::Gates::Strict)
        .map(|_| ())
}

pub(in crate::pty::lifecycle) fn check_pressed_resume_limit(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
    gates: crate::accounts::gate::Gates,
) -> Result<Option<Failure>> {
    use crate::accounts::gate;
    let Some(reset) = store
        .restore_limit(&row.id, row.generation)
        .map_err(crate::store::dispatch_journal::at!())?
    else {
        return Ok(None);
    };
    let at = now();
    let end = reset.as_deref().and_then(parse_limit_timestamp);
    if end.is_some_and(|end| end <= at) {
        return Ok(None);
    }
    let account = match store
        .claude_account(&row.id, row.generation)
        .map_err(crate::store::dispatch_journal::at!())?
    {
        Some(binding) => store
            .account(&binding.account_id)
            .map_err(crate::store::dispatch_journal::at!())?,
        None => None,
    };
    if end.is_none()
        && account
            .as_ref()
            .is_none_or(|account| service.start_verdict_at(account, at) != LimitVerdict::Full)
    {
        return Ok(None);
    }
    let held = error(
        ErrorCode::AccountUnusable,
        "The restored role is waiting for its account limit to reset",
        false,
        json!({"reason": "restore_limit", "resets_at": reset}),
    );
    if let Some(account) = &account
        && gates.offers_full_confirmation()
        && gate::can_offer_full_confirmation(service, store, account, row.project_id.as_deref(), at)
            .map_err(crate::store::dispatch_journal::at!())?
    {
        // The live account check may allow the press or supply the terms for this restore refusal.
        return Ok(Some(held));
    }
    Err(held)
}

pub(in crate::pty::lifecycle) fn keep_restore_reason(
    held: Option<Failure>,
    mut cause: Failure,
) -> Failure {
    if let Some(mut held) = held
        && cause.code == ErrorCode::AccountUnusable
        && cause.details.get("reason").and_then(Value::as_str) == Some("vendor_limit_reached")
    {
        for key in [
            "account_id",
            "client",
            "confirm_full_limit",
            crate::accounts::unknown_limit::FIELD,
            "resets_at",
        ] {
            if let Some(value) = cause.details.remove(key) {
                held.details.insert(key.into(), value);
            }
        }
        return held;
    }
    cause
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
        match service.start_limit_at_restore(&account, now()) {
            (LimitVerdict::Room, _) => return Ok(None),
            (LimitVerdict::Full, reset) => return Ok(Some(reset.map(timestamp))),
            _ => {}
        }
    }
    Ok(entry
        .limit
        .as_ref()
        .filter(|limit| future(limit.resets_at.as_deref()))
        .map(|limit| limit.resets_at.clone()))
}
