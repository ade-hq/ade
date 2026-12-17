//! Selection over one snapshot: the same policy, request and snapshot give the same decision.

use std::collections::BTreeSet;

use crate::{
    accounts::{gate, home_state},
    store::{
        AccountRecord, Store, StoreError,
        account_plan::{AccountPlanSource, EffectiveAccountPlan},
    },
    tasks::{independence::Authors, vendors::vendor},
    usage::forecast,
    wire::{
        accounts::{
            AccountLimitReading, AccountLimitWindow, AccountPlanGate, HomeState, LimitGateState,
            LimitVerdict, SignInState, parse_limit_timestamp,
        },
        agents::AccountClient,
        projects::ProjectOrigin,
        tasks::{TaskAssignment, TaskHolder, TaskIndependence, TaskRef, TaskVendor},
        usage::UsageWindowClass,
    },
};

use super::policy::{ActivePolicy, Effort, Kind, PickOption, Revision, Risk};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const BURST_SPAN_MS: i64 = 20 * MINUTE_MS;
const CAPACITY_BLOCK_MS: i64 = 30 * MINUTE_MS;
const PACE_SPAN_MS: i64 = 6 * HOUR_MS;
const HIGH_RISK_PERCENT: f64 = 90.0;

/// What a task needs, and what a launch profile offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub shell: bool,
    pub outside_worktree: bool,
    pub web: bool,
    pub vision: bool,
    pub isolation: bool,
    pub resume: bool,
}

impl Capabilities {
    fn union(self, other: Self) -> Self {
        Self {
            shell: self.shell || other.shell,
            outside_worktree: self.outside_worktree || other.outside_worktree,
            web: self.web || other.web,
            vision: self.vision || other.vision,
            isolation: self.isolation || other.isolation,
            resume: self.resume || other.resume,
        }
    }

    fn missing(self, offered: Self) -> impl Iterator<Item = &'static str> {
        [
            (self.shell, offered.shell, "needs_shell"),
            (
                self.outside_worktree,
                offered.outside_worktree,
                "needs_outside_worktree",
            ),
            (self.web, offered.web, "needs_web"),
            (self.vision, offered.vision, "needs_vision"),
            (self.isolation, offered.isolation, "needs_isolation"),
            (self.resume, offered.resume, "needs_resume"),
        ]
        .into_iter()
        .filter_map(|(needed, offered, reason)| (needed && !offered).then_some(reason))
    }
}

/// What the actual launch of a client can do on this OS. The entry of an exact model wins over
/// the client's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub client: AccountClient,
    pub model: Option<String>,
    pub installed: bool,
    pub capabilities: Capabilities,
    /// A verified session can continue on another account (accounts.md 5).
    pub moves_session: bool,
}

/// A row of the kind table, as the policy writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tuple {
    pub client: AccountClient,
    pub model: String,
    pub effort: Option<Effort>,
}

impl Tuple {
    fn is(&self, option: &PickOption) -> bool {
        self.client == option.client && self.model == option.model && self.effort == option.effort
    }
}

/// The owner's recorded authorization, already matched to this project and start by its store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    pub id: String,
    pub tuple: Tuple,
}

/// The decision a continuation or a retry starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prior {
    pub kind: Kind,
    pub risk: Risk,
    pub needs: Capabilities,
    pub tuple: Tuple,
    /// Recorded with the decision; an unlisted tuple has none.
    pub tier: Option<u32>,
    pub account_id: String,
    /// The session is verified and bound to that account.
    pub session_verified: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The work was too weak: a stronger option.
    Model,
    Review,
    Env,
    Brief,
    /// A verified limit stop. Its window and time are in `Request::limit_stops`.
    Limit,
    /// The vendor had no capacity for the model at that time.
    Capacity {
        at: i64,
    },
    Billing,
    /// The provider refused on safety grounds: the attempt stops for the lead.
    ContentFilter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Intent {
    New {
        /// A worker without a saved binding: the Claude reserve applies to it alone.
        unbound_worker: bool,
    },
    Override {
        tuple: Tuple,
        account_id: Option<String>,
        exception: Option<Exception>,
    },
    Continue(Prior),
    Retry(Prior, Failure),
}

/// An account this task stopped on at its limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitStop {
    pub account_id: String,
    /// The window that ran out, when the evidence names it.
    pub window: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub project_id: String,
    pub kind: Kind,
    pub risk: Option<Risk>,
    pub needs: Capabilities,
    pub image_attachments: bool,
    pub intent: Intent,
    pub limit_stops: Vec<LimitStop>,
}

impl Request {
    fn prior(&self) -> Option<&Prior> {
        match &self.intent {
            Intent::Continue(prior) | Intent::Retry(prior, _) => Some(prior),
            Intent::New { .. } | Intent::Override { .. } => None,
        }
    }

    /// Kind, risk and needs of the task: a later attempt keeps its first ones and can only add.
    fn resolve(&self, review: bool) -> (Kind, Risk, Capabilities) {
        let prior = self.prior();
        let kind = if review {
            Kind::Review
        } else {
            prior.map_or(self.kind, |prior| prior.kind)
        };
        let default = if kind == Kind::Critical {
            Risk::High
        } else {
            Risk::Medium
        };
        let risk = match prior {
            Some(prior) => self.risk.map_or(prior.risk, |risk| risk.max(prior.risk)),
            None => self.risk.unwrap_or(default),
        };
        let mut needs = self.needs;
        if let Some(prior) = prior {
            needs = needs.union(prior.needs);
        }
        needs.vision |= kind == Kind::Design || self.image_attachments;
        (kind, risk, needs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pool {
    Primary,
    Overflow,
}

/// The models one set of vendor windows governs. Antigravity reports its limits per group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelGroup {
    /// Every window of the account counts.
    All,
    Gemini,
    ClaudeAndGpt,
}

impl ModelGroup {
    pub(super) fn of_client(client: AccountClient) -> &'static [Self] {
        match client {
            AccountClient::Antigravity => &[Self::Gemini, Self::ClaudeAndGpt, Self::All],
            _ => &[Self::All],
        }
    }

    fn of_model(client: AccountClient, model: &str) -> Self {
        let name = base_name(model);
        match client {
            AccountClient::Antigravity if name.starts_with("gemini-") => Self::Gemini,
            AccountClient::Antigravity
                if name.starts_with("claude-") || name.starts_with("gpt-") =>
            {
                Self::ClaudeAndGpt
            }
            _ => Self::All,
        }
    }

    /// Group names as `agy usage --json` reports them, before the window's own name. A window of
    /// a group this core does not know counts for every model.
    pub(super) fn governed_by(self, window: &AccountLimitWindow) -> bool {
        let group = match window.name.split_once('.') {
            Some(("Gemini Models", _)) => Self::Gemini,
            Some(("Claude and GPT models", _)) => Self::ClaudeAndGpt,
            _ => Self::All,
        };
        self == Self::All || group == Self::All || group == self
    }
}

/// The reading and plan gates of one model group on an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quota {
    pub group: ModelGroup,
    pub reading: Option<AccountLimitReading>,
    pub gates: Vec<AccountPlanGate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecentStart {
    pub at: i64,
    /// Admitted and not settled yet.
    pub pending: bool,
}

/// An account of the effective plan, in plan order within its pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanAccount {
    pub id: String,
    pub client: AccountClient,
    pub pool: Pool,
    /// Removal, sign-in, home or billing rules the account out.
    pub unavailable: Option<&'static str>,
    pub ceiling: Option<u8>,
    pub hold_until: Option<i64>,
    pub starts: Vec<RecentStart>,
    pub quotas: Vec<Quota>,
    pub history: Vec<AccountLimitReading>,
}

impl PlanAccount {
    fn quota(&self, model: &str) -> Option<&Quota> {
        let group = ModelGroup::of_model(self.client, model);
        self.quotas.iter().find(|quota| quota.group == group)
    }
}

/// A 30-minute block of a model at the effort that met no capacity, and above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityBlock {
    pub client: AccountClient,
    pub model: String,
    pub effort: Option<Effort>,
    pub at: i64,
}

/// The authors a reviewer must be independent of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub independence: TaskIndependence,
    pub assignments: Vec<TaskAssignment>,
    pub reviewer: TaskHolder,
    /// The task journal's `TaskSameMaker` approval for this subject. Leave it off to ask whether
    /// another maker is available.
    pub same_maker_approved: bool,
    /// Makers the caller excludes on top of the journal's.
    pub excluded_makers: Vec<TaskVendor>,
}

impl Review {
    fn blocker(&self, authors: &Authors<'_>, maker: TaskVendor) -> Option<&'static str> {
        if self.excluded_makers.contains(&maker) {
            return Some("excluded_maker");
        }
        authors
            .reason(self.independence, &self.reviewer, &[maker])
            .or_else(|| {
                // No recorded work generation: the journal must name the maker first.
                (self.independence == TaskIndependence::Vendor && authors.vendors.is_empty())
                    .then_some("unknown_vendor")
            })
            .filter(|reason| *reason != "same_vendor" || !self.same_maker_approved)
    }
}

/// Everything a decision depends on besides the policy and the request, as of `at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub at: i64,
    pub plan_revision: i64,
    pub accounts: Vec<PlanAccount>,
    pub profiles: Vec<Profile>,
    pub capacity_blocks: Vec<CapacityBlock>,
    pub review: Option<Review>,
    pub room_percent: u8,
    pub fresh_ms: i64,
}

/// An active hold on an account, whatever the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub account_id: String,
    pub until: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInput {
    pub task_id: String,
    pub reviewer: TaskHolder,
    pub same_maker_approved: bool,
    pub excluded_makers: Vec<TaskVendor>,
}

/// What the caller knows and the store does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs {
    pub project_id: String,
    pub at: i64,
    /// `limit_room_percent` and `limit_fresh_ms` of the core's configuration.
    pub room_percent: u8,
    pub fresh_ms: i64,
    pub profiles: Vec<Profile>,
    pub holds: Vec<Hold>,
    pub capacity_blocks: Vec<CapacityBlock>,
    pub review: Option<ReviewInput>,
}

impl Snapshot {
    /// Read the project's effective plan, its accounts and the review's authors in one
    /// transaction. Refresh stale readings before: nothing is asked of a vendor here.
    pub fn read(store: &Store, inputs: Inputs) -> Result<Self, StoreError> {
        store.read_snapshot(|store| Self::read_in_snapshot(store, inputs))
    }

    fn read_in_snapshot(store: &Store, inputs: Inputs) -> Result<Self, StoreError> {
        let project = &inputs.project_id;
        let effective = store.effective_account_plan(project)?;
        let primary = effective.plan.allowed.iter().map(|entry| {
            let account = &entry.account;
            (Pool::Primary, &account.account_id, account.client)
        });
        let overflow = (effective.plan.overflow.iter())
            .map(|entry| (Pool::Overflow, &entry.account_id, entry.client));
        let mut accounts = Vec::new();
        for (pool, id, client) in primary.chain(overflow) {
            let row = store.account(id)?;
            let Some(client) = row.as_ref().map(|row| row.account.client).or(client) else {
                continue;
            };
            let mut account = PlanAccount {
                id: id.clone(),
                client,
                pool,
                unavailable: Some("account_removed"),
                ceiling: None,
                hold_until: inputs
                    .holds
                    .iter()
                    .filter(|hold| &hold.account_id == id)
                    .map(|hold| hold.until)
                    .max(),
                starts: Vec::new(),
                quotas: Vec::new(),
                history: Vec::new(),
            };
            if let Some(mut row) = row {
                // The store keeps no folder state; a launch checks the folder too.
                row.account.home.state = home_state(row.canonical.as_path());
                account.unavailable = unavailable(&row);
                account.ceiling = row.account.limit_ceiling_percent;
                account.starts = store
                    .account_session_starts(id, inputs.at - BURST_SPAN_MS)?
                    .into_iter()
                    .map(|(at, pending)| RecentStart { at, pending })
                    .collect();
                account.history = store.account_limit_history(id)?;
                for group in ModelGroup::of_client(client) {
                    account
                        .quotas
                        .push(quota(store, &effective, &row, *group, &inputs)?);
                }
            }
            accounts.push(account);
        }
        let review = match inputs.review {
            None => None,
            Some(review) => {
                let task = store
                    .task(&TaskRef::Id {
                        task_id: review.task_id.clone(),
                    })?
                    .filter(|task| &task.summary.project_id == project)
                    .ok_or(StoreError::InvalidData("unknown task of this project"))?;
                Some(Review {
                    independence: store
                        .task_policy(project)?
                        .map_or(TaskIndependence::Vendor, |policy| policy.independence),
                    assignments: store.task_assignments(&task.summary.id)?,
                    reviewer: review.reviewer,
                    same_maker_approved: review.same_maker_approved,
                    excluded_makers: review.excluded_makers,
                })
            }
        };
        Ok(Self {
            at: inputs.at,
            plan_revision: effective.revision,
            accounts,
            profiles: inputs.profiles,
            capacity_blocks: inputs.capacity_blocks,
            review,
            room_percent: inputs.room_percent,
            fresh_ms: inputs.fresh_ms,
        })
    }

    fn profile(&self, client: AccountClient, model: &str) -> Option<&Profile> {
        let of = |wanted: Option<&str>| {
            self.profiles
                .iter()
                .find(|profile| profile.client == client && profile.model.as_deref() == wanted)
        };
        of(Some(model)).or_else(|| of(None))
    }

    fn fresh<'a>(&self, quota: &'a Quota) -> Option<&'a AccountLimitReading> {
        quota.reading.as_ref().filter(|reading| {
            reading
                .age_ms(self.at)
                .is_some_and(|age| (0..=self.fresh_ms).contains(&age))
        })
    }
}

/// Version 1 routes only onto a subscription whose client says it bills the subscription
/// (accounts.md 1.4, 5.3 check 4). Qwen Code and Antigravity have no status command that names
/// the route, so for them the sign-in must not be known as bad.
fn unavailable(row: &AccountRecord) -> Option<&'static str> {
    let account = &row.account;
    let sign_in = &account.sign_in;
    if account.home.state != HomeState::Ok {
        return Some("home_missing");
    }
    match sign_in.state {
        SignInState::SignedOut => return Some("signed_out"),
        SignInState::Expired => return Some("expired"),
        _ if account.is_metered() => return Some("metered"),
        _ => {}
    }
    let method = match account.client {
        AccountClient::ClaudeCode => "claude.ai",
        AccountClient::Codex => "chatgpt",
        _ => return None,
    };
    (sign_in.state != SignInState::SignedIn || sign_in.method.as_deref() != Some(method))
        .then_some("billing_unverified")
}

/// The account's gates over the windows of one model group, by the same code as a launch.
fn quota(
    store: &Store,
    effective: &EffectiveAccountPlan,
    row: &AccountRecord,
    group: ModelGroup,
    inputs: &Inputs,
) -> Result<Quota, StoreError> {
    let mut row = row.clone();
    if let Some(reading) = &mut row.account.limits {
        reading.windows.retain(|window| group.governed_by(window));
    }
    let (project, at, fresh_ms) = (&inputs.project_id, inputs.at, inputs.fresh_ms);
    let inherited = match effective.source {
        // A launch reads the saved plan alone, so the default's gates are asked for by entry.
        AccountPlanSource::Default => store
            .project(project)?
            .filter(|project| project.origin != ProjectOrigin::Sandbox)
            .and_then(|_| gate::managed::entry(&effective.plan, &row.account.id)),
        AccountPlanSource::Project | AccountPlanSource::Legacy => None,
    };
    let gates = match inherited {
        Some(entry) => gate::managed::project(store, &row, project, entry, at, fresh_ms)?.gates,
        None => gate::checks(store, &row, Some(project), at, fresh_ms)?
            .into_iter()
            .map(|check| AccountPlanGate {
                kind: check.kind,
                limit_percent: Some(check.limit),
                gate: check.gate,
                vendor_percent: None,
            })
            .collect(),
    };
    Ok(Quota {
        group,
        reading: row.account.limits,
        gates,
    })
}

/// When a blocker goes away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifts {
    /// At a known time, when the pick is worth asking again.
    At(i64),
    /// With a new reading or event whose time nobody knows.
    Unknown,
    /// Not by waiting: a rule, a setting or the request itself.
    Never,
}

impl Lifts {
    fn time(self) -> Option<i64> {
        match self {
            Self::At(at) => Some(at),
            Self::Unknown | Self::Never => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocker {
    pub reason: &'static str,
    pub lifts: Lifts,
}

impl Blocker {
    const fn never(reason: &'static str) -> Self {
        Self {
            reason,
            lifts: Lifts::Never,
        }
    }

    fn at(reason: &'static str, at: Option<i64>) -> Self {
        Self {
            reason,
            lifts: at.map_or(Lifts::Unknown, Lifts::At),
        }
    }
}

/// A projection that moved rows back in the order.
#[derive(Debug, Clone, PartialEq)]
pub struct Pace {
    pub account_id: String,
    pub window: String,
    pub percent_per_hour: f64,
    pub stops_at: i64,
}

/// Why the Claude rows went behind the others.
#[derive(Debug, Clone, PartialEq)]
pub struct Reserve {
    pub pace: Pace,
    /// The held Claude account that comes back after `pace.stops_at`.
    pub next_account_id: String,
    pub next_reset_at: i64,
}

/// A vendor window as it was read.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowUse {
    pub name: String,
    pub used_percent: Option<f64>,
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionUse {
    New,
    /// The verified session on its own account.
    Resume,
    /// The verified session on another account, by the adapter's move.
    Move,
}

/// One considered tuple on one account, or a tuple no plan account can run.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The table the row came from: the kind's own, or the fallback's.
    pub kind: Kind,
    pub tuple: Tuple,
    /// Absent for an unlisted tuple.
    pub tier: Option<u32>,
    /// The effort the model runs at: given, encoded in the model id, or pinned by the core.
    pub effort: Option<Effort>,
    /// The effort to pass to the client. A model id that encodes its effort takes none.
    pub launch_effort: Option<Effort>,
    pub account_id: Option<String>,
    pub pool: Option<Pool>,
    pub session: SessionUse,
    pub blockers: Vec<Blocker>,
    pub windows: Vec<WindowUse>,
    pub read_at: Option<String>,
    pub gates: Vec<AccountPlanGate>,
    /// The projections of every account of the pool that could start the tuple, when all of them
    /// stop before their weekly reset.
    pub pace: Vec<Pace>,
    pub reserve: Option<Reserve>,
}

impl Candidate {
    pub fn eligible(&self) -> bool {
        self.blockers.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub tuple: Tuple,
    pub tier: Option<u32>,
    pub launch_effort: Option<Effort>,
    pub account_id: String,
    pub pool: Pool,
    pub session: SessionUse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Selected(Selection),
    Refused {
        code: &'static str,
        /// When a tuple could pass, if every obstacle of the ones that can is known and timed.
        retry_at: Option<i64>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub outcome: Outcome,
    pub requested_kind: Kind,
    pub kind: Kind,
    pub risk: Risk,
    pub needs: Capabilities,
    pub policy: Revision,
    pub plan_revision: i64,
    /// Makers a reviewer could not come from, by the journal and the caller.
    pub excluded_makers: Vec<TaskVendor>,
    /// The owner's authorization the pick relied on.
    pub exception_id: Option<String>,
    /// In the order they were considered.
    pub candidates: Vec<Candidate>,
}

/// Select a tuple and account, or refuse with the reason of every option.
pub fn evaluate(policy: &ActivePolicy, request: &Request, snapshot: &Snapshot) -> Decision {
    let (kind, risk, needs) = request.resolve(snapshot.review.is_some());
    let authors = snapshot
        .review
        .as_ref()
        .map(|review| Authors::new(&review.assignments));
    let pick = Pick {
        policy,
        request,
        snapshot,
        kind,
        risk,
        needs,
        authors: authors.as_ref(),
    };
    let mut candidates = Vec::new();
    let outcome = match pick.rows() {
        Ok(rows) => {
            candidates = pick.rank(&rows);
            pick.outcome(&candidates)
        }
        Err(code) => Outcome::Refused {
            code,
            retry_at: None,
        },
    };
    let mut excluded: BTreeSet<_> = BTreeSet::new();
    if let Some((review, authors)) = snapshot.review.as_ref().zip(authors.as_ref()) {
        excluded.extend(&review.excluded_makers);
        if review.independence == TaskIndependence::Vendor && !review.same_maker_approved {
            excluded.extend(&authors.vendors);
        }
    }
    Decision {
        outcome,
        requested_kind: request.kind,
        kind,
        risk,
        needs,
        policy: policy.revision().clone(),
        plan_revision: snapshot.plan_revision,
        excluded_makers: excluded.into_iter().collect(),
        exception_id: pick.exception().map(|exception| exception.id.clone()),
        candidates,
    }
}

/// A row of the table in use, with what rules it out on every account.
struct Row {
    kind: Kind,
    option: PickOption,
    tier: Option<u32>,
    effort: Option<Effort>,
    launch_effort: Option<Effort>,
    /// Only for a `model` retry: a stronger tier before more effort at the same tier.
    same_tier: bool,
    blockers: Vec<Blocker>,
}

struct Pick<'a> {
    policy: &'a ActivePolicy,
    request: &'a Request,
    snapshot: &'a Snapshot,
    kind: Kind,
    risk: Risk,
    needs: Capabilities,
    authors: Option<&'a Authors<'a>>,
}

impl Pick<'_> {
    fn exception(&self) -> Option<&Exception> {
        match &self.request.intent {
            Intent::Override {
                tuple, exception, ..
            } => exception
                .as_ref()
                .filter(|exception| &exception.tuple == tuple),
            _ => None,
        }
    }

    /// The options to consider, or the refusal that stands before any of them.
    fn rows(&self) -> Result<Vec<Row>, &'static str> {
        let project = &self.request.project_id;
        if self
            .policy
            .projects
            .get(project)
            .is_some_and(|rule| rule.paused)
        {
            return Err("project_paused");
        }
        if matches!(
            self.request.intent,
            Intent::Retry(_, Failure::ContentFilter)
        ) {
            return Err("content_filter");
        }
        if self.kind == Kind::Review && self.snapshot.review.is_none() {
            return Err("review_subject_required");
        }
        let exact = match &self.request.intent {
            Intent::Override { tuple, .. } => Some(tuple),
            Intent::Continue(prior) => Some(&prior.tuple),
            Intent::New { .. } | Intent::Retry(..) => None,
        };
        // The fallback is consulted once, and only when risk or retry strength leaves nothing.
        let mut rows = self.table(self.kind);
        let mut usable = rows.iter().any(|(_, usable)| *usable);
        if !usable && self.policy.fallback_kind != self.kind {
            let fallback = self.table(self.policy.fallback_kind);
            usable = fallback.iter().any(|(_, usable)| *usable);
            rows.extend(fallback);
        }
        if !usable && matches!(self.request.intent, Intent::Retry(_, Failure::Model)) {
            return Err("no_stronger_option");
        }
        let mut rows: Vec<_> = rows.into_iter().map(|(row, _)| row).collect();
        let Some(exact) = exact else {
            return Ok(rows);
        };
        // A kind's own row and the fallback's can name the same tuple: the last one is usable.
        rows.retain(|row| exact.is(&row.option));
        if let Some(row) = rows.pop() {
            return Ok(vec![row]);
        }
        match &self.request.intent {
            Intent::Override {
                exception: Some(_), ..
            } if self.exception().is_none() => return Err("exception_mismatch"),
            Intent::Override {
                exception: None, ..
            } => return Err("unlisted_tuple"),
            _ => {}
        }
        let option = PickOption {
            client: exact.client,
            model: exact.model.clone(),
            tier: 0,
            effort: exact.effort,
            risk: BTreeSet::from([self.risk]),
            while_lasts: false,
        };
        let mut row = self.row(self.kind, &option).0;
        row.tier = self.request.prior().and_then(|prior| prior.tier);
        Ok(vec![row])
    }

    /// The rows of a kind, each with whether it passes the risk and retry strength filters.
    fn table(&self, kind: Kind) -> Vec<(Row, bool)> {
        self.policy
            .options(&self.request.project_id, kind)
            .iter()
            .map(|option| self.row(kind, option))
            .collect()
    }

    fn row(&self, kind: Kind, option: &PickOption) -> (Row, bool) {
        let mut blockers = Vec::new();
        let ceiling = self.effort_ceiling(option.client, &option.model);
        let (effort, launch_effort) = match self.effort(option, ceiling) {
            Ok(effort) => effort,
            Err(reason) => {
                blockers.push(Blocker::never(reason));
                (None, None)
            }
        };
        if !option.risk.contains(&self.risk) {
            blockers.push(Blocker::never("risk_not_allowed"));
        }
        if self.risk == Risk::High && effort.is_some_and(|effort| effort < Effort::High) {
            blockers.push(Blocker::never("effort_below_risk"));
        }
        let mut same_tier = false;
        if let Intent::Retry(prior, Failure::Model) = &self.request.intent {
            match self.stronger(prior, option, effort) {
                Some(by_effort) => same_tier = by_effort,
                None => blockers.push(Blocker::never("not_stronger")),
            }
        }
        let usable = blockers.is_empty();

        if self.exception().is_none() {
            if is_fable(&option.model) && !self.policy.owner.allow_fable {
                blockers.push(Blocker::never("fable_not_allowed"));
            }
            if effort.is_some_and(|effort| effort > ceiling) {
                blockers.push(Blocker::never("effort_above_ceiling"));
            }
        }
        match self.snapshot.profile(option.client, &option.model) {
            _ if !option.client.definition().launch_available => {
                blockers.push(Blocker::never("qualification_pending"));
            }
            None => blockers.push(Blocker::never("platform_unsupported")),
            Some(profile) if !profile.installed => {
                blockers.push(Blocker::never("client_not_installed"));
            }
            Some(profile) => {
                blockers.extend(self.needs.missing(profile.capabilities).map(Blocker::never));
            }
        }
        if let Some((review, authors)) = self.snapshot.review.as_ref().zip(self.authors) {
            let maker = vendor(option.client, Some(&option.model));
            blockers.extend(review.blocker(authors, maker).map(Blocker::never));
        }
        if let Some(until) = self.capacity_block(option, effort) {
            blockers.push(Blocker::at("capacity_block", Some(until)));
        }
        let row = Row {
            kind,
            option: option.clone(),
            tier: Some(option.tier),
            effort,
            launch_effort,
            same_tier,
            blockers,
        };
        (row, usable)
    }

    fn effort_ceiling(&self, client: AccountClient, model: &str) -> Effort {
        let owner = &self.policy.owner;
        let mut ceiling = owner.effort_ceiling;
        if let Some(by_client) = owner.effort_by_client.get(&client) {
            ceiling = ceiling.min(*by_client);
        }
        if is_fable(model) {
            ceiling = ceiling.min(owner.fable_effort_ceiling);
        }
        ceiling
    }

    /// The effort an option runs at and the one to pass. Without either, the core pins one.
    fn effort(
        &self,
        option: &PickOption,
        ceiling: Effort,
    ) -> Result<(Option<Effort>, Option<Effort>), &'static str> {
        let supported = |effort: Effort| {
            option
                .client
                .definition()
                .capabilities
                .effort_options
                .contains(&effort.name())
        };
        match (option.effort, encoded(option.client, &option.model).1) {
            (Some(given), coded)
                if !supported(given) || coded.is_some_and(|coded| coded != given) =>
            {
                Err("effort_unsupported")
            }
            (Some(given), _) => Ok((Some(given), Some(given))),
            (None, Some(coded)) => Ok((Some(coded), None)),
            (None, None) => {
                let pinned = if self.risk == Risk::High {
                    Effort::High
                } else {
                    Effort::Medium.min(ceiling)
                };
                if pinned > ceiling || !supported(pinned) {
                    return Err("effort_unknown");
                }
                Ok((Some(pinned), Some(pinned)))
            }
        }
    }

    /// `Some(false)` for a stronger tier, `Some(true)` for more effort at the same tier.
    fn stronger(&self, prior: &Prior, option: &PickOption, effort: Option<Effort>) -> Option<bool> {
        let listed = [self.kind, self.policy.fallback_kind]
            .into_iter()
            .flat_map(|kind| self.policy.options(&self.request.project_id, kind))
            .find(|option| prior.tuple.is(option))
            .map(|option| option.tier);
        let tier = listed.or(prior.tier)?;
        let before = prior
            .tuple
            .effort
            .or_else(|| encoded(prior.tuple.client, &prior.tuple.model).1);
        if option.tier > tier {
            return Some(false);
        }
        (option.tier == tier && effort.zip(before).is_some_and(|(now, then)| now > then))
            .then_some(true)
    }

    fn capacity_block(&self, option: &PickOption, effort: Option<Effort>) -> Option<i64> {
        let failed = match &self.request.intent {
            Intent::Retry(prior, Failure::Capacity { at }) => Some(CapacityBlock {
                client: prior.tuple.client,
                model: prior.tuple.model.clone(),
                effort: prior.tuple.effort,
                at: *at,
            }),
            _ => None,
        };
        let model = encoded(option.client, &option.model).0;
        self.snapshot
            .capacity_blocks
            .iter()
            .chain(&failed)
            .filter(|block| {
                let (blocked, coded) = encoded(block.client, &block.model);
                block.client == option.client
                    && blocked == model
                    && block
                        .effort
                        .or(coded)
                        .zip(effort)
                        .is_none_or(|(blocked, effort)| effort >= blocked)
            })
            .map(|block| block.at.saturating_add(CAPACITY_BLOCK_MS))
            .filter(|until| *until > self.snapshot.at)
            .max()
    }

    /// The accounts of a pool in order, each with the policy's own overflow maximum.
    fn pool(&self, pool: Pool) -> Vec<(&PlanAccount, Option<(&str, u8)>)> {
        let accounts = || (self.snapshot.accounts.iter()).filter(move |item| item.pool == pool);
        let listed = self
            .policy
            .projects
            .get(&self.request.project_id)
            .and_then(|rule| rule.overflow.as_ref())
            .filter(|_| pool == Pool::Overflow);
        match listed {
            None => accounts().map(|account| (account, None)).collect(),
            Some(rules) => rules
                .iter()
                .filter_map(|rule| {
                    let account = accounts().find(|account| account.id == rule.account_id)?;
                    Some((account, Some((rule.window.as_str(), rule.max_used_pct))))
                })
                .collect(),
        }
    }

    /// Every row on every account, in the order they are preferred.
    fn rank(&self, rows: &[Row]) -> Vec<Candidate> {
        let pools = [Pool::Primary, Pool::Overflow].map(|pool| (pool, self.pool(pool)));
        let reserve = self.claude_reserve(&pools[0].1);
        let mut ranked = Vec::new();
        for (order, row) in rows.iter().enumerate() {
            let mut placed = false;
            let mut primary_open = false;
            for (pool, accounts) in &pools {
                let mut group: Vec<_> = accounts
                    .iter()
                    .enumerate()
                    .filter(|(_, (account, _))| account.client == row.option.client)
                    .map(|(position, (account, maximum))| {
                        (
                            position,
                            *account,
                            self.candidate(row, account, *pool, *maximum),
                        )
                    })
                    .collect();
                placed |= !group.is_empty();
                let open = group.iter().any(|(_, _, item)| item.eligible());
                self.restrict_account(&mut group, *pool, primary_open);
                primary_open |= open;
                let pace = self.weekly_pace(row, &group);
                for (position, account, mut item) in group {
                    item.pace.clone_from(&pace);
                    if row.option.client == AccountClient::ClaudeCode {
                        item.reserve.clone_from(&reserve);
                    }
                    let (same_binding, same_tuple) = self.preferred(row, account);
                    let key = (
                        !same_binding,
                        *pool,
                        !same_tuple,
                        row.same_tier,
                        item.reserve.is_some(),
                        !item.pace.is_empty(),
                        order,
                        position,
                    );
                    ranked.push((key, item));
                }
            }
            if !placed {
                let mut item = self.bare(row, SessionUse::New);
                item.blockers.push(Blocker::never("no_account_in_plan"));
                let key = (
                    true,
                    Pool::Overflow,
                    true,
                    true,
                    true,
                    true,
                    order,
                    usize::MAX,
                );
                ranked.push((key, item));
            }
        }
        ranked.sort_by_key(|(key, _)| *key);
        ranked.into_iter().map(|(_, item)| item).collect()
    }

    /// An override can name its account. An overflow one still waits for the primary pool.
    fn restrict_account(
        &self,
        group: &mut [(usize, &PlanAccount, Candidate)],
        pool: Pool,
        primary_open: bool,
    ) {
        let Intent::Override {
            account_id: Some(wanted),
            ..
        } = &self.request.intent
        else {
            return;
        };
        for (_, account, item) in group {
            if &account.id != wanted {
                item.blockers.push(Blocker::never("account_not_requested"));
            } else if pool == Pool::Overflow && primary_open {
                item.blockers.push(Blocker::never("primary_available"));
            }
        }
    }

    /// Whether a later attempt prefers this account's binding, or at least its tuple.
    fn preferred(&self, row: &Row, account: &PlanAccount) -> (bool, bool) {
        let (prior, binding) = match &self.request.intent {
            Intent::Continue(prior)
            | Intent::Retry(prior, Failure::Review | Failure::Env | Failure::Brief) => {
                (prior, true)
            }
            Intent::Retry(prior, Failure::Limit) => (prior, false),
            _ => return (false, false),
        };
        let same = prior.tuple.is(&row.option);
        (binding && same && account.id == prior.account_id, same)
    }

    fn session(&self, row: &Row, account: &PlanAccount) -> SessionUse {
        let prior = match &self.request.intent {
            Intent::Continue(prior)
            | Intent::Retry(prior, Failure::Review | Failure::Env | Failure::Limit)
                if prior.session_verified && prior.tuple.is(&row.option) =>
            {
                prior
            }
            _ => return SessionUse::New,
        };
        let profile = self.snapshot.profile(row.option.client, &row.option.model);
        if account.id == prior.account_id {
            if profile.is_some_and(|profile| profile.capabilities.resume) {
                return SessionUse::Resume;
            }
        } else if profile.is_some_and(|profile| profile.moves_session) {
            return SessionUse::Move;
        }
        SessionUse::New
    }

    fn bare(&self, row: &Row, session: SessionUse) -> Candidate {
        let option = &row.option;
        let mut blockers = row.blockers.clone();
        // A pause stops new sessions. A verified one may go on.
        if session == SessionUse::New
            && self
                .policy
                .model_paused(&self.request.project_id, option.client, &option.model)
        {
            blockers.push(Blocker::never("model_paused"));
        }
        Candidate {
            kind: row.kind,
            tuple: Tuple {
                client: option.client,
                model: option.model.clone(),
                effort: option.effort,
            },
            tier: row.tier,
            effort: row.effort,
            launch_effort: row.launch_effort,
            account_id: None,
            pool: None,
            session,
            blockers,
            windows: Vec::new(),
            read_at: None,
            gates: Vec::new(),
            pace: Vec::new(),
            reserve: None,
        }
    }

    fn candidate(
        &self,
        row: &Row,
        account: &PlanAccount,
        pool: Pool,
        maximum: Option<(&str, u8)>,
    ) -> Candidate {
        let session = self.session(row, account);
        let mut item = self.bare(row, session);
        item.account_id = Some(account.id.clone());
        item.pool = Some(pool);
        let quota = account.quota(&row.option.model);
        item.blockers.extend(self.account_blockers(account));
        item.blockers
            .extend(self.quota_blockers(account, quota, session == SessionUse::New));
        if let Some((window, percent)) = maximum {
            item.blockers
                .extend(self.overflow_blocker(quota, window, percent));
        }
        if session == SessionUse::New {
            item.blockers.extend(self.burst_blocker(account));
        }
        if let Some(quota) = quota {
            item.gates.clone_from(&quota.gates);
            if let Some(reading) = &quota.reading {
                item.read_at = Some(reading.read_at.clone());
                item.windows = reading.windows.iter().map(window_use).collect();
            }
        }
        item
    }

    fn account_blockers(&self, account: &PlanAccount) -> Vec<Blocker> {
        let mut blockers: Vec<_> = account
            .unavailable
            .map(Blocker::never)
            .into_iter()
            .collect();
        if let Some(until) = account.hold_until.filter(|until| *until > self.snapshot.at) {
            blockers.push(Blocker::at("account_held", Some(until)));
        }
        let mut stops: Vec<_> = self
            .request
            .limit_stops
            .iter()
            .filter(|stop| stop.account_id == account.id)
            .collect();
        let unrecorded = LimitStop {
            account_id: account.id.clone(),
            window: None,
            at: self.snapshot.at,
        };
        if let Intent::Retry(prior, Failure::Limit) = &self.request.intent
            && prior.account_id == account.id
            && stops.is_empty()
        {
            stops.push(&unrecorded);
        }
        blockers.extend(
            stops
                .into_iter()
                .find_map(|stop| self.stopped(account, stop)),
        );
        blockers
    }

    /// The account stays out for the task until a reading taken after the stop shows room in the
    /// window that ran out, or in every window when the evidence did not name it.
    fn stopped(&self, account: &PlanAccount, stop: &LimitStop) -> Option<Blocker> {
        let quota = (account.quotas.iter()).find(|quota| quota.group == ModelGroup::All);
        let windows: Vec<_> = quota
            .and_then(|quota| quota.reading.as_ref())
            .into_iter()
            .flat_map(|reading| &reading.windows)
            .filter(|window| stop.window.as_ref().is_none_or(|name| name == &window.name))
            .collect();
        let read_after = quota
            .and_then(|quota| self.snapshot.fresh(quota))
            .and_then(|reading| parse_limit_timestamp(&reading.read_at))
            .is_some_and(|read| read > stop.at);
        let room = |window: &&AccountLimitWindow| {
            gate::percent(window).is_some_and(|used| used <= f64::from(self.snapshot.room_percent))
                && reset(window).is_none_or(|reset| reset > self.snapshot.at)
        };
        if read_after && !windows.is_empty() && windows.iter().all(room) {
            return None;
        }
        let lifts = latest(
            (windows.iter().filter(|window| !room(window)))
                .map(|window| reset(window).filter(|reset| *reset > self.snapshot.at)),
        );
        Some(Blocker::at("stopped_at_limit", lifts))
    }

    /// Plan gates, the room verdict, the configured reserve and the high-risk margin over the
    /// windows that govern the model, at full precision.
    fn quota_blockers(
        &self,
        account: &PlanAccount,
        quota: Option<&Quota>,
        new_session: bool,
    ) -> Vec<Blocker> {
        let Some(quota) = quota else {
            return vec![Blocker::at("limits_unknown", None)];
        };
        let mut blockers: Vec<_> = quota.gates.iter().filter_map(gate_blocker).collect();
        let windows = quota
            .reading
            .as_ref()
            .map_or(&[][..], |reading| &reading.windows);
        let known: Vec<_> = windows
            .iter()
            .filter(|window| reset(window).is_none_or(|reset| reset > self.snapshot.at))
            .filter_map(|window| Some((gate::percent(window)?, reset(window))))
            .collect();
        let over = |reason: &'static str, past: &dyn Fn(f64) -> bool| {
            if past(0.0) {
                // Not even an unused account passes: a setting, not a matter of time.
                return Some(Blocker::never(reason));
            }
            let mut past = known.iter().filter(|(used, _)| past(*used)).peekable();
            past.peek()?;
            Some(Blocker::at(reason, latest(past.map(|(_, reset)| *reset))))
        };
        let room = f64::from(self.snapshot.room_percent);
        blockers.extend(over("no_room", &|used| used > room));
        let qualified = self.snapshot.fresh(quota).is_some_and(|reading| {
            reading.verdict != LimitVerdict::Unknown
                && reading.verdict_at(self.snapshot.at, None) != LimitVerdict::Unknown
                && known.len() == windows.len()
                && !windows.is_empty()
        });
        if !qualified {
            blockers.push(Blocker::at("limits_unknown", None));
        }
        let rule = self.policy.account_rule(&account.id);
        let stop = 100.0 - f64::from(rule.reserve_pct);
        if rule.reserve_pct > 0 {
            blockers.extend(over("reserve_reached", &|used| used >= stop));
        }
        let start = stop - f64::from(rule.new_worker_room_pct);
        if new_session && rule.new_worker_room_pct > 0 {
            blockers.extend(over("new_worker_room", &|used| used > start));
        }
        if self.risk == Risk::High {
            blockers.extend(over("high_risk_margin", &|used| used >= HIGH_RISK_PERCENT));
        }
        blockers
    }

    /// The policy's own maximum on an overflow account, on top of the plan's.
    fn overflow_blocker(
        &self,
        quota: Option<&Quota>,
        window: &str,
        maximum: u8,
    ) -> Option<Blocker> {
        let found = quota
            .and_then(|quota| self.snapshot.fresh(quota))
            .and_then(|reading| reading.windows.iter().find(|item| item.name == window))
            .filter(|window| reset(window).is_none_or(|reset| reset > self.snapshot.at));
        match found.and_then(|window| Some((gate::percent(window)?, reset(window)))) {
            None => Some(Blocker::at("overflow_maximum_unknown", None)),
            Some((used, reset)) => {
                (used > f64::from(maximum)).then(|| Blocker::at("overflow_maximum_exceeded", reset))
            }
        }
    }

    fn burst_blocker(&self, account: &PlanAccount) -> Option<Blocker> {
        let cap = self.policy.account_rule(&account.id).burst_max as usize;
        let mut ends: Vec<Option<i64>> = account
            .starts
            .iter()
            .map(|start| (!start.pending).then_some(start.at + BURST_SPAN_MS))
            .filter(|end| end.is_none_or(|end| end > self.snapshot.at))
            .collect();
        let over = ends.len().checked_sub(cap)?;
        // Pending starts have no known end and sort last. At the cap the oldest start frees the
        // next slot; a cap lowered since then waits for more of them.
        ends.sort_by_key(|end| end.unwrap_or(i64::MAX));
        Some(Blocker::at("burst_cap", ends[over]))
    }

    /// The vendor use at which the account stops: its reserve or its ceiling. A project share is
    /// not projected, because it moves with the other projects' use.
    fn stop(&self, account: &PlanAccount) -> f64 {
        let reserve = 100 - self.policy.account_rule(&account.id).reserve_pct.min(100);
        f64::from(
            account
                .ceiling
                .map_or(reserve, |ceiling| ceiling.min(reserve)),
        )
    }

    /// When a window at its rate since `samples[0]` reaches the stop before its own reset.
    fn projected(
        &self,
        account: &PlanAccount,
        window: &AccountLimitWindow,
        samples: &[(i64, f64)],
    ) -> Option<Pace> {
        let (&(from, before), &(at, used)) = (samples.first()?, samples.last()?);
        let per_ms = (used - before) / (at - from) as f64;
        if at <= from || per_ms <= 0.0 {
            return None;
        }
        let stops_at = at + ((self.stop(account) - used).max(0.0) / per_ms).ceil() as i64;
        reset(window)
            .is_some_and(|reset| stops_at < reset)
            .then(|| Pace {
                account_id: account.id.clone(),
                window: window.name.clone(),
                percent_per_hour: per_ms * HOUR_MS as f64,
                stops_at,
            })
    }

    /// A `while_lasts` row goes back when every account that could start it runs out of its week
    /// at the rate of the last six hours. One account without that evidence keeps the row.
    fn weekly_pace(&self, row: &Row, group: &[(usize, &PlanAccount, Candidate)]) -> Vec<Pace> {
        if !row.option.while_lasts {
            return Vec::new();
        }
        let paces: Option<Vec<_>> = group
            .iter()
            .filter(|(_, _, item)| item.eligible())
            .map(|(_, account, _)| {
                let reading = account.quota(&row.option.model)?.reading.as_ref()?;
                weekly(reading)
                    .filter_map(|window| {
                        let samples = forecast::cycle(&account.history, reading, window);
                        let now = samples.last()?.0;
                        // The newest sample that is six hours old, and not much older.
                        let first = samples.iter().rposition(|(at, _)| {
                            (PACE_SPAN_MS..=PACE_SPAN_MS + forecast::MAX_GAP).contains(&(now - at))
                        })?;
                        self.projected(account, window, &samples[first..])
                    })
                    .min_by_key(|pace| pace.stops_at)
            })
            .collect();
        paces.unwrap_or_default()
    }

    /// One Claude subscription has room and runs out before another comes back: new workers leave
    /// it to the kinds that stay.
    fn claude_reserve(&self, primary: &[(&PlanAccount, Option<(&str, u8)>)]) -> Option<Reserve> {
        let rule = &self.policy.claude_reserve;
        let worker = matches!(
            self.request.intent,
            Intent::New {
                unbound_worker: true
            }
        );
        if !worker || !rule.enabled || rule.stay_kinds.contains(&self.kind) {
            return None;
        }
        let mut open = Vec::new();
        let mut next: Option<(i64, &str)> = None;
        for (account, _) in primary {
            if account.client != AccountClient::ClaudeCode
                || !self.account_blockers(account).is_empty()
            {
                continue;
            }
            let quota = account.quotas.first();
            let held = self.quota_blockers(account, quota, true);
            if held.is_empty() {
                open.push(*account);
                continue;
            }
            if let Some(at) = latest(held.iter().map(|blocker| blocker.lifts.time()))
                && next.is_none_or(|(earliest, _)| at < earliest)
            {
                next = Some((at, &account.id));
            }
        }
        let ([account], Some((next_reset_at, next_account_id))) = (open.as_slice(), next) else {
            return None;
        };
        let reading = account.quotas.first()?.reading.as_ref()?;
        let span = i64::from(rule.min_sample_hours) * HOUR_MS;
        let cycle = |window| forecast::cycle(&account.history, reading, window);
        let proven = weekly(reading).any(|window| {
            let samples = cycle(window);
            samples
                .first()
                .zip(samples.last())
                .is_some_and(|((from, _), (at, used))| {
                    at - from >= span && *used >= f64::from(rule.weekly_floor_pct)
                })
        });
        if !proven {
            return None;
        }
        let pace = reading
            .windows
            .iter()
            .filter_map(|window| self.projected(account, window, &cycle(window)))
            .min_by_key(|pace| pace.stops_at)?;
        (pace.stops_at < next_reset_at).then(|| Reserve {
            pace,
            next_account_id: next_account_id.into(),
            next_reset_at,
        })
    }

    fn outcome(&self, candidates: &[Candidate]) -> Outcome {
        let selected = candidates.iter().find(|item| item.eligible());
        if let Some(item) = selected
            && let Some((account_id, pool)) = item.account_id.clone().zip(item.pool)
        {
            return Outcome::Selected(Selection {
                tuple: item.tuple.clone(),
                tier: item.tier,
                launch_effort: item.launch_effort,
                account_id,
                pool,
                session: item.session,
            });
        }
        Outcome::Refused {
            code: "no_eligible_option",
            retry_at: retry_at(candidates),
        }
    }
}

/// The earliest time a tuple could pass. One that waits for something without a known time could
/// pass sooner, so then no time is promised.
fn retry_at(candidates: &[Candidate]) -> Option<i64> {
    let mut earliest = None;
    for item in candidates {
        if (item.blockers.iter()).any(|blocker| blocker.lifts == Lifts::Never) {
            continue;
        }
        let passes = latest(item.blockers.iter().map(|blocker| blocker.lifts.time()))?;
        earliest = Some(earliest.map_or(passes, |at: i64| at.min(passes)));
    }
    earliest
}

/// The last of some times, when every one of them is known.
fn latest(times: impl Iterator<Item = Option<i64>>) -> Option<i64> {
    times.collect::<Option<Vec<_>>>()?.into_iter().max()
}

fn gate_blocker(item: &AccountPlanGate) -> Option<Blocker> {
    let reason = gate::Check {
        kind: item.kind,
        limit: item.limit_percent.unwrap_or_default(),
        gate: item.gate.clone(),
    }
    .reason()?;
    Some(
        if item.gate.state == LimitGateState::At && item.gate.window.is_none() {
            // A limit of zero holds at any use.
            Blocker::never(reason)
        } else {
            let reset = (item.gate.state == LimitGateState::At)
                .then_some(item.gate.resets_at.as_deref())
                .flatten();
            Blocker::at(reason, reset.and_then(parse_limit_timestamp))
        },
    )
}

fn weekly(reading: &AccountLimitReading) -> impl Iterator<Item = &AccountLimitWindow> {
    (reading.windows.iter()).filter(|window| gate::window_class(window) == UsageWindowClass::Week)
}

fn reset(window: &AccountLimitWindow) -> Option<i64> {
    window.resets_at.as_deref().and_then(parse_limit_timestamp)
}

fn window_use(window: &AccountLimitWindow) -> WindowUse {
    WindowUse {
        name: window.name.clone(),
        used_percent: gate::percent(window),
        resets_at: reset(window),
    }
}

fn base_name(model: &str) -> String {
    (model.rsplit('/').next().unwrap_or(model)).to_ascii_lowercase()
}

fn is_fable(model: &str) -> bool {
    base_name(model)
        .split(['-', '['])
        .any(|part| part == "fable")
}

/// Antigravity writes the effort into the model id (`gemini-4-neon-high`): the model without it,
/// and the effort. Other clients use such words as parts of model names.
fn encoded(client: AccountClient, model: &str) -> (&str, Option<Effort>) {
    if client == AccountClient::Antigravity
        && let Some((base, suffix)) = model.rsplit_once('-')
        && let Some(effort) = (Effort::ALL.into_iter()).find(|effort| effort.name() == suffix)
    {
        return (base, Some(effort));
    }
    (model, None)
}
