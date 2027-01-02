//! Unattended recovery shares the role lifecycle: the same project order,
//! tab fence, launch plan and spawn transaction as a manual resume
//! (recovery.md, reconcile and resume).

use crate::{
    accounts::{
        billing_route::{
            AntigravityReading, AntigravityRefusal, CodexBilling, read_antigravity_for_recovery,
        },
        claude_usage::PROOF_MS,
        gate,
        moves::{BillingCheck, OwnRecoveryRoute, RouteFailure},
        recovery_payer::{self, Waiting},
        sign_in_mark::Mark,
    },
    agents::continuation::{self, Choice},
    claude::{Confirmation, StartSource, carry},
    homes::codex_process::Recorded,
    ipc::receipts::Receipt,
    pick::{Hold, PolicyError, Purpose},
    store::{
        AccountRecord, Episode, EpisodeState, HistoryRow, RecoveryPolicy, RecoveryWrite,
        StoreError, account_plan::EffectiveAccountPlan,
    },
    supervisor::{
        duty::{self, MAX_ATTEMPTS},
        recovery_reason::{FreshAfterBilling, RecoveryEndReason, RecoveryLaunch},
    },
    wire::{
        JsonObject,
        accounts::{
            AccountOverage, LimitGateState, LimitVerdict, MoveSkipReason, SignInState,
            parse_limit_timestamp,
        },
        agents::{
            AdapterState, RecoveryAuthority, RecoveryHistoryKind, RecoverySetArgs, RecoverySource,
            RecoverySuccessorCharges,
        },
        control::{ControlSet, RoleResult},
    },
};

/// The role's session is open in a plain terminal: it goes on when that one has ended.
pub(crate) const SESSION_OPEN: &str = "session_open";

/// Compare the reading's evidence time with the stopped turn's end, falling back to the
/// generation's end. A Claude reset no later than the evidence already accounts for the stop.
/// A full reading can also date the stop without showing room. A later stop of another agent on the
/// account counts as well.
fn room_predates_stop(
    service: &Service,
    store: &Store,
    episode: &Episode,
    account: &AccountRecord,
) -> std::result::Result<bool, StoreError> {
    let terminal = &episode.terminal_id;
    let generation = episode.current_generation;
    let Some(reading) = account.account.limits.as_ref() else {
        return Ok(false);
    };
    if gate::unanswered_stop(service, store, account, now(), Gates::StrictHandover)?.is_some_and(
        |stop| !stop.is_of(terminal) && !service.undated_room_since(account, stop.since()),
    ) {
        return Ok(true);
    }
    let mark = store.recovery_mark(terminal, generation)?;
    if !mark.at_limit
        || !store
            .claude_account(terminal, generation)?
            .is_some_and(|bound| bound.account_id == account.account.id)
    {
        return Ok(false);
    }
    let ended = store
        .claude_generation(terminal, generation)?
        .and_then(|state| {
            if state.binding.client == AccountClient::Codex {
                crate::agents::codex_binding::own_turn_ended_at(&state)
            } else {
                state.turn.end.as_ref().map(|end| end.at)
            }
        });
    let since = match ended {
        Some(ended) => Some(ended),
        None => store
            .generation(terminal, generation)?
            .and_then(|row| row.ended_at),
    };
    let Some(evidence) = store.limit_evidence_at(&account.account.id, reading)? else {
        return Ok(false);
    };
    if account.account.client == AccountClient::ClaudeCode
        && (mark.resets_at.is_some_and(|reset| reset <= evidence)
            || since.is_some_and(|since| {
                crate::agents::standing::claude_read_reset(reading, since).is_some()
            }))
    {
        return Ok(false);
    }
    Ok(since.is_some_and(|since| evidence < since))
}

/// Crash episodes with admitted launches per role in a rolling day.
const CRASH_EPISODES: u32 = 3;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

use super::super::managed_plan::PAUSED;
use super::*;
use crate::pty::managed::{Package, fetch_missing};

/// The wait for a provider that has no capacity for the session's model (recovery.md).
const OVERLOADED: &str = "model_overloaded";

/// What one due check of a waiting episode came to.
pub(crate) enum Attempt {
    /// The resume was admitted and spawned as this generation, with the
    /// launch's result for a duty that asked.
    Started {
        target: u64,
        result: Option<JsonObject>,
    },
    /// Not yet: the reason code, a known reset, whether the wait rests on
    /// usable evidence, and the account the wait is about.
    Wait {
        reason: &'static str,
        until: Option<i64>,
        evidence: bool,
        account: Option<String>,
    },
    /// The owner has to act: a binding, policy or configuration problem.
    GiveUp(RecoveryEndReason),
    /// A stop, start, policy or authority change closed the episode.
    Cancel(RecoveryEndReason),
    /// The admitted attempt failed to spawn.
    Failed(String),
    /// Another start was admitted on the account in this pass of the writer: nothing is
    /// written, and the next pass looks.
    Later,
}

/// The client of an account did not say who is signed in: it is asked again.
pub(crate) const SIGN_IN_CHECK: &str = "sign_in_check";
pub(crate) const NO_RESUME_ACCOUNT: &str = "no_resume_account";
pub(crate) const EXTRA_CHARGES_UNANSWERED: &str = "extra_charges_unanswered";
pub(crate) const ANTIGRAVITY_PROOF: &str = "antigravity_subscription_unverified";

fn unanswered_charges(row: &AccountRecord) -> bool {
    matches!(
        row.account.client,
        AccountClient::ClaudeCode
            | AccountClient::Codex
            | AccountClient::QwenCode
            | AccountClient::Antigravity
    ) && row.account.overage == AccountOverage::Unknown
        && crate::accounts::moves::unchecked(row)
}

fn reached_blocker(
    blockers: &[(&'static str, Option<i64>)],
) -> Option<(&'static str, Option<i64>, bool)> {
    let &(reason, _) = blockers.first()?;
    let known = blockers.iter().all(|(_, reset)| reset.is_some());
    let until = blockers.iter().filter_map(|(_, reset)| *reset).max();
    Some((reason, until.filter(|_| known), known))
}
pub(crate) const KEY_LOCKED: &str = "key_locked";

impl Attempt {
    /// Something was slow or busy and passes.
    fn busy(account: &str) -> Self {
        Self::Wait {
            reason: "busy",
            until: None,
            evidence: false,
            account: Some(account.to_owned()),
        }
    }

    fn overloaded(until: i64, account: &str) -> Self {
        Self::Wait {
            reason: OVERLOADED,
            until: Some(until),
            evidence: true,
            account: Some(account.to_owned()),
        }
    }

    fn with_unreadable_conversation(self, unreadable: bool) -> Self {
        match self {
            Self::GiveUp(
                RecoveryEndReason::NotResumable | RecoveryEndReason::UnsupportedResume,
            ) if unreadable => Self::GiveUp(RecoveryEndReason::HandoverTranscriptUnavailable),
            other => other,
        }
    }

    /// Another account offers nothing before its model has capacity, and `self` is what the own
    /// one says: a wait for the earlier of the two. A hold keeps its reason whichever that is,
    /// because its lift wakes the wait; a reading wakes its own. Another account that only lacks
    /// the person's word on the copy keeps its reason and is the account of the wait, whatever the
    /// own one says, and the known end of the own one stands beside it.
    fn or_overloaded(self, other: Self) -> Self {
        let Self::Wait {
            until: free,
            reason: other_reason,
            ..
        } = &other
        else {
            return other;
        };
        if *other_reason == super::super::moves::CLAUDE_COPY_APPROVAL {
            // The person may never allow the copy, and the own account comes back at its time
            // all the same: the work names that time, and until then the day in which nothing is
            // known does not run.
            return match (self, other) {
                (
                    Self::Wait {
                        until: until @ Some(_),
                        evidence: true,
                        ..
                    },
                    Self::Wait {
                        reason, account, ..
                    },
                ) => Self::Wait {
                    reason,
                    until,
                    evidence: true,
                    account,
                },
                (_, other) => other,
            };
        }
        match self {
            Self::Wait {
                reason: "account_held",
                until,
                evidence,
                account,
            } => Self::Wait {
                reason: "account_held",
                until: until.into_iter().chain(*free).min(),
                evidence,
                account,
            },
            // The other account can answer at any moment, and the known end of the own one stands:
            // until then the day in which nothing is known does not run.
            Self::Wait {
                until: until @ Some(_),
                evidence: true,
                account,
                ..
            } if free.is_none() && matches!(*other_reason, SIGN_IN_CHECK | ANTIGRAVITY_PROOF) => {
                Self::Wait {
                    reason: other_reason,
                    until,
                    evidence: true,
                    account,
                }
            }
            Self::Wait { until, .. } if until.is_none() || until <= *free => self,
            _ => other,
        }
    }

    /// An account passed over because the role left it at a limit takes the role again at `reset`.
    /// A wait with no time, a past one or a later one gets that hour, so that it neither ends nor
    /// asks on before it. A hold, sign-in, or charges wait keeps its account and reason.
    /// `nobody`: the session's own account cannot take it and there was no other to choose. That
    /// end waits for this account too, but for a missing client, which no account of it mends.
    fn or_left(self, account: &str, reset: i64, now: i64, nobody: bool) -> Self {
        match self {
            Self::GiveUp(reason)
                if nobody && !matches!(reason, RecoveryEndReason::ClientNotInstalled) =>
            {
                Self::Wait {
                    reason: "limit",
                    until: Some(reset),
                    evidence: true,
                    account: Some(account.to_owned()),
                }
            }
            Self::Wait { reason: "busy", .. } => self,
            Self::Wait {
                until: Some(until), ..
            } if until > now && until <= reset => self,
            Self::Wait {
                reason,
                account: own,
                ..
            } => {
                let theirs = !matches!(
                    reason,
                    "account_held"
                        | "sign_in"
                        | SIGN_IN_CHECK
                        | EXTRA_CHARGES_UNANSWERED
                        | ANTIGRAVITY_PROOF
                );
                Self::Wait {
                    reason: if theirs { "limit" } else { reason },
                    until: Some(reset),
                    evidence: true,
                    account: if theirs {
                        Some(account.to_owned())
                    } else {
                        own
                    },
                }
            }
            other => other,
        }
    }
}

/// The accounts of the plan that the role left at a limit and that are still not back, each with
/// the reset that was announced (accounts.md 5.3, check 2).
fn passed_over(
    service: &Service,
    store: &Store,
    exact: &ExactResume,
) -> Result<Vec<(String, Option<i64>)>> {
    let by = crate::accounts::departure::By::Itself {
        project: Some(&exact.role.project_id),
    };
    let mut passed = Vec::new();
    for left in store.departures(&exact.role.id).map_err(store_failure)? {
        let holds = service.departure_holds(store, &exact.role.id, &left, by);
        if let Some(reset) = holds.map_err(store_failure)? {
            passed.push((left, reset));
        }
    }
    Ok(passed)
}

/// Use the picker's full list of blockers. An account also blocked by its limits, sign-in,
/// settings or model must not be presented as a choice that only needs a decision about charges.
fn successor_charges(
    store: &Store,
    refusal: &Failure,
    excluded: &std::collections::BTreeSet<String>,
) -> Result<Option<RecoverySuccessorCharges>> {
    let Some(candidates) = refusal
        .details
        .get("candidates")
        .and_then(serde_json::Value::as_array)
    else {
        return Ok(None);
    };
    let mut seen = excluded.clone();
    let mut possible = Vec::new();
    let mut unchecked = Vec::new();
    for candidate in candidates {
        let Some(id) = candidate["account_id"]
            .as_str()
            .filter(|_| candidate["reasons"] == json!(["metered"]))
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let Some(row) = store.account(id).map_err(store_failure)? else {
            continue;
        };
        match row.account.overage {
            AccountOverage::Possible => possible.push(row.account.label),
            AccountOverage::Unknown => unchecked.push(row.account.label),
            AccountOverage::None => {}
        }
    }
    Ok(RecoverySuccessorCharges::from_names(possible, unchecked))
}

/// What the plan's pick did for the session on another account.
enum Carried {
    Started(JsonObject),
    /// Its line would begin a turn on a model without capacity until then.
    Overloaded(i64),
}

/// The recovery attempt a launch carries to its spawn transaction.
pub(in crate::pty::lifecycle) struct Admission {
    episode: Episode,
    op_id: String,
    account_id: String,
    /// The session's own account, or another one for it: which bound of room applies.
    purpose: Purpose,
    plan: Option<EffectiveAccountPlan>,
    /// The assigned duty role that asked, or `None` for ADE's own writer.
    duty: Option<String>,
    /// The account as its billing route and sign-in were checked: an owner's
    /// edit or a sign-in change since then refuses the spawn.
    route: String,
    /// The launch carries the line that tells the agent to go on.
    line: bool,
    /// Only numbers of an unknown time show room (accounts.md 4.4).
    undated: bool,
    /// Nobody can ask the account, and its announced reset is the proof (`duty::reset_proof`).
    by_time: bool,
    /// The account that was left gave no answer who is signed in: this launch is not one that began
    /// after its reset was proven, so it does not use up that account's own try.
    left_silent: bool,
    /// When Claude Code said who is signed in, for a start that needs a live answer.
    asked: Option<i64>,
    mark: Option<(ade_platform::FileId, Mark)>,
    launch: RecoveryLaunch,
}

/// The refusal of a start whose answer about the sign-in has aged.
const ANSWER_AGED: &str = "sign_in_aged";

/// Admission refused the start: no launch was made and no try counted.
fn not_admitted(cause: &Failure) -> bool {
    cause.details.contains_key("recovery")
}

fn stop_before_recovery(service: &Service, store: &Store, role: &str) -> Result<Option<Attempt>> {
    // Preparation is reversible, including the holds it puts on roles.
    if service.window_close_pending() {
        return Ok(Some(Attempt::Later));
    }
    Ok(store
        .person_stop(role)
        .map_err(store_failure)?
        .map(|_| Attempt::Cancel(RecoveryEndReason::Stopped)))
}

/// What a start that was refused with no try made does to the recovery. One table for both roads:
/// the recovery ends only on what is final, each with its own word. `None`: nothing in the refusal
/// says that it can pass.
fn refused_start(failure: &Failure, account: Option<&str>) -> Option<Attempt> {
    let detail = |name| failure.details.get(name).and_then(|value| value.as_str());
    let policy = detail("reason");
    let wait = |reason| Attempt::Wait {
        reason,
        until: None,
        evidence: false,
        account: account.map(str::to_owned),
    };
    Some(match detail("recovery") {
        _ if policy == Some(KEY_LOCKED) => wait(KEY_LOCKED),
        _ if policy == Some(crate::pty::key_sign_in::REASON) => {
            wait(crate::pty::key_sign_in::REASON)
        }
        _ if policy == Some(PAUSED) => wait(PAUSED),
        // Whether the project is paused is unknown until the file is repaired.
        _ if policy == Some(PolicyError::CODE) => wait(PolicyError::CODE),
        Some("changed") => Attempt::Cancel(RecoveryEndReason::Superseded),
        Some("stopped") => Attempt::Cancel(RecoveryEndReason::Stopped),
        _ if policy == Some("stopped_by_person") => Attempt::Cancel(RecoveryEndReason::Stopped),
        Some("policy") => Attempt::Cancel(RecoveryEndReason::AuthorityChanged),
        Some("reading" | "account") => wait("reading"),
        Some("sign_in_changed") => wait(SIGN_IN_CHECK),
        Some("plan_changed") => wait("plan_changed"),
        Some("account_policy") => Attempt::GiveUp(RecoveryEndReason::AccountPolicy),
        Some("attempts") => Attempt::GiveUp(RecoveryEndReason::Attempts),
        Some("deadline") => Attempt::GiveUp(RecoveryEndReason::Deadline),
        Some("crash_budget") => Attempt::GiveUp(RecoveryEndReason::CrashBudget),
        _ if super::super::past::is_session_open(failure) => wait(SESSION_OPEN),
        // Somebody has started this agent since it was chosen, as the checks of a look see it.
        _ if matches!(
            failure.code,
            ErrorCode::TerminalRunning | ErrorCode::GenerationMismatch
        ) =>
        {
            Attempt::Cancel(RecoveryEndReason::Superseded)
        }
        _ if policy == Some(ANTIGRAVITY_PROOF) => wait(ANTIGRAVITY_PROOF),
        _ if policy == Some("metered") => Attempt::GiveUp(RecoveryEndReason::Metered),
        _ if matches!(
            policy,
            Some("antigravity_adc" | "antigravity_settings" | "antigravity_version" | "paid_key")
        ) =>
        {
            Attempt::GiveUp(RecoveryEndReason::BillingRoute)
        }
        _ if failure.code == ErrorCode::AccountUnusable => wait("gate"),
        // Who pays became known since the look, and the end is the one that the look would give.
        _ if crate::accounts::moves::no_plan_pays(failure) => {
            Attempt::GiveUp(RecoveryEndReason::BillingRoute)
        }
        _ if failure.code == ErrorCode::MeteredTarget => {
            Attempt::GiveUp(RecoveryEndReason::Metered)
        }
        _ if failure.retryable => wait("busy"),
        _ => return None,
    })
}

struct ExactResume {
    role: AdapterRole,
    row: TerminalRecord,
    location: Location,
    project: ProjectRecord,
    binding: AdapterSession,
    resume_supported: bool,
    /// The source account can still need a key-store question when its cached state refuses it.
    account: Option<AccountRecord>,
    /// Why the account of the attempt is not used.
    refusal: Option<RecoveryEndReason>,
    /// The account is signed out after the one try by time: that sign-in is waited for.
    sign_in_waits: bool,
    /// The newest change of the attempted account, also of one that is refused.
    seen: Option<i64>,
    attempted: String,
    conversation_source: String,
    plan: Option<EffectiveAccountPlan>,
}

/// The selected home, if this terminal previously held the verified conversation there.
pub(in crate::pty::lifecycle) fn previous_session_home(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
    target: &AccountRecord,
    id: &str,
) -> Result<Option<PathBuf>> {
    let Some(home) = service.account_home(target) else {
        return Ok(None);
    };
    let held = store
        .held_claude_session_before(&row.id, row.generation, &target.account.id, &home, id)
        .map_err(crate::store::dispatch_journal::at!())?;
    Ok(held.then_some(home))
}

/// The account that a Claude conversation would go to without the project's yes to a copy, where
/// the organization that owns the session is proved to own that account as well. It is read
/// before the role's fence and compared under it (`copy_allowed`).
pub(in crate::pty::lifecycle) fn same_organization_target(
    service: &Service,
    store: &SharedStore,
    (project, cwd): (&str, &Path),
    adapter: &crate::claude::Generation,
    account: &str,
) -> Result<Option<AccountRecord>> {
    let target = {
        let db = store.lock().expect("store poisoned");
        if db
            .allows_claude_copy(project, account)
            .map_err(crate::store::dispatch_journal::at!())?
        {
            None
        } else {
            db.account(account)
                .map_err(crate::store::dispatch_journal::at!())?
        }
    };
    Ok(target.filter(|target| {
        adapter.ownership_organization().is_some_and(|original| {
            service
                .claude_resume_owner(target, cwd)
                .is_some_and(|owner| owner.organization == original)
        })
    }))
}

/// Whether the conversation may be copied into this account's home: the project said yes, or the
/// account is still the one that was proved to be of the session's own organization.
pub(in crate::pty::lifecycle) fn copy_allowed(
    service: &Service,
    db: &Store,
    project: &str,
    target: &AccountRecord,
    same_organization: Option<&AccountRecord>,
) -> Result<bool> {
    Ok(db
        .allows_claude_copy(project, &target.account.id)
        .map_err(crate::store::dispatch_journal::at!())?
        || same_organization
            .is_some_and(|proved| super::super::moves::same_copy_account(service, target, proved)))
}

/// A wait for numbers or for room while the account that a move left is signed out is a wait for
/// its sign-in: no number comes of it, and no time is promised. A known end of another account
/// stays with the wait, which lives to it.
fn or_sign_in(
    store: &SharedStore,
    episode: &Episode,
    attempt: Attempt,
    seen: &mut Option<i64>,
) -> Attempt {
    let Attempt::Wait {
        reason: "limit" | "reading" | "gate",
        until,
        evidence,
        ..
    } = attempt
    else {
        return attempt;
    };
    let guard = store.lock().expect("store poisoned");
    // Where the agents are not moved, that sign-in would not bring this one there.
    if !matches!(guard.moves_by_itself(&episode.project_id), Ok(true)) {
        return attempt;
    }
    let Ok(Some(left)) = duty::left_bound(&guard, episode) else {
        return attempt;
    };
    if !matches!(duty::signed_out(&guard, &left.account), Ok(true)) {
        return attempt;
    }
    let Ok(Some(row)) = guard.account(&left.account) else {
        return attempt;
    };
    *seen = (*seen).max(Some(row.changed_at()));
    Attempt::Wait {
        reason: "sign_in",
        until,
        evidence,
        account: Some(left.account),
    }
}

/// What the billing route and sign-in checks of an account depended on.
fn route_key(row: &AccountRecord) -> String {
    let account = &row.account;
    json!([
        account.client,
        account.kind,
        account.overage,
        account.sign_in.state,
        account.sign_in.method,
        account.home.state,
        account.home.canonical_path,
        row.removed_at,
    ])
    .to_string()
}

/// What a client has to say before an attempt can go on. It can take a quarter of a minute, so it
/// is asked while no lock is held, and the attempt then begins anew.
enum Question {
    Key(String),
    Limits(String),
    Charges(Box<duty::ChargeLook>),
    Route(Box<RouteQuestion>),
}

struct RouteQuestion {
    account: AccountRecord,
    cwd: PathBuf,
    env: Environment,
    session: Option<String>,
    check: OwnRecoveryRoute,
}

pub(super) fn continuation_billing<'a>(
    service: &Service,
    account: &AccountRecord,
    session: Option<&'a str>,
) -> Option<CodexBilling<'a>> {
    if account.account.client == AccountClient::Codex {
        service.codex_resume_billing(account, session?, true).ok()
    } else {
        Some(CodexBilling::New)
    }
}

struct RouteAnswer {
    route: String,
    check: OwnRecoveryRoute,
    at: i64,
    mark: Option<(ade_platform::FileId, Mark)>,
    told: std::result::Result<(), RouteFailure>,
    agy: Option<std::result::Result<AntigravityReading, AntigravityRefusal>>,
}

/// What Claude Code answered to one question, and when.
type TimedAnswer = (i64, std::result::Result<(), RouteFailure>);

/// What Claude Code said in this attempt of an account, and whether it was asked for a start by an
/// announced time: the choice of another account is made again after every question, and one try asks
/// each account once.
#[derive(Default)]
struct Timed {
    answers: std::collections::BTreeMap<(String, bool), TimedAnswer>,
    /// The account that was left gave no answer, so it is left out of this look.
    left_silent: bool,
    /// A handover could not read the previous conversation before admitting a launch.
    transcript_unavailable: bool,
}

/// What this attempt has asked and heard so far.
#[derive(Default)]
struct Heard {
    open: Option<Question>,
    key: Option<String>,
    limits: bool,
    charge_look: Option<Box<duty::ChargeLook>>,
    routes: u8,
    route: Option<RouteAnswer>,
}

impl Heard {
    fn answer(
        &mut self,
        service: &Service,
        store: &SharedStore,
        episode: &Episode,
        share: bool,
        question: Question,
    ) -> Result<()> {
        let scoped = recovery_payer::scoped()
            && episode
                .session
                .as_ref()
                .is_some_and(|(client, _)| *client == AccountClient::ClaudeCode);
        let waiting = |id: &str| {
            scoped.then(|| {
                Waiting::before_question(&store.lock().expect("store poisoned"), episode, id, share)
            })
        };
        match question {
            Question::Key(account) => {
                service
                    .refresh_account_key(store, &account)
                    .map_err(store_failure)?;
                self.key = Some(account);
            }
            Question::Limits(account) => {
                self.limits = true;
                let _ = service.read_limits_for_recovery(&account, waiting(&account));
            }
            Question::Charges(mut look) => {
                self.limits = true;
                let waiting = waiting(look.account_id());
                look.ask(waiting);
                self.charge_look = Some(look);
            }
            Question::Route(question) => {
                self.routes += 1;
                let (account, cwd) = (&question.account, &question.cwd);
                let route = route_key(account);
                if scoped
                    && question.check == OwnRecoveryRoute::Again
                    && let Some((at, mark)) = service.take_recovery_payer(account, episode, cwd)
                {
                    self.route = Some(RouteAnswer {
                        route,
                        check: question.check,
                        at,
                        mark: Some((account.file_id.clone(), mark)),
                        told: Ok(()),
                        agy: None,
                    });
                    return Ok(());
                }
                let waiting = waiting(&account.account.id);
                let at = now();
                let mark = scoped.then(|| service.sign_in_mark(account));
                let told = continuation_billing(service, account, question.session.as_deref())
                    .ok_or(RouteFailure::GiveUp(RecoveryEndReason::BillingRoute))
                    .and_then(|codex| {
                        service.own_recovery_route(
                            account,
                            cwd,
                            &question.env,
                            codex,
                            question.check,
                            None,
                        )
                    });
                if matches!(told, Ok(true))
                    && question.check == OwnRecoveryRoute::Again
                    && let (Some(mut waiting), Some(mark)) = (waiting, mark.clone())
                {
                    waiting.take(episode);
                    service.keep_recovery_payer(account, waiting, Some(cwd), at, mark);
                }
                let agy = (told.is_ok() && account.account.client == AccountClient::Antigravity)
                    .then(|| read_antigravity_for_recovery(service, account));
                self.route = Some(RouteAnswer {
                    route,
                    check: question.check,
                    at: if scoped { at } else { now() },
                    mark: mark.map(|mark| (account.file_id.clone(), mark)),
                    told: told.map(drop),
                    agy,
                });
            }
        }
        Ok(())
    }

    /// What the client said of this very account, for as long as an answer proves a sign-in.
    fn told(
        &self,
        route: &str,
        check: OwnRecoveryRoute,
    ) -> Option<std::result::Result<(), RouteFailure>> {
        let answer = self.route.as_ref()?;
        let counts = answer.route == route
            && answer.check == check
            && (0..=PROOF_MS).contains(&(now() - answer.at));
        counts.then(|| answer.told.clone())
    }
}

/// Whether this launch tells the agent to go on, and with which words. The tab's fence is held
/// and its process is gone, so what this reads stays as it is until the spawn.
fn go_on(
    service: &Service,
    store: &SharedStore,
    episode: &Episode,
    role: &AdapterRole,
    duty: bool,
) -> Result<(Choice, Option<String>)> {
    let (before, managed, line) = {
        let store = store.lock().expect("store poisoned");
        (
            continuation::Before::read(&store, episode).map_err(store_failure)?,
            crate::pty::managed::inherited_mode(
                &store,
                &episode.terminal_id,
                episode.current_generation,
            )?,
            store
                .undecided_line(
                    &episode.role_id,
                    (episode.generation, episode.current_generation),
                )
                .map_err(store_failure)?,
        )
    };
    let keeps_wait = crate::agents::open_wait::keeps(role, managed);
    let mut choice = before.choose(service, episode, managed, duty, keeps_wait);
    if let Some((generation, at, turn)) = &line {
        let line = (*generation, *at, turn.as_deref());
        choice = before.after_line(service, episode, line, choice);
    }
    let line = if choice == Choice::Sent {
        let line = continuation::launch_line(episode.cause);
        Some(
            if episode.cause == RecoveryCause::Reset
                && store
                    .lock()
                    .expect("store poisoned")
                    .has_unread_dispatch(&episode.role_id)
                    .map_err(store_failure)?
            {
                continuation::with_unread_dispatch(line)
            } else {
                line
            },
        )
    } else {
        None
    };
    Ok((choice, line))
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
    pub(super) fn window_restore(store: &Store, episode: &Episode) -> Result<Self> {
        let account_id = episode
            .account_id
            .clone()
            .ok_or_else(|| refused("account"))?;
        let account = store
            .account(&account_id)
            .map_err(store_failure)?
            .ok_or_else(|| refused("account"))?;
        Ok(Self {
            episode: episode.clone(),
            op_id: uuid::Uuid::now_v7().to_string(),
            account_id,
            purpose: Purpose::Start,
            plan: super::super::managed_plan::read(store, &episode.project_id)?,
            duty: None,
            route: route_key(&account),
            line: false,
            undated: false,
            by_time: false,
            left_silent: false,
            asked: None,
            mark: None,
            launch: RecoveryLaunch::Resume,
        })
    }

    pub(super) fn account_id(&self) -> &str {
        &self.account_id
    }

    pub(in crate::pty::lifecycle) fn fresh_after_billing(&self) -> Option<FreshAfterBilling> {
        self.launch.billing()
    }

    pub(in crate::pty::lifecycle) fn launch(&self) -> RecoveryLaunch {
        self.launch
    }

    pub(in crate::pty::lifecycle) fn set_handover_context(&mut self, has_context: bool) {
        if self.fresh_after_billing().is_some() && !has_context {
            self.launch = RecoveryLaunch::FreshAfterBilling(FreshAfterBilling::WithoutContext);
        }
    }

    /// Whether the announced reset of its account is what lets this attempt go on.
    pub(in crate::pty::lifecycle) fn by_time(&self) -> bool {
        self.by_time
    }

    fn check_plan(&self, store: &Store) -> Result<()> {
        let plan = super::super::managed_plan::read(store, &self.episode.project_id)?;
        if plan != self.plan {
            return Err(refused("plan_changed"));
        }
        if let Some(plan) = plan
            && store
                .outside_plan(&plan.plan, &self.episode.role_id, &self.account_id)
                .map_err(store_failure)?
        {
            return Err(refused("account_policy"));
        }
        Ok(())
    }

    /// The record as this launch judges it.
    fn judged(&self, service: &Service, account: &AccountRecord) -> AccountRecord {
        if self.by_time {
            duty::as_after_reset(&service.accounts.limits, account, now())
        } else {
            account.clone()
        }
    }

    fn check_account(&self, service: &Service, store: &Store) -> Result<AccountRecord> {
        let account = store
            .account(&self.account_id)
            .map_err(store_failure)?
            .ok_or_else(|| refused("account"))?;
        service.require_start_key(&account)?;
        service
            .require_account_home(&account)
            .map_err(|_| refused("account"))?;
        if route_key(&account) != self.route {
            return Err(refused("account"));
        }
        if let Some((folder, mark)) = &self.mark
            && (*folder != account.file_id || !mark.allows_start(&service.sign_in_mark(&account)))
        {
            return Err(refused("sign_in_changed"));
        }
        if self.episode.is_window_restore() {
            if !service
                .window_retry_valid(store, &self.episode)
                .map_err(store_failure)?
            {
                return Err(refused("reading"));
            }
            return Ok(account);
        }
        if self.purpose == Purpose::Start && !self.by_time {
            let unresolved = store
                .undated_limit(&self.episode.terminal_id, self.episode.current_generation)
                .map_err(store_failure)?
                .is_some_and(|(id, _)| id == self.account_id);
            if unresolved
                || room_predates_stop(service, store, &self.episode, &account)
                    .map_err(store_failure)?
            {
                return Err(refused("reading"));
            }
        }
        let account = self.judged(service, &account);
        let verdict = match self.purpose {
            Purpose::Start => service.start_verdict(&account),
            Purpose::Move => service.recovery_verdict(&account),
        };
        let room = match verdict {
            LimitVerdict::Room => true,
            LimitVerdict::Unknown => self.undated && service.undated_room(&account),
            LimitVerdict::Full => false,
        };
        if !room {
            return Err(refused("reading"));
        }
        Ok(account)
    }

    /// The gates of this launch, right before the spawn.
    pub(in crate::pty::lifecycle) fn start_refusal(
        &self,
        service: &Service,
        store: &Store,
        account: &AccountRecord,
        project: Option<&str>,
    ) -> Result<Option<Failure>> {
        let fresh_ms = service.accounts.limits.fresh_ms;
        if self.episode.is_window_restore() {
            return gate::asked_refusal_with_proof(
                service,
                store,
                account,
                project,
                now(),
                gate::Gates::StrictRestore,
                (None, false),
            )
            .map_err(store_failure);
        }
        let account = &self.judged(service, account);
        if self.undated {
            gate::undated_refusal(store, account, project, now(), fresh_ms)
        } else {
            gate::start_refusal(store, account, project, now(), fresh_ms)
        }
        .map_err(store_failure)
    }

    /// Account settings or readings may change after the spawn intent commits.
    pub(in crate::pty::lifecycle) fn recheck_before_spawn(
        &self,
        service: &Service,
        store: &Store,
    ) -> Result<()> {
        self.check_plan(store)?;
        if self.plan.is_some() || self.episode.is_window_restore() {
            let account = self.check_account(service, store)?;
            gate::refuse_held(store, &self.account_id)?;
            if let Some(refusal) =
                self.start_refusal(service, store, &account, Some(&self.episode.project_id))?
            {
                return Err(refusal);
            }
        }
        Ok(())
    }

    /// Under the tab fence and the store lock, right where the spawn is
    /// committed: the same episode, policy, authority and room as planned.
    pub(in crate::pty::lifecycle) fn admit(
        &self,
        service: &Service,
        store: &Store,
        row: &TerminalRecord,
    ) -> Result<(Episode, Vec<HistoryRow>)> {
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
        // A stop admitted for the generation this attempt would follow.
        if store
            .recovery_mark(&row.id, episode.current_generation)
            .map_err(store_failure)?
            .stop
            .is_some()
        {
            return Err(refused("stopped"));
        }
        let at = now();
        episode.finish_charge_wait(at);
        if at >= episode.deadline_at {
            return Err(refused("deadline"));
        }
        #[cfg(test)]
        if let Some(why) = duty::refusal(&self.account_id) {
            return Err(refused(why));
        }
        // A launch can wait long behind its locks. An answer about the sign-in holds for the try
        // only as long as it proves one.
        if let Some(asked) = self.asked {
            let at = now();
            #[cfg(test)]
            let at = at + duty::aged(&self.account_id);
            if !(0..=PROOF_MS).contains(&(at - asked)) {
                return Err(refused(ANSWER_AGED));
            }
        }
        if episode.is_window_restore() {
            if store
                .window_restore_revision(&episode.role_id)
                .map_err(store_failure)?
                != Some(episode.revision)
            {
                return Err(refused("policy"));
            }
        } else {
            store
                .recovery_policy(&episode.role_id)
                .map_err(store_failure)?
                .filter(|policy| {
                    policy.revision == episode.revision
                        && policy.switch(episode.cause)
                        && match &self.duty {
                            None => policy.authority == RecoveryAuthority::Ade,
                            Some(duty) => {
                                policy.authority == RecoveryAuthority::Duty
                                    && policy.duty_role_id.as_ref() == Some(duty)
                            }
                        }
                })
                .ok_or_else(|| refused("policy"))?;
        }
        if episode.attempts >= MAX_ATTEMPTS {
            return Err(refused("attempts"));
        }
        let at = now();
        // The rolling crash budget counts admitted launches: an episode that
        // waited past a day counts when its first launch is admitted.
        if episode.cause == crate::wire::agents::RecoveryCause::Crash
            && episode.attempts == 0
            && store
                .crash_admissions_since(&episode.role_id, at - DAY_MS, Some(&episode.id))
                .map_err(store_failure)?
                >= CRASH_EPISODES
        {
            return Err(refused("crash_budget"));
        }
        self.check_plan(store)?;
        self.check_account(service, store)?;
        if let Some((client, _)) = &episode.session
            && crate::accounts::select(
                store,
                &ResolveArgs {
                    account_id: Some(self.account_id.clone()),
                    client: *client,
                    role_id: Some(episode.role_id.clone()),
                    project_id: Some(episode.project_id.clone()),
                },
            )
            .is_err()
        {
            return Err(refused("account_policy"));
        }
        #[cfg(test)]
        duty::ADMITTED
            .lock()
            .expect("admitted starts poisoned")
            .push((
                self.account_id.clone(),
                at,
                self.by_time,
                self.asked.is_some(),
            ));
        episode.state = EpisodeState::Starting;
        episode.attempts += 1;
        episode.op_id = Some(self.op_id.clone());
        episode.target_generation = Some(row.generation);
        episode.account_id = Some(self.account_id.clone());
        if !episode.is_window_restore() {
            episode.wait_reason = None;
        }
        episode.reason = None;
        // While the try runs: whether the reset of an account that a move left was proven as it
        // began (`duty::attempt_failed`).
        if !episode.is_window_restore() {
            episode.wait_due_at = if self.left_silent {
                None
            } else {
                duty::proven_reset(service, store, &episode).map_err(store_failure)?
            };
        }
        episode.wait_started_at = None;
        episode.probe = 0;
        episode.due_at = None;
        let mut history = HistoryRow::of(&episode, RecoveryHistoryKind::Attempt, at);
        history.reason = Some(self.launch.stored_reason());
        history.op_id = Some(self.op_id.clone());
        if self.duty.is_some() {
            history.source = RecoverySource::Duty;
        }
        let mut rows = vec![history];
        if self.line {
            let mut sent = HistoryRow::of(&episode, RecoveryHistoryKind::Continuation, at);
            sent.reason = Some("sent".into());
            sent.op_id = Some(self.op_id.clone());
            rows.push(sent);
        }
        Ok((episode, rows))
    }
}

/// Whether ADE's adapter finds the session's transcript now where the resume
/// would look: the account's launch home and, for Qwen Code, the runtime
/// folder a launch on the account gets (accounts.md 3.2). The cached flag only
/// says it once did.
fn transcript_visible(
    service: &Service,
    store: &Store,
    row: &TerminalRecord,
    binding: &AdapterSession,
) -> Result<bool> {
    if binding.client == AccountClient::OpenCode2 {
        // Its sessions live in the account's server, which the resume asks.
        return Ok(true);
    }
    let source = resume_source(store, row, binding)?;
    let account = match resume_registration(service, store, source.as_deref(), binding.client) {
        Ok(account) => account,
        Err(failure) if failure.code == ErrorCode::NotResumable => return Ok(false),
        Err(failure) => return Err(failure),
    };
    let mut env = super::super::terminal_environment(service)?;
    let owner = service.platform.paths.home();
    let account_home = match &account {
        Some(record) => {
            if binding.client == AccountClient::QwenCode
                && let Some(runtime) = service.shared_history(record)
            {
                env.set(crate::accounts::QWEN_RUNTIME_VARIABLE, runtime.as_os_str());
            }
            crate::agents::claude::launch_home(&record.account)?
        }
        None => {
            match check_plain_resume_session(service, store, binding) {
                Ok(()) => {}
                Err(failure) if failure.code == ErrorCode::NotResumable => return Ok(false),
                Err(failure) => return Err(failure),
            }
            if check_plain_resume_home(
                service,
                store,
                binding.client,
                &owner.join(binding.client.plain_home()),
            )
            .is_err()
            {
                return Ok(false);
            }
            None
        }
    };
    let home = resume_home(
        binding.client,
        &env,
        row.cwd_canonical.as_path(),
        owner,
        account_home.as_deref(),
    );
    if (account.is_none() || binding.client == AccountClient::QwenCode)
        && check_plain_resume_home(service, store, binding.client, &home).is_err()
    {
        return Ok(false);
    }
    Ok(check_transcript(&home, binding).is_ok())
}

impl Manager {
    /// Check a due waiting episode under the project order and, when every
    /// check passes, admit and spawn the exact resume in the same tab. `duty`
    /// is the assigned integrated duty that asked, with its receipt. Beside the
    /// outcome stands the newest change of the role's own account that it rests on.
    pub(crate) fn recover_role(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        episode: &Episode,
        op_id: &str,
        duty: Option<(&str, &Receipt)>,
    ) -> (Attempt, Option<i64>, Option<Box<duty::ChargeLook>>) {
        let mut seen = None;
        let mut heard = Heard::default();
        let mut done = self.recover_role_inner(
            service,
            store,
            episode,
            op_id,
            duty,
            (&mut seen, &mut heard),
        );
        // No lock is held while the package is downloaded, so every check is made again.
        if done.as_ref().is_err_and(managed_package::is_missing)
            && managed_package::prepare(service).is_ok()
        {
            #[cfg(test)]
            self.pass_gate(&episode.role_id);
            done = self.recover_role_inner(
                service,
                store,
                episode,
                op_id,
                duty,
                (&mut seen, &mut heard),
            );
        }
        let attempt = match done {
            Ok(attempt) => {
                if let Attempt::Wait {
                    reason: "account_held",
                    ..
                } = &attempt
                    && self
                        .recovery_waits_for_hold(
                            service,
                            store,
                            episode,
                            Vec::new(),
                            &Default::default(),
                        )
                        .is_err()
                {
                    service.trace("recovery.hold_wait_failed");
                }
                attempt
            }
            Err(failure)
                if failure.retryable
                    && failure
                        .details
                        .get("reason")
                        .and_then(|value| value.as_str())
                        == Some("pick_state_changed") =>
            {
                Attempt::Wait {
                    reason: "plan_changed",
                    until: None,
                    evidence: false,
                    account: episode.account_id.clone(),
                }
            }
            Err(failure) if managed_package::is_missing(&failure) => Attempt::Wait {
                reason: "busy",
                until: None,
                evidence: false,
                account: episode.account_id.clone(),
            },
            Err(failure) => {
                refused_start(&failure, episode.account_id.as_deref()).unwrap_or_else(|| {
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
                    Attempt::GiveUp(RecoveryEndReason::from_error_code(&reason))
                })
            }
        };
        let attempt = or_sign_in(store, episode, attempt, &mut seen);
        #[cfg(test)]
        self.pass_gate(&episode.role_id);
        (attempt, seen, heard.charge_look)
    }

    /// The role is stopped, and a hold keeps it from its own account or from every other one:
    /// its person sees it waiting while the episode keeps looking (waiting.md 1).
    fn recovery_waits_for_hold(
        &self,
        service: &Service,
        store: &SharedStore,
        episode: &Episode,
        others: Vec<crate::wire::accounts::AccountMoveSkip>,
        billing: &super::super::managed_plan::MoveBilling,
    ) -> Result<()> {
        use super::super::managed_plan::{Looked, held_skip, wait_for_account};
        let mut store = store.lock().expect("store poisoned");
        let source = duty::conversation_generation(&store, episode).map_err(store_failure)?;
        let Some(account) = store
            .claude_account(&episode.terminal_id, source)
            .map_err(store_failure)?
        else {
            return Ok(());
        };
        let mut skipped = others;
        if let Some(held) = held_skip(&store, &account.account_id)? {
            skipped.retain(|skip| skip.account_id != held.account_id);
            skipped.insert(0, held);
        }
        let role = live_role(&store, &episode.role_id)?;
        wait_for_account(
            service,
            &mut store,
            &role,
            episode.current_generation,
            &account.account_id,
            Looked::InRecovery,
            (skipped, billing),
        )
    }

    /// Whether a start of the agent has begun since `since`, on whichever account.
    fn tried_after(&self, store: &SharedStore, episode: &Episode, since: i64) -> Result<bool> {
        let launched = store
            .lock()
            .expect("store poisoned")
            .generation(&episode.terminal_id, episode.current_generation)
            .map_err(store_failure)?;
        Ok(launched.is_some_and(|launched| launched.started_at >= since))
    }

    fn recover_role_inner(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        episode: &Episode,
        op_id: &str,
        duty: Option<(&str, &Receipt)>,
        (seen, heard): (&mut Option<i64>, &mut Heard),
    ) -> Result<Attempt> {
        let mut timed = Timed::default();
        loop {
            let attempt = self.recover_role_once(
                service,
                store,
                episode,
                op_id,
                duty,
                seen,
                (heard, &mut timed),
            )?;
            let Some(question) = heard.open.take() else {
                // The account that was left can still answer, so the recovery does not end on what
                // stands in the way of the other.
                return Ok(match attempt {
                    Attempt::GiveUp(_) if timed.left_silent => Attempt::Wait {
                        reason: SIGN_IN_CHECK,
                        until: None,
                        evidence: false,
                        account: None,
                    },
                    attempt => attempt,
                });
            };
            {
                let db = store.lock().expect("store poisoned");
                if let Some(attempt) = stop_before_recovery(service, &db, &episode.role_id)? {
                    return Ok(attempt);
                }
            }
            #[cfg(test)]
            let routes_before = heard.routes;
            heard.answer(service, store, episode, duty.is_none(), question)?;
            #[cfg(test)]
            if heard.routes != routes_before
                && heard
                    .route
                    .as_ref()
                    .is_some_and(|answer| answer.told.is_ok())
            {
                self.pass_gate(&format!("{}/recovery-route", episode.role_id));
            }
            // The stop of the core cut the question off: the next core puts it again.
            if self.check_stopping().is_err() {
                return Ok(Attempt::Later);
            }
        }
    }

    /// One pass under the project's lock, which asks no client. With a question left open in
    /// `heard` nothing has happened yet, and the outcome says nothing.
    #[allow(clippy::too_many_arguments)]
    fn recover_role_once(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        episode: &Episode,
        op_id: &str,
        duty: Option<(&str, &Receipt)>,
        seen: &mut Option<i64>,
        (heard, timed): (&mut Heard, &mut Timed),
    ) -> Result<Attempt> {
        let operations = self.project_role_operations(&episode.project_id);
        let mut order = Some(operations.lock().expect("role operations poisoned"));
        let writer = if duty.is_some() {
            RecoverySource::Duty
        } else {
            RecoverySource::Core
        };
        let checks = |heard: &mut Heard| -> Result<_> {
            let checked = {
                let mut guard = store.lock().expect("store poisoned");
                self.recovery_checks(service, &mut guard, episode, writer)?
            };
            let Ok(exact) = checked else {
                return Ok(checked);
            };
            if let Some(account) = exact
                .account
                .as_ref()
                .filter(|row| row.account.key.is_some())
            {
                // The outer attempt asks after releasing the locks. A locked key keeps
                // this recovery on its source even if a left account could take the role.
                if heard.key.as_deref() != Some(exact.attempted.as_str()) {
                    heard.open = Some(Question::Key(exact.attempted.clone()));
                    return Ok(Err(Attempt::busy(&exact.attempted)));
                }
                if service.key_start_issue(account) == Some(KEY_LOCKED) {
                    return Ok(Err(Attempt::Wait {
                        reason: KEY_LOCKED,
                        until: None,
                        evidence: false,
                        account: Some(exact.attempted),
                    }));
                }
                if !exact.plan.as_ref().is_some_and(|plan| plan.plan.auto_move)
                    && let Some(reason) = exact.refusal.as_ref()
                {
                    return Ok(Err(Attempt::GiveUp(reason.clone())));
                }
            }
            Ok(Ok(exact))
        };
        let mut exact = match checks(heard)? {
            Ok(checked) => checked,
            Err(attempt) => return Ok(attempt),
        };
        // Once three tries are made, nothing is started by itself before the reset that the kept
        // one waits for, whatever woke the wait. A person's own start takes another road.
        {
            let guard = store.lock().expect("store poisoned");
            let behind = duty::kept_try_behind(service, &guard, episode).map_err(store_failure)?;
            if let Some((left, until)) = behind {
                let account = guard.account(&left.account).map_err(store_failure)?;
                let others = duty::others_changed_at(&guard, &episode.project_id, &left.account);
                // The wait is on that account: only what is read or changed after this wakes it.
                *seen = account.as_ref().map(AccountRecord::changed_at).max(others);
                return Ok(Attempt::Wait {
                    reason: "limit",
                    until: Some(until),
                    evidence: true,
                    account: Some(left.account),
                });
            }
        }
        // The bound that a move left has reset: an account with room comes before another try
        // where the move put the agent. With none, or with others that only wait for an overloaded
        // model, that one is checked as ever, and its own wait is weighed against theirs there.
        // One that is signed out has no reset to wait for.
        let left = if exact.plan.as_ref().is_some_and(|plan| plan.plan.auto_move) {
            let guard = store.lock().expect("store poisoned");
            match duty::left_bound(&guard, episode).map_err(store_failure)? {
                Some(left) => (left.reset <= now()
                    || duty::signed_out(&guard, &left.account).map_err(store_failure)?
                    || duty::left_is_back(service, &guard, episode, &left)
                        .map_err(store_failure)?)
                .then_some(left),
                None => None,
            }
        } else {
            None
        };
        // The last try does not go to another account behind a reset that nothing has proven.
        let spare = left
            .as_ref()
            .filter(|_| episode.attempts + 1 >= duty::MAX_ATTEMPTS);
        if left.is_some() {
            drop(order.take());
            let kept = (spare, &mut *timed, None);
            match self.recover_on_successor(
                service,
                store,
                &exact,
                episode,
                op_id,
                duty,
                kept,
                &exact.attempted,
            )? {
                None
                | Some(Attempt::Wait {
                    reason: OVERLOADED, ..
                }) => {}
                Some(other) => return Ok(other),
            }
            // The lock was let go, so the checks are made again.
            order = Some(operations.lock().expect("role operations poisoned"));
            exact = match checks(heard)? {
                Ok(checked) => checked,
                Err(attempt) => return Ok(attempt),
            };
        }
        let left_silent = timed.left_silent;
        if let Some(left) = spare {
            let (waits, changed) = {
                let guard = store.lock().expect("store poisoned");
                let waits =
                    duty::kept_try_waits(service, &guard, episode, left).map_err(store_failure)?;
                let account = guard.account(&left.account).map_err(store_failure)?;
                let others = duty::others_changed_at(&guard, &episode.project_id, &left.account);
                (
                    waits,
                    account.as_ref().map(AccountRecord::changed_at).max(others),
                )
            };
            if let Some((reason, until)) = waits {
                // The wait is on that account: only what is read or changed of it after this wakes it.
                *seen = changed;
                return Ok(Attempt::Wait {
                    reason,
                    until,
                    evidence: reason == "limit" && until.is_some(),
                    account: Some(left.account.clone()),
                });
            }
        }
        *seen = exact.seen.max(duty::others_changed_at(
            &store.lock().expect("store poisoned"),
            &episode.project_id,
            &exact.attempted,
        ));
        let ExactResume {
            role,
            row,
            project,
            binding,
            attempted,
            plan,
            ..
        } = &exact;
        let mut replace = |otherwise: Attempt| {
            if !plan.as_ref().is_some_and(|plan| plan.plan.auto_move) {
                return Ok(otherwise);
            }
            drop(order.take());
            let refusal = match &otherwise {
                Attempt::GiveUp(reason) => Some(reason),
                _ => None,
            };
            let kept = (spare, &mut *timed, refusal);
            let other = self.recover_on_successor(
                service, store, &exact, episode, op_id, duty, kept, attempted,
            )?;
            let nobody = matches!(
                other,
                None | Some(Attempt::GiveUp(RecoveryEndReason::SuccessorCharges(_)))
            );
            let own = match other {
                Some(other) => otherwise.or_overloaded(other),
                None => otherwise.with_unreadable_conversation(timed.transcript_unavailable),
            };
            let planned = |id: &str| {
                plan.as_ref().is_some_and(|plan| {
                    let allowed = plan
                        .plan
                        .allowed
                        .iter()
                        .map(|entry| &entry.account.account_id);
                    let overflow = plan.plan.overflow.iter().map(|entry| &entry.account_id);
                    allowed.chain(overflow).any(|planned| planned == id)
                })
            };
            // The earliest hour at which an account passed over can take the role again, among
            // those of the plan that somebody is signed in to and that costs nothing extra. A hold
            // past the reset moves it.
            let first = {
                let db = store.lock().expect("store poisoned");
                let mut first: Option<(i64, String)> = None;
                for (left, reset) in passed_over(service, &db, &exact)? {
                    let Some(reset) = reset else {
                        continue;
                    };
                    let Some(row) = db.account(&left).map_err(store_failure)? else {
                        continue;
                    };
                    if left == *attempted
                        || !planned(&left)
                        || duty::signed_out(&db, &left).map_err(store_failure)?
                        || crate::accounts::moves::metered_refusal(&row).is_some()
                    {
                        continue;
                    }
                    let held = Hold::on(&db, &left, now()).map_err(store_failure)?;
                    let at = held.map_or(reset, |hold| reset.max(hold.until));
                    first = first.into_iter().chain([(at, left)]).min();
                }
                first
            };
            Ok(match first {
                Some((reset, left)) => own.or_left(&left, reset, now(), nobody),
                None => own,
            })
        };
        let wait = |reason, until, evidence| Attempt::Wait {
            reason,
            until,
            evidence,
            account: Some(attempted.clone()),
        };
        if !exact.resume_supported {
            return replace(Attempt::GiveUp(RecoveryEndReason::NotResumable));
        }
        if matches!(exact.refusal, Some(RecoveryEndReason::Metered)) {
            let account = store
                .lock()
                .expect("store poisoned")
                .account(attempted)
                .map_err(store_failure)?;
            if let Some(account) = account.filter(unanswered_charges) {
                let env =
                    super::super::moves::billing_environment(service, account.account.client)?;
                if service
                    .paid_elsewhere(
                        &account,
                        binding.id.as_deref(),
                        exact.location.cwd.as_path(),
                        &env,
                    )
                    .is_some_and(|payer| {
                        payer.is_key() || payer.path.is_some() || payer.variable.is_some()
                    })
                {
                    return replace(Attempt::GiveUp(RecoveryEndReason::Metered));
                }
                if !matches!(
                    account.account.client,
                    AccountClient::ClaudeCode | AccountClient::Codex
                ) {
                    return replace(Attempt::GiveUp(RecoveryEndReason::ExtraChargesUnchecked));
                }
                if account.account.sign_in.state != SignInState::SignedIn {
                    return replace(wait(SIGN_IN_CHECK, None, false));
                }

                let db = store.lock().expect("store poisoned");
                if let Some(hold) = Hold::on(&db, attempted, now()).map_err(store_failure)? {
                    drop(db);
                    return replace(wait("account_held", Some(hold.until), true));
                }
                let reset =
                    duty::awaited_reset(service, &db, episode, &account).map_err(store_failure)?;
                let mut blockers = Vec::new();
                if service.start_verdict(&account) == LimitVerdict::Full {
                    let limit = service.start_closed_until(&account, now());
                    blockers.push(("limit", limit.or(reset)));
                }
                blockers.extend(
                    gate::checks(
                        &db,
                        &account,
                        Some(&project.id),
                        now(),
                        service.accounts.limits.fresh_ms,
                    )
                    .map_err(store_failure)?
                    .into_iter()
                    .filter(|check| check.gate.state == LimitGateState::At)
                    .map(|check| {
                        let reason =
                            if check.kind == crate::wire::accounts::LimitGateKind::VendorLimit {
                                "limit"
                            } else {
                                "gate"
                            };
                        (
                            reason,
                            parse_limit_timestamp(
                                check.gate.resets_at.as_deref().unwrap_or_default(),
                            ),
                        )
                    }),
                );
                if let Some((reason, until, known)) = reached_blocker(&blockers) {
                    drop(db);
                    return replace(wait(reason, until, known));
                }
                if account.account.client == AccountClient::ClaudeCode
                    && crate::accounts::claude_usage::not_asked(&account)
                    || managed_plan::charge_read_gates(service, &db, &account, &project.id)?
                        .is_none()
                {
                    drop(db);
                    return replace(Attempt::GiveUp(RecoveryEndReason::ExtraChargesUnchecked));
                }
                if !heard.limits
                    && let Some(look) =
                        duty::claim_charge_look(service, &db, &account, reset, now())
                            .map_err(store_failure)?
                {
                    heard.open = Some(Question::Charges(Box::new(look)));
                    return Ok(Attempt::busy(attempted));
                }
                drop(db);
                return replace(wait(EXTRA_CHARGES_UNANSWERED, reset, false));
            }
        }
        if !heard.limits
            && matches!(
                exact.refusal.as_ref(),
                None | Some(RecoveryEndReason::Metered)
            )
        {
            let db = store.lock().expect("store poisoned");
            if let Some(account) = db.account(attempted).map_err(store_failure)?
                && service.extra_charges_need_reading(&account)
                && managed_plan::charge_read_gates(service, &db, &account, &project.id)?.is_some()
            {
                heard.open = Some(Question::Limits(attempted.clone()));
                return Ok(Attempt::busy(attempted));
            }
        }
        let Some(account) = exact
            .account
            .as_ref()
            .filter(|_| exact.refusal.is_none())
            .cloned()
        else {
            return replace(if exact.sign_in_waits {
                wait("sign_in", None, false)
            } else {
                Attempt::GiveUp(
                    exact
                        .refusal
                        .clone()
                        .unwrap_or(RecoveryEndReason::AccountPolicy),
                )
            });
        };
        // These starts go one per pass. Keep a waiting start's payer answer for the pass in
        // which it can actually launch.
        if recovery_payer::scoped()
            && account.account.client == AccountClient::ClaudeCode
            && duty.is_none()
            && service.recovery.taken(&account.account.id)
        {
            return Ok(Attempt::Later);
        }
        // A hold needs no reading, and its end is known. Its lift wakes the wait.
        let hold = Hold::on(
            &store.lock().expect("store poisoned"),
            &account.account.id,
            now(),
        )
        .map_err(store_failure)?;
        if let Some(hold) = hold {
            return replace(wait("account_held", Some(hold.until), true));
        }
        // Room on a current reading and every start gate clear. A missing,
        // stale or incomplete reading cannot authorize a launch, so the reader
        // is asked once in an attempt; an unknown gate is read once too.
        let unknown_gate = |account: &AccountRecord| {
            gate::start_blockers(
                &store.lock().expect("store poisoned"),
                account,
                Some(&project.id),
                now(),
                service.accounts.limits.fresh_ms,
            )
            .map(|blockers| {
                blockers
                    .iter()
                    .any(|(reason, _)| reason.ends_with("_unknown"))
            })
            .map_err(store_failure)
        };
        let ran = duty::ran_before_restart(
            &store.lock().expect("store poisoned"),
            episode,
            episode.current_generation,
        )
        .map_err(store_failure)?;
        let unknown = service.start_verdict(&account) == LimitVerdict::Unknown;
        // The client whose numbers have no time is still held in the folder, and nothing newer
        // comes from it.
        let told = unknown && ran && service.undated_verdict(&account).is_some();
        let (unresolved, due, handed_off, older) = {
            let db = store.lock().expect("store poisoned");
            let unresolved = db
                .undated_limit(&episode.terminal_id, episode.current_generation)
                .map_err(store_failure)?
                .is_some_and(|(id, _)| id == account.account.id);
            let due = if unresolved {
                db.undated_limit_due(&account.account.id)
                    .map_err(store_failure)?
            } else {
                None
            };
            let handed_off = unresolved
                && db
                    .undated_limit_handed_off(&account.account.id)
                    .map_err(store_failure)?;
            (
                unresolved,
                due,
                handed_off,
                room_predates_stop(service, &db, episode, &account).map_err(store_failure)?,
            )
        };
        if !told
            && due.is_none()
            && !heard.limits
            && (unknown
                || older
                || gate::needs_full_answer(&account, now())
                || unknown_gate(&account)?)
        {
            heard.open = Some(Question::Limits(account.account.id.clone()));
            return Ok(Attempt::busy(attempted));
        }
        // Nobody can ask this account: once the reset that was announced for it has passed, that
        // time is the proof, and the record is judged as it stands after it.
        let by_time = {
            let db = store.lock().expect("store poisoned");
            let awaited =
                duty::awaited_reset(service, &db, episode, &account).map_err(store_failure)?;
            match awaited {
                Some(since) => matches!(
                    duty::reset_proof(service, &db, episode, &account.account.id, since)
                        .map_err(store_failure)?,
                    duty::ResetProof::Time { .. }
                ),
                None => false,
            }
        };
        let account = if by_time {
            duty::as_after_reset(&service.accounts.limits, &account, now())
        } else {
            account
        };
        // The vendor's reset the ended generation recorded with its limit
        // schedules the check when the reading names none; only a reading
        // with room, or that time, admits (recovery.md, account eligibility).
        let recorded_reset = store
            .lock()
            .expect("store poisoned")
            .recovery_mark(&episode.terminal_id, episode.current_generation)
            .map_err(store_failure)?
            .resets_at
            .filter(|reset| *reset > now());
        let verdict = service.start_verdict(&account);
        let limit_due = due.or(recorded_reset);
        let undated = verdict == LimitVerdict::Unknown && ran;
        if verdict == LimitVerdict::Unknown {
            match service.undated_verdict(&account).filter(|_| undated) {
                Some((LimitVerdict::Room, _)) => {}
                Some((LimitVerdict::Full, reset)) => {
                    return replace(wait("limit", reset, reset.is_some()));
                }
                _ if handed_off || (older && recorded_reset.is_some()) => {
                    return replace(wait("limit", limit_due, limit_due.is_some()));
                }
                _ if unresolved => return replace(wait("reading", None, false)),
                _ => {
                    let reason = if account.account.client == AccountClient::Antigravity {
                        ANTIGRAVITY_PROOF
                    } else {
                        "reading"
                    };
                    return replace(wait(reason, recorded_reset, recorded_reset.is_some()));
                }
            }
        }
        if unresolved || (verdict != LimitVerdict::Full && older && !by_time) {
            if unresolved && !handed_off && recorded_reset.is_none() {
                return replace(wait("reading", None, false));
            }
            return replace(wait("limit", limit_due, limit_due.is_some()));
        }
        // Every blocker counts: the latest known reset among the full
        // windows and the gates schedules the wake when all of them have one
        // (recovery.md, account eligibility).
        let mut blockers: Vec<(&'static str, Option<i64>)> = Vec::new();
        if verdict == LimitVerdict::Full {
            let reset = service.start_closed_until(&account, now());
            blockers.push(("limit", reset.or(recorded_reset)));
        }
        blockers.extend(
            gate::start_blockers(
                &store.lock().expect("store poisoned"),
                &account,
                Some(&project.id),
                now(),
                service.accounts.limits.fresh_ms,
            )
            .map_err(store_failure)?
            .into_iter()
            .filter(|(reason, _)| !undated || *reason != gate::VENDOR_UNKNOWN)
            .map(|(_, reset)| ("gate", reset)),
        );
        if let Some((reason, until, known)) = reached_blocker(&blockers) {
            return replace(wait(reason, until, known));
        }
        // A retry away from the real session still goes through the usual move and copy checks.
        if attempted != &exact.conversation_source {
            drop(order.take());
            let kept = (spare, &mut *timed, None);
            let next = self.recover_on_successor(
                service,
                store,
                &exact,
                episode,
                op_id,
                duty,
                kept,
                &exact.conversation_source,
            )?;
            return Ok(next.unwrap_or_else(|| wait(NO_RESUME_ACCOUNT, None, false)));
        }
        // Prove the billing route and live sign-in for this continuation.
        let env = super::super::moves::billing_environment(service, binding.client)?;
        let Some(codex) = continuation_billing(service, &account, binding.id.as_deref()) else {
            return replace(Attempt::GiveUp(RecoveryEndReason::BillingRoute));
        };
        let route = route_key(&account);
        let cwd = row.cwd_canonical.as_path();
        // The try that was kept goes here once while the left account is silent.
        if left_silent
            && let Some(left) = spare
            && self.tried_after(store, episode, left.reset)?
        {
            return replace(wait(SIGN_IN_CHECK, None, false));
        }
        // A reset proves only the account whose window reset. Where nobody can ask for usage,
        // still ask who pays: a key can have been signed in since.
        let check = if by_time || duty::cannot_be_asked(&account) {
            OwnRecoveryRoute::ByTime
        } else if left_silent
            || spare.is_some() && {
                let db = store.lock().expect("store poisoned");
                duty::left_proven_by_time(service, &db, episode)
                    .map_err(store_failure)?
                    .is_some()
            }
        {
            OwnRecoveryRoute::AfterOtherReset
        } else {
            OwnRecoveryRoute::Again
        };
        let told = match heard.told(&route, check) {
            // The person can have changed the settings since the question.
            Some(told) => told.and_then(|()| {
                if let Some((folder, mark)) =
                    heard.route.as_ref().and_then(|answer| answer.mark.as_ref())
                    && (*folder != account.file_id
                        || !mark.allows_start(&service.sign_in_mark(&account)))
                {
                    return Err(RouteFailure::Wait(SIGN_IN_CHECK));
                }
                service.recovery_route_stands(&account, cwd, &env, codex)
            }),
            None if heard.routes < 2 => {
                heard.open = Some(Question::Route(Box::new(RouteQuestion {
                    cwd: cwd.to_owned(),
                    env: env.clone(),
                    session: binding.id.clone(),
                    account,
                    check,
                })));
                return Ok(Attempt::busy(attempted));
            }
            // The account changed each time.
            None => Err(RouteFailure::Wait(SIGN_IN_CHECK)),
        };
        match told {
            Ok(()) => {}
            Err(RouteFailure::Wait(reason)) => return replace(wait(reason, None, false)),
            Err(RouteFailure::GiveUp(reason)) => return replace(Attempt::GiveUp(reason)),
        }
        let Ok(turn) = repository_turn(service, store, &project.id) else {
            return Ok(wait("repository", None, false));
        };
        let session = self.session(row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        if session.running().is_some() {
            return Ok(Attempt::Cancel(RecoveryEndReason::Superseded));
        }
        if super::super::moves::refuse_moving(&session).is_err()
            || super::super::handovers::refuse(&store.lock().expect("store poisoned"), &role.id)
                .is_err()
        {
            return Ok(wait("transition_in_progress", None, false));
        }
        let location = {
            let db = store.lock().expect("store poisoned");
            role_location(service, &db, &project.id, &role_cwd(row))?
        };
        let (choice, line) = go_on(service, store, episode, role, duty.is_some())?;
        // The line begins a turn at once, and nobody is there to repeat a failed one.
        if line.is_some() {
            let overloaded = super::super::managed_plan::running_overloaded(
                &store.lock().expect("store poisoned"),
                role,
            )?;
            if let Some(until) = overloaded {
                return Ok(Attempt::overloaded(until, attempted));
            }
        }
        let mut launch = match plan_role(
            service,
            role.clone(),
            row.clone(),
            location,
            project,
            LaunchOptions {
                // The resume keeps the previous generation's mode.
                managed: None,
                account_id: Some(&account.account.id),
                registered_role: true,
                prompt: line.as_deref(),
                mail: super::LaunchMail::WithPrompt,
                resume: Some(binding),
                // The gates were read above and are read again right before the spawn. Another
                // look here could ask the client under the project's lock.
                gated: false,
                gates_judged: false,
                start_bound: crate::accounts::gate::start_bound::StartBound::Open,
                limit_check: None,
                gates: Gates::Strict,
                codex_rights: None,
            },
        ) {
            Ok(launch) => launch,
            Err(failure) if failure.code == ErrorCode::NotResumable => {
                drop(_fence);
                drop(turn);
                return replace(Attempt::GiveUp(RecoveryEndReason::NotResumable));
            }
            Err(failure) if managed_package::is_missing(&failure) => return Err(failure),
            Err(failure) if failure.retryable => return Ok(wait("busy", None, false)),
            Err(failure) => return Err(failure),
        };
        // The route the check proved is the one this spawn gets: the billing
        // preparation edits the launch's own environment, as R3 does for its
        // target, before the admission commits.
        if account.account.client == AccountClient::Antigravity {
            let proof = heard.route.as_ref().and_then(|answer| answer.agy.as_ref());
            let pinned = match proof {
                Some(Ok(reading)) => crate::accounts::billing_route::pin_antigravity_subscription(
                    service,
                    &account,
                    &mut launch.plan,
                    Some(reading),
                ),
                Some(Err(cause)) => Err(*cause),
                None => Err(AntigravityRefusal::SubscriptionUnverified),
            };
            if let Err(cause) = pinned {
                let refused = match cause {
                    AntigravityRefusal::SubscriptionUnverified => {
                        wait(ANTIGRAVITY_PROOF, None, false)
                    }
                    AntigravityRefusal::Limit | AntigravityRefusal::Ceiling => {
                        wait("limit", None, false)
                    }
                    AntigravityRefusal::ExtraCharges => Attempt::GiveUp(RecoveryEndReason::Metered),
                    _ => Attempt::GiveUp(RecoveryEndReason::BillingRoute),
                };
                drop(_fence);
                drop(turn);
                return replace(refused);
            }
        } else if !super::super::moves::pin_plan_billing_route(
            service,
            &account,
            &mut launch.plan,
            codex,
            true,
        ) {
            return Ok(Attempt::GiveUp(RecoveryEndReason::BillingRoute));
        }
        if duty.is_none() && service.recovery.taken(&account.account.id) {
            return Ok(Attempt::Later);
        }
        launch.gated = true;
        // The saved account stays the role's preference; the binding's
        // account is used, as a manual resume uses it.
        launch.saves_account = false;
        launch.non_metered = true;
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
        launch.admitted_prompt = duty.is_none() && line.is_some();
        launch.plan.generation.continuation = Some(choice);
        let target = launch.row.generation;
        launch.recovery = Some(Admission {
            episode: episode.clone(),
            op_id: op_id.into(),
            account_id: account.account.id.clone(),
            purpose: Purpose::Start,
            plan: plan.clone(),
            duty: duty.map(|(role, _)| role.to_owned()),
            route,
            line: line.is_some(),
            undated,
            by_time,
            left_silent,
            asked: heard
                .route
                .as_ref()
                .filter(|answer| check != OwnRecoveryRoute::Again || answer.mark.is_some())
                .map(|answer| answer.at),
            mark: heard.route.as_ref().and_then(|answer| answer.mark.clone()),
            launch: RecoveryLaunch::Resume,
        });
        let receipt = duty.map(|(_, receipt)| {
            role_receipt(receipt, &launch.row, &launch.role, launch.task.clone())
        });
        match self.launch_role(
            service,
            store,
            receipt.as_ref(),
            &session,
            (launch, turn),
            false,
        ) {
            Ok(result) => Ok(Attempt::Started {
                target,
                result: duty.is_some().then_some(result),
            }),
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
                let reason = failure
                    .details
                    .get("recovery")
                    .and_then(|value| value.as_str());
                if admitted {
                    return Ok(Attempt::Failed(reason.map_or(code, str::to_owned)));
                }
                if account.account.client == AccountClient::Antigravity
                    && matches!(
                        failure
                            .details
                            .get("reason")
                            .and_then(|value| value.as_str()),
                        Some(
                            ANTIGRAVITY_PROOF
                                | "metered"
                                | "antigravity_adc"
                                | "antigravity_settings"
                                | "antigravity_version"
                        )
                    )
                    && let Some(refused) = refused_start(&failure, Some(attempted))
                {
                    drop(_fence);
                    return replace(refused);
                }
                Ok(refused_start(&failure, Some(attempted))
                    .unwrap_or_else(|| Attempt::GiveUp(RecoveryEndReason::from_error_code(&code))))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn recover_on_successor(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        exact: &ExactResume,
        episode: &Episode,
        op_id: &str,
        duty: Option<(&str, &Receipt)>,
        (spare, timed, refusal): (
            Option<&duty::LeftBound>,
            &mut Timed,
            Option<&RecoveryEndReason>,
        ),
        from: &str,
    ) -> Result<Option<Attempt>> {
        use super::super::{handovers, managed_plan};
        let Some(plan) = &exact.plan else {
            return Ok(None);
        };
        // A start that was refused has no record of its own: the session is the one of the
        // generation that a move left.
        let adapter = {
            let store = store.lock().expect("store poisoned");
            let terminal = &exact.row.id;
            let source = store
                .conversation_generation(
                    terminal,
                    exact.row.generation,
                    exact.binding.client,
                    exact.binding.id.as_deref(),
                )
                .map_err(store_failure)?;
            match store
                .claude_generation(terminal, source)
                .map_err(store_failure)?
            {
                Some(held) => Some(held),
                None => match store
                    .left_by_a_move(&exact.role.id, terminal, exact.row.generation, false)
                    .map_err(store_failure)?
                {
                    Some(left) => store
                        .claude_generation(terminal, left)
                        .map_err(store_failure)?,
                    None => None,
                },
            }
        }
        .ok_or_else(|| refused("unverified"))?;
        let id = exact
            .binding
            .id
            .as_deref()
            .ok_or_else(|| refused("unverified"))?;
        let mut excluded = std::collections::BTreeSet::from([from.to_owned()]);
        excluded.extend(managed_plan::needing_person(service, store, plan)?);
        // An account that the role left at its limit is passed over, as by a move.
        {
            let db = store.lock().expect("store poisoned");
            let passed = passed_over(service, &db, exact)?;
            excluded.extend(passed.into_iter().map(|(left, _)| left));
        }
        let (kind, review) = managed_plan::active_route(store, &exact.role)?;
        let (asked, mut request) = {
            let db = store.lock().expect("store poisoned");
            let asked = managed_plan::history::Asked::recovery(
                &db,
                duty.map(|(_, receipt)| &receipt.request.principal),
                op_id,
                &exact.role,
            )?;
            let request = managed_plan::successor(&db, &exact.role, kind, from)?;
            (asked, request)
        };
        // The account that a move left, where nobody can ask it and its reset is proven by time.
        let by_time = {
            let db = store.lock().expect("store poisoned");
            duty::left_proven_by_time(service, &db, episode).map_err(store_failure)?
        };
        // Why it is waited for an account that was left out only because its client said nothing.
        let mut unanswered = None;
        let mut fetch = managed_package::Fetch::default();
        let billing_refused = matches!(refusal, Some(RecoveryEndReason::BillingRoute));
        let source_is_paid = episode.cause == RecoveryCause::Reset
            && matches!(refusal, Some(RecoveryEndReason::Metered));
        loop {
            let stopped = || {
                let db = store.lock().expect("store poisoned");
                stop_before_recovery(service, &db, &exact.role.id)
            };
            if let Some(attempt) = stopped()? {
                return Ok(Some(attempt));
            }
            let mut billing = managed_plan::MoveBilling::new();
            let mut recovery_wait = None;
            let pick = match managed_plan::choose_after_reset(
                service,
                store,
                plan.clone(),
                request.clone(),
                review.clone(),
                exact.location.cwd.as_path(),
                (
                    excluded.clone(),
                    Some(asked.clone()),
                    by_time.as_deref(),
                    &mut billing,
                    source_is_paid.then_some(&mut recovery_wait),
                ),
            ) {
                Ok(pick) => Arc::new(pick),
                Err(cause) if cause.code == ErrorCode::NoAccount => {
                    let mut skipped = Vec::new();
                    managed_plan::move_skips(&cause, &excluded, &Default::default(), &mut skipped);
                    let free = skipped
                        .iter()
                        .filter(|skip| skip.reason == MoveSkipReason::ModelOverloaded)
                        .filter_map(|skip| parse_limit_timestamp(skip.until.as_deref()?))
                        .min();
                    managed_plan::kept_off::tell_in_recovery(
                        service,
                        &mut store.lock().expect("store poisoned"),
                        (&exact.role, from, episode),
                        &excluded,
                        skipped.clone(),
                    )?;
                    let charges = if billing_refused && free.is_none() {
                        let db = store.lock().expect("store poisoned");
                        successor_charges(&db, &cause, &excluded)?
                    } else {
                        None
                    };
                    self.recovery_waits_for_hold(service, store, episode, skipped, &billing)?;
                    let silent = cause
                        .details
                        .get(ANTIGRAVITY_PROOF)
                        .and_then(|value| value.as_str());
                    let followup =
                        unanswered.or_else(|| silent.map(|id| (ANTIGRAVITY_PROOF, id.to_owned())));
                    // Keep asking a program that can answer before the other account resets.
                    if let Some((reason @ (SIGN_IN_CHECK | ANTIGRAVITY_PROOF), account)) = &followup
                    {
                        let until = recovery_wait.as_ref().and_then(|wait| wait.until);
                        return Ok(Some(Attempt::Wait {
                            reason,
                            until,
                            evidence: until.is_some(),
                            account: Some(account.clone()),
                        }));
                    }
                    if let Some(wait) = recovery_wait
                        && free
                            .is_none_or(|earlier| wait.until.is_some_and(|until| until <= earlier))
                    {
                        return Ok(Some(Attempt::Wait {
                            reason: if wait.until.is_some() {
                                "limit"
                            } else {
                                "reading"
                            },
                            until: wait.until,
                            evidence: wait.until.is_some(),
                            account: Some(wait.account),
                        }));
                    }
                    if let Some((reason, account)) = followup {
                        return Ok(Some(Attempt::Wait {
                            reason,
                            until: None,
                            evidence: false,
                            account: Some(account),
                        }));
                    }
                    if let Some(charges) = charges {
                        return Ok(Some(Attempt::GiveUp(RecoveryEndReason::SuccessorCharges(
                            charges,
                        ))));
                    }
                    return Ok(free.map(|until| Attempt::overloaded(until, &exact.attempted)));
                }
                Err(cause) => return Err(cause),
            };
            if let Some(left) = spare
                && pick.selected.account_id != left.account
                && duty::kept_try_waits(
                    service,
                    &store.lock().expect("store poisoned"),
                    episode,
                    left,
                )
                .map_err(store_failure)?
                .is_some()
            {
                excluded.insert(pick.selected.account_id.clone());
                continue;
            }
            let client = pick.selected.tuple.client;
            let tab = (exact.row.id.as_str(), exact.row.generation);
            match fetch_missing(service, store, &mut fetch, client, tab)? {
                Package::There => {}
                Package::Fetched => continue,
                Package::Missing => {
                    excluded.insert(pick.selected.account_id.clone());
                    continue;
                }
            }
            let checked = pick.recheck(service, &store.lock().expect("store poisoned"), None);
            let account = match checked {
                Err(cause) if managed_plan::held_since_choice(&cause) => continue,
                checked => checked?,
            };
            if duty.is_none() && service.recovery.taken(&account.account.id) {
                return Ok(Some(Attempt::Later));
            }
            let proven = by_time.as_deref() == Some(account.account.id.as_str());
            // Room from before the last stop there is no room. This look goes on without the
            // account, and the next one asks again.
            if !proven
                && let Err(cause) = service.check_start_gates(
                    &account.account.id,
                    Some(&exact.project.id),
                    Gates::StrictHandover,
                )
            {
                if !managed_plan::held_since_choice(&cause) {
                    excluded.insert(account.account.id);
                }
                continue;
            }
            if let Some(attempt) = stopped()? {
                return Ok(Some(attempt));
            }
            // Asked under no lock, right before the start. The choice itself has just asked Codex.
            // A reading that shows room says nothing of who pays by now.
            let on_time = proven || duty::cannot_be_asked(&account);
            let mut asked_at = None;
            if client == AccountClient::ClaudeCode {
                let key = (route_key(&account), on_time);
                let kept = timed
                    .answers
                    .get(&key)
                    .filter(|(at, _)| (0..=PROOF_MS).contains(&(now() - at)))
                    .cloned();
                let (at, told) = match kept {
                    Some(kept) => kept,
                    None => {
                        let env = super::super::moves::billing_environment(service, client)?;
                        let billing = BillingCheck {
                            env: &env,
                            codex_openai_thread: false,
                        };
                        let cwd = exact.location.cwd.as_path();
                        let told = if on_time {
                            service.time_route(&account, cwd, billing)
                        } else {
                            service.unpressed_route(&account, cwd, billing)
                        };
                        let at = now();
                        timed.answers.insert(key, (at, told.clone()));
                        // A person can read why the account that was left was passed over.
                        if proven && matches!(told, Err(RouteFailure::Wait(_))) {
                            let kind = RecoveryHistoryKind::Waiting;
                            let mut row = HistoryRow::of(episode, kind, now());
                            row.account_id = Some(account.account.id.clone());
                            row.reason = Some("sign_in_unanswered".into());
                            let write = Change::PutRecovery(RecoveryWrite {
                                policy: None,
                                episode: None,
                                history: &[row],
                                mail: None,
                            });
                            let mut db = store.lock().expect("store poisoned");
                            db.apply(&[write]).map_err(store_failure)?;
                        }
                        (at, told)
                    }
                };
                asked_at = Some(at);
                match told {
                    Ok(()) => {}
                    // It is left out of this look only, and the try goes on without it.
                    Err(RouteFailure::Wait(_)) if proven => {
                        timed.left_silent = true;
                        excluded.insert(account.account.id);
                        continue;
                    }
                    Err(RouteFailure::Wait(reason)) if on_time => {
                        return Ok(Some(Attempt::Wait {
                            reason,
                            until: None,
                            evidence: false,
                            account: None,
                        }));
                    }
                    // Another account can take the agent now. With none, all are asked again.
                    Err(RouteFailure::Wait(_)) => {
                        unanswered = Some((SIGN_IN_CHECK, exact.attempted.clone()));
                        excluded.insert(account.account.id);
                        continue;
                    }
                    Err(RouteFailure::GiveUp(_)) => {
                        excluded.insert(account.account.id);
                        continue;
                    }
                }
            }
            if timed.left_silent
                && let Some(left) = spare
                && self.tried_after(store, episode, left.reset)?
            {
                return Ok(Some(Attempt::Wait {
                    reason: SIGN_IN_CHECK,
                    until: None,
                    evidence: false,
                    account: None,
                }));
            }
            let admission = Admission {
                episode: episode.clone(),
                op_id: op_id.into(),
                account_id: account.account.id.clone(),
                purpose: Purpose::Move,
                plan: exact.plan.clone(),
                duty: duty.map(|(role, _)| role.to_owned()),
                route: route_key(&account),
                line: false,
                undated: false,
                by_time: proven,
                left_silent: timed.left_silent,
                asked: asked_at,
                mark: None,
                launch: RecoveryLaunch::Resume,
            };
            let retry_fresh = matches!(
                &request.intent,
                crate::pick::Intent::Successor(successor) if successor.fresh.contains(&account.account.id)
            );
            let resume = if exact.resume_supported
                && pick.selected.tuple.client == exact.binding.client
                && !retry_fresh
            {
                self.resume_on_successor(
                    service,
                    store,
                    exact,
                    (&adapter, id),
                    (pick.clone(), admission),
                    duty,
                )?
            } else {
                Err(not_resumable("different_client"))
            };
            let result = match resume {
                Ok(Carried::Overloaded(until)) => {
                    return Ok(Some(Attempt::overloaded(until, &exact.attempted)));
                }
                Ok(Carried::Started(result)) => Ok(result),
                Err(cause)
                    if cause.details.get("reason").and_then(|value| value.as_str())
                        == Some(super::super::moves::CLAUDE_COPY_APPROVAL) =>
                {
                    return Ok(Some(Attempt::Wait {
                        reason: super::super::moves::CLAUDE_COPY_APPROVAL,
                        until: None,
                        evidence: false,
                        account: Some(account.account.id),
                    }));
                }
                Err(cause)
                    if cause.code == ErrorCode::MoveNotSupported
                        || cause.code == ErrorCode::NotResumable =>
                {
                    if managed_plan::start_fresh_on(&mut request, &pick) {
                        continue;
                    }
                    let switched_to = (pick.selected.tuple.client != exact.binding.client)
                        .then_some(pick.selected.tuple.client);
                    self.managed_handover(
                        service,
                        store,
                        handovers::ManagedHandover {
                            role_id: &exact.role.id,
                            generation: exact.row.generation,
                            source: handovers::ManagedSource::Ended,
                            pick,
                            recovery: Some(Admission {
                                episode: episode.clone(),
                                op_id: op_id.into(),
                                account_id: account.account.id.clone(),
                                purpose: Purpose::Move,
                                plan: exact.plan.clone(),
                                duty: duty.map(|(role, _)| role.to_owned()),
                                route: route_key(&account),
                                line: false,
                                undated: false,
                                by_time: proven,
                                left_silent: timed.left_silent,
                                asked: asked_at,
                                mark: None,
                                launch: if billing_refused {
                                    RecoveryLaunch::FreshAfterBilling(
                                        FreshAfterBilling::WithContext,
                                    )
                                } else {
                                    RecoveryLaunch::Fresh(
                                        crate::wire::agents::RecoveryFreshSession { switched_to },
                                    )
                                },
                            }),
                            recovery_receipt: duty.map(|(_, receipt)| receipt),
                            recovery_op_id: Some(op_id),
                        },
                    )
                }
                Err(cause) => Err(cause),
            };
            let cause = match result {
                Ok(result) => {
                    return Ok(Some(Attempt::Started {
                        target: exact.row.generation + 1,
                        result: duty.is_some().then_some(result),
                    }));
                }
                Err(cause) => cause,
            };
            let db = store.lock().expect("store poisoned");
            if db
                .open_episode(&episode.role_id)
                .map_err(store_failure)?
                .is_some_and(|current| {
                    current.op_id.as_deref() == Some(op_id)
                        && current.state == EpisodeState::Starting
                })
            {
                return Ok(Some(Attempt::Failed("replacement_spawn".into())));
            }
            if terminal(&db, &exact.row.id)?.generation != exact.row.generation {
                return Ok(Some(Attempt::Cancel(RecoveryEndReason::Superseded)));
            }
            // Admission refused it with no try made: the account is not to blame, and the next look
            // chooses anew.
            if not_admitted(&cause)
                && let Some(refused) = refused_start(&cause, Some(&exact.attempted))
            {
                return Ok(Some(refused));
            }
            if cause.details.get("reason").and_then(|value| value.as_str())
                == Some(ANTIGRAVITY_PROOF)
            {
                unanswered = Some((ANTIGRAVITY_PROOF, account.account.id.clone()));
            } else if crate::accounts::moves::no_answer(&cause) {
                unanswered = Some((SIGN_IN_CHECK, exact.attempted.clone()));
            } else if codex_rights::unanswered(&cause) {
                unanswered = unanswered.or_else(|| Some(("busy", exact.attempted.clone())));
            }
            timed.transcript_unavailable |=
                cause.details.get("reason").and_then(|value| value.as_str())
                    == Some(RecoveryEndReason::HandoverTranscriptUnavailable.code());
            // One held since the choice stays in the plan, so the next choice names its hold.
            if !managed_plan::held_since_choice(&cause) {
                excluded.insert(account.account.id);
            }
        }
    }

    fn resume_on_successor(
        &self,
        service: &Arc<Service>,
        store: &SharedStore,
        exact: &ExactResume,
        (adapter, id): (&crate::claude::Generation, &str),
        (pick, mut admission): (Arc<super::super::managed_plan::Pick>, Admission),
        duty: Option<(&str, &Receipt)>,
    ) -> Result<Result<Carried>> {
        use super::super::{handovers, managed_plan, moves};
        let same_organization = if exact.binding.client == AccountClient::ClaudeCode {
            same_organization_target(
                service,
                store,
                (&exact.project.id, exact.location.cwd.as_path()),
                adapter,
                &pick.selected.account_id,
            )?
        } else {
            None
        };
        let operations = self.project_role_operations(&exact.project.id);
        let _order = operations.lock().expect("role operations poisoned");
        let turn = repository_turn(service, store, &exact.project.id)?;
        let session = self.session(&exact.row)?;
        let _fence = session.lifecycle.lock().expect("PTY lifecycle poisoned");
        let (target, mut role, location, history_at_target) = {
            let mut db = store.lock().expect("store poisoned");
            handovers::refuse(&db, &exact.role.id)?;
            moves::refuse_moving(&session)?;
            let current = terminal(&db, &exact.row.id)?;
            check_respawn(&current, exact.row.generation)?;
            let role = live_role(&db, &exact.role.id)?;
            let _ = super::person_stop::check_release(&db, &role, None)?;
            sandbox_preflight(
                service,
                role.sandbox.unwrap_or_default(),
                &db,
                current.worktree_id.as_deref(),
            )?;
            let location = role_location(service, &db, &exact.project.id, &role_cwd(&current))?;
            let target = match pick.recheck(service, &db, None) {
                Err(cause) if managed_plan::held_since_choice(&cause) => return Ok(Err(cause)),
                checked => checked?,
            };
            let (target, history_at_target) = if exact.binding.client == AccountClient::ClaudeCode
                && let Some(home) = previous_session_home(service, &db, &exact.row, &target, id)?
            {
                // The role order and terminal fence still hold during the transcript read.
                drop(db);
                let present = carry::already_present(&adapter.home, &home, id).unwrap_or(false);
                db = store.lock().expect("store poisoned");
                let current_target = db
                    .account(&pick.selected.account_id)
                    .map_err(store_failure)?;
                let Some(current_target) = current_target.filter(|current| {
                    current.account.id == target.account.id
                        && service.account_home(current).as_deref() == Some(home.as_path())
                }) else {
                    return Ok(Err(refused("account")));
                };
                (current_target, present)
            } else {
                (target, false)
            };
            if exact.binding.client == AccountClient::ClaudeCode
                && !history_at_target
                && !copy_allowed(
                    service,
                    &db,
                    &exact.project.id,
                    &target,
                    same_organization.as_ref(),
                )?
            {
                return Ok(Err(moves::copy_approval_refusal(&target.account.id)));
            }
            if exact.binding.client == AccountClient::Codex {
                let Some(source) = db
                    .account(&exact.conversation_source)
                    .map_err(store_failure)?
                else {
                    return Ok(Err(not_resumable("missing_account")));
                };
                if let Err(cause) = service
                    .check_codex_move_home(&source)
                    .and_then(|()| service.check_codex_move_home(&target))
                {
                    return Ok(Err(cause));
                }
            }
            // Check the same authority before writing into the successor's history.
            let mut next = current;
            next.generation += 1;
            match admission.admit(service, &db, &next) {
                // Judged where the attempt is made, as a launch that was refused.
                Err(cause) if not_admitted(&cause) => return Ok(Err(cause)),
                admitted => admitted?,
            };
            (target, role, location, history_at_target)
        };
        pick.apply(&mut role);
        let (choice, line) = go_on(service, store, &admission.episode, &role, duty.is_some())?;
        if line.is_some()
            && let Some(until) = managed_plan::overloaded_until(
                &store.lock().expect("store poisoned"),
                &pick.selected.tuple,
            )?
        {
            return Ok(Ok(Carried::Overloaded(until)));
        }
        if !history_at_target
            && let Err(cause) = moves::prepare_recovery_resume(service, adapter, &target, id)
        {
            return Ok(Err(cause));
        }
        admission.line = line.is_some();
        let mut launch = match plan_role(
            service,
            role,
            exact.row.clone(),
            location,
            &exact.project,
            LaunchOptions {
                managed: None,
                account_id: Some(&target.account.id),
                registered_role: true,
                prompt: line.as_deref(),
                mail: super::LaunchMail::WithPrompt,
                resume: Some(&exact.binding),
                gated: true,
                gates_judged: admission.by_time,
                start_bound: crate::accounts::gate::start_bound::StartBound::Open,
                limit_check: None,
                gates: Gates::Strict,
                codex_rights: None,
            },
        ) {
            Ok(launch) => launch,
            Err(cause) => return Ok(Err(cause)),
        };
        if let Err(cause) = pick.pin(service, &target, &mut launch.plan) {
            return Ok(Err(cause));
        }
        launch.saves_account = false;
        launch.non_metered = true;
        launch.task_cause = crate::wire::tasks::TaskEventDataCause::Resume;
        launch.admitted_prompt = duty.is_none() && line.is_some();
        launch.plan.generation.continuation = Some(choice);
        launch.recovery = Some(admission);
        launch.account_pick = Some(pick);
        let launched = self.launch_role(
            service,
            store,
            duty.map(|(_, receipt)| receipt),
            &session,
            (launch, turn),
            false,
        );
        Ok(launched.map(Carried::Started))
    }

    /// An idle Codex resume's proof where R3 has one (accounts.md 5.4): the
    /// recorded native process of the attempted generation is alive and the
    /// shared store holds the expected rollout. `None` when no such proof is
    /// available yet, so the adapter's own report has to come.
    pub(crate) fn codex_idle_proof(
        &self,
        service: &Service,
        store: &SharedStore,
        episode: &Episode,
        target: u64,
    ) -> Option<bool> {
        let (client, id) = episode.session.as_ref()?;
        if *client != AccountClient::Codex {
            return None;
        }
        let (row, adapter) = {
            let guard = store.lock().expect("store poisoned");
            let row = terminal(&guard, &episode.terminal_id).ok()?;
            let adapter = guard
                .claude_generation(&episode.terminal_id, target)
                .ok()
                .flatten()?;
            (row, adapter)
        };
        let session = self.session(&row).ok()?;
        let Some(running) = session.running() else {
            return Some(false);
        };
        let binding = &adapter.binding;
        if running.generation != target
            || !matches!(running.tree.try_wait(), Ok(None))
            || binding.session_mode != AdapterSessionMode::Resume
            || binding.session.id.as_deref() != Some(id.as_str())
            || binding.state == AdapterState::Ended
        {
            return Some(false);
        }
        // The adapter state is read again here, so the first turn's hook may
        // have committed since the caller looked (ADE-265: Codex reports
        // SessionStart at the first prompt). The same resumed session is the
        // proof, as R3 accepts it; any other report is not.
        match (&adapter.confirmation, binding.session.verification) {
            (None, AdapterVerification::Pending) => {}
            (Some(Confirmation::Confirmed(evidence)), AdapterVerification::Verified)
                if evidence.source == StartSource::Resume && evidence.session_id == *id =>
            {
                return Some(true);
            }
            _ => return Some(false),
        }
        let native = match running.codex_native.get() {
            Some(Recorded::Native(native)) => *native,
            Some(Recorded::LaunchShape) | None => return None,
        };
        if !service.codex_processes().runs(native) {
            return Some(false);
        }
        super::super::moves::codex_shared_session(service, id)
            .is_ok()
            .then_some(true)
    }

    /// The checks that need the store: fences, the old generation and its
    /// survivors, the verified binding and the account that owns it.
    #[allow(clippy::type_complexity)]
    fn recovery_checks(
        &self,
        service: &Service,
        store: &mut Store,
        episode: &Episode,
        writer: RecoverySource,
    ) -> Result<std::result::Result<ExactResume, Attempt>> {
        let stop = |attempt| Ok(Err(attempt));
        let give_up = |reason| Ok(Err(Attempt::GiveUp(reason)));
        let Some(policy) = store
            .recovery_policy(&episode.role_id)
            .map_err(store_failure)?
        else {
            return stop(Attempt::Cancel(RecoveryEndReason::PolicyRemoved));
        };
        if policy.writer() != Some(writer) || policy.revision != episode.revision {
            return stop(Attempt::Cancel(RecoveryEndReason::AuthorityChanged));
        }
        if !policy.switch(episode.cause) {
            return stop(Attempt::Cancel(RecoveryEndReason::PolicyOff));
        }
        let Some(role) = store
            .role(&episode.role_id)
            .map_err(store_failure)?
            .filter(|role| role.removed_at.is_none())
        else {
            return stop(Attempt::Cancel(RecoveryEndReason::RoleRemoved));
        };
        if let Some(attempt) = stop_before_recovery(service, store, &role.id)? {
            return stop(attempt);
        }
        if role.local.is_some() {
            return give_up(RecoveryEndReason::NotResumable);
        }
        let Some(project) = store
            .project(&role.project_id)
            .map_err(store_failure)?
            .filter(|project| project.removed_at.is_none())
        else {
            return stop(Attempt::Cancel(RecoveryEndReason::RoleRemoved));
        };
        let Ok(row) = role_terminal(store, &role) else {
            return stop(Attempt::Cancel(RecoveryEndReason::TabMissing));
        };
        if row.id != episode.terminal_id
            || row.generation != episode.current_generation
            || matches!(row.state, State::Running | State::Starting)
        {
            return stop(Attempt::Cancel(RecoveryEndReason::Superseded));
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
                return give_up(RecoveryEndReason::PossibleSurvivors);
            }
        }
        let Ok(binding) = verified_binding(&role) else {
            return give_up(RecoveryEndReason::Unverified);
        };
        if episode.session.as_ref().is_some_and(|(client, id)| {
            binding.client != *client || binding.id.as_deref() != Some(id.as_str())
        }) || role.client != binding.client
        {
            return give_up(RecoveryEndReason::BindingChanged);
        }
        let supported_version = !store
            .claude_generation(&row.id, row.generation)
            .map_err(store_failure)?
            .is_some_and(|adapter| {
                adapter
                    .binding
                    .notes
                    .contains(&AdapterNote::UnsupportedVersion)
            });
        let id = binding
            .id
            .as_deref()
            .ok_or_else(|| not_resumable("pending"))?;
        if store
            .outside_recovery(binding.client, id)
            .map_err(store_failure)?
        {
            return stop(Attempt::Cancel(RecoveryEndReason::OutsideAuthority));
        }
        if let Err(failure) = check_lease(store, &role, &row, binding, false) {
            if super::super::past::is_session_open(&failure) {
                return stop(Attempt::Wait {
                    reason: SESSION_OPEN,
                    until: None,
                    evidence: false,
                    account: None,
                });
            }
            return give_up(
                failure
                    .details
                    .get("reason")
                    .and_then(|reason| reason.as_str())
                    .map_or(
                        RecoveryEndReason::LeaseHeld,
                        RecoveryEndReason::from_error_code,
                    ),
            );
        }
        let Some(conversation_source) = resume_source(store, &row, binding)? else {
            return give_up(RecoveryEndReason::NoAccount);
        };
        let plan = super::super::managed_plan::read(store, &project.id)?;
        // The failed spare supplies the wait conditions. It never took over the conversation.
        let attempted = if plan.as_ref().is_some_and(|plan| plan.plan.auto_move)
            && duty::conversation_generation(store, episode).map_err(store_failure)?
                != episode.current_generation
        {
            store
                .claude_account(&episode.terminal_id, episode.current_generation)
                .map_err(store_failure)?
                .map_or_else(|| conversation_source.clone(), |binding| binding.account_id)
        } else {
            conversation_source.clone()
        };
        if crate::accounts::select(
            store,
            &ResolveArgs {
                account_id: Some(attempted.clone()),
                client: binding.client,
                role_id: Some(role.id.clone()),
                project_id: Some(role.project_id.clone()),
            },
        )
        .is_err()
        {
            return give_up(RecoveryEndReason::AccountPolicy);
        }
        if !supported_version && !plan.as_ref().is_some_and(|plan| plan.plan.auto_move) {
            return give_up(RecoveryEndReason::UnsupportedResume);
        }
        let account = store.account(&attempted).map_err(store_failure)?;
        if account
            .as_ref()
            .is_some_and(|account| account.account.client != binding.client)
        {
            return give_up(RecoveryEndReason::BindingChanged);
        }
        if crate::pty::key_sign_in::unattended_refused(store, &row.id, row.generation, &attempted)
            .map_err(store_failure)?
        {
            return stop(Attempt::Wait {
                reason: crate::pty::key_sign_in::REASON,
                until: None,
                evidence: false,
                account: Some(attempted),
            });
        }
        let linked_key = account
            .as_ref()
            .is_some_and(|row| row.account.key.is_some());
        let outside = match &plan {
            Some(plan) => store
                .outside_plan(&plan.plan, &role.id, &attempted)
                .map_err(store_failure)?,
            None => false,
        };
        let refusal = if outside {
            Some(RecoveryEndReason::AccountPolicy)
        } else if let Some(reason) = account
            .as_ref()
            .and_then(|row| service.key_start_issue(row))
        {
            Some(RecoveryEndReason::from_error_code(reason))
        } else {
            match &account {
                None => Some(RecoveryEndReason::AccountRemoved),
                Some(account)
                    if matches!(
                        account.account.sign_in.state,
                        SignInState::SignedOut | SignInState::Expired
                    ) =>
                {
                    Some(RecoveryEndReason::SignIn)
                }
                Some(account) if account.account.has_no_plan() => {
                    Some(RecoveryEndReason::BillingRoute)
                }
                Some(account) if crate::accounts::moves::metered_refusal(account).is_some() => {
                    Some(RecoveryEndReason::Metered)
                }
                Some(_) => None,
            }
        };
        // A person has to sign in before any start, and after the one try by time nothing else
        // would bring the agent back: the recovery stays and says so (recovery.md, "Limits and
        // resets"). It uses no try.
        let sign_in_waits = matches!(refusal, Some(RecoveryEndReason::SignIn))
            && store
                .try_failed(&episode.role_id, episode.current_generation)
                .map_err(store_failure)?
                .is_some();
        // Let the outer attempt check the key store or refresh a stored metered refusal.
        if !linked_key
            && !sign_in_waits
            && !plan.as_ref().is_some_and(|plan| plan.plan.auto_move)
            && let Some(reason) = refusal.as_ref()
            && !matches!(reason, RecoveryEndReason::Metered)
        {
            return give_up(reason.clone());
        }
        let Ok(location) = role_location(service, store, &project.id, &role_cwd(&row)) else {
            return give_up(RecoveryEndReason::Checkout);
        };
        if location.cwd != row.cwd_canonical {
            return give_up(RecoveryEndReason::Checkout);
        }
        let binding = binding.clone();
        let resume_supported = binding.resumable && supported_version;
        Ok(Ok(ExactResume {
            role,
            row,
            location,
            project,
            binding,
            resume_supported,
            seen: account.as_ref().map(AccountRecord::changed_at),
            account,
            refusal,
            sign_in_waits,
            attempted,
            conversation_source,
            plan,
        }))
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
        // The assigned duty role: named, or the project's one duty role.
        let duty = if args.authority == RecoveryAuthority::Duty {
            Some(assigned_duty(&store, &role, args.duty_role_id.as_deref())?)
        } else {
            None
        };
        if args.authority != current.authority || duty != current.duty_role_id {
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
            let held = |store: &Store, binding: &AdapterSession| -> Result<bool> {
                let Some(id) = binding.id.as_deref() else {
                    return Ok(false);
                };
                Ok(store
                    .claude_lease(id, &role.id, binding.client)
                    .map_err(store_failure)?
                    .is_some()
                    || store
                        .session_terminal(binding.client, id, "")
                        .map_err(store_failure)?
                        .is_some())
            };
            let busy = |reason: &str, message: &str| {
                error(
                    ErrorCode::Conflict,
                    message,
                    true,
                    json!({"reason": reason}),
                )
            };
            next.outside = None;
            if args.authority == RecoveryAuthority::Outside
                && current.authority != RecoveryAuthority::Outside
            {
                // Rollback: ADE's own generation is settled, and no ADE
                // generation of any role still holds the session, before an
                // outside launcher may raise it.
                let tab = role_terminal(&store, &role)?;
                if matches!(tab.state, State::Running | State::Starting) {
                    return Err(busy(
                        "role_running",
                        "Stop the role in ADE before an outside launcher takes it",
                    ));
                }
                let binding = verified_binding(&role)?;
                if held(&store, binding)? {
                    return Err(busy(
                        "session_held",
                        "An ADE generation may still hold this session",
                    ));
                }
                let id = binding.id.clone().ok_or_else(|| not_resumable("pending"))?;
                next.outside = Some((binding.client, id));
            } else if args.authority == RecoveryAuthority::Outside {
                next.outside.clone_from(&current.outside);
            }
            if current.authority == RecoveryAuthority::Outside
                && args.authority != RecoveryAuthority::Outside
            {
                // Cutover: the owner attests that the outside launcher and its
                // crash watch are off, the launches they had already started
                // have finished and every process they started for the role
                // has exited, none of which ADE can see itself; ADE's adapter
                // sees the session's transcript now, and no ADE generation
                // holds it.
                if !args.outside_drained {
                    return Err(busy(
                        "outside_not_drained",
                        "Turn the outside launcher and its crash watch off, wait until the launches they already started have finished, and let every process they started for this role exit first",
                    ));
                }
                let binding = verified_binding(&role)?;
                if !binding.resumable
                    || !transcript_visible(
                        service,
                        &store,
                        &role_terminal(&store, &role)?,
                        binding,
                    )?
                {
                    return Err(not_resumable("session_not_visible"));
                }
                if held(&store, binding)? {
                    return Err(busy(
                        "session_held",
                        "An ADE generation may still hold this session",
                    ));
                }
                history.push(row(
                    RecoveryHistoryKind::Authority,
                    "outside_drained".into(),
                ));
            }
            next.authority = args.authority;
            next.duty_role_id.clone_from(&duty);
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
            || (next.writer().is_some() && next.writer() != current.writer())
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
                Some(RecoveryEndReason::AuthorityChanged)
            } else if !next.switch(episode.cause) {
                Some(RecoveryEndReason::PolicyOff)
            } else {
                None
            }
        });
        if let (Some(reason), Some(episode)) = (cancel.as_ref(), episode.as_mut()) {
            let reason = reason.code();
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
            let cancelled = episode.as_ref().filter(|_| cancel.is_some());
            let write = Change::PutRecovery(RecoveryWrite {
                policy: Some(&next),
                episode: cancelled,
                history: &history,
                mail: None,
            });
            if let Some(episode) = cancelled {
                store
                    .apply(&[write, Change::WaitsNoMore(&episode.role_id)])
                    .map_err(store_failure)?;
                crate::supervisor::duty::called_off(service, &mut store, episode);
            } else {
                store.apply(&[write]).map_err(store_failure)?;
            }
            role = live_role(&store, &role.id)?;
            role.updated_at = timestamp(at);
            self.live_role_view(&store, &mut role);
            service.hub.publish(
                SubscriptionData::RoleUpdated { role: role.clone() },
                Some(project),
            );
            if let Some(terminal) = role.terminal_id.as_deref() {
                self.publish_limit_answer_change(service, &store, terminal);
            }
        } else {
            self.live_role_view(&store, &mut role);
        }
        Ok(RoleResult { role })
    }
}

/// The duty role whose requests may recover `role`: the one named, or the
/// project's one live role with the `duty` set.
fn assigned_duty(store: &Store, role: &AdapterRole, named: Option<&str>) -> Result<String> {
    let duty = |candidate: &AdapterRole| {
        candidate.project_id == role.project_id
            && candidate.removed_at.is_none()
            && candidate
                .control
                .as_ref()
                .is_some_and(|control| control.set == ControlSet::Duty)
    };
    if let Some(named) = named {
        return match store.role(named).map_err(store_failure)? {
            Some(candidate) if duty(&candidate) => Ok(candidate.id),
            _ => Err(control_invalid("/args/duty_role_id", "not_a_duty_role")),
        };
    }
    let duties: Vec<_> = store
        .roles(Some(&role.project_id), false)
        .map_err(store_failure)?
        .into_iter()
        .filter(|candidate| duty(candidate))
        .map(|candidate| candidate.id)
        .collect();
    match duties.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(control_invalid("/args/duty_role_id", "no_duty_role")),
        _ => Err(control_invalid("/args/duty_role_id", "duty_ambiguous")),
    }
}

fn name(value: RecoveryAuthority) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_conversation_keeps_a_billing_refusal() {
        let result =
            Attempt::GiveUp(RecoveryEndReason::BillingRoute).with_unreadable_conversation(true);
        assert!(matches!(
            result,
            Attempt::GiveUp(RecoveryEndReason::BillingRoute)
        ));
    }

    #[test]
    fn an_unreadable_conversation_keeps_the_sign_in_wait() {
        let result = Attempt::Wait {
            reason: "sign_in",
            until: None,
            evidence: false,
            account: Some("own".into()),
        }
        .with_unreadable_conversation(true);
        assert!(matches!(
            result,
            Attempt::Wait {
                reason: "sign_in",
                until: None,
                ..
            }
        ));
    }

    #[test]
    fn an_unreadable_conversation_keeps_the_announced_limit_reset() {
        let result = Attempt::Wait {
            reason: "limit",
            until: Some(250),
            evidence: true,
            account: Some("other".into()),
        }
        .with_unreadable_conversation(true);
        assert!(matches!(result, Attempt::Wait {
            reason: "limit", until: Some(250), evidence: true, account: Some(account),
        } if account == "other"));
    }

    #[test]
    fn a_late_person_stop_cancels_recovery() {
        let failure = error(
            ErrorCode::Conflict,
            "A person stopped this agent",
            false,
            json!({"reason": "stopped_by_person"}),
        );
        assert!(matches!(
            refused_start(&failure, Some("account")),
            Some(Attempt::Cancel(RecoveryEndReason::Stopped))
        ));
    }

    /// Event: the start of a recovery is refused before any try is made. Each final refusal ends the
    /// recovery with a word that the person can read, also one that became true since the last look.
    #[test]
    fn a_start_refused_for_good_ends_the_recovery_with_a_word_of_its_own() {
        let costs = |details| {
            error(
                ErrorCode::MeteredTarget,
                "It may cost money",
                false,
                details,
            )
        };
        for (refusal, word) in [
            (refused("account_policy"), "account_policy"),
            (refused("attempts"), "attempts"),
            (refused("deadline"), "deadline"),
            (refused("crash_budget"), "crash_budget"),
            (costs(json!({"no_plan": true})), "billing_route"),
            (costs(json!({})), "metered"),
        ] {
            let Some(Attempt::GiveUp(reason)) = refused_start(&refusal, Some("account")) else {
                panic!("the recovery does not end: {word}");
            };
            assert_eq!(reason.code(), word);
            let forwarded = matches!(reason, RecoveryEndReason::Forwarded(_));
            assert!(!forwarded, "{word}");
        }
    }
}

#[cfg(test)]
mod charge_wait_tests {
    use super::*;

    #[test]
    fn another_accounts_reset_preserves_the_charge_wait_and_its_account() {
        let wait = Attempt::Wait {
            reason: EXTRA_CHARGES_UNANSWERED,
            until: None,
            evidence: false,
            account: Some("own".into()),
        };
        assert!(
            matches!(
                wait.or_left("left", 253, 100, true),
                Attempt::Wait {
                    reason: EXTRA_CHARGES_UNANSWERED,
                    until: Some(253),
                    evidence: true,
                    account: Some(account),
                } if account == "own"
            ),
            "the earlier reset keeps the wait for the own account's charge answer"
        );
    }
}
