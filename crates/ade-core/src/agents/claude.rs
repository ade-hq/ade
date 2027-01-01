//! Claude Code launch and observations (adapters.md §§3–7).

mod carried_limit;
pub mod carry;
mod launch;
mod limit_stop;
pub(crate) mod managed_package;
mod status_line;
mod turn;
pub use status_line::status_line_programs;
mod usage;

pub use super::memory::MemoryAttach;
pub use super::qwen::Effect as QwenEffect;

pub use launch::{LaunchAccount, LaunchPlan, LaunchRequest, MIN_VERSION};
pub mod compaction;
pub(crate) mod memory;
pub(crate) use carried_limit::{CarriedLimit, LeftLimit};
#[cfg(test)]
pub(in crate::agents) use launch::layers_in;
pub(crate) use launch::{
    LOCAL_SETTINGS, Layer, forbids_bypass, forbids_full_access, launch_home, linked_main_checkout,
    local_settings_root, random_uuid, settings_layers, version_at_least,
};
pub use memory::PROJECT_FOLDERS;
pub use usage::{Transcript, UsageRecord};

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use ade_platform::{CanonicalPath, FileId, Paths};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub(crate) use self::limit_stop::{LimitRefusal, used_up_until};
use self::limit_stop::{LimitStop, TurnAfterLimit, VendorQuotaTurn};
use super::{
    continuation::Cut,
    managed::Permission,
    overload::{FailedTurn, Overload},
    turn_end::{Named, Turn, TurnOutcome},
};
use crate::{
    supervisor::timestamp,
    wire::agents::{
        AccountClient, AdapterBinding, AdapterBoundBy, AdapterLimit, AdapterLimitKind,
        AdapterLimitSource, AdapterNote, AdapterReportSource, AdapterSession, AdapterSessionMode,
        AdapterState, AdapterVerification, ReportArgs,
    },
};

pub const MOVE_CONFIRM_MS: u64 = 120_000;
const IDLE_INPUT_GUARD: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProfileDirectory {
    path: PathBuf,
    canonical: CanonicalPath,
    file_id: FileId,
    codex_default: bool,
}

impl ProfileDirectory {
    pub(crate) fn registered(row: &crate::store::AccountRecord) -> Self {
        Self {
            path: PathBuf::from(&row.account.home.path),
            canonical: row.canonical.clone(),
            file_id: row.file_id.clone(),
            codex_default: row.account.client == AccountClient::Codex
                && row.account.home.location == crate::wire::accounts::HomeLocation::ClientDefault,
        }
    }

    pub(crate) fn capture(paths: &dyn Paths, path: &Path) -> Option<Self> {
        let directory = Self {
            path: path.into(),
            canonical: paths.canonicalize(path).ok()?,
            file_id: paths.file_id(path).ok()?,
            codex_default: false,
        };
        directory.current(paths).then_some(directory)
    }

    pub(crate) fn canonical(&self) -> &Path {
        self.canonical.as_path()
    }

    pub(crate) fn same_directory(&self, other: &Self) -> bool {
        self.canonical == other.canonical && self.file_id.same_object(&other.file_id)
    }

    pub(crate) fn matches(&self, path: &Path, directory: Option<&Self>) -> bool {
        self.path == path
            || self.canonical.as_path() == path
            || directory.is_some_and(|other| {
                self.canonical == other.canonical || self.file_id == other.file_id
            })
    }

    pub(crate) fn current(&self, paths: &dyn Paths) -> bool {
        self.matches_on_disk(paths, &self.path)
            && (!self.codex_default
                || self
                    .matches_on_disk(paths, &paths.home().join(AccountClient::Codex.plain_home())))
    }

    fn matches_on_disk(&self, paths: &dyn Paths, path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
            && paths
                .canonicalize(path)
                .is_ok_and(|path| path == self.canonical)
            && paths
                .file_id(path)
                .is_ok_and(|id| id.same_object(&self.file_id))
    }
}

#[derive(Clone, Default)]
pub(crate) enum ProfileScope {
    #[default]
    Unscoped,
    Bound(Arc<dyn Paths>, ProfileDirectory),
    Unavailable,
}

impl ProfileScope {
    pub(crate) fn current(&self) -> bool {
        match self {
            Self::Unscoped => true,
            Self::Bound(paths, directory) => directory.current(paths.as_ref()),
            Self::Unavailable => false,
        }
    }

    pub(crate) fn current_with(&self, registration: Option<&ProfileDirectory>) -> bool {
        self.current()
            && match (self, registration) {
                (Self::Bound(paths, directory), Some(registration))
                    if directory != registration =>
                {
                    registration.current(paths.as_ref())
                }
                _ => true,
            }
    }

    pub(crate) fn require_current(&self) -> io::Result<()> {
        self.current()
            .then_some(())
            .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
    }
}

impl fmt::Debug for ProfileScope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unscoped => "Unscoped",
            Self::Bound(..) => "Bound",
            Self::Unavailable => "Unavailable",
        })
    }
}

impl PartialEq for ProfileScope {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Bound(_, left), Self::Bound(_, right)) => left == right,
            (Self::Unscoped, Self::Unscoped) | (Self::Unavailable, Self::Unavailable) => true,
            _ => false,
        }
    }
}

impl Eq for ProfileScope {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartSource {
    Startup,
    Resume,
    Clear,
    Compact,
    Fork,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStartEvidence {
    pub generation: u64,
    pub source: StartSource,
    pub session_id: String,
    pub transcript_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Confirmation {
    Confirmed(SessionStartEvidence),
    Mismatch(SessionStartEvidence),
    Ended { generation: u64, input_seen: bool },
}

/// The move owns the deadline and the rollback. Ordinary launches only observe.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct MoveConfig {
    #[serde(default = "default_move_confirm_ms")]
    pub move_confirm_ms: u64,
}

impl Default for MoveConfig {
    fn default() -> Self {
        Self {
            move_confirm_ms: MOVE_CONFIRM_MS,
        }
    }
}

fn default_move_confirm_ms() -> u64 {
    MOVE_CONFIRM_MS
}

/// A verified native prompt observed under the input fence before a vendor gate stop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VendorPromptAtStop {
    pub(crate) session_id: String,
    pub(crate) resets_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub binding: AdapterBinding,
    pub generation: u64,
    /// The most recent vendor-limit stop, from the client or the core, even after this generation ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vendor_gate_stopped_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vendor_prompt_at_stop: Option<VendorPromptAtStop>,
    /// The full sample a person confirmed for this launch. Another session's status line cannot revoke it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) vendor_quota_confirmed_at: Option<i64>,
    /// Only the latest own turn and any status line that arrived before its Stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vendor_quota_turn: Option<VendorQuotaTurn>,
    /// This launch installed adehq's linked-key helper.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) uses_owned_key: bool,
    /// The committed key-store entry last handed to this client, never the key itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owned_key_slot: Option<Uuid>,
    /// When this generation first got the currently recorded slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owned_key_handed_at: Option<i64>,
    /// The last unanswered Codex turn and slot for which this generation asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_codex_key_check: Option<(Uuid, Uuid)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) key_sign_in_refusal: Option<KeySignInRefusal>,
    /// A proven turn of a manual retry ends the earlier refusal on the same account.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) owned_key_succeeded: bool,
    /// The managed mail turn that received the last linked-key refusal in this generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) key_sign_in_mail_turn: Option<Uuid>,
    /// A managed limit stop's one pending failback under the departure plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failback_plan: Option<crate::store::account_plan::AccountPlanRevision>,
    /// The core stopped this generation because its account had left the project's plan. Its other
    /// stops at the end of a turn have a gate, in `binding.gate_stop`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) removed_from_plan: bool,
    /// A person stopped this generation while it ran or was on its way to another account.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) stopped_by_person: bool,
    /// The core brought this session back with its window, and no person has put it to work since
    /// (accounts.md 5.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) brought_back: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) compaction_hooks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) compaction_observed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) compaction_reread: Option<crate::wire::control::CompactionReread>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) compaction_half: Option<compaction::Half>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) context_used_percent: Option<u8>,
    pub confirmation: Option<Confirmation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clear_transcript_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ownership_copied_from: Option<String>,
    // None until the copied session reports its own later prompt. A Stop
    // confirms rest, without acknowledging the message that triggered the copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) copy_turn_finished: Option<bool>,
    /// Qwen Code: the prompt whose `StopFailure` was a `billing_error` and whose HTTP status
    /// the session file has not yet confirmed (adapters.md 6.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) quota_prompt: Option<String>,
    /// Qwen Code: the prompt of the last `Stop`, until the session file shows that its last
    /// request succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) success_prompt: Option<String>,
    /// Account effects of the last report, taken by the core in the same call chain.
    #[serde(skip)]
    pub(crate) effects: Vec<(QwenEffect, i64)>,
    pub(crate) home: PathBuf,
    /// The launch's saved registration, resolved by ID when the generation is loaded.
    #[serde(skip)]
    pub(crate) profile: ProfileScope,
    /// Codex took ADE's hooks from its session flags at launch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) codex_scoped_hooks: bool,
    /// This generation also carries the launch-scoped UserPromptSubmit hook.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) codex_prompt_context_hook: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) client_version: Option<String>,
    pub(crate) previous: Option<AdapterSession>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) usage_ends: BTreeMap<PathBuf, u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) usage_incomplete: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    leased_sessions: BTreeSet<String>,
    prompt_passed: bool,
    /// Mail queued when this generation's launch prompt asked the role to read its inbox.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) launch_mail: Vec<String>,
    /// Set with the end of a generation stopped to resume it with queued mail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mail_resume_refusal: Option<crate::wire::terminals::MailResumeRefusal>,
    /// A new session that began with a message ended before the client's first report, and nobody
    /// had typed. The tab shows it as a note. It is kept beside the notes, because an older core
    /// cannot read a stored note that it does not know, and then lists no terminal at all.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) ended_unreported: bool,
    reports_enabled: bool,
    clear_pending: bool,
    last_input: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_prompt_submit: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_prompt_submit: Option<i64>,
    /// When the latest turn ended with a `Stop` (control.md 7.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_stop: Option<i64>,
    /// The last prompt and the last `Stop` from before the turns that the client began itself.
    /// `None` when the latest turn was not one of those, and in a state an older core stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) before_notice: Option<(Option<i64>, Option<i64>)>,
    /// The start and the reset of the limit that the session stood at when the client began a
    /// turn itself. When that turn fails at the same limit, the limit keeps its start, and with it
    /// the id of its wait (waiting.md 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notice_limit: Option<(String, Option<String>)>,
    /// What the client said at the end of the last turn (tasks.md 2.4).
    #[serde(default, skip_serializing_if = "Turn::is_empty")]
    pub(crate) turn: Turn,
    /// The models whose provider refused this generation for lack of capacity, one entry each.
    /// The next prompt leaves them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) overloads: Vec<Overload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failed_turn: Option<FailedTurn>,
    last_status: Option<(Option<String>, Option<u64>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) observed_model: Option<String>,
    /// Antigravity CLI: when the quota bucket that is used up resets, from the last status line
    /// (adapters.md 6.5), in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) quota_reset: Option<i64>,
    /// Qwen Code: the tab's last write when the `billing_error` `StopFailure` arrived that the
    /// verified subscription 402 belongs to, `i64::MIN` for none (adapters.md 6.4). It is kept
    /// only while nothing at all came after that failure. A move by hand reads it (accounts.md
    /// 5.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) limit_input: Option<i64>,
    /// Qwen Code: the same mark for a `billing_error` whose session record has not been found
    /// yet. It becomes `limit_input` when the record proves a 402, and is dropped by any report
    /// that comes first (accounts.md 5.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) quota_mark: Option<i64>,
    /// Claude Code: its last stop at a limit, while nothing of its own has come after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) limit_stop: Option<LimitStop>,
    /// Claude Code in the dialogue: the refusal its stream told of, until its next report but the
    /// `StopFailure` of the same turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit_refusal: Option<LimitRefusal>,
    /// Claude Code: the turn that has begun since the limit in the binding, while nothing shows yet
    /// that the model has answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_after_limit: Option<TurnAfterLimit>,
    /// Claude Code: the latest reset that this session has told and gone on before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    over_before: Option<i64>,
    /// What the core cut when it ended this generation for another account.
    #[serde(default, skip_serializing_if = "Cut::nothing")]
    pub(crate) cut: Cut,
    /// The limit that this launch still stands at, from the generation before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) carried_limit: Option<CarriedLimit>,
    /// The last stop of this generation that it has left (`left_limit`). Absent in a state that an
    /// older core stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left_limit: Option<LeftLimit>,
    /// A room answer or a person's start without a reader released the prior undated stop.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) released_undated_resume: bool,
    /// A manual resume started the process while its previously undated stop still held mail.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) pressed_with_held_dispatch: bool,
    /// The state the generation ended in; `None` when an older core ended it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ended_in: Option<AdapterState>,
    /// When adehq saw the limit that the generation ended at: its `state_since` until the end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ended_at_limit_since: Option<i64>,
    /// What a recovery's launch chose about the line that tells the agent to go on
    /// (recovery.md, going on with the work); `None` for every other launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) continuation: Option<super::continuation::Choice>,
    /// OpenCode: the model of the session as its server last named it, at first the one the
    /// launch names. `binding.model` stays the person's choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_model: Option<super::opencode::choice::Model>,
    /// OpenCode: what the session that this launch takes up last ran on. Gone once the client
    /// changes the model again, since the two no longer say what happened at the launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model_before: Option<super::opencode::choice::Model>,
}

/// What a launch plan knows about a generation before its first report.
pub(crate) struct LaunchedGeneration {
    pub binding: AdapterBinding,
    pub generation: u64,
    pub home: PathBuf,
    pub previous: Option<AdapterSession>,
    pub prompt_passed: bool,
    pub reports_enabled: bool,
}

fn transcript_path(report: &ReportArgs) -> Option<PathBuf> {
    report
        .payload
        .get("transcript_path")
        .and_then(Value::as_str)
        .map(PathBuf::from)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeySignInRefusal {
    pub(crate) account_id: String,
    pub(crate) at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) slot: Option<Uuid>,
    /// The client ID of a new prompt admitted after this failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) retry_prompt: Option<String>,
}

impl Generation {
    /// The check of the project's plan stopped this generation at the end of a turn.
    pub(crate) fn stopped_by_plan(&self) -> bool {
        self.binding.gate_stop.is_some() || self.removed_from_plan
    }

    pub(crate) fn new_unbound(binding: AdapterBinding, generation: u64, home: PathBuf) -> Self {
        Self {
            binding,
            generation,
            vendor_gate_stopped_at: None,
            vendor_prompt_at_stop: None,
            vendor_quota_confirmed_at: None,
            vendor_quota_turn: None,
            uses_owned_key: false,
            owned_key_slot: None,
            owned_key_handed_at: None,
            last_codex_key_check: None,
            key_sign_in_refusal: None,
            owned_key_succeeded: false,
            key_sign_in_mail_turn: None,
            failback_plan: None,
            removed_from_plan: false,
            stopped_by_person: false,
            brought_back: false,
            confirmation: None,
            compaction_hooks: false,
            compaction_observed_at: None,
            compaction_reread: None,
            compaction_half: None,
            context_used_percent: None,
            clear_transcript_path: None,
            ownership_copied_from: None,
            copy_turn_finished: None,
            quota_prompt: None,
            success_prompt: None,
            effects: Vec::new(),
            home,
            profile: ProfileScope::default(),
            codex_scoped_hooks: false,
            codex_prompt_context_hook: false,
            client_version: None,
            previous: None,
            usage_ends: BTreeMap::new(),
            usage_incomplete: false,
            leased_sessions: BTreeSet::new(),
            prompt_passed: false,
            launch_mail: Vec::new(),
            mail_resume_refusal: None,
            ended_unreported: false,
            reports_enabled: false,
            clear_pending: false,
            last_input: None,
            first_prompt_submit: None,
            last_prompt_submit: None,
            last_stop: None,
            before_notice: None,
            notice_limit: None,
            turn: Default::default(),
            overloads: Vec::new(),
            failed_turn: None,
            last_status: None,
            observed_model: None,
            quota_reset: None,
            limit_input: None,
            quota_mark: None,
            limit_stop: None,
            limit_refusal: None,
            turn_after_limit: None,
            over_before: None,
            cut: Cut::default(),
            carried_limit: None,
            left_limit: None,
            released_undated_resume: false,
            pressed_with_held_dispatch: false,
            ended_in: None,
            ended_at_limit_since: None,
            continuation: None,
            session_model: None,
            model_before: None,
        }
    }

    pub(crate) fn launched(launch: LaunchedGeneration) -> Self {
        let mut state = Self::new_unbound(launch.binding, launch.generation, launch.home);
        state.previous = launch.previous;
        state.prompt_passed = launch.prompt_passed;
        state.reports_enabled = launch.reports_enabled;
        state
    }

    pub(crate) fn observe_spawn(&mut self, at: i64) {
        if self.binding.client == AccountClient::Codex
            && self.binding.state == AdapterState::Starting
        {
            self.state(AdapterState::Unknown, at);
        }
    }

    pub(crate) fn saw_new_api_response(&self, previous: &Self) -> bool {
        self.last_status != previous.last_status
            && self
                .last_status
                .as_ref()
                .is_some_and(|(prompt, duration)| prompt.is_some() || duration.is_some())
    }

    pub(crate) fn prompt_passed(&self) -> bool {
        self.prompt_passed
    }

    /// When the agent last began or ended a turn.
    pub(crate) fn last_turn(&self) -> Option<i64> {
        self.last_prompt_submit.max(self.last_stop)
    }

    /// The last prompt and the last `Stop` of the turns that a person's line or the launch prompt
    /// began.
    pub(crate) fn own_turn(&self) -> (Option<i64>, Option<i64>) {
        self.before_notice
            .unwrap_or((self.last_prompt_submit, self.last_stop))
    }

    /// The later of the prompt and the `Stop` of `own_turn`.
    pub(crate) fn last_own_turn(&self) -> Option<i64> {
        let (prompt, stop) = self.own_turn();
        prompt.max(stop)
    }

    /// Whether the client began the latest turn itself.
    pub(crate) fn client_turn(&self) -> bool {
        self.before_notice.is_some()
    }

    /// A turn that the client began itself runs, or has just failed, at a limit the session stood
    /// at before: nothing is known yet that would end that stand (tasks.md 2.4).
    pub(crate) fn keeps_limit(&self) -> bool {
        self.notice_limit.is_some()
            && matches!(
                self.binding.state,
                AdapterState::Running | AdapterState::AtLimit
            )
    }

    /// The last input in the tab, as a report or the core's look has it.
    pub(crate) fn last_input(&self) -> Option<i64> {
        self.last_input
    }

    /// The end of the last turn that ended by itself. What reached the idle agent before it is in
    /// the conversation (tasks.md 3.2). A turn cut by a limit or an error does not count.
    pub(crate) fn read_through(&self) -> Option<i64> {
        if matches!(
            self.binding.client,
            AccountClient::ClaudeCode | AccountClient::QwenCode
        ) {
            return self.last_stop;
        }
        self.turn
            .end
            .as_ref()
            .filter(|end| matches!(end.outcome, TurnOutcome::Done | TurnOutcome::Over))
            .map(|end| end.at)
    }

    /// When the last turn that ended by itself did; a later one that was cut does not hide it.
    pub(crate) fn ended_well_at(&self) -> Option<i64> {
        self.turn.done_at
    }

    /// Whether the client reported a message or a turn of this generation. Codex reports its
    /// start only with the first message.
    pub(crate) fn began_turn(&self) -> bool {
        self.last_turn().is_some()
            || self.binding.client == AccountClient::Codex
                && matches!(
                    self.confirmation,
                    Some(Confirmation::Confirmed(_) | Confirmation::Mismatch(_))
                )
    }

    pub fn confirmed_idle(&self, last_write: Option<i64>) -> bool {
        (!self.ownership_delivery_unconfirmed() || self.copy_turn_finished == Some(true))
            && self.binding.idle_confirmed_at.is_some()
            && last_write.is_none_or(|at| self.last_input == Some(at))
    }

    pub(crate) fn observe_copy_turn(&mut self, report: &ReportArgs) {
        if !self.ownership_delivery_unconfirmed()
            || self.ownership_copied_from.is_none()
            || report.source != AdapterReportSource::ClaudeHook
            || self.binding.session.verification != AdapterVerification::Verified
            || report.payload["session_id"].as_str() != self.binding.session.id.as_deref()
        {
            return;
        }
        match report.event.as_deref() {
            Some("UserPromptSubmit") if !super::client_began(report) => {
                self.copy_turn_finished = Some(false)
            }
            Some("Stop" | "StopFailure") if self.copy_turn_finished == Some(false) => {
                self.copy_turn_finished = Some(true)
            }
            Some("Interrupt") => self.copy_turn_finished = None,
            _ => {}
        }
    }

    pub(crate) fn ownership_copy_delivery(&self, previous: &str) -> Option<bool> {
        (self.ownership_copied_from.as_deref() == Some(previous))
            .then(|| !self.ownership_delivery_unconfirmed())
    }

    pub(crate) fn ownership_delivery_unconfirmed(&self) -> bool {
        self.binding
            .notes
            .contains(&AdapterNote::OwnershipDeliveryUnconfirmed)
    }

    pub(crate) fn mark_ownership_delivery_unconfirmed(&mut self) {
        if !self.ownership_delivery_unconfirmed() {
            self.binding
                .notes
                .push(AdapterNote::OwnershipDeliveryUnconfirmed);
        }
    }

    /// Qwen Code: notes the tab's last input at the `StopFailure` that may make the limit. The
    /// mark waits for the record that proves the 402 (`Generation::resolve_evidence`).
    pub fn note_limit_input(&mut self) {
        self.quota_mark = Some(self.last_input.unwrap_or(i64::MIN));
    }

    /// Qwen Code: a report of any kind but a notification came after the failure, so the session
    /// is not idle at the limit any more, whichever failure's 402 is proved later.
    pub(crate) fn end_quiet(&mut self) {
        self.limit_input = None;
        self.quota_mark = None;
    }

    /// Qwen Code: no input has reached the tab since `note_limit_input`, as the adapter knows it
    /// and as the writer's last write says (accounts.md 5.2).
    pub fn quiet_since_limit(&self, last_write: Option<i64>) -> bool {
        let seen = self.last_input.unwrap_or(i64::MIN);
        self.limit_input == Some(seen) && last_write.unwrap_or(i64::MIN) == seen
    }

    pub fn input(&mut self, at: i64) {
        if self.last_input != Some(at) {
            self.last_input = Some(at);
            self.binding.idle_confirmed_at = None;
        }
    }

    /// True when the report can also feed this generation's notification episode.
    pub fn report(&mut self, report: &ReportArgs, at: i64) -> bool {
        self.report_with_qwen_success(report, at, None)
    }

    pub(crate) fn report_with_qwen_success(
        &mut self,
        report: &ReportArgs,
        at: i64,
        qwen_success: Option<i64>,
    ) -> bool {
        self.profile.current() && self.report_after_profile_check(report, at, qwen_success)
    }

    /// Applies a report after the caller verified the same profile outside the store lock.
    pub(crate) fn report_after_profile_check(
        &mut self,
        report: &ReportArgs,
        at: i64,
        qwen_success: Option<i64>,
    ) -> bool {
        if !self.reports_enabled
            || report.generation != self.generation
            || report.source.client() != self.binding.client
            || self.binding.state == AdapterState::Ended
        {
            return false;
        }
        let hook = matches!(
            report.source,
            AdapterReportSource::ClaudeHook | AdapterReportSource::QwenHook
        );
        let event = report.event.as_deref();
        let kind = report
            .payload
            .get("notification_type")
            .and_then(Value::as_str);
        let idle = self.binding.client == AccountClient::ClaudeCode
            && hook
            && event == Some("Notification")
            && kind == Some("idle_prompt");
        if hook && (!idle || report.truncated) {
            self.binding.idle_confirmed_at = None;
        }
        if hook && event != Some("Notification") {
            self.limit_stop = None;
            if event != Some("StopFailure") {
                self.limit_refusal = None;
            }
        }
        if hook && self.binding.client == AccountClient::ClaudeCode {
            self.answered_after_limit(report, at);
        }
        // Before the truncated reports are dropped: a long last message cuts
        // a `Stop` down to its name, and the turn is over all the same.
        if hook && event == Some("Stop") {
            self.last_stop = Some(at);
            if report.truncated
                && self.binding.session.verification == AdapterVerification::Verified
            {
                self.turn.ended_by_client(
                    at,
                    TurnOutcome::Done,
                    None,
                    Named::default(),
                    self.binding.limit.is_some() || self.binding.state == AdapterState::AtLimit,
                );
            }
        }
        if self.binding.client == AccountClient::Antigravity {
            return self.antigravity_report(report, at);
        }
        if report.truncated {
            return false;
        }
        let seen = report.payload.get("session_id").and_then(Value::as_str);
        let source = || {
            report
                .payload
                .get("source")
                .cloned()
                .and_then(|source| serde_json::from_value(source).ok())
                .unwrap_or(StartSource::Other)
        };
        if self.confirmation.is_none() {
            if hook && event == Some("SessionStart") {
                let evidence = SessionStartEvidence {
                    generation: self.generation,
                    source: source(),
                    session_id: seen.unwrap_or_default().into(),
                    transcript_path: transcript_path(report),
                };
                let expected_source = match self.binding.session_mode {
                    AdapterSessionMode::New => StartSource::Startup,
                    AdapterSessionMode::Resume => StartSource::Resume,
                };
                if seen != self.binding.session.id.as_deref() || evidence.source != expected_source
                {
                    self.confirmation = Some(Confirmation::Mismatch(evidence));
                    self.unverify(at);
                    if self.binding.session_mode == AdapterSessionMode::Resume {
                        self.binding.notes.push(AdapterNote::ResumeUnconfirmed);
                    }
                    return false;
                }
                self.confirmation = Some(Confirmation::Confirmed(evidence));
                self.bind(
                    seen.expect("launch has an expected id"),
                    AdapterBoundBy::Launch,
                    at,
                );
                self.state(
                    if self.prompt_passed {
                        AdapterState::Running
                    } else {
                        AdapterState::WaitingInput
                    },
                    at,
                );
                self.takes_up_limit(at);
                return true;
            }
        } else {
            if self.binding.session.verification != AdapterVerification::Verified {
                return false;
            }
            if hook && event == Some("SessionStart") {
                match source() {
                    StartSource::Clear
                        if self.clear_pending && seen != self.binding.session.id.as_deref() =>
                    {
                        if let Some(id) = seen.filter(|id| Uuid::parse_str(id).is_ok()) {
                            self.bind(id, AdapterBoundBy::Transition, at);
                            self.clear_transcript_path = transcript_path(report);
                            self.last_status = None;
                            self.clears_limit();
                            self.binding.last_error = None;
                            self.turn.began();
                            self.state(AdapterState::WaitingInput, at);
                            return true;
                        }
                    }
                    StartSource::Compact if seen == self.binding.session.id.as_deref() => {
                        return true;
                    }
                    _ => {}
                }
                self.unverify(at);
                return false;
            }
            if seen != self.binding.session.id.as_deref() {
                self.unverify(at);
                return false;
            }
            if hook && event == Some("SessionEnd") {
                match report.payload.get("reason").and_then(Value::as_str) {
                    Some("clear") => self.clear_pending = true,
                    Some("resume" | "fork" | "background") => {
                        self.unverify(at);
                        return false;
                    }
                    _ => self.clear_pending = false,
                }
                return true;
            }
            if hook {
                self.clear_pending = false;
            }
        }
        if hook && self.binding.client == AccountClient::QwenCode {
            self.qwen_hook(event, report, at, qwen_success);
        } else if hook {
            self.hook(event, kind, report, at);
        } else {
            self.statusline(report, at);
        }
        true
    }

    fn hook(&mut self, event: Option<&str>, kind: Option<&str>, report: &ReportArgs, at: i64) {
        use AdapterState::{AtLimit, Running, WaitingApproval, WaitingInput};
        self.claude_turn(event, &report.payload, at);
        let state = match event {
            Some("UserPromptSubmit") => {
                let notice = super::client_began(report);
                // A notice that comes while a turn runs leaves that turn as it was.
                let joins = notice && matches!(self.binding.state, Running | WaitingApproval);
                if !notice {
                    self.before_notice = None;
                    self.notice_limit = None;
                } else if !joins {
                    self.before_notice = Some(self.own_turn());
                    self.notice_limit = (self.binding.state == AtLimit).then(|| {
                        let limit = self.binding.limit.as_ref();
                        let reset = limit.and_then(|limit| limit.resets_at.clone());
                        (self.binding.state_since.clone(), reset)
                    });
                }
                self.first_prompt_submit
                    .get_or_insert(self.last_prompt_submit.unwrap_or(at));
                if !joins {
                    self.last_prompt_submit = Some(at);
                    // The error belongs to the turn before, and only a turn without one is told.
                    self.binding.last_error = None;
                }
                Running
            }
            Some("PermissionRequest") => WaitingApproval,
            Some("PostToolUse") if self.binding.state == WaitingApproval => Running,
            Some("Stop") => WaitingInput,
            // Escape, or No on a request: the turn is over and no `Stop` follows. A managed
            // dialogue knows its own turns, and a denial there does not end one.
            Some("Interrupt")
                if matches!(self.binding.state, Running | WaitingApproval)
                    && !self.binding.notes.contains(&AdapterNote::ManagedDialogue) =>
            {
                WaitingInput
            }
            Some("StopFailure") => {
                let error = report.payload.get("error").and_then(Value::as_str);
                if error == Some("rate_limit") {
                    self.binding.limit = Some(AdapterLimit {
                        kind: AdapterLimitKind::RateLimit,
                        resets_at: None,
                        source: AdapterLimitSource::Forwarder,
                    });
                    AtLimit
                } else {
                    self.binding.last_error = error.map(str::to_owned);
                    WaitingInput
                }
            }
            Some("Notification") => match kind {
                Some("elicitation_dialog" | "elicitation_url_dialog") => WaitingApproval,
                Some("quota_auto_resume_fired") => {
                    self.clears_limit();
                    self.notice_limit = None;
                    Running
                }
                Some("idle_prompt") => {
                    if self.binding.session.verification == AdapterVerification::Verified
                        && self.last_input.is_none_or(|input| {
                            at.saturating_sub(input) >= IDLE_INPUT_GUARD.as_millis() as i64
                        })
                    {
                        self.binding.idle_confirmed_at = Some(timestamp(at));
                    }
                    return;
                }
                _ => return,
            },
            _ => return,
        };
        self.state(state, at);
        self.limit_stop = (state == AtLimit)
            .then(|| LimitStop::of(&report.payload, at))
            .flatten();
        if state == AtLimit
            && let Some((since, _)) = &self.notice_limit
        {
            self.binding.state_since.clone_from(since);
        }
        self.proves_refusal(at);
    }

    fn statusline(&mut self, report: &ReportArgs, at: i64) {
        let body = &report.payload;
        if self.binding.client == AccountClient::ClaudeCode {
            self.context_used_percent = body
                .get("context_window")
                .and_then(|window| window["used_percentage"].as_f64())
                .filter(|percent| (0.0..=100.0).contains(percent))
                .map(|percent| percent.round() as u8);
            if self.binding.session.verification == AdapterVerification::Verified
                && let Some(model) = body
                    .get("model")
                    .and_then(|value| value["id"].as_str())
                    .and_then(crate::accounts::model_id)
            {
                self.observed_model = Some(model);
            }
        }
        let fields = (
            body.get("prompt_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            body.get("cost")
                .and_then(|cost| cost["total_api_duration_ms"].as_u64()),
        );
        if self
            .last_status
            .as_ref()
            .is_some_and(|last| last != &fields)
        {
            self.binding.idle_confirmed_at = None;
        }
        self.last_status = Some(fields);
        if self.binding.session.verification == AdapterVerification::Verified
            && let Some(effort) = body.get("effort").and_then(|value| value["level"].as_str())
        {
            self.binding.effort = Some(effort.into());
        }
        let resets_at = ["five_hour", "seven_day"]
            .into_iter()
            .filter_map(|key| {
                let window = &body.get("rate_limits")?[key];
                if window["used_percentage"].as_f64()? < 100.0 {
                    return None;
                }
                window["resets_at"]
                    .as_i64()?
                    .checked_mul(1000)
                    .filter(|reset| *reset > at)
            })
            .max();
        if let Some(stop) = &mut self.limit_stop {
            let prompt = body.get("prompt_id").and_then(Value::as_str);
            stop.status_line(prompt, resets_at.is_some(), at);
        }
        if self.binding.state == AdapterState::AtLimit
            && let Some(resets_at) = resets_at
        {
            self.at_usage_limit(resets_at, at);
        }
    }

    /// The reset of the usage limit that this generation stands at, while it lies ahead. A limit
    /// told without one, and the limit of one model, name none.
    pub(crate) fn stands_until(&self, at: i64) -> Option<i64> {
        let limit = self.binding.limit.as_ref();
        let limit = limit.filter(|limit| limit.kind == AdapterLimitKind::UsageLimit)?;
        let reset = crate::wire::accounts::parse_limit_timestamp(limit.resets_at.as_deref()?)?;
        Some(reset).filter(|reset| *reset > at)
    }

    /// The latest reset that this generation has told of its account's limits, while it lies ahead.
    /// It does not say that the agent stands at a limit until then: the agent can have gone on, or
    /// have met another limit since that ended sooner. The account's reading can rest on what the
    /// session told, and the gates must not stop an agent by its own word.
    pub(crate) fn limit_reset(&self, at: i64) -> Option<i64> {
        let over = self.over_before.filter(|reset| *reset > at);
        self.stands_until(at).max(over)
    }

    fn at_usage_limit(&mut self, resets_at: i64, at: i64) {
        let resets_at = Some(timestamp(resets_at));
        let stop_at =
            self.limit_stop.as_ref().map(|stop| stop.at).or_else(|| {
                crate::wire::accounts::parse_limit_timestamp(&self.binding.state_since)
            });
        // Only now is it known whether a turn of the client's own failed at another limit.
        if let Some((_, reset)) = self.notice_limit.take()
            && reset != resets_at
        {
            self.binding.state_since = timestamp(at);
        }
        // The binding's limit is cleared on finish, but questions already underway still
        // need the time of this stop.
        self.vendor_gate_stopped_at = stop_at.max(self.vendor_gate_stopped_at);
        self.binding.limit = Some(AdapterLimit {
            kind: AdapterLimitKind::UsageLimit,
            resets_at,
            source: AdapterLimitSource::Forwarder,
        });
    }

    pub fn end(&mut self, at: i64) {
        self.finish(at, true, false);
    }

    /// A silent mail stop closed the writer before the person sent input.
    pub(crate) fn end_silent_codex_mail(&mut self, at: i64) {
        self.finish(at, true, true);
    }

    /// The end of a launch whose process never started: its message reached nobody.
    pub(crate) fn end_unstarted(&mut self, at: i64) {
        self.finish(at, false, false);
    }

    fn finish(&mut self, at: i64, started: bool, silent_codex_mail: bool) {
        if self.binding.state == AdapterState::Ended {
            return;
        }
        self.ended_in = Some(self.binding.state);
        self.ended_at_limit_since = (self.binding.state == AdapterState::AtLimit)
            .then(|| crate::wire::accounts::parse_limit_timestamp(&self.binding.state_since))
            .flatten();
        // A Codex resume that ended before the expected id was reported (homes.md 3.3).
        let codex_resume = self.binding.client == AccountClient::Codex
            && self.binding.session_mode == AdapterSessionMode::Resume
            && self.binding.session.verification == AdapterVerification::Pending;
        if (codex_resume
            || matches!(
                self.binding.client,
                AccountClient::ClaudeCode | AccountClient::QwenCode | AccountClient::Antigravity
            ))
            && self.confirmation.is_none()
        {
            let untouched = silent_codex_mail
                && codex_resume
                && !self.prompt_passed()
                && !self.began_turn()
                && self.turn.end.is_none();
            let input_seen = self.last_input.is_some() && !untouched;
            self.confirmation = Some(Confirmation::Ended {
                generation: self.generation,
                input_seen,
            });
            // The message is no input: a client that quits at once would cost the role its earlier
            // session. A resume goes back to the session it was in, so nothing is left behind.
            self.ended_unreported = !input_seen
                && started
                && self.prompt_passed
                && self.binding.session_mode == AdapterSessionMode::New;
            if input_seen {
                self.unverify(at);
            } else if let Some(previous) = self.previous.take() {
                self.binding.session = previous;
                self.binding.notes.retain(|note| {
                    !matches!(
                        note,
                        AdapterNote::HooksPending | AdapterNote::SessionPending
                    )
                });
                if self.binding.session_mode == AdapterSessionMode::Resume {
                    self.binding.notes.push(AdapterNote::ResumeFailed);
                }
            }
        }
        self.binding.idle_confirmed_at = None;
        self.binding.limit = None;
        self.limit_stop = None;
        self.state(AdapterState::Ended, at);
    }

    pub(super) fn bind(&mut self, id: &str, by: AdapterBoundBy, at: i64) {
        self.ownership_copied_from = None;
        self.copy_turn_finished = None;
        self.compaction_observed_at = None;
        self.compaction_reread = None;
        self.compaction_half = None;
        self.context_used_percent = None;
        self.observed_model = None;
        self.leased_sessions.insert(id.into());
        self.binding.session = AdapterSession {
            id: Some(id.into()),
            client: self.binding.client,
            bound_by: Some(by),
            verification: AdapterVerification::Verified,
            resumable: false,
            bound_at: Some(Some(timestamp(at))),
        };
        self.clear_pending = false;
        self.binding.notes.retain(|note| {
            !matches!(
                note,
                AdapterNote::HooksPending | AdapterNote::SessionPending
            )
        });
    }

    pub(crate) fn adopt_ownership_copy(
        &mut self,
        previous: &str,
        report: &ReportArgs,
        path: PathBuf,
        at: i64,
    ) -> bool {
        if !self.reports_enabled
            || report.truncated
            || report.generation != self.generation
            || self.binding.client != AccountClient::ClaudeCode
            || self.binding.state == AdapterState::Ended
            || self.binding.session_mode != AdapterSessionMode::Resume
            || self.binding.session.verification != AdapterVerification::Verified
            || self.binding.session.id.as_deref() != Some(previous)
            || !self.profile.current()
        {
            return false;
        }
        let Some(id) = report.payload.get("session_id").and_then(Value::as_str) else {
            return false;
        };
        self.bind(id, AdapterBoundBy::Transition, at);
        self.clear_transcript_path = Some(path);
        self.ownership_copied_from = Some(previous.into());
        self.last_status = None;
        self.binding.limit = None;
        self.binding.last_error = None;
        self.state(AdapterState::Running, at);
        true
    }

    pub(super) fn unverify(&mut self, at: i64) {
        self.observed_model = None;
        self.binding.session.verification = AdapterVerification::Unverified;
        self.binding.session.resumable = false;
        self.binding.idle_confirmed_at = None;
        self.clears_limit();
        self.turn = Turn::default();
        self.binding.notes.retain(|note| {
            !matches!(
                note,
                AdapterNote::HooksPending | AdapterNote::SessionPending
            )
        });
        self.binding.notes.push(AdapterNote::SessionUnverified);
        self.state(AdapterState::Unknown, at);
    }

    /// A managed dialogue holds the permission requests itself, so its state follows them. The
    /// hooks alone keep `waiting_approval` after a denial and while an allowed tool runs, and
    /// lose it when the first of two requests is answered.
    pub(crate) fn permission(&mut self, permission: Permission, at: i64) {
        match permission {
            Permission::Asked | Permission::Waits => self.state(AdapterState::WaitingApproval, at),
            Permission::Settled if self.binding.state == AdapterState::WaitingApproval => {
                self.state(AdapterState::Running, at);
            }
            Permission::Settled => {}
        }
    }

    /// ADE's own hook has continued the turn at its `Stop` (tasks.md 3.3). Another hook can have
    /// done so before it, and that `Stop` was taken for the end.
    pub(crate) fn goes_on(&mut self, at: i64) {
        self.binding.idle_confirmed_at = None;
        self.state(AdapterState::Running, at);
    }

    /// The turn that the end of the role's wait should have begun did not come, or it was cut and
    /// the client said nothing (tasks.md 3.3).
    pub(crate) fn stands_again(&mut self, at: i64) {
        self.turn.over(at);
        self.state(AdapterState::WaitingInput, at);
    }

    pub(super) fn state(&mut self, state: AdapterState, at: i64) {
        if matches!(state, AdapterState::Running | AdapterState::WaitingApproval) {
            self.turn.began();
        }
        match state {
            AdapterState::AtLimit => self.left_limit = None,
            // `ended_in` keeps a stop at which the generation ends.
            AdapterState::Ended => {}
            _ => self.leaves_limit(),
        }
        if self.binding.state != state {
            self.binding.state = state;
            self.binding.state_since = timestamp(at);
        }
    }
}
