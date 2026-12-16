//! Unattended recovery shares the role lifecycle: the same project order,
//! tab fence, launch plan and spawn transaction as a manual resume
//! (recovery.md, reconcile and resume).

use crate::{
    store::{Episode, EpisodeState, HistoryRow, RecoveryPolicy, RecoveryWrite},
    wire::{
        accounts::{LimitVerdict, SignInState, parse_limit_timestamp},
        agents::{RecoveryAuthority, RecoveryHistoryKind, RecoverySetArgs, RecoverySource},
        control::RoleResult,
    },
};

use super::*;

/// What one due check of a waiting episode came to.
pub(crate) enum Attempt {
    /// The resume was admitted and spawned as this generation.
    Started { target: u64 },
    /// Not yet: the reason code, a known reset, whether the wait rests on
    /// usable evidence, and the account the wait is about.
    Wait {
        reason: &'static str,
        until: Option<i64>,
        evidence: bool,
        account: Option<String>,
    },
    /// The owner has to act: a binding, policy or configuration problem.
    GiveUp(String),
    /// A stop, start, policy or authority change closed the episode.
    Cancel(&'static str),
    /// The admitted attempt failed to spawn.
    Failed(String),
}

/// The recovery attempt a launch carries to its spawn transaction.
pub(in crate::pty::lifecycle) struct Admission {
    episode: Episode,
    op_id: String,
    account_id: String,
}

fn refused(reason: &str) -> Failure {
    error(
        ErrorCode::Conflict,
        "The recovery attempt was not admitted",
        true,
        json!({"recovery": reason}),
    )
}

impl Admission {
    /// Under the tab fence and the store lock, right where the spawn is
    /// committed: the same episode, policy, authority and room as planned.
    pub(in crate::pty::lifecycle) fn admit(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
    ) -> Result<(Episode, HistoryRow)> {
        let mut episode = store
            .open_episode(&self.episode.role_id)
            .map_err(store_failure)?
            .filter(|current| {
                current.id == self.episode.id
                    && current.state == EpisodeState::Waiting
                    && current.attempts == self.episode.attempts
                    && current.current_generation.checked_add(1) == Some(row.generation)
            })
            .ok_or_else(|| refused("changed"))?;
        store
            .recovery_policy(&episode.role_id)
            .map_err(store_failure)?
            .filter(|policy| {
                policy.native()
                    && policy.revision == episode.revision
                    && policy.switch(episode.cause)
            })
            .ok_or_else(|| refused("policy"))?;
        if episode.attempts >= crate::supervisor::duty::MAX_ATTEMPTS {
            return Err(refused("attempts"));
        }
        let account = store
            .account(&self.account_id)
            .map_err(store_failure)?
            .ok_or_else(|| refused("account"))?;
        if service.target_verdict(&account) != LimitVerdict::Room {
            return Err(refused("reading"));
        }
        let at = now();
        episode.state = EpisodeState::Starting;
        episode.attempts += 1;
        episode.op_id = Some(self.op_id.clone());
        episode.target_generation = Some(row.generation);
        episode.account_id = Some(self.account_id.clone());
        episode.wait_reason = None;
        episode.wait_due_at = None;
        episode.wait_started_at = None;
        episode.probe = 0;
        episode.due_at = None;
        let mut history = HistoryRow::of(&episode, RecoveryHistoryKind::Attempt, at);
        history.op_id = Some(self.op_id.clone());
        Ok((episode, history))
    }
}

/// The latest reset among the reached windows, when every one has a known end.
fn reading_reset(account: &crate::store::AccountRecord) -> Option<i64> {
    let reading = account.account.limits.as_ref()?;
    let mut latest = None;
    for window in reading.windows.iter().filter(|window| window.reached) {
        let reset = parse_limit_timestamp(window.resets_at.as_deref()?)?;
        latest = Some(latest.map_or(reset, |known: i64| known.max(reset)));
    }
    latest
}

impl Manager {
    /// Check a due waiting episode under the project order and, when every
    /// check passes, admit and spawn the exact resume in the same tab.
    pub(crate) fn recover_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        episode: &Episode,
        op_id: &str,
    ) -> Attempt {
        match self.recover_role_inner(service, store, episode, op_id) {
            Ok(attempt) => attempt,
            Err(failure) => {
                let reason = failure
                    .details
                    .get("reason")
                    .and_then(|reason| reason.as_str())
                    .map_or_else(
                        || {
                            serde_json::to_value(failure.code)
                                .ok()
                                .and_then(|code| code.as_str().map(str::to_owned))
                                .unwrap_or_else(|| "internal".into())
                        },
                        str::to_owned,
                    );
                Attempt::GiveUp(reason)
            }
        }
    }

    fn recover_role_inner(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        episode: &Episode,
        op_id: &str,
    ) -> Result<Attempt> {
        let operations = self.project_role_operations(&episode.project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let checked = {
            let mut guard = store.lock().expect("store poisoned");
            self.recovery_checks(service, &mut guard, episode)?
        };
        let (role, row, location, project, binding, account) = match checked {
            Ok(checked) => checked,
            Err(attempt) => return Ok(attempt),
        };
        let account_id = account.account.id.clone();
        let wait = |reason, until, evidence| Attempt::Wait {
            reason,
            until,
            evidence,
            account: Some(account_id.clone()),
        };
        // Room on a current reading: a missing, stale or incomplete one cannot
        // authorize a launch, so the reader is asked once within its interval.
        let mut account = account;
        if service.target_verdict(&account) == LimitVerdict::Unknown {
            let _ = service.read_account_limits(&account.account.id);
            if let Some(fresh) = store
                .lock()
                .expect("store poisoned")
                .account(&account.account.id)
                .map_err(store_failure)?
            {
                account = fresh;
            }
        }
        match service.target_verdict(&account) {
            LimitVerdict::Room => {}
            LimitVerdict::Full => {
                let until = reading_reset(&account);
                return Ok(wait("limit", until, until.is_some()));
            }
            LimitVerdict::Unknown => return Ok(wait("reading", None, false)),
        }
        // The owner's ceiling and the project's share (accounts.md 4.4).
        if let Err(refusal) = service.check_start_gates(&account.account.id, Some(&project.id)) {
            let reason = refusal
                .details
                .get("reason")
                .and_then(|reason| reason.as_str())
                .unwrap_or_default();
            let until = refusal
                .details
                .get("resets_at")
                .and_then(|at| at.as_str())
                .and_then(parse_limit_timestamp);
            let evidence = !reason.ends_with("_unknown") && until.is_some();
            return Ok(wait("gate", until, evidence));
        }
        let Ok(turn) = repository_turn(service, store, &project.id) else {
            return Ok(wait("repository", None, false));
        };
        let session = self.session(&row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        if session.running().is_some() {
            return Ok(Attempt::Cancel("superseded"));
        }
        let mut launch = match plan_role(
            service,
            role,
            row,
            location,
            &project,
            LaunchOptions {
                account_id: Some(&account.account.id),
                registered_role: true,
                prompt: None,
                resume: Some(&binding),
                gated: true,
            },
        ) {
            Ok(launch) => launch,
            Err(failure) if failure.retryable => return Ok(wait("busy", None, false)),
            Err(failure) => return Err(failure),
        };
        // The saved account stays the role's preference; the binding's
        // account is used, as a manual resume uses it.
        launch.saves_account = false;
        launch.non_metered = true;
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
        let target = launch.row.generation;
        launch.recovery = Some(Admission {
            episode: episode.clone(),
            op_id: op_id.into(),
            account_id: account.account.id.clone(),
        });
        match self.launch_role(service, store, None, &session, (launch, turn), false) {
            Ok(_) => Ok(Attempt::Started { target }),
            Err(failure) => {
                let admitted = store
                    .lock()
                    .expect("store poisoned")
                    .open_episode(&episode.role_id)
                    .map_err(store_failure)?
                    .is_some_and(|current| {
                        current.state == EpisodeState::Starting
                            && current.op_id.as_deref() == Some(op_id)
                    });
                let code = serde_json::to_value(failure.code)
                    .ok()
                    .and_then(|code| code.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "internal".into());
                if admitted {
                    return Ok(Attempt::Failed(code));
                }
                Ok(
                    match failure
                        .details
                        .get("recovery")
                        .and_then(|value| value.as_str())
                    {
                        Some("changed") => Attempt::Cancel("superseded"),
                        Some("policy") => Attempt::Cancel("authority_changed"),
                        Some("reading" | "account") => wait("reading", None, false),
                        Some("attempts") => Attempt::GiveUp("attempts".into()),
                        _ if failure.code == ErrorCode::AccountUnusable => {
                            wait("gate", None, false)
                        }
                        _ if failure.retryable => wait("busy", None, false),
                        _ => Attempt::GiveUp(code),
                    },
                )
            }
        }
    }

    /// The checks that need the store: fences, the old generation and its
    /// survivors, the verified binding and the account that owns it.
    #[allow(clippy::type_complexity)]
    fn recovery_checks(
        &self,
        service: &Service,
        store: &mut Store,
        episode: &Episode,
    ) -> Result<
        std::result::Result<
            (
                AdapterRole,
                TerminalRecord,
                Location,
                ProjectRecord,
                AdapterSession,
                crate::store::AccountRecord,
            ),
            Attempt,
        >,
    > {
        let stop = |attempt| Ok(Err(attempt));
        let give_up = |reason: &str| Ok(Err(Attempt::GiveUp(reason.into())));
        let Some(policy) = store
            .recovery_policy(&episode.role_id)
            .map_err(store_failure)?
        else {
            return stop(Attempt::Cancel("policy_removed"));
        };
        if !policy.native() || policy.revision != episode.revision {
            return stop(Attempt::Cancel("authority_changed"));
        }
        if !policy.switch(episode.cause) {
            return stop(Attempt::Cancel("policy_off"));
        }
        let Some(role) = store
            .role(&episode.role_id)
            .map_err(store_failure)?
            .filter(|role| role.removed_at.is_none())
        else {
            return stop(Attempt::Cancel("role_removed"));
        };
        let Some(project) = store
            .project(&role.project_id)
            .map_err(store_failure)?
            .filter(|project| project.removed_at.is_none())
        else {
            return stop(Attempt::Cancel("role_removed"));
        };
        let Ok(row) = role_terminal(store, &role) else {
            return stop(Attempt::Cancel("tab_missing"));
        };
        if row.id != episode.terminal_id
            || row.generation != episode.current_generation
            || matches!(row.state, State::Running | State::Starting)
        {
            return stop(Attempt::Cancel("superseded"));
        }
        let mut generation = store
            .generation(&row.id, row.generation)
            .map_err(store_failure)?
            .ok_or_else(internal)?;
        if generation.ended_at.is_none() {
            return stop(Attempt::Wait {
                reason: "settling",
                until: None,
                evidence: false,
                account: None,
            });
        }
        // The old generation and every possible survivor must be gone: a PID
        // alone proves nothing, the recorded tree's containment does.
        if generation.survivors == Survivors::Possible {
            let trees = generation.tree.as_slice();
            let evidence =
                crate::supervisor::check_trees(service.platform.processes.as_ref(), trees);
            if crate::supervisor::survivor_evidence(&evidence, trees, Some(generation.unit_kind))
                == Survivors::None
            {
                generation.survivors = Survivors::None;
                store
                    .apply(&[Change::PutGeneration(&generation)])
                    .map_err(store_failure)?;
            } else {
                return give_up("possible_survivors");
            }
        }
        let Ok(binding) = verified_binding(&role) else {
            return give_up("unverified");
        };
        if episode.session.as_ref().is_some_and(|(client, id)| {
            binding.client != *client || binding.id.as_deref() != Some(id.as_str())
        }) || role.client != binding.client
        {
            return give_up("binding_changed");
        }
        if !binding.resumable {
            return give_up("not_resumable");
        }
        if store
            .claude_generation(&row.id, row.generation)
            .map_err(store_failure)?
            .is_some_and(|adapter| {
                adapter
                    .binding
                    .notes
                    .contains(&AdapterNote::UnsupportedVersion)
            })
        {
            return give_up("unsupported_resume");
        }
        let id = binding
            .id
            .as_deref()
            .ok_or_else(|| not_resumable("pending"))?;
        if store
            .outside_recovery(binding.client, id)
            .map_err(store_failure)?
        {
            return stop(Attempt::Cancel("outside_authority"));
        }
        if let Err(failure) = check_lease(store, &role, &row, binding, false) {
            return give_up(
                failure
                    .details
                    .get("reason")
                    .and_then(|reason| reason.as_str())
                    .unwrap_or("lease_held"),
            );
        }
        // The account that owns the binding, still registered, allowed for the
        // project and role, signed in, and a subscription without overage.
        let Some(source) = resume_source(store, &row, binding)? else {
            return give_up("no_account");
        };
        if crate::accounts::select(
            store,
            &ResolveArgs {
                account_id: Some(source.clone()),
                client: binding.client,
                role_id: Some(role.id.clone()),
                project_id: Some(role.project_id.clone()),
            },
        )
        .is_err()
        {
            return give_up("account_policy");
        }
        let Some(account) = store.account(&source).map_err(store_failure)? else {
            return give_up("account_removed");
        };
        if crate::accounts::moves::metered_refusal(&account).is_some() {
            return give_up("metered");
        }
        if matches!(
            account.account.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        ) {
            return give_up("sign_in");
        }
        let Ok(location) = role_location(service, store, &project.id, &role_cwd(&row)) else {
            return give_up("checkout");
        };
        if location.cwd != row.cwd_canonical {
            return give_up("checkout");
        }
        let binding = binding.clone();
        Ok(Ok((role, row, location, project, binding, account)))
    }

    /// Stop an attempted generation that did not prove its session, through
    /// the ordinary lifecycle, with the role order and the tab fence.
    pub(crate) fn stop_recovery_attempt(
        &self,
        service: &Service,
        store: &SharedStore,
        episode: &Episode,
        generation: u64,
    ) {
        let operations = self.project_role_operations(&episode.project_id);
        let _order = operations.lock().expect("role operations poisoned");
        let Ok(row) = terminal(&store.lock().expect("store poisoned"), &episode.terminal_id) else {
            return;
        };
        let Ok(session) = self.session(&row) else {
            return;
        };
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        if self
            .stop_role_generation(service, store, &session, generation, None)
            .is_err()
        {
            service.trace("recovery.stop_failed");
        }
    }

    /// The owner's recovery switches, PM and authority (recovery.md, owner
    /// policy and one recovery authority).
    pub(crate) fn set_role_recovery(
        &self,
        service: &Service,
        store: &SharedStore,
        principal: &crate::wire::common::Principal,
        args: &RecoverySetArgs,
    ) -> Result<RoleResult> {
        let project = role_project(store, &args.role_id)?;
        let operations = self.project_role_operations(&project);
        let _order = operations.lock().expect("role operations poisoned");
        let mut store = store.lock().expect("store poisoned");
        let _pass = service
            .lan
            .fence
            .pass(principal)
            .map_err(|_| crate::ipc::Fault::CapabilityRevoked.into_error())?;
        let mut role = live_role(&store, &args.role_id)?;
        let at = now();
        let current = store
            .recovery_policy(&role.id)
            .map_err(store_failure)?
            .unwrap_or_else(|| RecoveryPolicy::new(&role.id, at));
        if args.expect_revision != current.revision {
            return Err(error(
                ErrorCode::Conflict,
                "The recovery authority changed",
                true,
                json!({"reason": "stale_revision", "revision": current.revision}),
            ));
        }
        let pm = match &args.pm_role_id {
            Some(pm) => {
                let valid = store
                    .role(pm)
                    .map_err(store_failure)?
                    .is_some_and(|pm| pm.project_id == role.project_id && pm.removed_at.is_none());
                if !valid {
                    return Err(control_invalid("/args/pm_role_id", "not_a_project_role"));
                }
                Some(pm.clone())
            }
            None => match crate::supervisor::duty::project_pm(&store, &role.project_id)
                .map_err(store_failure)?
            {
                Ok(pm) => pm,
                Err(()) => return Err(control_invalid("/args/pm_role_id", "pm_ambiguous")),
            },
        };
        let mut next = current.clone();
        next.on_reboot = args.on_reboot;
        next.on_reset = args.on_reset;
        next.on_crash = args.on_crash;
        next.pm_role_id = pm;
        next.updated_at = at;
        let mut history = Vec::new();
        let mut episode = store.open_episode(&role.id).map_err(store_failure)?;
        let row = |kind, reason: String| HistoryRow {
            role_id: role.id.clone(),
            project_id: role.project_id.clone(),
            episode_id: None,
            at,
            kind,
            source: RecoverySource::Owner,
            cause: None,
            from_generation: None,
            to_generation: None,
            account_id: None,
            reason: Some(reason),
            due_at: None,
            op_id: None,
        };
        if args.authority != current.authority {
            // An admitted attempt keeps its reservation until it settles.
            if episode.as_ref().is_some_and(|episode| {
                matches!(
                    episode.state,
                    EpisodeState::Starting | EpisodeState::Verifying
                )
            }) {
                return Err(error(
                    ErrorCode::Conflict,
                    "A recovery attempt is in flight",
                    true,
                    json!({"reason": "attempt_in_flight"}),
                ));
            }
            next.outside = None;
            if args.authority == RecoveryAuthority::Outside {
                // ADE's own generation is settled before an outside launcher
                // may raise the session.
                let tab = role_terminal(&store, &role)?;
                if matches!(tab.state, State::Running | State::Starting) {
                    return Err(error(
                        ErrorCode::Conflict,
                        "Stop the role in ADE before an outside launcher takes it",
                        true,
                        json!({"reason": "role_running"}),
                    ));
                }
                let binding = verified_binding(&role)?;
                let id = binding.id.clone().ok_or_else(|| not_resumable("pending"))?;
                next.outside = Some((binding.client, id));
            }
            if current.authority == RecoveryAuthority::Outside {
                // The saved session must be visible to ADE's adapter.
                let binding = verified_binding(&role)?;
                if !binding.resumable {
                    return Err(not_resumable("session_not_visible"));
                }
            }
            next.authority = args.authority;
            next.revision = current.revision.saturating_add(1);
            history.push(row(
                RecoveryHistoryKind::Authority,
                format!("{}_to_{}", name(current.authority), name(args.authority)),
            ));
        }
        let armed = |before: bool, after: bool| !before && after;
        if armed(current.on_reboot, next.on_reboot)
            || armed(current.on_reset, next.on_reset)
            || armed(current.on_crash, next.on_crash)
            || (next.native() && !current.native())
        {
            next.armed_at = at;
        }
        if (current.on_reboot, current.on_reset, current.on_crash)
            != (next.on_reboot, next.on_reset, next.on_crash)
        {
            let switch = |on: bool| if on { "on" } else { "off" };
            history.push(row(
                RecoveryHistoryKind::Policy,
                format!(
                    "reboot_{}_reset_{}_crash_{}",
                    switch(next.on_reboot),
                    switch(next.on_reset),
                    switch(next.on_crash)
                ),
            ));
        }
        // A pending episode ends when its writer or its switch goes away.
        let cancel = episode.as_ref().and_then(|episode| {
            if next.revision != current.revision {
                Some("authority_changed")
            } else if !next.switch(episode.cause) {
                Some("policy_off")
            } else {
                None
            }
        });
        if let (Some(reason), Some(episode)) = (cancel, episode.as_mut()) {
            episode.state = EpisodeState::Cancelled;
            episode.reason = Some(reason.into());
            episode.closed_at = Some(at);
            episode.due_at = None;
            let mut cancelled = HistoryRow::of(episode, RecoveryHistoryKind::Cancelled, at);
            cancelled.reason = Some(reason.into());
            cancelled.source = RecoverySource::Owner;
            history.push(cancelled);
        }
        if next != current
            || store
                .recovery_policy(&role.id)
                .map_err(store_failure)?
                .is_none()
        {
            store
                .apply(&[Change::PutRecovery(RecoveryWrite {
                    policy: Some(&next),
                    episode: episode.as_ref().filter(|_| cancel.is_some()),
                    history: &history,
                    mail: None,
                })])
                .map_err(store_failure)?;
            role = live_role(&store, &role.id)?;
            role.updated_at = timestamp(at);
            self.live_role_view(&store, &mut role);
            service.hub.publish(
                SubscriptionData::RoleUpdated { role: role.clone() },
                Some(project),
            );
        } else {
            self.live_role_view(&store, &mut role);
        }
        Ok(RoleResult { role })
    }
}

fn name(value: RecoveryAuthority) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
