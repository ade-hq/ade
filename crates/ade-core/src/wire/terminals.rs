use serde::{Deserialize, Serialize};

use super::{
    accounts::{MoveSkipReason, PaidElsewhere},
    common::{Exit, ProcessIdentity, Seq, Size, Timestamp, Uuid7},
    envelope::{NotificationTag, Success},
    tasks::{TaskPurpose, TaskReturnResult, TaskVerdict},
};

/// Where a file is that a program named in its terminal (core-ipc 4.5.14).
pub(crate) const FILE_FEATURE: &str = "terminal_files";
pub(crate) const FILE_OP: &str = "terminal.file";
/// A tab can wait with the reason `unread` (docs/contracts/waiting.md 2).
pub(crate) const UNREAD_WAIT_FEATURE: &str = "unread_wait";
pub(crate) const UNREAD_WAIT_ROUTING_FEATURE: &str = "unread_wait_routing";
pub(crate) const READ_WAITING_MAIL_FEATURE: &str = "read_waiting_mail";
pub(crate) const TRY_FAILED_WAIT_FEATURE: &str = "try_failed_wait";
pub(crate) const PAYER_CHANGED_WAIT_FEATURE: &str = "payer_changed_wait";
pub(crate) const KEY_SIGN_IN_WAIT_FEATURE: &str = "key_sign_in_wait";
pub(crate) const LIMIT_GOES_ON_FEATURE: &str = "limit_goes_on";

/// The reasons of `Waits` that came after the first list, and which of them a connection knows. A
/// reader of an older list can refuse the whole tab, or break on a reason it has no words for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct LateWaits {
    pub unread: bool,
    pub unread_routing: bool,
    pub read_waiting_mail: bool,
    pub try_failed: bool,
    pub payer_changed: bool,
    pub key_sign_in: bool,
    pub limit_goes_on: bool,
    pub refused_starts: bool,
}

impl LateWaits {
    pub fn all(self) -> bool {
        self.unread
            && self.try_failed
            && self.payer_changed
            && self.key_sign_in
            && self.limit_goes_on
            && self.refused_starts
            && self.read_waiting_mail
    }

    fn knows(self, reason: WaitReason) -> bool {
        match reason {
            WaitReason::Unread => self.unread,
            WaitReason::TryFailed => self.try_failed,
            WaitReason::StartRefused => self.refused_starts,
            WaitReason::PayerChanged => self.payer_changed,
            WaitReason::KeySignIn => self.key_sign_in,
            _ => true,
        }
    }
}

wire_enum!(State {
    Starting,
    Running,
    Exited,
    Lost,
    Closed
});
wire_enum!(Survivors { None, Possible });
wire_enum!(MailResumeRefusal { Room, Payer, Start });
wire_enum!(Mode { Control, View });
wire_enum!(ModeUsed { Replay, Snapshot });
wire_enum!(CloseOutcome {
    Graceful,
    Forced,
    AlreadyExited,
    AlreadyClosed,
    EndedByRestart,
    SpawnFailed
});

wire_enum!(WaitReason {
    Permission,
    Question,
    HooksQuestion,
    Limit,
    MoveBlocked,
    StartUnconfirmed,
    ResumedIdle,
    LimitReset,
    Unread,
    TryFailed,
    StartRefused,
    PayerChanged,
    KeySignIn
});

wire_enum!(RestartObstacle {
    Off,
    OtherAuthority,
    Unsupported,
    Unverified,
    Metered,
    ExtraChargesUnchecked,
    AccountHeld,
    Home,
    AlreadyRestarted,
    LimitRefusedAgain,
    Typed,
    Unsent,
    Background,
    BackgroundUnknown,
    LimitAgain,
    NoReading,
    SignInUnanswered,
    Gate,
    Paused,
    Refused
});

wire_enum!(BackgroundKind { Command, Unknown });

/// Work of the agent's own that its client named at the end of the turn (tasks.md 9.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Background {
    pub kind: BackgroundKind,
    /// When the client first named it. It may have begun earlier.
    pub since: Timestamp,
}

/// What a role's tab waits for the person with (docs/contracts/waiting.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waits {
    /// Stays while this one wait lasts, and no later wait of the tab has it.
    pub id: String,
    pub reason: WaitReason,
    pub since: Timestamp,
    /// Why adehq did not restart the role by itself: with `limit_reset` in a terminal only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obstacle: Option<RestartObstacle>,
    /// What pays for the work there in place of the plan, or hides who pays, where adehq did not let
    /// the agent go on because of it. With `limit_reset` and `unread` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_elsewhere: Option<PaidElsewhere>,
    /// With `limit_reset`: no announced reset is over, the account's own answer showed room.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_room: bool,
}

wire_enum!(SignedOut { Nobody, Expired });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LettersHeld {
    /// Stays while this one change lasts. `agent.go_on` names it.
    pub id: String,
    pub since: Timestamp,
    /// What pays there now, or hides who pays. Absent: the client does not answer that, or
    /// `signed_out` says why there is no payer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paid_elsewhere: Option<PaidElsewhere>,
    /// The client did answer: nobody is signed in there, or the sign-in has expired. It waits for a
    /// new sign-in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<SignedOut>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Signal {
    Int,
    Term,
    Hup,
    Kill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shell {
    pub program: String,
    pub args: Vec<String>,
}

/// Why the last automatic return check left the agent on its spare account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountReturnDelay {
    pub account_id: Uuid7,
    pub show_at: Timestamp,
    pub reason: AccountReturnReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AccountReturnReason {
    NoReading,
    Working,
    UnfinishedTask,
    Unsent,
    Retry,
    Blocked {
        reason: MoveSkipReason,
        #[serde(skip_serializing_if = "Option::is_none")]
        until: Option<Timestamp>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminal {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_starts: Vec<super::agents::RefusedStart>,
    pub id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub project_id: Option<Uuid7>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub worktree_id: Option<Uuid7>,
    pub cwd: String,
    pub shell: Shell,
    pub title: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub title_user: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub title_program: Option<String>,
    pub size: Size,
    pub state: State,
    pub generation: u64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub process: Option<ProcessIdentity>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub exit: Option<Exit>,
    pub survivors: Survivors,
    pub output_epoch: Uuid7,
    pub seq_head: Seq,
    pub attached: u64,
    pub position: u64,
    pub created_at: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<TerminalAgent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hand_session: Option<HandSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<super::accounts::AccountBinding>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_move_blocked: Option<super::accounts::AccountMoveBlocked>,
    /// Until the reset of the limit that the agent left (accounts.md 5.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_move: Option<super::accounts::AccountLimitMove>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_return_delay: Option<AccountReturnDelay>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<Waits>,
    /// The settings source that prevented this generation from getting its linked key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_route_refusal: Option<KeyRouteRefusal>,
    /// This generation's linked Claude key needs checking or replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_sign_in_refusal: Option<KeySignInRefusal>,

    /// Another payer than the plan came during the agent's work, or its client does not say who pays,
    /// so adehq hands over no letter and no event there (accounts.md 1.7).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letters_held: Option<LettersHeld>,
    /// The client does not say who is signed in, whether or not something waits for that: the `id`
    /// that `letters_held` has or would have. A person's answer names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer_unanswered: Option<String>,
    /// The role generation stayed stopped at the account limit after restore.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restore_limit: Option<RestoreLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_check_at: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub return_stop_pending: bool,
    /// The stopped worker or reviewer handed in its work (tasks.md 2.8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_in: Option<HandedIn>,
    /// A restart waits for the download of the dialogue's Claude Code (adapters.md 13.6).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dialogue_downloading: bool,
    /// An unsent line may stand in Claude Code's input (control.md 7.1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsent_line: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread_mail: bool,
    /// How many messages `unread_mail` stands for. Absent without unread mail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_mail_count: Option<u64>,
    /// Whether any of the counted messages came from the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_mail_from_owner: Option<bool>,
    /// The owner can ask this running terminal to read queued mail.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_waiting_mail: bool,
    /// Stopped mail belongs to the held-work row from this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_work_after: Option<Timestamp>,
    /// Why a generation stopped to read mail and has not resumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail_resume_refusal: Option<MailResumeRefusal>,
    /// A role whose client wakes it by a wait for its mail has none open in its terminal
    /// (tasks.md 3.3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deaf: bool,
    /// A reached ceiling or share waits for a command of the agent's own and stops the agent at this
    /// time at the latest (accounts.md 4.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_waits_until: Option<Timestamp>,
    /// Whether the agent stopped at its subscription limit has a way on without the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_goes_on: Option<bool>,
    /// Room on the account was asked for after that stop, so its limit is known to be over. Only
    /// beside `limit_goes_on: false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limit_room: bool,
    /// The turn is over, and the agent waits for work of its own and not for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<Background>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyRouteRefusal {
    pub path: String,
    pub vendor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySignInRefusal {
    pub account_id: Uuid7,
}

impl Terminal {
    pub(crate) fn sync_refused_start_wait(&mut self) {
        if self
            .waits
            .as_ref()
            .is_some_and(|wait| wait.reason != WaitReason::StartRefused)
        {
            return;
        }
        self.waits = self
            .refused_starts
            .iter()
            .find(|line| line.needs_person)
            .map(|line| Waits {
                id: line.refusal_id.clone(),
                reason: WaitReason::StartRefused,
                since: line.at.clone(),
                obstacle: None,
                paid_elsewhere: None,
                by_room: false,
            });
    }

    pub(crate) fn stopped_at_limit(&self) -> bool {
        self.agent
            .as_ref()
            .is_some_and(|agent| self.stopped_at_limit_with(&agent.binding))
    }

    pub(crate) fn stopped_at_limit_with(&self, binding: &super::agents::AdapterBinding) -> bool {
        use super::accounts::LimitGateKind::{ProjectThreshold, StartBound, VendorLimit};
        matches!(self.state, State::Exited | State::Lost)
            && binding.gate_stop.as_ref().is_some_and(|stop| {
                matches!(stop.gate, VendorLimit | ProjectThreshold | StartBound)
            })
    }
}

/// Adapter state paired with the mode of this particular generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalAgent {
    #[serde(flatten)]
    pub binding: super::agents::AdapterBinding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<super::agents::SandboxMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_change: Option<super::agents::AdapterModelChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_language_delivery: Option<DocumentLanguageDelivery>,
}

wire_enum!(DocumentLanguageDelivery {
    Launch,
    FirstTask,
    Letter,
    Pending,
    NotSent,
});

impl std::ops::Deref for TerminalAgent {
    type Target = super::agents::AdapterBinding;

    fn deref(&self) -> &Self::Target {
        &self.binding
    }
}

/// How the role's latest task ended, by its own return or verdict (tasks.md 2.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandedIn {
    pub purpose: TaskPurpose,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<TaskReturnResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<TaskVerdict>,
    pub round: u64,
    pub at: Timestamp,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dispatch_queued: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub person_stop: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreLimit {
    pub resets_at: Option<Timestamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandSession {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<super::agents::AccountClient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

impl Terminal {
    /// What the connection sees by its features `agents`, `accounts`, `window_close` and
    /// `unread_wait`, `try_failed_wait`, `payer_changed_wait`, `key_sign_in_wait` and
    /// `limit_goes_on`, which `limit_room` goes with.
    pub(crate) fn filter_features(
        &mut self,
        (agents, accounts, window_close, restore_next_check, late): (
            bool,
            bool,
            bool,
            bool,
            LateWaits,
        ),
    ) {
        if !agents {
            self.agent = None;
            self.hand_session = None;
            self.waits = None;
            self.letters_held = None;
            self.payer_unanswered = None;
            self.return_stop_pending = false;
            self.handed_in = None;
            self.dialogue_downloading = false;
            self.unsent_line = false;
            self.unread_mail = false;
            self.unread_mail_count = None;
            self.unread_mail_from_owner = None;
            self.deaf = false;
            self.background = None;
        }
        if !agents || !window_close {
            self.restore_limit = None;
        }
        if !restore_next_check {
            self.next_check_at = None;
        }
        if !agents || !accounts || !late.refused_starts {
            self.refused_starts.clear();
        }
        if !agents || !accounts || !late.read_waiting_mail {
            self.read_waiting_mail = false;
            self.mail_work_after = None;
            self.mail_resume_refusal = None;
        }
        self.waits = (self.waits.take()).filter(|wait| late.knows(wait.reason));
        if !accounts {
            self.accounts = None;
            if let Some(facts) = &mut self.hand_session {
                facts.account_id = None;
            }
        }
        if !agents || !accounts {
            self.key_route_refusal = None;
            self.key_sign_in_refusal = None;
            self.account_move_blocked = None;
            self.limit_move = None;
            self.gate_waits_until = None;
        }
        if !agents || !accounts || !late.limit_goes_on {
            self.limit_goes_on = None;
            self.limit_room = false;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub past_sessions: Option<PastQuery>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_closed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adoption: Option<AdoptionQuery>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub past_sessions: Option<PastSessions>,
    pub terminals: Vec<Terminal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adoption: Option<AdoptionPreview>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdoptionQuery {
    pub terminal_id: Uuid7,
    pub expect_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdoptionPreview {
    pub client: super::agents::AccountClient,
    pub account_id: Uuid7,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Cwd {
    Worktree { worktree_id: Uuid7 },
    Project { project_id: Uuid7 },
    Path { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvEntry {
    pub name: String,
    pub value: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_past: Option<super::agents::PastSessionRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_account_id: Option<Uuid7>,
    pub cwd: Cwd,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<super::accounts::AccountBinding>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<ShellArgs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<Vec<EnvEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalResult {
    pub terminal: Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    pub epoch: Uuid7,
    pub seq: Seq,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachArgs {
    pub terminal_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_bytes: Option<u32>,
}

/// The feature that tells a connection who owns a terminal's size (4.5.6).
pub const SIZE_OWNER_FEATURE: &str = "size-owner";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachResult {
    pub stream: u32,
    pub mode: Mode,
    pub mode_used: ModeUsed,
    pub generation: u64,
    pub state: State,
    pub size: Size,
    /// Only on a connection that negotiated `size-owner`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_owner: Option<bool>,
    /// The terminal history the view keeps as scrollback (core-ipc 4.5.4, 5.1);
    /// a core of an older build does not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_lines: Option<u32>,
    pub output_epoch: Uuid7,
    pub seq_head: Seq,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachArgs {
    pub stream: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachResult {
    pub stream: u32,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputArgs {
    pub stream: u32,
    pub expect_generation: u64,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputResult {
    pub written: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResizeArgs {
    pub stream: u32,
    pub expect_generation: u64,
    pub cols: u16,
    pub rows: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResizeResult {
    pub size: Size,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalArgs {
    pub stream: u32,
    pub expect_generation: u64,
    pub signal: Signal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalResult {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameArgs {
    pub terminal_id: Uuid7,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileArgs {
    pub terminal_id: Uuid7,
    /// As the program printed it, without the line and the column.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileResult {
    /// None when the project's folders have no such file.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseArgs {
    pub terminal_id: Uuid7,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expect_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grace_ms: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseResult {
    pub terminal: Terminal,
    pub outcome: CloseOutcome,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RespawnArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<super::accounts::AccountBinding>>,
    pub terminal_id: Uuid7,
    pub expect_generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<Vec<EnvEntry>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotificationOp {
    #[serde(rename = "stream.ack")]
    StreamAck,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AckNotification {
    pub t: NotificationTag,
    pub op: NotificationOp,
    pub args: AckArgs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AckArgs {
    pub stream: u32,
    pub snap: u32,
    pub seq: Seq,
}

pub type ListResponse = Success<ListResult>;
pub type CreateResponse = Success<TerminalResult>;
pub type AttachResponse = Success<AttachResult>;
pub type DetachResponse = Success<DetachResult>;
pub type InputResponse = Success<InputResult>;
pub type ResizeResponse = Success<ResizeResult>;
pub type SignalResponse = Success<SignalResult>;
pub type RenameResponse = Success<TerminalResult>;
pub type FileResponse = Success<FileResult>;
pub type CloseResponse = Success<CloseResult>;
pub type RespawnResponse = Success<TerminalResult>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PastQuery {
    pub client: super::agents::AccountClient,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastSessions {
    pub plan_account_id: Option<Uuid7>,
    pub sessions: Vec<PastSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ownership_copy: Option<OwnershipCopySession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnershipCopySession {
    pub session: super::agents::PastSessionRef,
    pub last_message_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastSession {
    pub client: super::agents::AccountClient,
    pub session_id: String,
    pub account_id: Option<Uuid7>,
    pub worktree_id: Option<Uuid7>,
    pub title: String,
    pub last_activity: Timestamp,
    pub live: bool,
    pub can_move_to_plan: bool,
}
