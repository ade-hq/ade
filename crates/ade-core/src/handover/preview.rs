use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use uuid::Uuid;

use crate::{
    accounts::{self, departure::By, gate},
    claude::{Generation, Transcript, carry},
    ipc::{internal, not_found},
    store::{AccountRecord, HandoverRecord, HandoverSide, Store, TerminalRecord},
    supervisor::{Service, now, timestamp},
    wire::{
        accounts::{
            HomeState, LimitGateState, LimitVerdict, ResolveArgs, SignInState,
            parse_limit_timestamp,
        },
        agents::{
            AccountClient, AdapterAgentMode, AdapterHandoverChecked as Checked,
            AdapterHandoverDeferred as Deferred, AdapterHandoverNotePreview as NotePreview,
            AdapterHandoverNoteReason as NoteReason, AdapterHandoverPhase,
            AdapterHandoverResume as Resume, AdapterHandoverResumeReason as Reason,
            AdapterHandoverResumeVia as Via, AdapterHandoverTarget, AdapterRole,
            AdapterSessionMode, AdapterVerification, HandoverPackArgs, HandoverPackResult,
            HandoverPreviewArgs, HandoverPreviewResult, LocalDestination,
        },
        common::{Error, ErrorCode},
        projects::ProjectOrigin,
    },
};

use super::{Build, files, read_pack};

#[derive(Clone, Copy, Default)]
pub(crate) enum ConfirmDefault {
    #[default]
    OtherClient,
    Always,
    Never,
}

impl ConfirmDefault {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "other_client" => Some(Self::OtherClient),
            "always" => Some(Self::Always),
            "never" => Some(Self::Never),
            _ => None,
        }
    }

    pub(crate) fn confirm(self, from: AccountClient, to: AccountClient) -> bool {
        match self {
            Self::OtherClient => from != to,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

type Result<T> = std::result::Result<T, Error<ErrorCode>>;

pub(crate) struct Snapshot {
    role: AdapterRole,
    mode: AdapterAgentMode,
    project_name: String,
    root: PathBuf,
    default_branch: Option<String>,
    pub from: HandoverSide,
    pub to: HandoverSide,
    from_account: Option<AccountRecord>,
    to_account: Option<AccountRecord>,
    role_brief: Option<String>,
    previous_pack: Option<crate::store::HandoverRecord>,
    cut_turn: bool,
    generation: Option<Generation>,
    terminal: Option<TerminalRecord>,
    resume: Resume,
}

impl Service {
    pub(crate) fn handover_pack(&self, args: &HandoverPackArgs) -> Result<HandoverPackResult> {
        match args {
            HandoverPackArgs::Preview(args) => {
                self.handover_preview(args).map(HandoverPackResult::Preview)
            }
            HandoverPackArgs::Read(args) => {
                let row = {
                    let store = self.store_handle().ok_or_else(internal)?;
                    let store = store.lock().expect("store poisoned");
                    live_role(&store, &args.role_id)?;
                    store
                        .handover(&args.handover_id)
                        .map_err(|_| internal())?
                        .filter(|row| row.role_id == args.role_id)
                        .ok_or_else(|| not_found("handover", &args.handover_id))?
                };
                Ok(HandoverPackResult::Read(read_pack(
                    &row,
                    args.text == Some(true),
                )))
            }
        }
    }

    fn handover_preview(&self, args: &HandoverPreviewArgs) -> Result<HandoverPreviewResult> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let snapshot = {
            let store = self.store_handle().ok_or_else(internal)?;
            let store = store.lock().expect("store poisoned");
            let mut snapshot = Snapshot::read(&store, &args.role_id, &args.target, None)?;
            snapshot.read_resume(self, &store)?;
            snapshot
        };
        let confirm_default = snapshot.to.local.is_some()
            || snapshot.from.local.is_some()
            || self
                .handover_confirm_default
                .confirm(snapshot.from.client, snapshot.to.client);
        let mut result = HandoverPreviewResult {
            estimate: true,
            resume: snapshot.resume.clone(),
            note: NotePreview {
                possible_after_wait: false,
                eligible_now: false,
                reason: Some(NoteReason::NoNoteTransport),
                reason_now: Some(NoteReason::NoNoteTransport),
            },
            confirm_default,
            parts: Vec::new(),
            files: None,
        };
        snapshot.check_transcript(&mut result.resume, self);
        result.resume.available = result.resume.reasons.is_empty();
        if !result.resume.available {
            result.resume.via = None;
        }
        if args.target.session == AdapterSessionMode::Resume {
            return Ok(result);
        }
        let pack = snapshot.pack(self, Uuid::now_v7(), None, None, false, deadline);
        result.files = (args.text == Some(true)).then(|| files::wire_files(pack.files));
        result.parts = pack.parts;
        Ok(result)
    }
}

impl Snapshot {
    pub(crate) fn pack(
        &self,
        service: &Service,
        id: Uuid,
        owner_note: Option<&str>,
        note: Option<&str>,
        interrupted: bool,
        deadline: Instant,
    ) -> super::Pack {
        let previous_task = self
            .previous_pack
            .as_ref()
            .map(|row| read_pack(row, true))
            .filter(|snapshot| !snapshot.changed)
            .and_then(|snapshot| snapshot.files)
            .and_then(|files| files.into_iter().find(|file| file.name == "task.md"))
            .map(|file| file.text);
        let claude_version = service.observed_client_version(AccountClient::ClaudeCode);
        let version = |client| {
            (client == AccountClient::ClaudeCode)
                .then_some(claude_version.as_deref())
                .flatten()
        };
        let build = Build {
            id,
            at: &timestamp(now()),
            role: &self.role,
            mode: self.mode,
            project_name: &self.project_name,
            root: &self.root,
            home: service.platform.paths.home(),
            default_branch: self.default_branch.as_deref(),
            from: &self.from,
            to: &self.to,
            from_label: self
                .from_account
                .as_ref()
                .map(|row| row.account.label.as_str()),
            to_label: self
                .to_account
                .as_ref()
                .map(|row| row.account.label.as_str()),
            from_version: self
                .generation
                .as_ref()
                .and_then(|generation| generation.client_version.as_deref())
                .or_else(|| version(self.from.client)),
            to_version: version(self.to.client),
            owner_note,
            note,
            role_brief: self.role_brief.as_deref(),
            previous_task: previous_task.as_deref(),
            generation: self.generation.as_ref(),
            interrupted,
            runner: &service.git,
            deadline,
            tasks: service,
            messages: service,
        };
        if self.cut_turn {
            let notice = match crate::notifications::Language::chosen(service) {
                crate::notifications::Language::English => "The usage limit cut this turn short.",
                crate::notifications::Language::Russian => "Лимит использования прервал этот ход.",
            };
            build.pack_with_notice(Some(notice))
        } else {
            build.pack()
        }
    }
}

fn live_role(store: &Store, id: &str) -> Result<AdapterRole> {
    store
        .role(id)
        .map_err(|_| internal())?
        .ok_or_else(|| not_found("role", id))
}

impl Snapshot {
    pub(crate) fn read(
        store: &Store,
        role_id: &str,
        requested: &AdapterHandoverTarget,
        fixed: Option<&HandoverRecord>,
    ) -> Result<Self> {
        let role = live_role(store, role_id)?;
        let project = store
            .project(&role.project_id)
            .map_err(|_| internal())?
            .filter(|row| row.removed_at.is_none())
            .ok_or_else(|| not_found("project", &role.project_id))?;
        let terminal = role
            .terminal_id
            .as_ref()
            .map(|id| store.terminal(id))
            .transpose()
            .map_err(|_| internal())?
            .flatten()
            .filter(|row| row.closed_at.is_none());
        let (generation, account) = if let Some(row) = &terminal {
            (
                store
                    .claude_generation(&row.id, row.generation)
                    .map_err(|_| internal())?,
                store
                    .claude_account(&row.id, row.generation)
                    .map_err(|_| internal())?,
            )
        } else {
            (None, None)
        };
        let root = if let Some(row) = &terminal {
            row.cwd_canonical.as_path().to_owned()
        } else if let Some(id) = &role.worktree_id {
            let row = store
                .worktree(id)
                .map_err(|_| internal())?
                .ok_or_else(|| not_found("worktree", id))?;
            row.canonical_path
                .map_or_else(|| PathBuf::from(row.path), |path| path.as_path().to_owned())
        } else {
            project.canonical_path.as_path().to_owned()
        };
        let binding = generation.as_ref().map(|generation| &generation.binding);
        let from = HandoverSide {
            local: role.local.clone(),
            client: binding.map_or(role.client, |binding| binding.client),
            model: binding
                .and_then(|binding| binding.model.clone())
                .or_else(|| role.model.clone()),
            effort: binding
                .and_then(|binding| binding.effort.clone())
                .or_else(|| role.effort.clone()),
            account_id: account.map(|account| account.account_id),
            session_id: binding
                .map(|binding| &binding.session)
                .or(role.session.as_ref())
                .and_then(|session| session.id.clone()),
        };
        let (from, to) = if let Some(row) = fixed {
            (row.request.from.clone(), row.request.to.clone())
        } else {
            let sandbox = project.origin == ProjectOrigin::Sandbox;
            let to = target(store, &role, &from, requested, sandbox)?;
            (from, to)
        };
        let (from_account, to_account) = (account_row(store, &from)?, account_row(store, &to)?);
        let previous_pack = if let Some(row) = &terminal {
            store
                .handovers_of(&role.id)
                .map_err(|_| internal())?
                .into_iter()
                .rev()
                .find(|handover| {
                    handover.pack_kept
                        && handover.phase == AdapterHandoverPhase::Done
                        && handover.to_generation == Some(row.generation)
                        && handover.terminal_id == row.id
                })
        } else {
            None
        };
        Ok(Self {
            resume: Resume {
                available: false,
                via: Some(Via::Relaunch),
                reasons: Vec::new(),
                checked: Vec::new(),
                deferred: Vec::new(),
            },
            mode: store
                .agent_mode(&role.project_id)
                .map_err(|_| internal())?
                .unwrap_or(AdapterAgentMode::Single),
            role_brief: store
                .first_prompt(&role.id)
                .map_err(|_| internal())?
                .map(|text| crate::agents::introductions::team(&text).into_owned()),
            role,
            project_name: project.name,
            default_branch: project.default_branch,
            root,
            from,
            to,
            from_account,
            to_account,
            previous_pack,
            cut_turn: fixed.is_some_and(|row| row.request.cut_limit.is_some()),
            generation,
            terminal,
        })
    }

    fn read_resume(&mut self, service: &Service, store: &Store) -> Result<()> {
        let resume = &mut self.resume;
        let session = self
            .generation
            .as_ref()
            .map(|generation| &generation.binding.session)
            .or(self.role.session.as_ref());
        if self.from.client != self.to.client {
            resume.reasons.push(Reason::OtherClient);
            return Ok(());
        }
        match session {
            Some(session) if session.verification == AdapterVerification::Unverified => {
                resume.reasons.push(Reason::Unverified)
            }
            Some(session)
                if session.verification == AdapterVerification::Verified
                    && session.id.is_some() =>
            {
                let id = session.id.as_deref().expect("verified session id");
                if store
                    .claude_lease(id, &self.role.id, session.client)
                    .map_err(|_| internal())?
                    .is_some_and(|lease| {
                        !self.terminal.as_ref().is_some_and(|row| {
                            lease.active
                                && lease.role == self.role.id
                                && lease.terminal == row.id
                                && lease.generation == row.generation
                        })
                    })
                    || store
                        .session_terminal(session.client, id, "")
                        .map_err(|_| internal())?
                        .is_some()
                {
                    resume.reasons.push(Reason::LeaseHeld);
                }
            }
            _ => resume.reasons.push(Reason::Pending),
        }
        // A person's server has a home of its own, and only the very same destination goes on
        // there, as the start allows.
        if self.from.local.is_some() || self.to.local.is_some() {
            let destination = |local: &LocalDestination| {
                (local.id.clone(), local.address.clone(), local.model.clone())
            };
            if self.from.local.as_ref().map(destination) != self.to.local.as_ref().map(destination)
            {
                resume.reasons.push(Reason::PlainHome);
            }
            return Ok(());
        }
        if self.to.account_id == self.from.account_id || self.from.account_id.is_none() {
            if self.to.account_id.is_some() && self.to_account.is_none() {
                resume.reasons.push(Reason::NotFound);
            }
            return Ok(());
        }
        resume.via = Some(Via::Move);
        resume.checked.push(Checked::Target);
        let Some(target) = self.to_account.as_ref() else {
            resume.reasons.push(Reason::NotFound);
            return Ok(());
        };
        if target.account.client != self.from.client {
            resume.reasons.push(Reason::ClientMismatch);
            return Ok(());
        }
        match self.from.client {
            AccountClient::Antigravity => {
                resume.reasons.push(Reason::OneAccount);
                return Ok(());
            }
            AccountClient::Codex => {
                resume.reasons.push(Reason::ClientNotYet);
                return Ok(());
            }
            AccountClient::OpenCode2 => {
                // Its sessions are in the database of the account's own home.
                resume.reasons.push(Reason::PlainHome);
                return Ok(());
            }
            _ => {}
        }
        if accounts::plain_home(&target.account)
            || self
                .from_account
                .as_ref()
                .is_some_and(|row| accounts::plain_home(&row.account))
        {
            resume.reasons.push(Reason::PlainHome);
        }
        if store
            .running_move(&self.role.id)
            .map_err(|_| internal())?
            .is_some()
        {
            resume.reasons.push(Reason::MoveInProgress);
        }
        resume.checked.extend([
            Checked::Home,
            Checked::SignIn,
            Checked::LeftOnLimit,
            Checked::Metered,
            Checked::Reading,
            Checked::Gates,
        ]);
        if accounts::home_state(target.canonical.as_path()) != HomeState::Ok {
            resume.reasons.push(Reason::Home);
        }
        if matches!(
            target.account.sign_in.state,
            SignInState::SignedOut | SignInState::Expired
        ) {
            resume.reasons.push(Reason::SignedOut);
        }
        let departure = store
            .departure(&self.role.id, &target.account.id)
            .map_err(|_| internal())?;
        // The press asks the account (accounts.md 5.3, check 2), so a departure with a reset ahead
        // refuses here only where a current answer of the account's own shows no room.
        let mut asked_at_press = false;
        match departure {
            Some(Some(until)) if until > now() => {
                let proved = service
                    .reset_early(
                        store,
                        &self.role.id,
                        &target.account.id,
                        By::Hand { since: None },
                    )
                    .map_err(|_| internal())?;
                if !proved {
                    let limits = target.account.limits.as_ref();
                    let answer = service
                        .answer_since_left(store, &self.role.id, &target.account.id, limits)
                        .map_err(|_| internal())?;
                    if answer.is_some() {
                        resume.reasons.push(Reason::LeftOnLimit);
                    } else {
                        asked_at_press = true;
                    }
                }
            }
            Some(None) if self.from.client == AccountClient::QwenCode => {
                resume.reasons.push(Reason::LeftOnLimit);
            }
            _ => {}
        }
        if accounts::moves::metered_refusal(target).is_some()
            || service.accounts.proofs.names_a_key(target)
        {
            resume.reasons.push(Reason::Metered);
        } else if self.from.client == AccountClient::ClaudeCode {
            resume.deferred.push(Deferred::SignInReported);
        }
        let at = now();
        let reading_reset = self.from.client == AccountClient::ClaudeCode
            && target.account.limits.as_ref().is_some_and(|reading| {
                reading.windows.iter().any(|window| {
                    window
                        .resets_at
                        .as_deref()
                        .and_then(parse_limit_timestamp)
                        .is_some_and(|reset| reset <= at)
                })
            });
        let verdict = if reading_reset {
            LimitVerdict::Unknown
        } else {
            service.target_verdict(target)
        };
        match verdict {
            LimitVerdict::Full => resume.reasons.push(Reason::ReadingFull),
            LimitVerdict::Unknown => resume.deferred.push(Deferred::ReadingNow),
            LimitVerdict::Room => {}
        }
        if asked_at_press && !resume.deferred.contains(&Deferred::ReadingNow) {
            resume.deferred.push(Deferred::ReadingNow);
        }
        if gate::refuse_held(store, &target.account.id).is_err() {
            resume.reasons.push(Reason::AccountHeld);
        }
        for check in gate::checks(
            store,
            target,
            Some(&self.role.project_id),
            at,
            service.accounts.limits.fresh_ms,
        )
        .map_err(|_| internal())?
        {
            match (check.kind, check.gate.state) {
                (gate::GateKind::Ceiling, LimitGateState::At) => {
                    resume.reasons.push(Reason::CeilingReached)
                }
                (
                    gate::GateKind::ProjectShare | gate::GateKind::FiveHourShare,
                    LimitGateState::At,
                ) => resume.reasons.push(Reason::ShareReached),
                (gate::GateKind::OverflowMaximum, LimitGateState::At) => {
                    resume.reasons.push(Reason::OverflowMaximumExceeded)
                }
                (gate::GateKind::VendorLimit, LimitGateState::At)
                    if !resume.reasons.contains(&Reason::ReadingFull) =>
                {
                    resume.reasons.push(Reason::ReadingFull)
                }
                (_, LimitGateState::Unknown) if !resume.deferred.contains(&Deferred::GateRead) => {
                    resume.deferred.push(Deferred::GateRead);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn check_transcript(&self, resume: &mut Resume, service: &Service) {
        let Some(generation) = &self.generation else {
            if resume.reasons.is_empty() {
                resume.reasons.push(Reason::Missing);
            }
            return;
        };
        let Some(id) = self.from.session_id.as_deref() else {
            return;
        };
        if self.from.client != self.to.client
            // Its sessions live in the account's server, which the resume asks.
            || self.from.client == AccountClient::OpenCode2
            || generation.binding.session.verification != AdapterVerification::Verified
        {
            return;
        }
        if resume.via == Some(Via::Move)
            && self.from.client == AccountClient::ClaudeCode
            && let Some(home) = self
                .to_account
                .as_ref()
                .and_then(|row| service.account_home(row))
        {
            match carry::route(&generation.home, &home, id) {
                Err(carry::CarryError::Conflict) => resume.reasons.push(Reason::HistoryConflict),
                Err(_) => resume.reasons.push(Reason::Missing),
                Ok(_) => {}
            }
        } else if !Transcript::find_for(self.from.client, &generation.home, id)
            .is_ok_and(|entry| entry.is_some())
        {
            resume.reasons.push(Reason::Missing);
        }
    }
}

fn account_row(store: &Store, side: &HandoverSide) -> Result<Option<AccountRecord>> {
    side.account_id
        .as_deref()
        .map(|id| store.account(id))
        .transpose()
        .map(Option::flatten)
        .map_err(|_| internal())
}

fn target(
    store: &Store,
    role: &AdapterRole,
    from: &HandoverSide,
    target: &AdapterHandoverTarget,
    sandbox: bool,
) -> Result<HandoverSide> {
    use crate::agents::opencode::local;
    if let Some(choice) = &target.local {
        local::available()?;
        if sandbox
            || target.client != Some(AccountClient::OpenCode2)
            || target.account_id.is_some()
            || target.model.is_some()
            || target.effort.is_some()
            || target.session != AdapterSessionMode::New
        {
            return Err(local::selection());
        }
        let selected = local::destination(choice, from.local.as_ref())?;
        return Ok(HandoverSide {
            client: AccountClient::OpenCode2,
            model: Some(local::model(&selected)?),
            local: Some(selected),
            effort: None,
            account_id: None,
            session_id: None,
        });
    }
    if from.local.is_some() && target.session == AdapterSessionMode::Resume {
        if target.account_id.is_some()
            || target.client.is_some_and(|client| client != from.client)
            || target.model.is_some()
            || target.effort.is_some()
        {
            return Err(local::selection());
        }
        return Ok(from.clone());
    }
    let client = target.client.unwrap_or(from.client);
    let same = client == from.client;
    let account_id = target.account_id.clone().or_else(|| {
        // The sandbox's replay runs without an account, and so does its
        // replacement: a default account here would never match the launch.
        if same && sandbox && from.account_id.is_none() {
            return None;
        }
        if same && target.session == AdapterSessionMode::Resume && from.account_id.is_some() {
            return from.account_id.clone();
        }
        accounts::select(
            store,
            &ResolveArgs {
                client,
                account_id: None,
                role_id: Some(role.id.clone()),
                project_id: Some(role.project_id.clone()),
            },
        )
        .ok()
        .map(|(id, _)| id)
    });
    Ok(HandoverSide {
        local: None,
        client,
        model: target.model.clone().or_else(|| {
            (same && from.local.is_none())
                .then(|| role.model.clone())
                .flatten()
        }),
        effort: target
            .effort
            .clone()
            .or_else(|| same.then(|| role.effort.clone()).flatten()),
        account_id,
        session_id: None,
    })
}
