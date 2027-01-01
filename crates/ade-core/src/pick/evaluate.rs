//! Selection over one snapshot: the same policy, request and snapshot give the same decision.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use serde::{Deserialize, Serialize};

use crate::{
    accounts::{gate, home_state, unusable_reason},
    store::{
        AccountRecord, Store, StoreError,
        account_plan::{AccountPlanSource, EffectiveAccountPlan, OverflowMaximum},
        tasks::TaskRecord,
    },
    tasks::{independence::Authors, vendors::vendor},
    usage::forecast,
    wire::{
        accounts::{
            AccountLimitReading, AccountLimitWindow, AccountModelOption, AccountPlanGate,
            LimitGateKind, LimitGateState, LimitVerdict, Payer, SignInState, parse_limit_timestamp,
        },
        agents::AccountClient,
        pick::HoldRecord,
        tasks::{
            TaskAssignment, TaskHolder, TaskIndependence, TaskRef, TaskSameMaker, TaskState,
            TaskSubjectRef, TaskVendor,
        },
        usage::UsageWindowClass,
    },
};

use super::{
    policy::{ActivePolicy, Effort, Kind, OverflowRule, PickOption, Revision, Risk},
    room::{Purpose, Room},
};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const BURST_SPAN_MS: i64 = 20 * MINUTE_MS;
/// The blocker of a model whose provider had no capacity.
pub(crate) const OVERLOADED: &str = "capacity_block";
/// The group in which Antigravity reports the limits of the models of other makers.
pub(crate) const HOSTED_MODELS: &str = "Claude and GPT models";
/// The plan has no account of the client.
pub(crate) const NO_ACCOUNT_IN_PLAN: &str = "no_account_in_plan";
/// The refusal of a chosen client that has no model in the kind's table.
pub(crate) const CLIENT_NOT_IN_TABLE: &str = "client_not_in_table";
/// How long a model that refused for lack of capacity stays out.
pub(crate) const CAPACITY_BLOCK_MS: i64 = 30 * MINUTE_MS;
const PACE_SPAN_MS: i64 = 6 * HOUR_MS;
const HIGH_RISK_PERCENT: u8 = 90;
/// A Claude week used this far lets another subscription go first, while that one is below the
/// second value.
const WEEK_NEARLY_USED: f64 = 90.0;
const WEEK_SPARE: f64 = 50.0;
/// Below this use a week's projection counts only with a stop this soon after the last sample.
const WEEK_BARELY_USED: f64 = 10.0;
const BARELY_USED_REACH_MS: i64 = 48 * HOUR_MS;

/// What a task needs, and what a launch profile offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    Shell,
    OutsideWorktree,
    Web,
    Vision,
    Isolation,
    Resume,
}

impl Need {
    const fn reason(self) -> &'static str {
        match self {
            Self::Shell => "needs_shell",
            Self::OutsideWorktree => "needs_outside_worktree",
            Self::Web => "needs_web",
            Self::Vision => "needs_vision",
            Self::Isolation => "needs_isolation",
            Self::Resume => "needs_resume",
        }
    }
}

/// What the launch of an exact model can do on this OS, by the adapter's own evidence. A model
/// without a profile is not picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub client: AccountClient,
    pub model: String,
    pub installed: bool,
    pub capabilities: BTreeSet<Need>,
    /// The levels the model takes. None for a model id that encodes its effort.
    pub efforts: Vec<Effort>,
    /// A verified session can continue on another account (accounts.md 5).
    pub moves_session: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Tuple {
    pub client: AccountClient,
    pub model: String,
    pub effort: Option<Effort>,
}

impl Tuple {
    pub(crate) fn effective(&self) -> Option<Effort> {
        self.effort.or_else(|| encoded(self.client, &self.model).1)
    }

    /// Whether a row is this tuple: as the policy writes it, or by the effort it runs at.
    pub(crate) fn runs(&self, row: &Self, effort: Option<Effort>) -> bool {
        self.client == row.client
            && self.model == row.model
            && (self.effort == row.effort
                || self
                    .effective()
                    .is_some_and(|wanted| effort == Some(wanted)))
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
    pub needs: BTreeSet<Need>,
    /// With the effort it ran at, as `Selection::tuple` gives it.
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

/// Work that another account takes over (pick.md, "The agent's own model and effort").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Successor {
    /// The pair the session runs on, and its account.
    pub prior: Prior,
    /// The agent's own pair: the same one, or the one it had before a move gave it another.
    pub own: Tuple,
    /// What goes before the kind's table, in this order.
    pub pairs: Vec<Tuple>,
    /// Whether the table follows. A failback returns with a pair of the agent or not at all.
    pub table: bool,
    /// The client that a person chose for the agent.
    pub client: Option<AccountClient>,
    /// Accounts that turned out not to take the session over: the work starts a new one there.
    pub fresh: BTreeSet<String>,
}

impl Successor {
    /// The agent's own pair, when the choice gives it another one.
    pub(crate) fn given_up(&self, chosen: &Selection) -> Option<&Tuple> {
        let kept = self.own.client == chosen.tuple.client
            && self.own.model == chosen.tuple.model
            && (self.own.effective()).is_none_or(|own| chosen.tuple.effort == Some(own));
        (!kept).then_some(&self.own)
    }
}

/// What a start names (pick.md, "A start that names a model"). The kind's table gives the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The client of the model. Without a model the table chooses the client too, unless
    /// `client_chosen`.
    pub client: AccountClient,
    /// Somebody chose the client, so the choice is made within it.
    pub client_chosen: bool,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub unbound_worker: bool,
}

impl Named {
    fn asks_for(&self, client: AccountClient, model: &str) -> bool {
        (self.model.as_deref()).is_none_or(|named| client == self.client && model == named)
    }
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
    Successor(Successor),
    Named(Named),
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
    pub needs: BTreeSet<Need>,
    pub image_attachments: bool,
    pub intent: Intent,
    /// Which bound of room applies.
    pub purpose: Purpose,
    pub limit_stops: Vec<LimitStop>,
}

impl Request {
    fn prior(&self) -> Option<&Prior> {
        match &self.intent {
            Intent::Continue(prior) | Intent::Retry(prior, _) => Some(prior),
            Intent::Successor(successor) => Some(&successor.prior),
            Intent::New { .. } | Intent::Override { .. } | Intent::Named(_) => None,
        }
    }

    /// The models that an agent already runs on or that a start names. ADE's own list of models
    /// does not limit them.
    pub(crate) fn models(&self) -> impl Iterator<Item = (AccountClient, &str)> {
        let named = match &self.intent {
            Intent::Named(named) => named.model.as_deref().map(|model| (named.client, model)),
            _ => None,
        };
        let own = self.pairs().iter();
        own.map(|pair| (pair.client, pair.model.as_str()))
            .chain(named)
    }

    /// The client that somebody chose for the start, or a person for the agent. No other one is
    /// weighed.
    pub(crate) fn chosen_client(&self) -> Option<AccountClient> {
        match &self.intent {
            Intent::Named(named) if named.client_chosen => Some(named.client),
            Intent::Successor(successor) => successor.client,
            _ => None,
        }
    }

    fn may_run_on(&self, client: AccountClient) -> bool {
        self.chosen_client().is_none_or(|chosen| chosen == client)
    }

    /// Whether the request itself asks for this client: by its name, by a model of it, or by the
    /// choice of a person that the agent keeps.
    fn asks_for(&self, client: AccountClient) -> bool {
        let named = match &self.intent {
            Intent::Named(named) if named.model.is_some() => Some(named.client),
            Intent::Override { tuple, .. } => Some(tuple.client),
            // A restart that names a model of the agent's client.
            Intent::Continue(prior) => Some(prior.tuple.client),
            _ => self.chosen_client(),
        };
        named == Some(client)
    }

    /// A worker without a task or a session, which the plan can place anywhere.
    fn unbound_worker(&self) -> bool {
        match &self.intent {
            Intent::New { unbound_worker } => *unbound_worker,
            Intent::Named(named) => named.unbound_worker,
            _ => false,
        }
    }

    /// The agent's own pairs, which go before the table when its work leaves an account.
    pub(crate) fn pairs(&self) -> &[Tuple] {
        match &self.intent {
            Intent::Successor(successor) => &successor.pairs,
            Intent::Retry(prior, Failure::Limit) => std::slice::from_ref(&prior.tuple),
            _ => &[],
        }
    }

    /// The account that stopped at its limit, as far as the intent says it.
    fn stopped_on(&self) -> Option<&str> {
        match &self.intent {
            Intent::Successor(successor) if successor.table => Some(&successor.prior.account_id),
            Intent::Retry(prior, Failure::Limit) => Some(&prior.account_id),
            _ => None,
        }
    }

    /// Kind, risk and needs of the task: a later attempt keeps its first ones and can only add.
    fn resolve(&self, review: bool) -> (Kind, Risk, BTreeSet<Need>) {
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
        let mut needs = self.needs.clone();
        needs.extend(prior.into_iter().flat_map(|prior| &prior.needs));
        if kind == Kind::Design || self.image_attachments {
            needs.insert(Need::Vision);
        }
        (kind, risk, needs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pool {
    Primary,
    Overflow,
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
    /// Current vendor evidence that extra usage is off. It cannot prove who pays for a launch.
    pub vendor_off: bool,
    pub ceiling: Option<u8>,
    pub(crate) full_until: Option<i64>,
    pub hold_until: Option<i64>,
    pub starts: Vec<RecentStart>,
    pub reading: Option<AccountLimitReading>,
    /// The ceiling, the project's shares and the plan's overflow maximum over the whole reading.
    pub gates: Vec<AccountPlanGate>,
    pub history: Vec<AccountLimitReading>,
}

impl PlanAccount {
    /// Subscription room for a start in at least one model group. An unknown, incomplete or stale
    /// reading supplies none.
    pub(crate) fn has_subscription_room(&self, at: i64, fresh_ms: i64, room: Room) -> bool {
        if !self.reading.as_ref().is_some_and(|reading| {
            reading.verdict != LimitVerdict::Unknown
                && !reading.incomplete
                && reading
                    .age_ms(at)
                    .is_some_and(|age| (0..=fresh_ms).contains(&age))
        }) || self.gates.iter().any(|check| gate_blocker(check).is_some())
        {
            return false;
        }
        let ceiling = f64::from(self.ceiling.unwrap_or(100));
        let available = |model| {
            let windows = self.windows(model);
            !windows.is_empty()
                && windows.iter().all(|window| {
                    !window.reached
                        && reset(window).is_none_or(|reset| reset > at)
                        && gate::percent(window).is_some_and(|used| {
                            used < 100.0
                                && used <= ceiling
                                && (self.full_until.is_some_and(|end| end > at)
                                    || !room.full_for(Purpose::Start, used, self.vendor_off))
                        })
                })
        };
        available("gemini-") || self.client == AccountClient::Antigravity && available("claude-")
    }

    /// The model group a window binds. Antigravity reports its limits per group, named as in
    /// `agy usage --json`. `None` binds every model, as a group this core does not know does.
    fn model_group(&self, window: &AccountLimitWindow) -> Option<ModelGroup> {
        if self.client != AccountClient::Antigravity {
            return None;
        }
        match window.name.split_once('.')? {
            ("Gemini Models", _) => Some(ModelGroup::Gemini),
            (HOSTED_MODELS, _) => Some(ModelGroup::Hosted),
            _ => None,
        }
    }

    /// The windows that bind a model.
    fn windows(&self, model: &str) -> Vec<&AccountLimitWindow> {
        let name = base_name(model);
        let gemini = name.starts_with("gemini-");
        let hosted = name.starts_with("claude-") || name.starts_with("gpt-");
        let binds = |window: &&AccountLimitWindow| match self.model_group(window) {
            Some(ModelGroup::Gemini) => !hosted,
            Some(ModelGroup::Hosted) => !gemini,
            None => true,
        };
        (self.reading.iter())
            .flat_map(|reading| &reading.windows)
            .filter(binds)
            .collect()
    }
}

/// Models that Antigravity limits together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelGroup {
    Gemini,
    Hosted,
}

/// A 30-minute block of a model at the effort that met no capacity, and above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapacityBlock {
    pub client: AccountClient,
    pub model: String,
    pub effort: Option<Effort>,
    pub at: i64,
}

impl CapacityBlock {
    /// The blocks in force at `at`, for every place that chooses or admits a new session.
    pub(crate) fn in_force(store: &Store, at: i64) -> Result<Vec<Self>, StoreError> {
        store.overloaded_models(at)
    }

    /// When the last of these blocks that concerns the tuple ends. One dated later than `now`
    /// does not count: the clock was ahead when it was written.
    pub(crate) fn end<'a>(
        blocks: impl IntoIterator<Item = &'a Self>,
        tuple: &Tuple,
        effort: Option<Effort>,
        now: i64,
    ) -> Option<i64> {
        (blocks.into_iter())
            .filter(|block| block.at <= now && block.covers(tuple, effort))
            .map(|block| block.at.saturating_add(CAPACITY_BLOCK_MS))
            .filter(|until| *until > now)
            .max()
    }

    /// The client's record names the version that ran. The policy may have only the family, and
    /// nobody knows which version that starts, so it is blocked too, as by a pause. `[1m]` is no
    /// other model: it sets how much of the conversation this one gets.
    fn covers(&self, tuple: &Tuple, effort: Option<Effort>) -> bool {
        let (blocked, coded) = encoded(self.client, &self.model);
        let model = encoded(tuple.client, &tuple.model).0;
        let same = if self.client == AccountClient::ClaudeCode {
            model.split('[').next() == blocked.split('[').next()
                || (claude_families(model).iter()).any(|family| of_family(blocked, family))
        } else {
            model == blocked
        };
        let from = self.effort.or(coded);
        self.client == tuple.client
            && same
            && (from.zip(effort)).is_none_or(|(from, effort)| effort >= from)
    }
}

/// The task a reviewer is picked for, and the authors they must be independent of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// Why the journal does not admit a review now.
    pub refusal: Option<&'static str>,
    pub independence: TaskIndependence,
    pub assignments: Vec<TaskAssignment>,
    pub reviewer: TaskHolder,
    /// The approval of this task for its makers. Leave it off to ask whether another maker is
    /// available, overflow included.
    pub same_maker: Option<TaskSameMaker>,
    /// Makers the caller excludes on top of the journal's.
    pub excluded_makers: Vec<TaskVendor>,
}

impl Review {
    fn approved(&self, authors: &Authors<'_>, maker: TaskVendor) -> bool {
        self.same_maker.as_ref().is_some_and(|approval| {
            approval.author_vendors == authors.vendors && approval.reviewer_vendors.contains(&maker)
        })
    }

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
            .filter(|reason| *reason != "same_vendor" || !self.approved(authors, maker))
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
    pub room_percent: Room,
    pub fresh_ms: i64,
}

impl Snapshot {
    /// The records of accounts that nobody can ask, as a start that somebody asked for sees them
    /// (`gate::asked_checks`; a passed reset is already judged in the record): their unknown vendor
    /// limit holds nothing unless a window is known as used up.
    pub(crate) fn waive(
        &mut self,
        store: &Store,
        (plan, project): (&EffectiveAccountPlan, &str),
        rows: Vec<AccountRecord>,
        draft: bool,
    ) -> Result<(), StoreError> {
        let (at, fresh_ms) = (self.at, self.fresh_ms);
        for row in rows {
            let Some(account) = self
                .accounts
                .iter_mut()
                .find(|one| one.id == row.account.id)
            else {
                continue;
            };
            let mut found = gates(store, plan, &row, (project, at, fresh_ms), draft)?;
            let vendor = |item: &AccountPlanGate| item.kind == LimitGateKind::VendorLimit;
            if !(found.iter()).any(|item| vendor(item) && item.gate.state == LimitGateState::At) {
                found.retain(|item| !vendor(item));
                found.push(match gate::used_up(&row, at) {
                    Some(held) => AccountPlanGate {
                        kind: LimitGateKind::VendorLimit,
                        limit_percent: Some(100),
                        gate: held,
                        vendor_percent: None,
                    },
                    None => gate::waived(),
                });
            }
            account.gates = found;
            account.reading = row.account.limits;
        }
        Ok(())
    }
}

/// An active hold on an account, whatever the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    pub account_id: String,
    pub until: i64,
}

impl Hold {
    pub(crate) fn of(record: &HoldRecord) -> Option<Self> {
        Some(Self {
            account_id: record.account_id.clone(),
            until: parse_limit_timestamp(&record.until)?,
        })
    }

    /// The holds in force at `at`, for every place that picks or admits an account.
    pub(crate) fn in_force(store: &Store, at: i64) -> Result<Vec<Self>, StoreError> {
        let (_, records) = store.pick_holds(at)?;
        Ok(records.iter().filter_map(Self::of).collect())
    }

    pub(crate) fn on(store: &Store, account: &str, at: i64) -> Result<Option<Self>, StoreError> {
        Ok(Self::in_force(store, at)?
            .into_iter()
            .find(|hold| hold.account_id == account))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewInput {
    pub task_id: String,
    /// The subject the dispatch verified against the checkout or the report.
    pub subject: TaskSubjectRef,
    pub review_part: Option<String>,
    pub continuing: bool,
    pub reviewer: TaskHolder,
    pub same_maker: Option<TaskSameMaker>,
    pub excluded_makers: Vec<TaskVendor>,
}

/// What the caller knows and the store does not hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs {
    pub project_id: String,
    pub at: i64,
    /// `limit_room_percent` and `limit_fresh_ms` of the core's configuration.
    pub room_percent: Room,
    pub fresh_ms: i64,
    pub profiles: Vec<Profile>,
    /// Accounts whose launch here (environment, home and worktree settings) the adapter found to
    /// bill the subscription (accounts.md 5.3 check 4). The others are not picked.
    pub billing_verified: BTreeSet<String>,
    pub holds: Vec<Hold>,
    pub capacity_blocks: Vec<CapacityBlock>,
    pub review: Option<ReviewInput>,
}

impl Snapshot {
    /// Read the project's effective plan, its accounts and the review's authors in one
    /// transaction. Refresh stale readings before: nothing is asked of a vendor here.
    pub fn read(store: &Store, inputs: Inputs) -> Result<Self, StoreError> {
        store.read_snapshot(|store| Self::read_in_snapshot(store, inputs, None))
    }

    pub(crate) fn for_draft(
        store: &Store,
        inputs: Inputs,
        draft: &EffectiveAccountPlan,
    ) -> Result<Self, StoreError> {
        store.read_snapshot(|store| Self::read_in_snapshot(store, inputs, Some(draft)))
    }

    fn read_in_snapshot(
        store: &Store,
        inputs: Inputs,
        draft: Option<&EffectiveAccountPlan>,
    ) -> Result<Self, StoreError> {
        let project = &inputs.project_id;
        let saved;
        let effective = match draft {
            Some(draft) => draft,
            None => {
                saved = store.effective_account_plan(project)?;
                &saved
            }
        };
        let primary = effective.plan.allowed.iter().map(|entry| {
            let account = &entry.account;
            (Pool::Primary, &account.account_id, account.client)
        });
        let overflow = (effective.plan.overflow.iter())
            .map(|entry| (Pool::Overflow, &entry.account_id, entry.client));
        let mut accounts = Vec::new();
        let marks = store.account_paces();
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
                vendor_off: false,
                ceiling: None,
                full_until: None,
                hold_until: inputs
                    .holds
                    .iter()
                    .filter(|hold| &hold.account_id == id)
                    .map(|hold| hold.until)
                    .max(),
                starts: Vec::new(),
                reading: None,
                gates: Vec::new(),
                history: Vec::new(),
            };
            if let Some(mut row) = row {
                // The store keeps no folder state; a launch checks the folder too.
                row.account.home.state = home_state(row.canonical.as_path());
                account.unavailable =
                    unavailable(&row, inputs.at, inputs.billing_verified.contains(id));
                account.vendor_off = row.vendor_off(inputs.at).is_some();
                account.ceiling = row.account.limit_ceiling_percent;
                account.full_until = marks.until(&row, inputs.at);
                account.starts = store
                    .account_session_starts(id, inputs.at - BURST_SPAN_MS)?
                    .into_iter()
                    .map(|(at, pending)| RecentStart { at, pending })
                    .collect();
                account.history = store.account_limit_history(id)?;
                let now = (inputs.project_id.as_str(), inputs.at, inputs.fresh_ms);
                account.gates = gates(store, effective, &row, now, draft.is_some())?;
                account.reading = row.account.limits;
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
                let policy = crate::strictness::judge(store, &task)?.map(|judged| judged.policy);
                let max_rounds = (task.max_review_rounds)
                    .or_else(|| policy.as_ref().map(|policy| policy.max_review_rounds));
                let spent = store.task_used_review_rounds(&task)?;
                let joining = review.continuing
                    || crate::tasks::review_parts::joins_round(
                        store,
                        &task,
                        &review.subject,
                        review.review_part.as_deref(),
                    )?;
                let exhausted =
                    if let Some(max) = max_rounds.filter(|&max| !joining && spent >= max) {
                        store.task_review_grant(&task, spent, max)?.is_none()
                    } else {
                        false
                    };
                Some(Review {
                    refusal: review_refusal(&task, &review.subject)
                        .or(exhausted.then_some("round_limit")),
                    independence: policy
                        .map_or(TaskIndependence::Vendor, |policy| policy.independence),
                    assignments: store.task_assignments(&task.summary.id)?,
                    reviewer: review.reviewer,
                    same_maker: (review.same_maker)
                        .filter(|approval| approval.task_id == task.summary.id),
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

    fn profile(&self, tuple: &Tuple) -> Option<&Profile> {
        (self.profiles.iter())
            .find(|profile| profile.client == tuple.client && profile.model == tuple.model)
    }

    fn fresh<'a>(&self, account: &'a PlanAccount) -> Option<&'a AccountLimitReading> {
        account.reading.as_ref().filter(|reading| {
            reading
                .age_ms(self.at)
                .is_some_and(|age| (0..=self.fresh_ms).contains(&age))
        })
    }
}

/// An open task and the subject it offers now (tasks.md 5.2).
fn review_refusal(task: &TaskRecord, subject: &TaskSubjectRef) -> Option<&'static str> {
    let task = &task.summary;
    if task.state != TaskState::Open {
        return Some("task_closed");
    }
    match (&task.head, &task.report_id, subject) {
        (None, None, _) => Some("review_subject_required"),
        (Some(head), _, TaskSubjectRef::Commit { head: given }) if head == given => None,
        (None, Some(id), TaskSubjectRef::Report { report_id }) if id == report_id => None,
        (Some(_), ..) => Some("stale_head"),
        (None, ..) => Some("other_report"),
    }
}

/// Version 1 routes only onto a subscription the launch is verified to bill (accounts.md 5.1).
fn unavailable(row: &AccountRecord, at: i64, verified: bool) -> Option<&'static str> {
    let account = &row.account;
    if let Some(reason) = unusable_reason(account) {
        return Some(reason);
    }
    if account.payer() == Payer::Key {
        return Some("billing_unverified");
    }
    if row.may_charge(at) {
        return Some("metered");
    }
    let method = match account.client {
        AccountClient::ClaudeCode => Some("claude.ai"),
        AccountClient::Codex => Some("chatgpt"),
        _ => None,
    };
    let sign_in = &account.sign_in;
    if verified && method.is_some() && sign_in.state == SignInState::Unknown {
        // The client has not answered, which says nothing of who pays.
        return Some("vendor_limit_unknown");
    }
    let billed = verified
        && (method.is_none()
            || sign_in.state == SignInState::SignedIn && sign_in.method.as_deref() == method);
    (!billed).then_some("billing_unverified")
}

/// The account's gates by the same code as a launch.
fn gates(
    store: &Store,
    effective: &EffectiveAccountPlan,
    row: &AccountRecord,
    (project, at, fresh_ms): (&str, i64, i64),
    draft: bool,
) -> Result<Vec<AccountPlanGate>, StoreError> {
    let draft_entry = if draft && effective.source == AccountPlanSource::Project {
        gate::managed::entry(&effective.plan, &row.account.id)
    } else {
        None
    };
    let mut gates: Vec<_> = match draft_entry {
        Some(entry) => gate::managed::project(store, row, project, entry, at, fresh_ms)?.gates,
        None => gate::checks(store, row, Some(project), at, fresh_ms)?
            .into_iter()
            .map(|check| AccountPlanGate {
                kind: check.kind,
                limit_percent: Some(check.limit),
                gate: check.gate,
                vendor_percent: None,
            })
            .collect(),
    };
    if row.account.client == AccountClient::Antigravity {
        // A used-up model group stops its own models: the room check reads the group's windows.
        gates.retain(|gate| gate.kind != LimitGateKind::VendorLimit);
    }
    Ok(gates)
}

/// When a blocker goes away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Blocker<R = &'static str> {
    pub reason: R,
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Pace {
    pub account_id: String,
    pub window: String,
    pub percent_per_hour: f64,
    pub stops_at: i64,
}

/// Why the Claude rows went behind the others.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Reserve {
    pub pace: Pace,
    /// The held Claude account that comes back after `pace.stops_at`.
    pub next_account_id: String,
    pub next_reset_at: i64,
}

/// Another Claude subscription of the pool goes first: this one's week is nearly used up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct WeekSpare {
    pub used_percent: f64,
    pub other_account_id: String,
    pub other_used_percent: f64,
}

/// What slows an account down near its limits (pick.md, "The pace of an account"), and the
/// Claude reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlowReason {
    NoRoom,
    ReserveReached,
    NewWorkerRoom,
    HighRiskMargin,
    ClaudeWeekSpare,
    WeeklyPace,
    ClaudeReserve,
}

impl SlowReason {
    /// The ones that keep an account out, by the code of their blocker.
    const BLOCKERS: [Self; 4] = [
        Self::NoRoom,
        Self::ReserveReached,
        Self::NewWorkerRoom,
        Self::HighRiskMargin,
    ];

    const fn code(self) -> &'static str {
        match self {
            Self::NoRoom => "no_room",
            Self::ReserveReached => "reserve_reached",
            Self::NewWorkerRoom => "new_worker_room",
            Self::HighRiskMargin => "high_risk_margin",
            Self::ClaudeWeekSpare => "claude_week_spare",
            Self::WeeklyPace => "weekly_pace",
            Self::ClaudeReserve => "claude_reserve",
        }
    }

    /// Whether a blocker only slows down: without it the account could take the work.
    pub(crate) fn blocks(reason: &str) -> bool {
        Self::BLOCKERS.iter().any(|slow| slow.code() == reason)
    }
}

/// The candidate that would have been chosen if nothing slowed down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SlowedFrom {
    pub account_id: String,
    pub reason: SlowReason,
    pub window: String,
    pub used_percent: Option<f64>,
    /// When the reason goes away, if that is known.
    pub until: Option<i64>,
}

/// A vendor window as it was read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct WindowUse {
    pub name: String,
    pub used_percent: Option<f64>,
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionUse {
    New,
    /// The verified session on its own account.
    Resume,
    /// The verified session on another account, by the adapter's move.
    Move,
}

/// One considered tuple on one account, or a tuple no plan account can run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Candidate<R = &'static str> {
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
    pub blockers: Vec<Blocker<R>>,
    pub windows: Vec<WindowUse>,
    pub read_at: Option<String>,
    pub gates: Vec<AccountPlanGate>,
    /// The projections of every account of the pool that could start the tuple, when all of them
    /// stop before their weekly reset.
    pub pace: Vec<Pace>,
    pub reserve: Option<Reserve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week_spare: Option<WeekSpare>,
}

impl Candidate {
    pub fn eligible(&self) -> bool {
        self.blockers.is_empty()
    }

    /// The row as the history keeps it.
    pub(crate) fn recorded(&self) -> Candidate<String> {
        let row = self.clone();
        let blockers = (row.blockers.into_iter()).map(|blocker| Blocker {
            reason: blocker.reason.to_owned(),
            lifts: blocker.lifts,
        });
        Candidate {
            kind: row.kind,
            tuple: row.tuple,
            tier: row.tier,
            effort: row.effort,
            launch_effort: row.launch_effort,
            account_id: row.account_id,
            pool: row.pool,
            session: row.session,
            blockers: blockers.collect(),
            windows: row.windows,
            read_at: row.read_at,
            gates: row.gates,
            pace: row.pace,
            reserve: row.reserve,
            week_spare: row.week_spare,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Selection {
    /// With the effort the model runs at: what a later attempt starts from.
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
    pub needs: BTreeSet<Need>,
    pub policy: Revision,
    pub plan_revision: i64,
    /// Makers a reviewer could not come from, by the journal and the caller.
    pub excluded_makers: Vec<TaskVendor>,
    /// The owner's authorization the pick relied on.
    pub exception_id: Option<String>,
    /// In the order they were considered.
    pub candidates: Vec<Candidate>,
    /// Present when slowing down changed the result.
    pub slowed_from: Option<SlowedFrom>,
}

/// Pick a tuple and an account, or say what stands in the way.
pub fn evaluate(policy: &ActivePolicy, request: &Request, snapshot: &Snapshot) -> Decision {
    evaluate_with_account_check(policy, request, snapshot, &BTreeMap::new(), &|_| None)
}

pub(crate) fn evaluate_with_account_check(
    policy: &ActivePolicy,
    request: &Request,
    snapshot: &Snapshot,
    catalogues: &BTreeMap<String, Vec<AccountModelOption>>,
    account_check: &dyn Fn(&Candidate) -> Option<&'static str>,
) -> Decision {
    let review = snapshot.review.as_ref();
    let authors = review.map(|review| Authors::new(&review.assignments));
    let (kind, risk, needs) = request.resolve(review.is_some());
    let pick = Pick {
        policy,
        request,
        snapshot,
        catalogues,
        kind,
        risk,
        needs,
        review: review.zip(authors.as_ref()),
        account_check,
    };
    let (outcome, candidates, slowed_from) = match pick.rows() {
        Ok(rows) => {
            let (candidates, slowed_from) = pick.rank(&rows);
            (outcome(&candidates), candidates, slowed_from)
        }
        Err(code) => {
            let retry_at = None;
            (Outcome::Refused { code, retry_at }, Vec::new(), None)
        }
    };
    let mut excluded: BTreeSet<_> = BTreeSet::new();
    if let Some((review, authors)) = pick.review {
        excluded.extend(review.excluded_makers.iter().copied());
        if review.independence == TaskIndependence::Vendor {
            let makers = authors.vendors.iter().copied();
            excluded.extend(makers.filter(|maker| !review.approved(authors, *maker)));
        }
    }
    Decision {
        outcome,
        requested_kind: request.kind,
        kind,
        risk,
        needs: pick.needs.clone(),
        policy: policy.revision().clone(),
        plan_revision: snapshot.plan_revision,
        excluded_makers: excluded.into_iter().collect(),
        exception_id: pick.exception().map(|exception| exception.id.clone()),
        candidates,
        slowed_from,
    }
}

/// A row of the table in use, with what rules it out on every account.
struct Row {
    item: Candidate,
    while_lasts: bool,
    /// Passes the risk and retry strength filters.
    usable: bool,
    /// Only for a `model` retry: a stronger tier goes before more effort at the same tier.
    same_tier: bool,
    /// A pair of the agent itself, from outside the table.
    own: bool,
    /// The shipped Claude row whose model is chosen from each account's catalogue.
    release_option: Option<PickOption>,
}

type AccountModelCheck<'a> = dyn Fn(&str, &Tuple, Option<Effort>) -> Option<&'static str> + 'a;

/// Recheck the explanation for the current stay using current routing evidence. A successor
/// preview has a different purpose and may exclude a row used by the historical decision.
pub(crate) fn current_slowdown(
    policy: &ActivePolicy,
    snapshot: &Snapshot,
    record: &crate::wire::pick::DecisionRecord,
    catalogues: &BTreeMap<String, Vec<AccountModelOption>>,
    account_check: &AccountModelCheck<'_>,
) -> Option<SlowedFrom> {
    use crate::wire::pick::IntentLabel;

    let cause = record.slowed_from.as_ref()?;
    if cause.until.is_some_and(|until| until <= snapshot.at)
        || policy
            .projects
            .get(&record.project_id)
            .is_some_and(|rule| rule.paused)
    {
        return None;
    }
    let candidate = record.considered.iter().find(|row| {
        row.account_id.as_ref() == Some(&cause.account_id)
            && row.windows.iter().any(|window| window.name == cause.window)
    })?;
    let kind = record.effective_kind?;
    let risk = record.risk?;
    let account = snapshot
        .accounts
        .iter()
        .find(|row| row.id == cause.account_id)?;
    let context = !SlowReason::blocks(cause.reason.code());
    let purpose = if candidate.session == SessionUse::Move || record.intent == IntentLabel::Retry {
        Purpose::Move
    } else {
        Purpose::Start
    };
    let request = Request {
        project_id: record.project_id.clone(),
        kind,
        risk: Some(risk),
        needs: record.needs.iter().copied().collect(),
        image_attachments: false,
        intent: Intent::New {
            unbound_worker: context,
        },
        purpose,
        limit_stops: Vec::new(),
    };
    let check =
        |row: &Candidate| account_check(row.account_id.as_deref()?, &row.tuple, row.launch_effort);
    if context {
        if record.intent != IntentLabel::New || kind == Kind::Review {
            return None;
        }
        return evaluate_with_account_check(policy, &request, snapshot, catalogues, &check)
            .slowed_from
            .filter(|current| {
                current.account_id == cause.account_id
                    && current.reason == cause.reason
                    && current.window == cause.window
            });
    }
    let pick = Pick {
        request: &request,
        snapshot,
        policy,
        kind,
        risk,
        needs: request.needs.clone(),
        review: None,
        catalogues,
        account_check: &check,
    };
    let new_session = candidate.session == SessionUse::New;
    let windows = account.windows(&candidate.tuple.model);
    // The stored label does not say whether a retry followed a limit.
    if record.intent == IntentLabel::Retry
        && (account.full_until.is_some_and(|end| end > snapshot.at)
            || cause.reason == SlowReason::NoRoom)
    {
        return None;
    }
    if account_check(&account.id, &candidate.tuple, candidate.launch_effort).is_some()
        || !pick.account_blockers(account).is_empty()
        || new_session
            && (pick.burst_blocker(account).is_some()
                || policy.model_paused(&record.project_id, account.client, &candidate.tuple.model))
        || pick
            .quota_blockers(account, &windows, new_session)
            .iter()
            .any(|blocker| !SlowReason::blocks(blocker.reason))
    {
        return None;
    }
    let window = windows
        .into_iter()
        .find(|window| window.name == cause.window)?;
    let used = gate::percent(window)?;
    let until = reset(window);
    if until.is_some_and(|end| end <= snapshot.at)
        || !pick
            .slowing(account)
            .margins(account, new_session)
            .iter()
            .any(|margin| margin.reason == cause.reason && (margin.full)(used))
    {
        return None;
    }
    Some(SlowedFrom {
        account_id: account.id.clone(),
        reason: cause.reason,
        window: window.name.clone(),
        used_percent: Some(used),
        until,
    })
}

type Placed<'a> = (usize, &'a PlanAccount, Candidate, bool);

/// The order of preference, field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    resumed: Reverse<bool>,
    /// The agent's own pairs one by one, each on every account, then the table.
    pair: usize,
    pool: Pool,
    /// The same account, then the same tuple.
    same: Reverse<(bool, bool)>,
    same_tier: bool,
    reserve: bool,
    pace: bool,
    order: usize,
    full_until: i64,
    week_spare: bool,
    position: usize,
}

impl Rank {
    /// The order if nothing slowed down.
    const fn unslowed(self) -> Self {
        Self {
            reserve: false,
            pace: false,
            week_spare: false,
            ..self
        }
    }

    /// Whether an overflow row gives way to the primary pool, whose first pair with room this is.
    fn waits(&self, primary: Option<usize>) -> bool {
        self.pool == Pool::Overflow
            && !self.resumed.0
            && primary.is_some_and(|pair| pair <= self.pair)
    }
}

/// The first pair that an account of the primary pool can take.
fn first_primary(
    ranked: &[(Rank, Candidate)],
    could: impl Fn(&Candidate) -> bool,
) -> Option<usize> {
    let primary = (ranked.iter()).filter(|(key, item)| key.pool == Pool::Primary && could(item));
    primary.map(|(key, _)| key.pair).min()
}

/// A share of a window that the account keeps back.
struct Margin {
    reason: SlowReason,
    full: Box<dyn Fn(f64) -> bool>,
}

/// The rules that slow an account down near its limits (pick.md, "The pace of an account"). The
/// choice of an account and Limits (usage.md 2.8) both go by them.
#[derive(Clone, Copy)]
struct Slowing<'a> {
    policy: &'a ActivePolicy,
    room: Room,
    purpose: Purpose,
    risk: Risk,
    full: bool,
}

impl Slowing<'_> {
    /// What the account keeps back near its limits, for a start of this kind.
    fn margins(&self, account: &PlanAccount, new_session: bool) -> Vec<Margin> {
        if self.full {
            return Vec::new();
        }
        let (room, purpose) = (self.room, self.purpose);
        let proved_off = account.vendor_off;
        let mut margins = vec![Margin {
            reason: SlowReason::NoRoom,
            full: Box::new(move |used| room.full_for(purpose, used, proved_off)),
        }];
        let rule = self.policy.account_rule(&account.id);
        let stop = 100.0 - f64::from(rule.reserve_pct);
        if rule.reserve_pct > 0 {
            margins.push(Margin {
                reason: SlowReason::ReserveReached,
                full: Box::new(move |used| used >= stop),
            });
        }
        let start = stop - f64::from(rule.new_worker_room_pct);
        if new_session && rule.new_worker_room_pct > 0 {
            margins.push(Margin {
                reason: SlowReason::NewWorkerRoom,
                full: Box::new(move |used| used > start),
            });
        }
        if self.risk == Risk::High {
            margins.push(Margin {
                reason: SlowReason::HighRiskMargin,
                full: Box::new(|used| used >= f64::from(HIGH_RISK_PERCENT)),
            });
        }
        margins
    }

    /// The vendor use in a window at which new starts on the account end: an overflow maximum
    /// counts in its own window. A project share is not projected, because it moves with the
    /// other projects' use.
    fn stop(&self, account: &PlanAccount, gates: &[AccountPlanGate], window: &str) -> f64 {
        let rule = self.policy.account_rule(&account.id);
        let start =
            100_u8.saturating_sub(rule.reserve_pct.saturating_add(rule.new_worker_room_pct));
        let margin = (self.risk == Risk::High).then_some(HIGH_RISK_PERCENT);
        let maxima = (gates.iter())
            .filter(|gate| gate.kind == LimitGateKind::OverflowMaximum)
            .filter(|gate| gate.gate.window.as_deref() == Some(window))
            .map(|gate| gate.limit_percent);
        let room = self.room.percent_for(self.purpose, account.vendor_off);
        let (start, stops) = if self.full {
            (100, [None, account.ceiling, None])
        } else {
            (start, [Some(room), account.ceiling, margin])
        };
        f64::from(
            stops
                .into_iter()
                .chain(maxima)
                .flatten()
                .fold(start, u8::min),
        )
    }

    /// When a window at its rate since `samples[0]` reaches the stop before its own reset.
    fn projected(
        &self,
        account: &PlanAccount,
        gates: &[AccountPlanGate],
        window: &AccountLimitWindow,
        samples: &[(i64, f64)],
    ) -> Option<Pace> {
        let (&(from, before), &(at, used)) = (samples.first()?, samples.last()?);
        let per_ms = (used - before) / (at - from) as f64;
        if at <= from || per_ms <= 0.0 {
            return None;
        }
        let stop = self.stop(account, gates, &window.name);
        // Compared before the sum: a use that barely moves needs longer than a timestamp holds.
        let delay = ((stop - used).max(0.0) / per_ms).ceil();
        let left = reset(window)?.saturating_sub(at) as f64;
        (delay < left).then(|| Pace {
            account_id: account.id.clone(),
            window: window.name.clone(),
            percent_per_hour: per_ms * HOUR_MS as f64,
            stops_at: at + delay as i64,
        })
    }

    /// The week of the account that runs out first at the rate of the last six hours, if one does.
    fn weekly_pace(
        &self,
        account: &PlanAccount,
        gates: &[AccountPlanGate],
        model: &str,
    ) -> Option<Pace> {
        if self.full {
            return None;
        }
        let reading = account.reading.as_ref()?;
        weekly(account.windows(model))
            .filter_map(|window| {
                let samples = forecast::cycle(&account.history, reading, window);
                let &(now, used) = samples.last()?;
                // The newest sample that is six hours old, and not much older.
                let first = samples.iter().rposition(|(at, _)| {
                    (PACE_SPAN_MS..=PACE_SPAN_MS + forecast::MAX_GAP).contains(&(now - at))
                })?;
                // A burst at the start of a week says little about its other days.
                self.projected(account, gates, window, &samples[first..])
                    .filter(|pace| {
                        used >= WEEK_BARELY_USED
                            || pace.stops_at <= now.saturating_add(BARELY_USED_REACH_MS)
                    })
            })
            .min_by_key(|pace| pace.stops_at)
    }
}

/// Why new agents leave an account alone now or take another one first.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Slowed {
    pub(crate) reason: SlowReason,
    pub(crate) window: String,
    /// The window binds one group of the client's models; the others can still start.
    pub(crate) some_models: bool,
    pub(crate) used_percent: f64,
    /// The reset of the window, if it is known.
    pub(crate) until: Option<i64>,
    /// `WeeklyPace` alone: when new starts end at this rate.
    pub(crate) runs_out_at: Option<i64>,
}

/// An account as Limits shows it: for a new worker at medium risk, in no project.
pub(crate) struct ForNewWorkers<'a> {
    pub(crate) policy: &'a ActivePolicy,
    pub(crate) room: Room,
    pub(crate) at: i64,
}

impl ForNewWorkers<'_> {
    fn slowing(&self, account: &PlanAccount, risk: Risk) -> Slowing<'_> {
        Slowing {
            policy: self.policy,
            room: self.room,
            purpose: Purpose::Start,
            risk,
            full: account.full_until.is_some_and(|end| end > self.at),
        }
    }

    /// Whether the weekly pace is asked of a client, which takes the history of its accounts.
    pub(crate) fn follows_pace(&self, client: AccountClient) -> bool {
        self.policy.while_lasts_models(client).next().is_some()
    }

    /// The percentage points of a window that new workers can still use.
    pub(crate) fn room_left(&self, account: &PlanAccount, window: &AccountLimitWindow) -> f64 {
        let stop = self
            .slowing(account, Risk::Medium)
            .stop(account, &account.gates, &window.name);
        gate::percent(window).map_or(0.0, |used| (stop - used).max(0.0))
    }

    /// The reasons in the order of the windows. One that keeps every new worker out of a window
    /// leaves the others of that window nothing to add.
    pub(crate) fn slowed(&self, account: &PlanAccount) -> Vec<Slowed> {
        if self.slowing(account, Risk::Medium).full {
            return Vec::new();
        }
        let paces: Vec<Pace> = (self.policy.while_lasts_models(account.client))
            .filter_map(|model| {
                self.slowing(account, Risk::Medium)
                    .weekly_pace(account, &account.gates, model)
            })
            .collect();
        // The high-risk margin comes last, after the ones that hold at any risk.
        let margins = self.slowing(account, Risk::High).margins(account, true);
        let mut slowed = Vec::new();
        for window in account.reading.iter().flat_map(|reading| &reading.windows) {
            let Some(used) = gate::percent(window) else {
                continue;
            };
            let mut add = |reason, runs_out_at| {
                slowed.push(Slowed {
                    reason,
                    window: window.name.clone(),
                    some_models: account.model_group(window).is_some(),
                    used_percent: used,
                    until: reset(window),
                    runs_out_at,
                });
            };
            let margin = margins.iter().find(|margin| (margin.full)(used));
            if let Some(margin) = margin {
                add(margin.reason, None);
                if margin.reason != SlowReason::HighRiskMargin {
                    continue;
                }
            }
            if window.name == CLAUDE_WEEK && nearly_used_week(account, self.at).is_some() {
                add(SlowReason::ClaudeWeekSpare, None);
            }
            if let Some(pace) = paces.iter().find(|pace| pace.window == window.name) {
                add(SlowReason::WeeklyPace, Some(pace.stops_at));
            }
        }
        slowed
    }
}

struct Pick<'a> {
    policy: &'a ActivePolicy,
    request: &'a Request,
    snapshot: &'a Snapshot,
    catalogues: &'a BTreeMap<String, Vec<AccountModelOption>>,
    account_check: &'a dyn Fn(&Candidate) -> Option<&'static str>,
    kind: Kind,
    risk: Risk,
    needs: BTreeSet<Need>,
    review: Option<(&'a Review, &'a Authors<'a>)>,
}

impl Pick<'_> {
    fn full_until(&self, account: &PlanAccount) -> Option<i64> {
        let covered = self.request.purpose == Purpose::Start
            && self.kind != Kind::Standing
            && !matches!(
                self.request.intent,
                Intent::Successor(_)
                    | Intent::Retry(_, Failure::Limit)
                    | Intent::Override {
                        account_id: Some(_),
                        ..
                    }
            );
        account
            .full_until
            .filter(|end| covered && *end > self.snapshot.at)
    }

    fn slowing(&self, account: &PlanAccount) -> Slowing<'_> {
        Slowing {
            policy: self.policy,
            room: self.snapshot.room_percent,
            purpose: self.request.purpose,
            risk: self.risk,
            full: self.full_until(account).is_some(),
        }
    }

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
        let intent = &self.request.intent;
        let project = self.policy.projects.get(&self.request.project_id);
        if project.is_some_and(|rule| rule.paused) {
            return Err("project_paused");
        }
        if matches!(intent, Intent::Retry(_, Failure::ContentFilter)) {
            return Err("content_filter");
        }
        let refusal = match self.review {
            Some((review, _)) => review.refusal,
            None => (self.kind == Kind::Review).then_some("review_subject_required"),
        };
        if let Some(refusal) = refusal {
            return Err(refusal);
        }
        if let Intent::Named(named) = intent
            && named.client_chosen
            && named.model.is_none()
            && (self.snapshot.accounts.iter()).all(|account| account.client != named.client)
        {
            return Err(NO_ACCOUNT_IN_PLAN);
        }
        let table = |kind| -> Vec<Row> {
            let options = self.policy.options(&self.request.project_id, kind).iter();
            let options = options.filter(|option| self.request.may_run_on(option.client));
            let release = self
                .policy
                .uses_release_table(&self.request.project_id, kind)
                && !matches!(intent, Intent::Override { .. } | Intent::Continue(_));
            match intent {
                Intent::Named(named) => self.named_rows(named, kind, options, release),
                _ => options
                    .map(|option| self.table_row(kind, option, release))
                    .collect(),
            }
        };
        let usable = |rows: &[Row]| {
            rows.iter().any(|row| {
                row.usable
                    || self.snapshot.accounts.iter().any(|account| {
                        self.release_row(row, account)
                            .is_ok_and(|resolved| resolved.is_some_and(|row| row.usable))
                    })
            })
        };
        // The fallback is consulted once, and only when risk or retry strength leaves nothing.
        let mut rows = table(self.kind);
        if !usable(&rows) && self.policy.fallback_kind != self.kind {
            rows.extend(table(self.policy.fallback_kind));
        }
        let (wanted, tier) = match intent {
            Intent::Successor(_) | Intent::Retry(_, Failure::Limit) => {
                let rows = self.own_first(rows);
                if rows.is_empty() && self.request.chosen_client().is_some() {
                    return Err(CLIENT_NOT_IN_TABLE);
                }
                return Ok(rows);
            }
            Intent::Retry(_, Failure::Model) if !usable(&rows) => return Err("no_stronger_option"),
            Intent::New { .. } | Intent::Retry(..) => return Ok(rows),
            Intent::Named(named) => {
                if let Some(model) = named.model.as_ref().filter(|_| rows.is_empty()) {
                    let mut tuple = Tuple {
                        client: named.client,
                        model: model.clone(),
                        effort: named.effort,
                    };
                    // An effort that somebody named stays as it is.
                    if tuple.effort.is_none() {
                        tuple.effort = self.own_effort(&tuple);
                    }
                    rows.push(self.unlisted(&tuple));
                }
                // Nobody named a model, and the table has none of the chosen client.
                if rows.is_empty() && named.client_chosen {
                    return Err(CLIENT_NOT_IN_TABLE);
                }
                return Ok(rows);
            }
            Intent::Override { tuple, .. } => (tuple, None),
            Intent::Continue(prior) if prior.tuple.effective().is_none() => {
                return Err("effort_unknown");
            }
            Intent::Continue(prior) => (&prior.tuple, prior.tier),
        };
        if rows.iter().any(|row| row.item.is(wanted)) {
            return Ok(rows);
        }
        if let Intent::Override { exception, .. } = intent
            && self.exception().is_none()
        {
            let given = exception.is_some();
            return Err(if given {
                "exception_mismatch"
            } else {
                "unlisted_tuple"
            });
        }
        let mut row = self.unlisted(wanted);
        row.item.tier = tier;
        rows.push(row);
        Ok(rows)
    }

    /// A tuple that the kind's table does not have.
    fn unlisted(&self, tuple: &Tuple) -> Row {
        let option = PickOption {
            client: tuple.client,
            model: tuple.model.clone(),
            tier: 0,
            effort: tuple.effort,
            risk: vec![self.risk],
            while_lasts: false,
        };
        let mut row = self.row(self.kind, &option, false);
        row.item.tier = None;
        row
    }

    /// The table's options for what a start names. The named model stands for any risk, and the
    /// named effort takes the place of the option's own.
    fn named_rows<'p>(
        &self,
        named: &Named,
        kind: Kind,
        options: impl Iterator<Item = &'p PickOption>,
        release: bool,
    ) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        for option in options.filter(|option| named.asks_for(option.client, &option.model)) {
            let mut option = option.clone();
            option.effort = named.effort.or(option.effort);
            if named.model.is_some() {
                option.risk = vec![self.risk];
            }
            let row = self.table_row(kind, &option, release && named.model.is_none());
            if rows.iter().all(|kept| kept.item.tuple != row.item.tuple) {
                rows.push(row);
            }
        }
        rows
    }

    /// The agent's own pairs before the table, which does not offer them a second time.
    fn own_first(&self, mut table: Vec<Row>) -> Vec<Row> {
        let mut rows = Vec::new();
        let pairs = self.request.pairs().iter();
        for tuple in pairs.filter(|pair| self.request.may_run_on(pair.client)) {
            let option = PickOption {
                client: tuple.client,
                model: tuple.model.clone(),
                tier: 0,
                effort: self.own_effort(tuple),
                risk: vec![self.risk],
                while_lasts: false,
            };
            let mut row = self.row(self.kind, &option, true);
            let listed = |item: &Row| item.item.is(&row.item.tuple);
            let tier = table.iter().find(|item| listed(item));
            row.item.tier = tier.map_or_else(
                || self.request.prior().and_then(|prior| prior.tier),
                |listed| listed.item.tier,
            );
            table.retain(|item| {
                !listed(item)
                    || self.snapshot.accounts.iter().any(|account| {
                        self.release_row(item, account)
                            .is_ok_and(|row| row.is_some())
                    })
            });
            rows.push(row);
        }
        if !matches!(&self.request.intent, Intent::Successor(successor) if !successor.table) {
            rows.append(&mut table);
        }
        rows
    }

    /// The effort an agent's own pair runs at: its own, down to the owner's ceiling, at the
    /// nearest level the model has. The one of an unknown effort is pinned as for the table. A
    /// start that names a model alone gets the same when no option of the table has that model.
    fn own_effort(&self, tuple: &Tuple) -> Option<Effort> {
        if encoded(tuple.client, &tuple.model).1.is_some() {
            return tuple.effort;
        }
        let pinned = if self.risk == Risk::High {
            Effort::High
        } else {
            Effort::Medium
        };
        let ceiling = self.policy.owner.ceiling(tuple.client, &tuple.model);
        let wanted = tuple.effort.unwrap_or(pinned).min(ceiling);
        let levels = (self.snapshot.profile(tuple))
            .map_or(&[][..], |profile| &profile.efforts)
            .iter()
            .copied()
            .filter(|level| *level <= ceiling);
        let below = levels.clone().filter(|level| *level <= wanted).max();
        Some(below.or(levels.min()).unwrap_or(wanted))
    }

    fn table_row(&self, kind: Kind, option: &PickOption, release: bool) -> Row {
        let mut row = self.row(kind, option, false);
        if release && option.client == AccountClient::ClaudeCode && !self.catalogues.is_empty() {
            row.release_option = Some(option.clone());
        }
        row
    }

    fn release_row(&self, row: &Row, account: &PlanAccount) -> Result<Option<Row>, &'static str> {
        let (Some(option), Some(list)) = (&row.release_option, self.catalogues.get(&account.id))
        else {
            return Ok(None);
        };
        let model = newest_claude_model(&option.model, list).ok_or("account_model_unavailable")?;
        if model == option.model {
            return Ok(None);
        }
        let option = PickOption {
            model: model.into(),
            ..option.clone()
        };
        Ok(Some(self.row(row.item.kind, &option, false)))
    }

    /// `own`: a pair of the agent, which the table's filters of risk do not concern.
    fn row(&self, kind: Kind, option: &PickOption, own: bool) -> Row {
        let tuple = Tuple {
            client: option.client,
            model: option.model.clone(),
            effort: option.effort,
        };
        let profile = self.snapshot.profile(&tuple);
        let ceiling = self.policy.owner.ceiling(option.client, &option.model);
        let mut reasons = Vec::new();
        let (effort, launch_effort) = match self.effort(&tuple, profile, ceiling) {
            Ok(effort) => effort,
            Err(reason) => {
                reasons.push(reason);
                (None, None)
            }
        };
        let unfiltered = reasons.len();
        if !option.risk.contains(&self.risk) {
            reasons.push("risk_not_allowed");
        }
        if !own && self.risk == Risk::High && effort.is_some_and(|effort| effort < Effort::High) {
            reasons.push("effort_below_risk");
        }
        // The tuple a later attempt follows keeps the tier it ran at, whatever the table says now.
        let same = (self.request.prior()).filter(|prior| prior.tuple.runs(&tuple, effort));
        let tier = same.map_or(Some(option.tier), |prior| prior.tier);
        let mut same_tier = false;
        if let Intent::Retry(prior, Failure::Model) = &self.request.intent {
            let before = prior.tuple.effective();
            let more_effort = before.is_some() && effort > before;
            match prior.tier {
                _ if same.is_some() => reasons.push("not_stronger"),
                Some(tier) if option.tier > tier => {}
                Some(tier) if option.tier == tier && more_effort => same_tier = true,
                _ => reasons.push("not_stronger"),
            }
        }
        let usable = reasons.len() == unfiltered;

        let excepted = |exception: &Exception| exception.tuple.runs(&tuple, effort);
        if !self.exception().is_some_and(excepted) {
            // The agent's own pair is asked on each account: its session may go on there.
            if !own && self.policy.owner.forbids(&option.model) {
                reasons.push("fable_not_allowed");
            }
            if effort.is_some_and(|effort| effort > ceiling) {
                reasons.push("effort_above_ceiling");
            }
        }
        let definition = option.client.definition();
        if !definition.capabilities.plan_may_choose && !self.request.asks_for(option.client) {
            reasons.push("client_not_chosen");
        }
        match profile {
            _ if !definition.launch_available => {
                reasons.push("qualification_pending");
            }
            None => reasons.push("model_unsupported"),
            Some(profile) if !profile.installed => reasons.push("client_not_installed"),
            Some(profile) => reasons
                .extend((self.needs.difference(&profile.capabilities)).map(|need| need.reason())),
        }
        let maker = vendor(option.client, Some(&option.model));
        reasons.extend(
            self.review
                .and_then(|(review, authors)| review.blocker(authors, maker)),
        );
        let blockers = reasons.into_iter().map(Blocker::never).collect();
        Row {
            item: Candidate {
                kind,
                tuple,
                tier,
                effort,
                launch_effort,
                account_id: None,
                pool: None,
                session: SessionUse::New,
                blockers,
                windows: Vec::new(),
                read_at: None,
                gates: Vec::new(),
                pace: Vec::new(),
                reserve: None,
                week_spare: None,
            },
            while_lasts: option.while_lasts,
            usable,
            same_tier,
            own,
            release_option: None,
        }
    }

    /// The effort an option runs at and the one to pass. Without either, the core pins one.
    fn effort(
        &self,
        tuple: &Tuple,
        profile: Option<&Profile>,
        ceiling: Effort,
    ) -> Result<(Option<Effort>, Option<Effort>), &'static str> {
        let supported = |effort| profile.is_none_or(|profile| profile.efforts.contains(&effort));
        match (tuple.effort, encoded(tuple.client, &tuple.model).1) {
            (Some(given), Some(coded)) if given != coded => Err("effort_unsupported"),
            (_, Some(coded)) => Ok((Some(coded), None)),
            (Some(given), None) if !supported(given) => Err("effort_unsupported"),
            (Some(given), None) => Ok((Some(given), Some(given))),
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

    /// The end of the last block on the model a new session would run on. A start whose caller
    /// names the model has none: the form tells a person about it before the press.
    fn capacity_block(&self, item: &Candidate) -> Option<i64> {
        let failed = match &self.request.intent {
            Intent::Named(named) if named.model.is_some() => return None,
            Intent::Retry(prior, Failure::Capacity { at }) => Some(CapacityBlock {
                client: prior.tuple.client,
                model: prior.tuple.model.clone(),
                // The others refuse the model at every effort.
                effort: (prior.tuple.effort).filter(|_| {
                    matches!(
                        prior.tuple.client,
                        AccountClient::Codex | AccountClient::Antigravity
                    )
                }),
                at: *at,
            }),
            _ => None,
        };
        let blocks = self.snapshot.capacity_blocks.iter().chain(&failed);
        CapacityBlock::end(blocks, &item.tuple, item.effort, self.snapshot.at)
    }

    /// The accounts of a pool in order, each with the policy's own overflow maximum.
    fn pool(&self, pool: Pool) -> Vec<(&PlanAccount, Option<&OverflowRule>)> {
        let accounts = (self.snapshot.accounts.iter()).filter(move |account| account.pool == pool);
        let rule = self.policy.projects.get(&self.request.project_id);
        match rule.and_then(|rule| rule.overflow.as_ref()) {
            Some(listed) if pool == Pool::Overflow => (listed.iter())
                .filter_map(|rule| {
                    let account = accounts
                        .clone()
                        .find(|account| account.id == rule.account_id);
                    Some((account?, Some(rule)))
                })
                .collect(),
            _ => accounts.map(|account| (account, None)).collect(),
        }
    }

    /// Every row on every account, in the order they are preferred.
    fn rank(&self, rows: &[Row]) -> (Vec<Candidate>, Option<SlowedFrom>) {
        let reserve = self.claude_reserve();
        let pairs = self.request.pairs().len();
        let pools = [Pool::Primary, Pool::Overflow].map(|pool| (pool, self.pool(pool)));
        let (mut ranked, mut unplaced) = (Vec::new(), Vec::new());
        for (order, row) in rows.iter().enumerate() {
            let tuple = &row.item.tuple;
            let claude = vendor(tuple.client, Some(&tuple.model)) == TaskVendor::Anthropic;
            let before = ranked.len();
            for (pool, accounts) in &pools {
                let group: Vec<Placed<'_>> = (accounts.iter().enumerate())
                    .filter(|(_, (account, _))| account.client == tuple.client)
                    .map(|(position, (account, maximum))| {
                        let resolved = self.release_row(row, account);
                        let placed = resolved
                            .as_ref()
                            .ok()
                            .and_then(Option::as_ref)
                            .unwrap_or(row);
                        let mut item = self.candidate(placed, account, *pool, *maximum);
                        if let Err(reason) = &resolved
                            && !item
                                .blockers
                                .iter()
                                .any(|blocker| blocker.reason == *reason)
                        {
                            item.blockers.push(Blocker::never(reason));
                        }
                        (position, *account, item, placed.same_tier)
                    })
                    .collect();
                let pace = self.weekly_pace(row, &group);
                let spare = self.week_spare(&group);
                for (position, account, mut item, same_tier) in group {
                    item.pace.clone_from(&pace);
                    item.reserve = reserve.clone().filter(|_| claude);
                    let full = self.full_until(account);
                    item.week_spare =
                        spare
                            .as_ref()
                            .filter(|_| full.is_none())
                            .and_then(|(id, used)| {
                                Some(WeekSpare {
                                    used_percent: nearly_used_week(account, self.snapshot.at)?,
                                    other_account_id: id.clone(),
                                    other_used_percent: *used,
                                })
                            });
                    let [resumed, same_account, same_tuple] = self.preferred(&item, account);
                    let key = Rank {
                        resumed: Reverse(resumed),
                        pair: order.min(pairs),
                        pool: *pool,
                        same: Reverse((same_account, same_tuple)),
                        same_tier,
                        reserve: item.reserve.is_some(),
                        pace: !item.pace.is_empty(),
                        order,
                        full_until: full
                            .filter(|_| self.request.unbound_worker())
                            .unwrap_or(i64::MAX),
                        week_spare: item.week_spare.is_some(),
                        position,
                    };
                    ranked.push((key, item));
                }
            }
            if ranked.len() == before {
                let mut item = row.item.clone();
                // Only an account's own list says which models there are, and none was read.
                (item.blockers).retain(|blocker| blocker.reason != "model_unsupported");
                item.blockers.push(Blocker::never(NO_ACCOUNT_IN_PLAN));
                unplaced.push(item);
            }
        }
        let unslowed = self.unslowed(&ranked);
        // Overflow waits for the whole primary pool, whatever tuple was asked for. Only the same
        // verified session goes on where it runs, and an agent's own pair waits for no other.
        let primary = first_primary(&ranked, Candidate::eligible);
        for (key, item) in &mut ranked {
            let waits = key.waits(primary);
            let reasons = waits.then_some("primary_available").into_iter();
            let reasons = reasons.chain(self.not_requested(item));
            item.blockers.extend(reasons.map(Blocker::never));
        }
        ranked.sort_by_key(|(key, _)| *key);
        let slowed_from = unslowed.and_then(|key| self.slowed_from(&ranked, key));
        let candidates = (ranked.into_iter().map(|(_, item)| item))
            .chain(unplaced)
            .collect();
        (candidates, slowed_from)
    }

    /// The candidate that would be chosen if nothing slowed down, by the same rules otherwise.
    fn unslowed(&self, ranked: &[(Rank, Candidate)]) -> Option<Rank> {
        // A reading that left out a window keeps its account out whatever slows down.
        let whole = |item: &Candidate| {
            let mut accounts = self.snapshot.accounts.iter();
            accounts
                .find(|account| Some(&account.id) == item.account_id.as_ref())
                .and_then(|account| account.reading.as_ref())
                .is_none_or(|reading| !reading.incomplete)
        };
        let could = |item: &Candidate| {
            (item.blockers.iter()).all(|blocker| SlowReason::blocks(blocker.reason)) && whole(item)
        };
        let primary = first_primary(ranked, could);
        (ranked.iter())
            .filter(|(key, item)| {
                could(item) && !key.waits(primary) && self.not_requested(item).is_none()
            })
            .map(|(key, _)| *key)
            .min_by_key(|key| key.unslowed())
    }

    /// Why that candidate was not chosen. `None` when it was.
    fn slowed_from(&self, ranked: &[(Rank, Candidate)], wanted: Rank) -> Option<SlowedFrom> {
        let chosen = ranked.iter().find(|(_, item)| item.eligible());
        if chosen.is_some_and(|(key, _)| *key == wanted) {
            return None;
        }
        let (_, item) = ranked.iter().find(|(key, _)| *key == wanted)?;
        let account_id = item.account_id.clone()?;
        let account = self
            .snapshot
            .accounts
            .iter()
            .find(|row| row.id == account_id)?;
        let slowed = |reason, window: &WindowUse, until| SlowedFrom {
            account_id: account_id.clone(),
            reason,
            window: window.name.clone(),
            used_percent: window.used_percent,
            until,
        };
        let named = |name: &str| item.windows.iter().find(|window| window.name == name);
        // The margin that ends last says when a start is possible again.
        let mut last: Option<SlowedFrom> = None;
        for margin in self
            .slowing(account)
            .margins(account, item.session == SessionUse::New)
        {
            for window in item.windows.iter().filter(|window| {
                window.used_percent.is_some_and(|used| (margin.full)(used))
                    && window
                        .resets_at
                        .is_none_or(|reset| reset > self.snapshot.at)
            }) {
                let end = |until: Option<i64>| until.unwrap_or(i64::MAX);
                if (last.as_ref()).is_none_or(|last| end(window.resets_at) > end(last.until)) {
                    last = Some(slowed(margin.reason, window, window.resets_at));
                }
            }
        }
        if last.is_some() {
            return last;
        }
        // Nothing keeps it out, so the order put another candidate before it.
        let (chosen, _) = chosen?;
        if let Some(reserve) = item.reserve.as_ref().filter(|_| !chosen.reserve) {
            let until = Some(reserve.next_reset_at);
            return Some(slowed(
                SlowReason::ClaudeReserve,
                named(&reserve.pace.window)?,
                until,
            ));
        }
        if !chosen.pace
            && let Some(pace) = item.pace.iter().find(|pace| pace.account_id == account_id)
        {
            let window = named(&pace.window)?;
            return Some(slowed(SlowReason::WeeklyPace, window, window.resets_at));
        }
        item.week_spare.as_ref()?;
        let window = named(CLAUDE_WEEK)?;
        Some(slowed(
            SlowReason::ClaudeWeekSpare,
            window,
            window.resets_at,
        ))
    }

    /// A Claude subscription of this pool that can take the tuple and has used less than half of
    /// its week. New workers alone look for one, and only a nearly used week gives way to it.
    fn week_spare(&self, group: &[Placed<'_>]) -> Option<(String, f64)> {
        if !self.request.unbound_worker() {
            return None;
        }
        group.iter().find_map(|(_, account, item, _)| {
            let used = claude_week(account, self.snapshot.at)?;
            (item.eligible() && used < WEEK_SPARE).then(|| (account.id.clone(), used))
        })
    }

    /// An override and a continuation are exact. The other rows only show the primary pool's room.
    fn not_requested(&self, item: &Candidate) -> Option<&'static str> {
        let (tuple, account) = match &self.request.intent {
            Intent::Override {
                tuple, account_id, ..
            } => (tuple, account_id.as_ref()),
            Intent::Continue(prior) => (&prior.tuple, None),
            Intent::New { .. } | Intent::Retry(..) | Intent::Successor(_) | Intent::Named(_) => {
                return None;
            }
        };
        if !item.is(tuple) {
            return Some("tuple_not_requested");
        }
        (account.is_some() && item.account_id.as_ref() != account)
            .then_some("account_not_requested")
    }

    /// Whether a later attempt goes on in its session here, prefers the account, or the tuple.
    fn preferred(&self, item: &Candidate, account: &PlanAccount) -> [bool; 3] {
        let prior = match &self.request.intent {
            Intent::Continue(prior)
            | Intent::Retry(prior, Failure::Review | Failure::Env | Failure::Brief) => prior,
            _ => return [false; 3],
        };
        let same = item.is(&prior.tuple);
        let bound = same && account.id == prior.account_id;
        [bound && item.session == SessionUse::Resume, bound, same]
    }

    /// `own`: a pair of the agent, on which its session goes on whatever effort it gets.
    fn session(&self, item: &Candidate, own: bool, account: &PlanAccount) -> SessionUse {
        let (prior, same) = match &self.request.intent {
            Intent::Continue(prior) | Intent::Retry(prior, Failure::Review | Failure::Env) => {
                (prior, item.is(&prior.tuple))
            }
            Intent::Retry(prior, Failure::Limit) => (prior, own),
            Intent::Successor(Successor { prior, fresh, .. }) => {
                let same = own && item.tuple.client == prior.tuple.client;
                (prior, same && !fresh.contains(&account.id))
            }
            _ => return SessionUse::New,
        };
        if !(same && prior.session_verified) {
            return SessionUse::New;
        }
        match self.snapshot.profile(&item.tuple) {
            Some(profile)
                if account.id == prior.account_id
                    && profile.capabilities.contains(&Need::Resume) =>
            {
                SessionUse::Resume
            }
            Some(profile) if account.id != prior.account_id && profile.moves_session => {
                SessionUse::Move
            }
            _ => SessionUse::New,
        }
    }

    fn candidate(
        &self,
        row: &Row,
        account: &PlanAccount,
        pool: Pool,
        maximum: Option<&OverflowRule>,
    ) -> Candidate {
        let mut item = row.item.clone();
        item.session = self.session(&item, row.own, account);
        item.account_id = Some(account.id.clone());
        item.pool = Some(pool);
        let checked = (self.account_check)(&item);
        let folder = ["home_missing", "home_changed"];
        let first = checked
            .filter(|why| folder.contains(why) || *why == "vendor_limit_unknown")
            .or(account.unavailable.filter(|why| folder.contains(why)));
        if let Some(reason) = checked.filter(|reason| Some(*reason) != first) {
            item.blockers.push(Blocker::never(reason));
        }
        let new = item.session == SessionUse::New;
        let Tuple { client, model, .. } = &item.tuple;
        // A pause stops new sessions. A verified one may go on.
        if new && (self.policy).model_paused(&self.request.project_id, *client, model) {
            item.blockers.push(Blocker::never("model_paused"));
        }
        if new && row.own && self.policy.owner.forbids(model) {
            item.blockers.push(Blocker::never("fable_not_allowed"));
        }
        let windows = account.windows(model);
        item.blockers.extend(self.account_blockers(account));
        // The account could not provide a catalogue. The folder or sign-in explains why.
        let unread = ["signed_out", "expired", "vendor_limit_unknown"];
        if first.is_some() || account.unavailable.is_some_and(|why| unread.contains(&why)) {
            let of_model = ["model_unsupported", "account_model_unavailable"];
            (item.blockers).retain(|blocker| !of_model.contains(&blocker.reason));
        }
        (item.blockers).extend(self.quota_blockers(account, &windows, new));
        if let Some(reason) = first {
            item.blockers.retain(|blocker| blocker.reason != reason);
            item.blockers.insert(0, Blocker::never(reason));
        }
        item.gates.clone_from(&account.gates);
        if let Some(rule) = maximum {
            // The policy's own maximum, on top of the plan's.
            let maximum = OverflowMaximum {
                window: rule.window.clone(),
                max_percent: rule.max_used_pct,
            };
            let reading = self.snapshot.fresh(account);
            let gate = gate::managed::overflow_gate(&maximum, reading, self.snapshot.at);
            item.blockers.extend(gate_blocker(&gate));
            item.gates.push(gate);
        }
        if new {
            item.blockers.extend(self.burst_blocker(account));
            // Last, since it is over soonest: the other reasons say more about the account.
            let overloaded = self.capacity_block(&item);
            item.blockers
                .extend(overloaded.map(|until| Blocker::at(OVERLOADED, Some(until))));
        }
        item.read_at = (account.reading.as_ref()).map(|reading| reading.read_at.clone());
        item.windows = windows.into_iter().map(window_use).collect();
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
        if self.request.stopped_on() == Some(account.id.as_str()) && stops.is_empty() {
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
        let windows: Vec<_> = (account.reading.iter())
            .flat_map(|reading| &reading.windows)
            .filter(|window| stop.window.as_ref().is_none_or(|name| name == &window.name))
            .collect();
        let read_after = (self.snapshot.fresh(account))
            .and_then(|reading| parse_limit_timestamp(&reading.read_at))
            .is_some_and(|read| read > stop.at);
        let room = |window: &&AccountLimitWindow| {
            gate::percent(window)
                .is_some_and(|used| !self.snapshot.room_percent.full(Purpose::Move, used))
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
        windows: &[&AccountLimitWindow],
        new_session: bool,
    ) -> Vec<Blocker> {
        let mut blockers: Vec<_> = (account.gates.iter())
            .filter_map(gate_blocker)
            .filter(|blocker| Some(blocker.reason) != account.unavailable)
            .collect();
        let known: Vec<_> = (windows.iter())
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
        if !(account.gates.iter()).any(|gate| gate.kind == LimitGateKind::VendorLimit) {
            // The launch gate's rule, over the windows of the model's group.
            blockers.extend(over("vendor_limit_reached", &|used| used >= 100.0));
        }
        let slowing = self.slowing(account);
        if slowing.full
            && !blockers
                .iter()
                .any(|blocker| blocker.reason == "vendor_limit_reached")
            && let Some(window) = windows.iter().find(|window| {
                window.reached && reset(window).is_none_or(|end| end > self.snapshot.at)
            })
        {
            blockers.push(Blocker::at("vendor_limit_reached", reset(window)));
        }
        let margins = slowing.margins(account, new_session);
        let room = margins
            .first()
            .and_then(|margin| over(margin.reason.code(), &margin.full));
        let full = room.is_some();
        blockers.extend(room);
        let qualified = !windows.is_empty()
            && known.len() == windows.len()
            && (self.snapshot.fresh(account)).is_some_and(|reading| {
                // A window that was left out may be the full one. The stored verdict hides
                // that where another window is above the move bound.
                reading.verdict != LimitVerdict::Unknown && (full || !reading.incomplete)
            });
        if !qualified && (slowing.full || !(account.gates.iter()).any(gate::is_waived)) {
            blockers.push(Blocker::at("limits_unknown", None));
        }
        let margins = margins.iter().skip(1);
        blockers.extend(margins.filter_map(|margin| over(margin.reason.code(), &margin.full)));
        blockers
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

    /// A `while_lasts` row goes back when every account that could start it runs out of its week
    /// at the rate of the last six hours. One account without that evidence keeps the row.
    fn weekly_pace(&self, row: &Row, group: &[Placed<'_>]) -> Vec<Pace> {
        if !row.while_lasts {
            return Vec::new();
        }
        let paces: Option<Vec<_>> = (group.iter())
            .filter(|(_, _, item, _)| item.eligible())
            .map(|(_, account, item, _)| {
                self.slowing(account)
                    .weekly_pace(account, &item.gates, &item.tuple.model)
            })
            .collect();
        paces.unwrap_or_default()
    }

    /// One Claude subscription can start and runs out before another comes back: new workers leave
    /// it to the kinds that stay.
    fn claude_reserve(&self) -> Option<Reserve> {
        let rule = &self.policy.claude_reserve;
        if !self.request.unbound_worker() {
            return None;
        }
        if !rule.enabled || rule.stay_kinds.contains(&self.kind) {
            return None;
        }
        let mut open = Vec::new();
        let mut next: Option<(i64, &str)> = None;
        for (account, _) in self.pool(Pool::Primary) {
            if account.client != AccountClient::ClaudeCode
                || !self.account_blockers(account).is_empty()
            {
                continue;
            }
            let held = self.quota_blockers(account, &account.windows(""), true);
            if held.is_empty() {
                // At its burst cap an account has room and still cannot start.
                open.extend(self.burst_blocker(account).is_none().then_some(account));
            } else if let Some(at) = latest(held.iter().map(|blocker| blocker.lifts.time()))
                && next.is_none_or(|(earliest, _)| at < earliest)
            {
                next = Some((at, &account.id));
            }
        }
        let ([account], Some((next_reset_at, next_account_id))) = (open.as_slice(), next) else {
            return None;
        };
        let reading = account.reading.as_ref()?;
        let span = i64::from(rule.min_sample_hours) * HOUR_MS;
        let cycle = |window| forecast::cycle(&account.history, reading, window);
        let proven = weekly(account.windows("")).any(|window| {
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
            .filter_map(|window| {
                self.slowing(account)
                    .projected(account, &account.gates, window, &cycle(window))
            })
            .min_by_key(|pace| pace.stops_at)?;
        (pace.stops_at < next_reset_at).then(|| Reserve {
            pace,
            next_account_id: next_account_id.into(),
            next_reset_at,
        })
    }
}

impl Candidate {
    fn is(&self, tuple: &Tuple) -> bool {
        tuple.runs(&self.tuple, self.effort)
    }
}

pub(crate) const NO_ELIGIBLE_OPTION: &str = "no_eligible_option";

fn outcome(candidates: &[Candidate]) -> Outcome {
    let selected = candidates.iter().find(|item| item.eligible());
    if let Some(item) = selected
        && let Some((account_id, pool)) = item.account_id.clone().zip(item.pool)
    {
        return Outcome::Selected(Selection {
            tuple: Tuple {
                effort: item.effort,
                ..item.tuple.clone()
            },
            tier: item.tier,
            launch_effort: item.launch_effort,
            account_id,
            pool,
            session: item.session,
        });
    }
    Outcome::Refused {
        code: NO_ELIGIBLE_OPTION,
        retry_at: retry_at(candidates),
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

/// The general weekly window of Claude Code. A week of single models is not it.
const CLAUDE_WEEK: &str = "seven_day";

/// The use of a Claude subscription's current week.
fn claude_week(account: &PlanAccount, at: i64) -> Option<f64> {
    if account.client != AccountClient::ClaudeCode {
        return None;
    }
    let windows = &account.reading.as_ref()?.windows;
    let window = windows.iter().find(|window| window.name == CLAUDE_WEEK)?;
    gate::percent(window).filter(|_| reset(window).is_none_or(|reset| reset > at))
}

/// The same, when another Claude subscription with a spare week goes before this one.
fn nearly_used_week(account: &PlanAccount, at: i64) -> Option<f64> {
    claude_week(account, at).filter(|used| *used >= WEEK_NEARLY_USED)
}

fn weekly(windows: Vec<&AccountLimitWindow>) -> impl Iterator<Item = &AccountLimitWindow> {
    (windows.into_iter()).filter(|window| gate::window_class(window) == UsageWindowClass::Week)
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

pub(super) fn of_family(model: &str, family: &str) -> bool {
    base_name(model)
        .split(['-', '['])
        .any(|part| part == family)
}

pub(super) fn is_fable(model: &str) -> bool {
    of_family(model, "fable")
}

/// The families that a Claude name without a version can start: `opus`, `opus[1m]`, `opusplan`.
/// `best` is another name for `opus`, and `default` starts it on a subscription
/// (code.claude.com/docs/en/model-config, December 2026).
pub(super) fn claude_families(model: &str) -> &'static [&'static str] {
    let name = base_name(model);
    match name.split('[').next().unwrap_or_default() {
        "fable" => &["fable"],
        "haiku" => &["haiku"],
        "sonnet" => &["sonnet"],
        "opus" | "best" | "default" => &["opus"],
        "opusplan" => &["opus", "sonnet"],
        _ => &[],
    }
}

fn newest_claude_model<'a>(fallback: &str, list: &'a [AccountModelOption]) -> Option<&'a str> {
    let family = ["opus", "sonnet", "haiku", "fable"]
        .into_iter()
        .find(|family| of_family(fallback, family))?;
    list.iter()
        .filter_map(|entry| {
            let model = entry.resolved_id.as_deref().unwrap_or(&entry.id);
            let name = base_name(model);
            let mut parts = name.strip_prefix("claude-")?.split(['-', '[']);
            if parts.next()? != family {
                return None;
            }
            let major = parts.next()?.parse::<u32>().ok()?;
            let version_part = |part: Option<&str>| {
                part.filter(|number| number.len() <= 3)
                    .and_then(|number| number.parse::<u32>().ok())
                    .unwrap_or(0)
            };
            let version = (
                major,
                version_part(parts.next()),
                version_part(parts.next()),
            );
            Some((version, entry.id == family, model))
        })
        .max()
        .map(|(_, _, model)| model)
}

/// Antigravity writes the effort into the model id (`gemini-4-neon-high`): the model without it,
/// and the effort. Other clients use such words as parts of model names.
pub(super) fn encoded(client: AccountClient, model: &str) -> (&str, Option<Effort>) {
    if client == AccountClient::Antigravity
        && let Some((base, suffix)) = model.rsplit_once('-')
        && let Some(effort) = (Effort::ALL.into_iter()).find(|effort| effort.name() == suffix)
    {
        return (base, Some(effort));
    }
    (model, None)
}

/// Whether two names can stand for one model: the same name, whatever effort Antigravity writes
/// into it, or a Claude name without a version beside a model of its family.
pub(crate) fn may_be_one_model(
    (client, model): (AccountClient, &str),
    (other_client, other): (AccountClient, &str),
) -> bool {
    let (model, _) = encoded(client, model);
    let (other, _) = encoded(other_client, other);
    let starts = |name: &str, model: &str| {
        (claude_families(name).iter()).any(|family| of_family(model, family))
    };
    base_name(model) == base_name(other) || starts(model, other) || starts(other, model)
}
