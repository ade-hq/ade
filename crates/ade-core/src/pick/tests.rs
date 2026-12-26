//! Policy fixtures, snapshot cases as tables, and the snapshot as the store gives it.

mod chosen_client;
mod named;
mod only_when_asked;
mod overloaded;
mod own_pair;
mod own_rules;
mod steps;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::*;
use crate::{
    accounts::moves::BillingCheck,
    store::account_plan::{
        AccountOverflowEntry, AccountPlan, AccountPlanEntry, AccountPlanSource, OverflowMaximum,
    },
    supervisor::timestamp,
    usage::fixture::{AccountSpec, Fixture},
    wire::{
        accounts::{
            AccountLimitGate, AccountLimitReading, AccountLimitWindow, AccountPlanGate,
            AccountProjectEntry, LimitGateKind, LimitGateState, LimitSource, LimitVerdict,
        },
        agents::AccountClient,
        tasks::{
            TaskActor, TaskAssignment, TaskAssignmentState, TaskGeneration, TaskHolder,
            TaskIndependence, TaskPurpose, TaskSameMaker, TaskSubjectRef, TaskVendor,
        },
    },
};

const RELEASE: &str = include_str!("default-policy.json");
const FIXTURES: &str = include_str!("../../../../contracts/core-ipc/pick-policy.cases.json");

const NOW: i64 = 1_797_000_000_000;
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const WEEK_RESET: i64 = NOW + 72 * HOUR;

const PROJECT: &str = "0198c000-0000-7000-8000-0000000000a1";
const TASK: &str = "0198c000-0000-7000-8000-0000000000b1";
const AUTHOR: &str = "0198c000-0000-7000-8000-0000000000b2";
const REVIEWER: &str = "0198c000-0000-7000-8000-0000000000b3";
const CLAUDE_1: &str = "0198c000-0000-7000-8000-0000000000c1";
const CLAUDE_2: &str = "0198c000-0000-7000-8000-0000000000c2";
const CODEX_1: &str = "0198c000-0000-7000-8000-0000000000d1";
const CODEX_2: &str = "0198c000-0000-7000-8000-0000000000d2";
const CODEX_3: &str = "0198c000-0000-7000-8000-0000000000d3";
const CODEX_4: &str = "0198c000-0000-7000-8000-0000000000d4";
const AGY_1: &str = "0198c000-0000-7000-8000-0000000000e1";
const QWEN_1: &str = "0198c000-0000-7000-8000-0000000000f1";

const SOL: &str = "gpt-6.2-sol";
const OPUS: &str = "claude-opus-5-5";
const SONNET: &str = "claude-sonnet-5-5";
const FABLE: &str = "claude-fable-5-2";
const NEON_XHIGH: &str = "gemini-4-neon-xhigh";
const HOSTED_OPUS: &str = "claude-opus-5-5-high";
const SOL_1: &str = "gpt-6.2-sol codex-1";
const SOL_2: &str = "gpt-6.2-sol codex-2";
const NEON: &str = "gemini-4-neon-xhigh agy-1";
const REFUSED: &str = "refused no_eligible_option";

fn label(account: &str) -> &str {
    match account {
        CLAUDE_1 => "claude-1",
        CLAUDE_2 => "claude-2",
        CODEX_1 => "codex-1",
        CODEX_2 => "codex-2",
        CODEX_3 => "codex-3",
        AGY_1 => "agy-1",
        QWEN_1 => "qwen-1",
        CODEX_4 => "codex-4",
        other => other,
    }
}

fn window(name: &str, minutes: u64, used: f64, reset: i64) -> AccountLimitWindow {
    AccountLimitWindow {
        name: name.into(),
        model: None,
        used_percent: serde_json::Number::from_f64(used),
        resets_at: Some(timestamp(reset)),
        window_minutes: Some(minutes),
        reached: used >= 100.0,
    }
}

/// A reading with the same weekly and five-hour use in every model group of the client.
fn reading(client: AccountClient, at: i64, weekly: f64, five_hour: f64) -> AccountLimitReading {
    let names: &[(&str, &str)] = match client {
        AccountClient::Antigravity => &[
            ("Gemini Models.weekly", "Gemini Models.5h"),
            ("Claude and GPT models.weekly", "Claude and GPT models.5h"),
        ],
        _ => &[("seven_day", "five_hour")],
    };
    AccountLimitReading {
        codex_credits: None,
        codex_reset_grants: None,
        source: LimitSource::CodexAppServer,
        incomplete: false,
        read_at: timestamp(at),
        verdict: if weekly.max(five_hour) > 90.0 {
            LimitVerdict::Full
        } else {
            LimitVerdict::Room
        },
        windows: names
            .iter()
            .flat_map(|(week, short)| {
                [
                    window(week, 10_080, weekly, WEEK_RESET),
                    window(short, 300, five_hour, NOW + 3 * HOUR),
                ]
            })
            .collect(),
    }
}

fn account(id: &str, client: AccountClient, pool: Pool) -> PlanAccount {
    PlanAccount {
        id: id.into(),
        client,
        pool,
        unavailable: None,
        ceiling: None,
        hold_until: None,
        starts: Vec::new(),
        reading: Some(reading(client, NOW, 10.0, 10.0)),
        gates: Vec::new(),
        history: Vec::new(),
    }
}

/// A profile for every model the tests name, with each effort the model id leaves open.
fn profiles() -> Vec<Profile> {
    use Need::{Isolation, OutsideWorktree, Resume, Shell, Vision, Web};
    let release = ActivePolicy::release();
    let listed = (release.kinds.values().flatten())
        .map(|option| (option.client, option.model.as_str()))
        .chain([(AccountClient::QwenCode, "qwen4-max")]);
    let models: std::collections::BTreeSet<_> = listed.collect();
    (models.into_iter())
        .map(|(client, model)| Profile {
            client,
            model: model.into(),
            installed: true,
            capabilities: [Shell, OutsideWorktree, Web, Vision, Isolation, Resume].into(),
            efforts: match client {
                AccountClient::Antigravity => Vec::new(),
                _ => Effort::ALL.into(),
            },
            moves_session: matches!(client, AccountClient::ClaudeCode | AccountClient::Codex),
        })
        .collect()
}

impl Profile {
    fn lose(&mut self, need: Need) {
        self.capabilities.remove(&need);
    }
}

fn tuple(client: AccountClient, model: &str, effort: Option<Effort>) -> Tuple {
    Tuple {
        client,
        model: model.into(),
        effort,
    }
}

fn sol() -> Tuple {
    tuple(AccountClient::Codex, SOL, Some(Effort::High))
}

fn opus() -> Tuple {
    tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::High))
}

fn fable() -> Tuple {
    tuple(AccountClient::ClaudeCode, FABLE, Some(Effort::High))
}

fn prior(tuple: Tuple, tier: u32, account: &str) -> Prior {
    Prior {
        kind: Kind::Implementation,
        risk: Risk::Medium,
        needs: Default::default(),
        tuple,
        tier: Some(tier),
        account_id: account.into(),
        session_verified: true,
    }
}

/// The release policy and a plan of two Claude, two Codex and one Antigravity accounts, all with
/// room. A case changes what it is about.
struct Setup {
    policy: Value,
    snapshot: Snapshot,
    request: Request,
}

impl Setup {
    fn new(kind: Kind) -> Self {
        Self {
            policy: serde_json::from_str(RELEASE).unwrap(),
            snapshot: Snapshot {
                at: NOW,
                plan_revision: 3,
                accounts: vec![
                    account(CLAUDE_1, AccountClient::ClaudeCode, Pool::Primary),
                    account(CLAUDE_2, AccountClient::ClaudeCode, Pool::Primary),
                    account(CODEX_1, AccountClient::Codex, Pool::Primary),
                    account(CODEX_2, AccountClient::Codex, Pool::Primary),
                    account(AGY_1, AccountClient::Antigravity, Pool::Primary),
                ],
                profiles: profiles(),
                capacity_blocks: Vec::new(),
                review: None,
                room_percent: Room(Some(90)),
                fresh_ms: 300_000,
            },
            request: Request {
                project_id: PROJECT.into(),
                kind,
                risk: None,
                needs: Default::default(),
                image_attachments: false,
                intent: Intent::New {
                    unbound_worker: true,
                },
                purpose: Purpose::Start,
                limit_stops: Vec::new(),
            },
        }
    }

    fn decide(&self) -> Decision {
        let policy = ActivePolicy::parse(self.policy.to_string().as_bytes()).unwrap();
        evaluate(&policy, &self.request, &self.snapshot)
    }

    fn account(&mut self, id: &str) -> &mut PlanAccount {
        (self.snapshot.accounts.iter_mut())
            .find(|account| account.id == id)
            .unwrap()
    }

    fn used(&mut self, id: &str, weekly: f64, five_hour: f64) {
        let account = self.account(id);
        account.reading = Some(reading(account.client, NOW, weekly, five_hour));
    }

    /// The weekly window of an account's reading.
    fn week(&mut self, id: &str) -> &mut AccountLimitWindow {
        &mut self.account(id).reading.as_mut().unwrap().windows[0]
    }

    fn profiles(&mut self, client: AccountClient) -> impl Iterator<Item = &mut Profile> {
        (self.snapshot.profiles.iter_mut()).filter(move |profile| profile.client == client)
    }

    fn rule(&mut self, id: &str, rule: Value) {
        self.policy["account_rules"][id] = rule;
    }

    fn table(&mut self, kind: &str, options: Value) {
        self.policy["kinds"][kind] = options;
    }

    /// The policy's own overflow list, each account up to 80% of its week.
    fn maxima(&mut self, ids: &[&str]) {
        let entry = |id| json!({"account_id": id, "window": "seven_day", "max_used_pct": 80});
        self.policy["projects"][PROJECT]["overflow"] = ids.iter().map(entry).collect();
    }

    fn hold(&mut self, ids: &[&str]) {
        for id in ids {
            self.account(id).hold_until = Some(NOW + HOUR);
        }
    }

    /// Weekly use some hours ago, in the same window.
    fn history(&mut self, id: &str, samples: &[(i64, f64)]) {
        let account = self.account(id);
        account.history = samples
            .iter()
            .map(|(hours, used)| reading(account.client, NOW - hours * HOUR, *used, 10.0))
            .collect();
    }

    fn overflow(&mut self, id: &str) {
        self.snapshot
            .accounts
            .push(account(id, AccountClient::Codex, Pool::Overflow));
    }

    fn starts(&mut self, id: &str, minutes_ago: &[i64]) {
        self.account(id).starts = minutes_ago
            .iter()
            .map(|minutes| RecentStart {
                at: NOW - minutes * MINUTE,
                pending: false,
            })
            .collect();
    }

    fn pause(&mut self, client: &str, model: &str) {
        self.policy["paused_models"] = json!([{
            "client": client, "model": model, "since": "2026-12-01T00:00:00Z",
            "reason_code": "operator_hold",
        }]);
    }

    fn review(&mut self, authors: &[&[TaskVendor]]) -> &mut Review {
        self.snapshot.review.insert(Review {
            refusal: None,
            independence: TaskIndependence::Vendor,
            assignments: authors.iter().map(|vendors| work(vendors)).collect(),
            reviewer: holder(REVIEWER),
            same_maker: None,
            excluded_makers: Vec::new(),
        })
    }
}

/// An option as the policy file writes it.
fn option(client: &str, model: &str, tier: u32, effort: Option<&str>) -> Value {
    json!({"client": client, "model": model, "tier": tier, "effort": effort})
}

fn approval(reviewer: TaskVendor, author: TaskVendor) -> Option<TaskSameMaker> {
    Some(TaskSameMaker {
        id: TASK.into(),
        task_id: TASK.into(),
        reviewer_vendors: vec![reviewer],
        author_vendors: vec![author],
        pool: Vec::new(),
        why: "Nobody else is available".into(),
        by: TaskActor::Owner,
        at: timestamp(NOW),
    })
}

fn holder(role: &str) -> TaskHolder {
    TaskHolder::Role {
        role_id: role.into(),
    }
}

/// One work assignment. Its only generation ran models of these makers.
fn work(vendors: &[TaskVendor]) -> TaskAssignment {
    TaskAssignment {
        id: TASK.into(),
        task_id: TASK.into(),
        parent_id: None,
        holder: holder(AUTHOR),
        purpose: TaskPurpose::Work,
        attempt: 1,
        by: TaskActor::Core,
        note: None,
        subject: None,
        continues: None,
        same_maker_id: None,
        state: TaskAssignmentState::Ended,
        end: None,
        worker_ended: None,
        worker_warning: None,
        generations: (!vendors.is_empty())
            .then(|| TaskGeneration {
                terminal_id: TASK.into(),
                generation: 1,
                client: AccountClient::Codex,
                model: None,
                vendors: vendors.to_vec(),
                started_at: timestamp(NOW),
                ended_at: None,
            })
            .into_iter()
            .collect(),
        started_at: timestamp(NOW),
    }
}

fn outcome(decision: &Decision) -> String {
    match &decision.outcome {
        Outcome::Selected(pick) => format!("{} {}", pick.tuple.model, label(&pick.account_id)),
        Outcome::Refused { code, .. } => format!("refused {code}"),
    }
}

fn session(decision: &Decision) -> Option<SessionUse> {
    match &decision.outcome {
        Outcome::Selected(pick) => Some(pick.session),
        Outcome::Refused { .. } => None,
    }
}

fn retry_at(decision: &Decision) -> Option<i64> {
    match decision.outcome {
        Outcome::Refused { retry_at, .. } => retry_at,
        Outcome::Selected(_) => panic!("expected a refusal, got {}", outcome(decision)),
    }
}

fn blockers(decision: &Decision, model: &str, account: &str) -> Vec<Blocker> {
    decision
        .candidates
        .iter()
        .find(|item| item.tuple.model == model && item.account_id.as_deref() == Some(account))
        .unwrap_or_else(|| panic!("{model} on {account} was not considered"))
        .blockers
        .clone()
}

fn reasons(decision: &Decision, model: &str, account: &str) -> Vec<&'static str> {
    blockers(decision, model, account)
        .into_iter()
        .map(|blocker| blocker.reason)
        .collect()
}

/// Rows of `cells => expected;`, which rustfmt leaves on one line.
macro_rules! rows {
    ($($($cell:expr),+ => $($expected:expr),+;)+) => {
        &[$(($($cell,)+ $($expected),+)),+]
    };
}

type Case = (&'static str, Kind, fn(&mut Setup), &'static str);

fn check(cases: &[Case]) {
    let mut wrong = Vec::new();
    for (name, kind, edit, expected) in cases {
        let mut setup = Setup::new(*kind);
        edit(&mut setup);
        let decision = setup.decide();
        assert_eq!(decision, setup.decide(), "{name}: not deterministic");
        if outcome(&decision) != *expected {
            wrong.push(format!("{name}: {}, not {expected}", outcome(&decision)));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

// Policy.

#[derive(Deserialize)]
struct PolicyCases {
    valid: Vec<PolicyCase>,
    invalid: Vec<PolicyCase>,
}

#[derive(Deserialize)]
struct PolicyCase {
    name: String,
    #[serde(default)]
    set: Map<String, Value>,
    #[serde(default)]
    remove: Vec<String>,
    raw: Option<String>,
    #[serde(default)]
    same_revision: bool,
    #[serde(default)]
    field: String,
    #[serde(default)]
    reason: String,
}

impl PolicyCase {
    fn document(&self) -> String {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        let mut document: Value = serde_json::from_str(RELEASE).unwrap();
        let parent = |pointer: &str| {
            let (parent, member) = pointer.rsplit_once('/').unwrap();
            (parent.to_owned(), member.to_owned())
        };
        for (pointer, value) in &self.set {
            let (parent, member) = parent(pointer);
            match document.pointer_mut(&parent).unwrap() {
                Value::Array(items) => items[member.parse::<usize>().unwrap()] = value.clone(),
                Value::Object(fields) => {
                    fields.insert(member, value.clone());
                }
                other => panic!("{}: {pointer} is inside {other}", self.name),
            }
        }
        for pointer in &self.remove {
            let (parent, member) = parent(pointer);
            document
                .pointer_mut(&parent)
                .and_then(Value::as_object_mut)
                .and_then(|fields| fields.remove(&member))
                .unwrap();
        }
        document.to_string()
    }
}

#[test]
fn policy_fixtures_give_a_revision_or_the_field_and_reason() {
    let cases: PolicyCases = serde_json::from_str(FIXTURES).unwrap();
    let release = ActivePolicy::release();
    assert_eq!(release.revision().policy.len(), 64);
    assert_eq!(release.revision().engine, ENGINE_VERSION);
    for case in &cases.valid {
        let policy = ActivePolicy::parse(case.document().as_bytes())
            .unwrap_or_else(|error| panic!("{}: {error}", case.name));
        assert_eq!(
            policy.revision() == release.revision(),
            case.same_revision,
            "{}",
            case.name
        );
    }
    for case in &cases.invalid {
        let error = ActivePolicy::parse(case.document().as_bytes()).expect_err(&case.name);
        assert_eq!(
            (error.pointer.as_str(), error.reason),
            (case.field.as_str(), case.reason.as_str()),
            "{}",
            case.name
        );
    }
}

#[test]
fn a_policy_is_bounded_and_keeps_pause_times_in_utc() {
    let padded = |size: usize| format!("{RELEASE}{}", " ".repeat(size - RELEASE.len()));
    assert!(ActivePolicy::parse(padded(MAX_POLICY_BYTES).as_bytes()).is_ok());
    let error = ActivePolicy::parse(padded(MAX_POLICY_BYTES + 1).as_bytes()).unwrap_err();
    assert_eq!(error.reason, "too_large");

    let mut setup = Setup::new(Kind::Review);
    setup.pause("codex", SOL);
    setup.policy["paused_models"][0]["since"] = json!("2026-12-18T02:00:00+02:00");
    let policy = ActivePolicy::parse(setup.policy.to_string().as_bytes()).unwrap();
    assert_eq!(policy.paused_models[0].since, "2026-12-18T00:00:00.000Z");
}

#[test]
fn the_release_policy_lists_only_what_the_adapters_can_start() {
    // The other clients' models come from the vendor, so only Claude's can be checked here.
    let claude: Vec<_> = include_str!("../accounts/model_catalog/claude-subscription.txt")
        .lines()
        .collect();
    let policy = ActivePolicy::release();
    for (kind, options) in &policy.kinds {
        for option in options {
            assert!(
                option.client != AccountClient::ClaudeCode
                    || claude.contains(&option.model.as_str()),
                "{kind:?} {}",
                option.model
            );
            let definition = option.client.definition();
            assert!(definition.launch_available, "{kind:?} {}", option.model);
            assert!(
                option.effort.is_none_or(|effort| definition
                    .capabilities
                    .effort_options
                    .contains(&effort.name())),
                "{kind:?} {}",
                option.model
            );
            let hosted_claude =
                option.client == AccountClient::Antigravity && option.model.starts_with("claude-");
            let codex_bulk = option.client == AccountClient::Codex
                && matches!(kind, Kind::Implementation | Kind::Research);
            assert_eq!(
                option.while_lasts,
                hosted_claude || codex_bulk,
                "{kind:?} {}",
                option.model
            );
        }
        if matches!(kind, Kind::Standing | Kind::Client) {
            assert!(
                options
                    .iter()
                    .all(|option| option.client == AccountClient::ClaudeCode)
            );
        }
    }
}

fn managed_plan(allowed: &[&str], overflow: &[&str]) -> AccountPlan {
    AccountPlan {
        auto_move: false,
        allowed: allowed
            .iter()
            .map(|id| AccountPlanEntry {
                account: AccountProjectEntry {
                    account_id: (*id).into(),
                    client: None,
                    spend_cap: None,
                },
                limit_share_percent: None,
                five_hour_share_percent: None,
            })
            .collect(),
        overflow: overflow
            .iter()
            .map(|id| AccountOverflowEntry {
                account_id: (*id).into(),
                client: None,
                maximum: None,
            })
            .collect(),
    }
}

fn save_plan(fixture: &Fixture, revision: i64, plan: AccountPlan) {
    let store = fixture.service.store_handle().unwrap();
    store
        .lock()
        .unwrap()
        .replace_account_plan(PROJECT, revision, plan)
        .unwrap();
}

fn execute(fixture: &Fixture, sql: &str) {
    fixture.with(|store| store.connection().execute_batch(sql).unwrap());
}

fn add_account(fixture: &Fixture, id: &'static str, client: AccountClient, weekly: f64, five: f64) {
    let mut spec = AccountSpec::new(id, client, 1);
    if client == AccountClient::Codex {
        spec.sign_in.method = Some("chatgpt".into());
    }
    spec.reading = Some(reading(client, NOW, weekly, five));
    fixture.account(spec);
}

/// Event: the person signs the client in with a key, and the account stays marked as a subscription
/// without extra charges.
#[test]
fn an_account_signed_in_with_a_key_is_never_free_of_extra_charges() {
    let fixture = Fixture::new();
    for (id, client, plan, keys) in [
        (
            CLAUDE_1,
            AccountClient::ClaudeCode,
            "claude.ai",
            &["api_key", "api_key_helper", "third_party"][..],
        ),
        (
            CODEX_1,
            AccountClient::Codex,
            "chatgpt",
            &["apiKey", "amazonBedrock"],
        ),
    ] {
        add_account(&fixture, id, client, 10.0, 10.0);
        let charges = |method: &str| {
            execute(
                &fixture,
                &format!(
                    "UPDATE accounts SET sign_in = json_set(sign_in, '$.method', '{method}')
                     WHERE id = '{id}'"
                ),
            );
            let row = fixture.with(|store| store.account(id)).unwrap().unwrap();
            let refused = crate::accounts::moves::metered_refusal(&row).is_some();
            assert_eq!(row.account.is_metered(), refused, "{method}");
            refused
        };
        assert!(!charges(plan), "{plan}");
        for key in keys {
            assert!(charges(key), "{key}");
        }
    }
}

/// A rule of an account that went away stops the picks, and the pause stays on the screen.
#[test]
fn the_screens_read_a_pause_from_every_file_that_parses() {
    let fixture = Fixture::new();
    let config = fixture.service.platform.paths.dirs().config.clone();
    std::fs::create_dir_all(&config).unwrap();
    assert!(paused_projects(&config).is_empty());
    let mut document: Value = serde_json::from_str(RELEASE).unwrap();
    document["projects"][PROJECT] = json!({"paused": true});
    document["projects"][TASK] = json!({"paused": false});
    document["account_rules"][CODEX_1] = json!({"reserve_pct": 5});
    std::fs::write(config.join(POLICY_FILE), document.to_string()).unwrap();
    assert!(fixture.with(|store| load(&config, store)).is_err());
    assert!(
        paused_projects(&config)
            .into_iter()
            .eq([PROJECT.to_owned()])
    );
    std::fs::write(config.join(POLICY_FILE), "{").unwrap();
    assert!(paused_projects(&config).is_empty());
}

#[test]
fn the_policy_file_replaces_the_release_only_when_it_is_valid_and_resolves() {
    let fixture = Fixture::new();
    let config = fixture.service.platform.paths.dirs().config.clone();
    std::fs::create_dir_all(&config).unwrap();
    let load = |edit: &dyn Fn(&mut Value)| {
        let mut document: Value = serde_json::from_str(RELEASE).unwrap();
        edit(&mut document);
        std::fs::write(config.join(POLICY_FILE), document.to_string()).unwrap();
        fixture
            .with(|store| load(&config, store))
            .map_err(|error| (error.pointer, error.reason))
    };
    let release = fixture.with(|store| super::load(&config, store)).unwrap();
    assert_eq!(release, ActivePolicy::release());

    assert_eq!(
        load(&|policy| policy["version"] = json!(3)),
        Err(("/version".into(), "unknown_version"))
    );
    let rule = |policy: &mut Value| policy["account_rules"][CODEX_1] = json!({"reserve_pct": 5});
    let unknown = |pointer: String| Err((pointer, "unknown_reference"));
    assert_eq!(load(&rule), unknown(format!("/account_rules/{CODEX_1}")));
    add_account(&fixture, CODEX_1, AccountClient::Codex, 10.0, 10.0);
    assert_eq!(load(&rule).unwrap().account_rule(CODEX_1).reserve_pct, 5);
    assert_eq!(load(&rule).unwrap().account_rule(CODEX_2).burst_max, 8);

    let project = |policy: &mut Value| {
        policy["projects"][PROJECT]["overflow"] =
            json!([{"account_id": CODEX_1, "window": "seven_day", "max_used_pct": 80}]);
    };
    assert_eq!(load(&project), unknown(format!("/projects/{PROJECT}")));
    fixture.project(PROJECT, 0, false);
    assert_eq!(
        load(&project),
        unknown(format!("/projects/{PROJECT}/overflow/0/account_id"))
    );
    save_plan(&fixture, 0, managed_plan(&[], &[CODEX_1]));
    assert!(load(&project).is_ok());

    // Removing the account later does not switch every project's picks off.
    execute(&fixture, "UPDATE accounts SET removed_at = 5");
    assert!(load(&rule).is_ok());
}

// Order, filters and gates.

#[test]
fn options_go_by_kind_order_then_plan_order() {
    use AccountClient::{Antigravity, ClaudeCode, Codex};
    use Kind::{Critical, Design, Helper, Implementation, Research, Routine};
    check(rows! {
        "the first row", Implementation, |_| {} => SOL_1;
        "plan order breaks a tie", Implementation,
            |s| s.snapshot.accounts.swap(2, 3) => SOL_2;
        "a held account leaves the tie to the other", Implementation,
            |s| s.hold(&[CODEX_1]) => SOL_2;
        "an expired hold does not count", Implementation,
            |s| s.account(CODEX_1).hold_until = Some(NOW) => SOL_1;
        "no account left for the row", Implementation,
            |s| s.hold(&[CODEX_1, CODEX_2]) => NEON;
        "an account that cannot be used", Implementation,
            |s| s.account(CODEX_1).unavailable = Some("signed_out") => SOL_2;
        "a paused model", Implementation, |s| s.pause("codex", SOL) => NEON;
        "a pause of the same model in another client", Implementation,
            |s| s.pause("open_code2", SOL) => SOL_1;
        "a pause of this project", Implementation, |s| {
            s.pause("codex", SOL); let pauses = s.policy["paused_models"].take();
            s.policy["paused_models"] = json!([]);
            s.policy["projects"][PROJECT]["paused_models"] = pauses;
        } => NEON;
        "a pause of another project", Implementation, |s| {
            s.pause("codex", SOL); let pauses = s.policy["paused_models"].take();
            s.policy["paused_models"] = json!([]);
            s.policy["projects"][TASK]["paused_models"] = pauses;
        } => SOL_1;
        "a paused project", Implementation,
            |s| s.policy["projects"][PROJECT]["paused"] = json!(true) => "refused project_paused";
        "a project's own table", Implementation, |s| {
            let options = json!([option("claude_code", OPUS, 4, Some("high"))]);
            s.policy["projects"][PROJECT]["kinds"]["implementation"] = options;
        } => "claude-opus-5-5 claude-1";
        "a client that is not installed", Implementation,
            |s| s.profiles(Codex).for_each(|item| item.installed = false) => NEON;
        "a model without a profile here", Implementation,
            |s| s.snapshot.profiles.retain(|item| item.model != SOL) => NEON;
        "an effort the exact model does not take", Implementation,
            |s| s.profiles(Codex).for_each(|item| item.efforts = vec![Effort::Max]) => NEON;
        "a needed capability", Implementation, |s| {
            s.request.needs.insert(Need::OutsideWorktree);
            s.profiles(Codex).for_each(|item| item.lose(Need::OutsideWorktree));
        } => NEON;
        "design needs vision", Design,
            |s| s.profiles(ClaudeCode).for_each(|item| item.lose(Need::Vision)) => SOL_1;
        "an image needs vision", Implementation, |s| {
            s.request.image_attachments = true;
            s.profiles(Codex).for_each(|item| item.lose(Need::Vision));
            s.profiles(Antigravity).for_each(|item| item.lose(Need::Vision));
        } => "claude-sonnet-5-5 claude-1";
        "vision of the exact model", Implementation, |s| {
            s.request.needs.insert(Need::Vision); s.hold(&[CODEX_1, CODEX_2]);
            let mut neon = s.profiles(Antigravity).filter(|item| item.model == NEON_XHIGH);
            neon.next().unwrap().lose(Need::Vision);
        } => "claude-opus-5-5-high agy-1";
        "high risk skips the rows that exclude it", Research, |s| {
            s.request.risk = Some(Risk::High); s.hold(&[AGY_1]);
        } => "claude-sonnet-5-5 claude-1";
        "high risk needs high effort, so the fallback table is asked", Helper,
            |s| s.request.risk = Some(Risk::High) => "claude-opus-5-5 claude-1";
        "an unavailable table does not open the fallback", Helper,
            |s| s.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]) => REFUSED;
        "Fable is off unless the owner allows it", Routine, |s| {
            s.hold(&[CODEX_1, CODEX_2]); s.pause("claude_code", SONNET);
        } => REFUSED;
        "Fable when allowed", Routine, |s| {
            s.hold(&[CODEX_1, CODEX_2]); s.pause("claude_code", SONNET);
            s.policy["owner"]["allow_fable"] = json!(true);
        } => "claude-fable-5-2 claude-1";
        "the stricter effort ceiling of a client", Implementation,
            |s| s.policy["owner"]["effort_by_client"] = json!({"codex": "medium"}) => NEON;
        "an effort in the model id meets the ceiling", Implementation, |s| {
            s.policy["owner"]["effort_ceiling"] = json!("high"); s.hold(&[CODEX_1, CODEX_2]);
        } => "claude-opus-5-5-high agy-1";
        "Fable's own effort ceiling", Critical, |s| {
            s.policy["owner"]["allow_fable"] = json!(true);
            s.policy["owner"]["fable_effort_ceiling"] = json!("medium");
            s.pause("claude_code", OPUS);
        } => SOL_1;
    });
}

#[test]
fn a_fixed_effort_option_gets_a_pinned_effort_within_the_bounds() {
    for (risk, ceiling, expected) in [
        (Risk::Medium, "xhigh", Some(Effort::Medium)),
        (Risk::Medium, "low", Some(Effort::Low)),
        (Risk::High, "xhigh", Some(Effort::High)),
        (Risk::High, "medium", None),
    ] {
        let mut setup = Setup::new(Kind::Client);
        setup.table("client", json!([option("claude_code", OPUS, 4, None)]));
        setup.policy["fallback_kind"] = json!("client");
        setup.policy["owner"]["effort_ceiling"] = json!(ceiling);
        setup.request.risk = Some(risk);
        let pinned = match setup.decide().outcome {
            Outcome::Selected(pick) => pick.launch_effort,
            Outcome::Refused { .. } => None,
        };
        assert_eq!(pinned, expected, "{risk:?} under {ceiling}");
    }
    // An id that encodes its effort takes no flag.
    let mut setup = Setup::new(Kind::Implementation);
    setup.hold(&[CODEX_1, CODEX_2]);
    let decision = setup.decide();
    let chosen = decision.candidates.iter().find(|item| item.eligible());
    let chosen = chosen.unwrap();
    assert_eq!(
        (chosen.effort, chosen.launch_effort),
        (Some(Effort::Xhigh), None)
    );
}

fn gate(kind: LimitGateKind, state: LimitGateState, reset: Option<i64>) -> AccountPlanGate {
    AccountPlanGate {
        kind,
        limit_percent: Some(50),
        gate: AccountLimitGate {
            state,
            percent: Some(50),
            window: reset.map(|_| "seven_day".into()),
            resets_at: reset.map(timestamp),
        },
        vendor_percent: None,
    }
}

#[test]
fn quota_reserve_and_burst_limits_hold_at_their_boundaries() {
    use Kind::{Critical, Implementation};
    check(rows! {
        "room at 90%", Implementation, |s| s.used(CODEX_1, 90.0, 10.0) => SOL_1;
        "no room above 90%", Implementation, |s| s.used(CODEX_1, 90.1, 10.0) => SOL_2;
        "no room in the short window", Implementation, |s| s.used(CODEX_1, 10.0, 90.1) => SOL_2;
        "high risk under 90%", Implementation, |s| {
            s.request.risk = Some(Risk::High); s.used(CODEX_1, 89.9, 10.0);
        } => SOL_1;
        "high risk at 90%", Implementation, |s| {
            s.request.risk = Some(Risk::High); s.used(CODEX_1, 90.0, 10.0);
        } => SOL_2;
        "critical work is high risk by default", Critical,
            |s| s.used(CLAUDE_1, 90.0, 10.0) => "claude-opus-5-5 claude-2";
        "a stale reading", Implementation, |s| {
            let old = reading(AccountClient::Codex, NOW - 300_001, 10.0, 10.0);
            s.account(CODEX_1).reading = Some(old);
        } => SOL_2;
        "no reading", Implementation, |s| s.account(CODEX_1).reading = None => SOL_2;
        "a window without a percentage", Implementation,
            |s| s.week(CODEX_1).used_percent = None => SOL_2;
        "a window that has reset since the reading", Implementation,
            |s| s.week(CODEX_1).resets_at = Some(timestamp(NOW - 1)) => SOL_2;
        "below the reserve", Implementation, |s| {
            s.rule(CODEX_1, json!({"reserve_pct": 20}));
            s.used(CODEX_1, 79.9, 10.0);
        } => SOL_1;
        "at the reserve", Implementation, |s| {
            s.rule(CODEX_1, json!({"reserve_pct": 20}));
            s.used(CODEX_1, 80.0, 10.0);
        } => SOL_2;
        "new worker room below the reserve", Implementation, |s| {
            s.rule(CODEX_1, json!({"reserve_pct": 20, "new_worker_room_pct": 10}));
            s.used(CODEX_1, 70.0, 10.0);
        } => SOL_1;
        "inside the new worker room", Implementation, |s| {
            s.rule(CODEX_1, json!({"reserve_pct": 20, "new_worker_room_pct": 10}));
            s.used(CODEX_1, 70.1, 10.0);
        } => SOL_2;
        "a resumed session does not need new worker room", Implementation, |s| {
            s.rule(CODEX_1, json!({"reserve_pct": 20, "new_worker_room_pct": 10}));
            s.used(CODEX_1, 70.1, 10.0);
            s.request.intent = Intent::Continue(prior(sol(), 4, CODEX_1));
        } => SOL_1;
        "seven starts in twenty minutes", Implementation, |s| s.starts(CODEX_1, &[1; 7]) => SOL_1;
        "eight starts in twenty minutes", Implementation, |s| s.starts(CODEX_1, &[1; 8]) => SOL_2;
        "the oldest start leaves the window", Implementation,
            |s| s.starts(CODEX_1, &[20, 1, 1, 1, 1, 1, 1, 1]) => SOL_1;
        "an old pending admission still counts", Implementation, |s| {
            s.starts(CODEX_1, &[45, 1, 1, 1, 1, 1, 1, 1]);
            s.account(CODEX_1).starts[0].pending = true;
        } => SOL_2;
        "a configured cap", Implementation, |s| {
            s.rule(CODEX_1, json!({"burst_max": 1})); s.starts(CODEX_1, &[1]);
        } => SOL_2;
        "a warm continuation takes no slot", Implementation, |s| {
            s.starts(CODEX_1, &[1; 8]);
            s.request.intent = Intent::Continue(prior(sol(), 4, CODEX_1));
        } => SOL_1;
    });
    for kind in [
        LimitGateKind::Ceiling,
        LimitGateKind::ProjectShare,
        LimitGateKind::FiveHourShare,
        LimitGateKind::VendorLimit,
        LimitGateKind::OverflowMaximum,
    ] {
        for (state, reset, lifts) in [
            (LimitGateState::At, Some(WEEK_RESET), Lifts::At(WEEK_RESET)),
            (LimitGateState::At, None, Lifts::Never),
            (LimitGateState::Unknown, None, Lifts::Unknown),
        ] {
            let mut setup = Setup::new(Implementation);
            setup.account(CODEX_1).gates = vec![gate(kind, state, reset)];
            let decision = setup.decide();
            assert_eq!(outcome(&decision), SOL_2, "{kind:?} {state:?}");
            assert_eq!(blockers(&decision, SOL, CODEX_1)[0].lifts, lifts);
        }
        let mut setup = Setup::new(Implementation);
        setup.account(CODEX_1).gates = vec![gate(kind, LimitGateState::Under, None)];
        assert_eq!(outcome(&setup.decide()), SOL_1, "{kind:?} under");
    }
}

/// Qwen Code has no probe: its gates stay open without a reading, and a routed start does not.
#[test]
fn a_qwen_start_needs_a_qualified_reading() {
    let mut setup = Setup::new(Kind::Implementation);
    let options = json!([option("qwen_code", "qwen4-max", 3, Some("high"))]);
    setup.table("implementation", options);
    setup.snapshot.accounts = vec![account(QWEN_1, AccountClient::QwenCode, Pool::Primary)];
    assert_eq!(outcome(&setup.decide()), "qwen4-max qwen-1");
    setup.account(QWEN_1).reading = None;
    setup.account(QWEN_1).gates =
        vec![gate(LimitGateKind::VendorLimit, LimitGateState::None, None)];
    let decision = setup.decide();
    assert_eq!(outcome(&decision), REFUSED);
    assert_eq!(reasons(&decision, "qwen4-max", QWEN_1), ["limits_unknown"]);
    assert_eq!(retry_at(&decision), None);
}

#[test]
fn overflow_opens_after_the_primary_pool_and_up_to_its_maximum() {
    use Kind::Implementation;
    fn exhausted(setup: &mut Setup) {
        setup.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]);
        setup.overflow(CODEX_3);
        setup.maxima(&[CODEX_3]);
    }
    const OVERFLOW: &str = "gpt-6.2-sol codex-3";
    check(rows! {
        "a later primary row before the first overflow row", Implementation, |s| {
            exhausted(s); s.account(CLAUDE_2).hold_until = None;
        } => "claude-sonnet-5-5 claude-2";
        "an exhausted primary pool", Implementation, exhausted => OVERFLOW;
        "use at the maximum", Implementation, |s| {
            exhausted(s); s.used(CODEX_3, 80.0, 10.0);
        } => OVERFLOW;
        "use above the maximum", Implementation, |s| {
            exhausted(s); s.used(CODEX_3, 80.1, 10.0);
        } => REFUSED;
        "a window the reading does not have", Implementation, |s| {
            exhausted(s);
            s.policy["projects"][PROJECT]["overflow"][0]["window"] = json!("monthly");
        } => REFUSED;
        "an empty list closes the overflow", Implementation, |s| {
            exhausted(s); s.policy["projects"][PROJECT]["overflow"] = json!([]);
        } => REFUSED;
        "without a list the plan's own overflow counts", Implementation, |s| {
            exhausted(s); s.policy["projects"] = json!({});
        } => OVERFLOW;
        "the policy orders the overflow accounts", Implementation, |s| {
            exhausted(s); s.overflow(CODEX_4); s.maxima(&[CODEX_4, CODEX_3]);
        } => "gpt-6.2-sol codex-4";
    });
}

#[test]
fn a_refusal_names_the_time_only_when_every_obstacle_has_one() {
    type Refusal = (&'static str, fn(&mut Setup), Option<i64>);
    let cases: &[Refusal] = rows! {
        "the first hold to end; the Fable rows never pass and do not count",
            |s| s.account(CLAUDE_2).hold_until = Some(NOW + 30 * MINUTE) => Some(NOW + 30 * MINUTE);
        "the last obstacle of an account", |s| s.used(CLAUDE_2, 95.0, 95.0) => Some(NOW + HOUR);
        "both accounts wait for their week", |s| {
            s.used(CLAUDE_1, 95.0, 95.0); s.used(CLAUDE_2, 95.0, 95.0);
        } => Some(WEEK_RESET);
        "an unknown reading could clear at any time",
            |s| s.account(CLAUDE_2).reading = None => None;
        "a signed-out account waits for a person",
            |s| s.account(CLAUDE_2).unavailable = Some("signed_out") => Some(NOW + HOUR);
        "the next start slot", |s| {
            s.account(CLAUDE_2).hold_until = None; s.starts(CLAUDE_2, &[15, 1, 1, 1, 1, 1, 1, 1]);
        } => Some(NOW + 5 * MINUTE);
        "a cap lowered below the starts waits for more of them", |s| {
            s.rule(CLAUDE_2, json!({"burst_max": 2}));
            s.account(CLAUDE_2).hold_until = None; s.starts(CLAUDE_2, &[15, 10, 5]);
        } => Some(NOW + 10 * MINUTE);
    };
    for (name, edit, expected) in cases {
        let mut setup = Setup::new(Kind::Standing);
        setup.hold(&[CLAUDE_1, CLAUDE_2]);
        edit(&mut setup);
        assert_eq!(retry_at(&setup.decide()), *expected, "{name}");
    }
}

// Preferences.

#[test]
fn a_while_lasts_row_waits_only_when_every_account_runs_out_of_its_week() {
    use Kind::Implementation;
    // From 22% to 40% in six hours: the 50% left to new starts last 16 h 40 min of the 72 hours.
    fn fast(setup: &mut Setup, id: &str) {
        setup.used(id, 40.0, 10.0);
        setup.history(id, &[(6, 22.0)]);
    }
    const KEPT: &str = SOL_1;
    const DEMOTED: &str = NEON;
    check(rows! {
        "every account runs out", Implementation, |s| {
            fast(s, CODEX_1); fast(s, CODEX_2);
        } => DEMOTED;
        "one account lasts", Implementation, |s| {
            fast(s, CODEX_1); s.used(CODEX_2, 40.0, 10.0); s.history(CODEX_2, &[(6, 39.0)]);
        } => KEPT;
        "one account has no history", Implementation, |s| fast(s, CODEX_1) => KEPT;
        "an account that cannot start the row does not count", Implementation, |s| {
            fast(s, CODEX_1); s.hold(&[CODEX_2]);
        } => DEMOTED;
        "no use in the last hours", Implementation, |s| {
            fast(s, CODEX_1); s.used(CODEX_2, 40.0, 10.0); s.history(CODEX_2, &[(6, 40.0)]);
        } => KEPT;
        "history shorter than six hours", Implementation, |s| {
            fast(s, CODEX_1); fast(s, CODEX_2); s.history(CODEX_2, &[(5, 22.0)]);
        } => KEPT;
        "nothing read near the start of the six hours", Implementation, |s| {
            fast(s, CODEX_1); fast(s, CODEX_2); s.history(CODEX_2, &[(9, 1.0)]);
        } => KEPT;
        "samples of the week before", Implementation, |s| {
            fast(s, CODEX_1); fast(s, CODEX_2);
            let history = &mut s.account(CODEX_2).history;
            history[0].windows[0].resets_at = Some(timestamp(NOW - HOUR));
        } => KEPT;
        "a week without a known reset", Implementation, |s| {
            fast(s, CODEX_1); fast(s, CODEX_2); let account = s.account(CODEX_2);
            account.reading.as_mut().unwrap().windows[0].resets_at = None;
        } => KEPT;
        "the ceiling is the stop", Implementation, |s| {
            s.hold(&[CODEX_2]); s.used(CODEX_1, 40.0, 10.0); s.history(CODEX_1, &[(6, 37.0)]);
            s.account(CODEX_1).ceiling = Some(60);
        } => DEMOTED;
        "the same pace without the ceiling", Implementation, |s| {
            s.hold(&[CODEX_2]); s.used(CODEX_1, 40.0, 10.0); s.history(CODEX_1, &[(6, 37.0)]);
        } => KEPT;
        "the reserve is the stop", Implementation, |s| {
            s.hold(&[CODEX_2]); s.used(CODEX_1, 40.0, 10.0); s.history(CODEX_1, &[(6, 37.0)]);
            s.rule(CODEX_1, json!({"reserve_pct": 40}));
        } => DEMOTED;
        "a demoted row still runs when it is the only one", Implementation, |s| {
            fast(s, CODEX_1); fast(s, CODEX_2); s.hold(&[CLAUDE_1, CLAUDE_2, AGY_1]);
        } => KEPT;
        "a row without the mark keeps its place", Kind::Review, |s| {
            s.review(&[&[TaskVendor::Google]]); fast(s, CODEX_1); fast(s, CODEX_2);
        } => KEPT;
    });

    let mut setup = Setup::new(Implementation);
    for id in [CODEX_1, CODEX_2, AGY_1] {
        fast(&mut setup, id);
    }
    let decision = setup.decide();
    let mut order: Vec<_> = (decision.candidates.iter())
        .map(|item| item.tuple.model.as_str())
        .collect();
    order.dedup();
    assert_eq!(
        order,
        [NEON_XHIGH, SONNET, OPUS, FABLE, SOL, "claude-opus-5-5-high"],
        "demoted rows follow in table order"
    );
    let pace = &decision
        .candidates
        .iter()
        .find(|item| item.tuple.model == SOL)
        .unwrap()
        .pace;
    assert_eq!(pace.len(), 2);
    assert_eq!(
        (pace[0].account_id.as_str(), pace[0].window.as_str()),
        (CODEX_1, "seven_day")
    );
    assert!((pace[0].percent_per_hour - 3.0).abs() < 1e-9);
    assert!((pace[0].stops_at - (NOW + 1000 * MINUTE)).abs() <= 1);
}

#[test]
fn the_last_open_claude_account_is_kept_for_the_kinds_that_stay() {
    use Kind::{Critical, Design};
    // Claude 1 went from 20% to 60% in 13 hours: the 90% of high risk is 9 h 45 min away.
    // Claude 2 is back in 72 hours.
    fn scarce(setup: &mut Setup) {
        setup.used(CLAUDE_1, 60.0, 10.0);
        setup.history(CLAUDE_1, &[(13, 20.0)]);
        setup.used(CLAUDE_2, 95.0, 10.0);
    }
    const KEPT: &str = "claude-opus-5-5 claude-1";
    const DEMOTED: &str = SOL_1;
    check(rows! {
        "the reserve", Critical, scarce => DEMOTED;
        "a kind that stays", Design, scarce => KEPT;
        "switched off", Critical, |s| {
            scarce(s); s.policy["claude_reserve"]["enabled"] = json!(false);
        } => KEPT;
        "a worker with a saved binding", Critical, |s| {
            scarce(s); s.request.intent = Intent::New { unbound_worker: false };
        } => KEPT;
        "less than twelve hours of samples", Critical, |s| {
            scarce(s); s.history(CLAUDE_1, &[(11, 20.0)]);
        } => KEPT;
        "below the weekly floor", Critical, |s| {
            scarce(s); s.used(CLAUDE_1, 49.0, 10.0); s.history(CLAUDE_1, &[(13, 1.0)]);
        } => KEPT;
        "two accounts with room", Critical, |s| {
            scarce(s); s.used(CLAUDE_2, 10.0, 10.0);
        } => KEPT;
        "the other account is held by a person, not by a quota", Critical, |s| {
            scarce(s); s.hold(&[CLAUDE_2]);
        } => KEPT;
        "the other account comes back first", Critical, |s| {
            scarce(s); s.used(CLAUDE_2, 10.0, 95.0);
        } => KEPT;
        "no other client can start", Critical, |s| {
            scarce(s); s.hold(&[CODEX_1, CODEX_2]);
        } => KEPT;
    });
    let mut setup = Setup::new(Critical);
    scarce(&mut setup);
    let decision = setup.decide();
    let kept = decision
        .candidates
        .iter()
        .find_map(|item| item.reserve.as_ref());
    let kept = kept.unwrap();
    assert_eq!(kept.pace.account_id, CLAUDE_1);
    assert_eq!(kept.next_account_id, CLAUDE_2);
    assert_eq!(kept.next_reset_at, WEEK_RESET);
    assert!((kept.pace.stops_at - (NOW + 585 * MINUTE)).abs() <= 1);
}

// Review independence.

#[test]
fn a_review_goes_to_a_maker_that_wrote_none_of_the_work() {
    use Kind::Review as Reviewing;
    use TaskVendor::{Anthropic, Google, Openai, Unknown};
    check(rows! {
        "an OpenAI author", Reviewing, |s| {
            s.review(&[&[Openai]]);
        } => "claude-opus-5-5-high agy-1";
        "OpenAI and Anthropic authors leave Google", Reviewing, |s| {
            s.review(&[&[Openai], &[Anthropic]]);
        } => NEON;
        "a model changed inside one generation counts", Reviewing, |s| {
            s.review(&[&[Openai, Anthropic]]);
        } => NEON;
        "nobody else has room", Reviewing, |s| {
            s.review(&[&[Openai], &[Anthropic]]); s.hold(&[AGY_1]);
        } => REFUSED;
        "an unknown author", Reviewing, |s| { s.review(&[&[Openai], &[Unknown]]); } => REFUSED;
        "no recorded author", Reviewing, |s| { s.review(&[&[]]); } => REFUSED;
        "makers the caller excludes come on top", Reviewing, |s| {
            s.review(&[&[Openai]]).excluded_makers = vec![Anthropic];
        } => NEON;
        "the journal's approval of the same maker", Reviewing, |s| {
            s.review(&[&[Openai]]).same_maker = approval(Openai, Openai);
        } => SOL_1;
        "an approval for another reviewer's maker", Reviewing, |s| {
            s.review(&[&[Openai]]).same_maker = approval(Anthropic, Openai);
            s.hold(&[CLAUDE_1, CLAUDE_2, AGY_1]);
        } => REFUSED;
        "an approval from before another maker joined", Reviewing, |s| {
            s.review(&[&[Openai], &[Anthropic]]).same_maker = approval(Openai, Openai);
            s.hold(&[AGY_1]);
        } => REFUSED;
        "asked without an approval, overflow has another maker", Reviewing, |s| {
            s.review(&[&[Openai], &[Anthropic]]); s.account(AGY_1).pool = Pool::Overflow;
        } => NEON;
        "a task the journal does not admit", Reviewing, |s| {
            s.review(&[&[Openai]]).refusal = Some("round_limit");
        } => "refused round_limit";
        "independence of the role alone", Reviewing, |s| {
            s.review(&[&[Openai]]).independence = TaskIndependence::Role;
        } => SOL_1;
        "a role does not review its own work", Reviewing, |s| {
            let review = s.review(&[&[Openai]]); review.independence = TaskIndependence::Role;
            review.reviewer = holder(AUTHOR);
        } => REFUSED;
        "the task's purpose decides the kind", Kind::Helper, |s| {
            s.review(&[&[Openai], &[Anthropic]]);
        } => NEON;
        "the fallback table keeps the exclusion", Reviewing, |s| {
            s.review(&[&[Anthropic]]); s.request.risk = Some(Risk::High);
            s.table("review", json!([option("codex", "gpt-6-luna", 1, Some("low"))]));
        } => SOL_1;
        "a continuation is checked against the authors of today", Reviewing, |s| {
            s.review(&[&[Openai]]); s.request.intent = Intent::Continue(prior(sol(), 4, CODEX_1));
        } => REFUSED;
        "a retry is checked as well", Reviewing, |s| {
            s.review(&[&[Openai], &[Anthropic]]);
            s.request.intent = Intent::Retry(prior(sol(), 4, CODEX_1), Failure::Env);
        } => NEON;
        "a review needs its task", Reviewing, |_| {} => "refused review_subject_required";
    });

    let mut setup = Setup::new(Reviewing);
    setup.review(&[&[Openai], &[Anthropic]]);
    let decision = setup.decide();
    assert_eq!(decision.excluded_makers, [Anthropic, Openai]);
    assert_eq!(
        reasons(&decision, "claude-opus-5-5-high", AGY_1),
        ["same_vendor"]
    );
    assert_eq!(reasons(&decision, SOL, CODEX_1), ["same_vendor"]);
    setup.review(&[&[Google, Unknown]]);
    assert_eq!(reasons(&setup.decide(), SOL, CODEX_1), ["unknown_vendor"]);
}

// Later attempts.

#[test]
fn a_continuation_keeps_its_tuple_and_prefers_its_account() {
    use SessionUse::{Move, New, Resume};
    type Continued = (
        &'static str,
        fn(&mut Setup, &mut Prior),
        &'static str,
        Option<SessionUse>,
    );
    let cases: &[Continued] = rows! {
        "its own account", |_, _| {} => SOL_2, Some(Resume);
        "another account of the tuple",
            |s, _| s.hold(&[CODEX_2]) => SOL_1, Some(Move);
        "a client without verified moves starts fresh there", |s, _| {
            s.hold(&[CODEX_2]);
            s.profiles(AccountClient::Codex).for_each(|item| item.moves_session = false);
        } => SOL_1, Some(New);
        "an unverified session starts fresh",
            |_, prior| prior.session_verified = false => SOL_2, Some(New);
        "never another model",
            |s, _| s.hold(&[CODEX_1, CODEX_2]) => REFUSED, None;
        "a verified session goes on with a paused model",
            |s, _| s.pause("codex", SOL) => SOL_2, Some(Resume);
        "a new session does not", |s, prior| {
            s.pause("codex", SOL); prior.session_verified = false;
        } => REFUSED, None;
        "its overflow account, while a primary one has room", |s, prior| {
            s.overflow(CODEX_3); prior.account_id = CODEX_3.into();
        } => "gpt-6.2-sol codex-3", Some(Resume);
        "an admitted override outside the table", |_, prior| {
            prior.tuple = tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Medium));
            prior.tier = None; prior.account_id = CLAUDE_2.into();
        } => "claude-opus-5-5 claude-2", Some(Resume);
        "the owner's model rule still applies", |_, prior| {
            prior.tuple = fable(); prior.account_id = CLAUDE_2.into();
        } => REFUSED, None;
    };
    for (name, edit, expected, used) in cases {
        let mut setup = Setup::new(Kind::Helper);
        let mut prior = prior(sol(), 4, CODEX_2);
        edit(&mut setup, &mut prior);
        setup.request.intent = Intent::Continue(prior);
        let decision = setup.decide();
        assert_eq!(outcome(&decision), *expected, "{name}");
        assert_eq!(session(&decision), *used, "{name}");
        assert_eq!(decision.kind, Kind::Implementation, "{name}");
    }
}

#[test]
fn a_retry_follows_its_typed_failure() {
    use SessionUse::{Move, New, Resume};
    type Retried = (
        &'static str,
        Failure,
        fn(&mut Setup, &mut Prior),
        &'static str,
        Option<SessionUse>,
    );
    fn stopped(setup: &mut Setup, account: &str, minutes_ago: i64) {
        setup.request.limit_stops.push(LimitStop {
            account_id: account.into(),
            window: Some("seven_day".into()),
            at: NOW - minutes_ago * MINUTE,
        });
    }
    let cases: &[Retried] = rows! {
        "a stronger tier, in table order", Failure::Model, |_, prior| {
            prior.tuple = tuple(AccountClient::ClaudeCode, SONNET, Some(Effort::High));
            prior.tier = Some(3);
        } => SOL_1, Some(New);
        "more effort at the same tier, from the fallback table", Failure::Model,
            |_, _| {} => "claude-opus-5-5 claude-1", Some(New);
        "a stronger tier goes before more effort", Failure::Model, |s, prior| {
            s.table("implementation", json!([
                option("codex", "gpt-6.1-terra", 2, Some("high")),
                option("claude_code", SONNET, 3, Some("medium")),
            ]));
            prior.tuple = tuple(AccountClient::Codex, "gpt-6.1-terra", Some(Effort::Medium));
            prior.tier = Some(2);
        } => "claude-sonnet-5-5 claude-1", Some(New);
        "nothing is stronger", Failure::Model, |_, prior| {
            prior.kind = Kind::Critical; prior.risk = Risk::High;
            prior.tuple = tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Xhigh));
        } => "refused no_stronger_option", None;
        "a stronger option without room is not the end of the table", Failure::Model, |s, prior| {
            prior.tuple = tuple(AccountClient::ClaudeCode, SONNET, Some(Effort::High));
            prior.tier = Some(3);
            s.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]);
        } => REFUSED, None;
        "findings go back to the same session", Failure::Review, |_, prior| {
            prior.tuple = opus(); prior.account_id = CLAUDE_2.into();
        } => "claude-opus-5-5 claude-2", Some(Resume);
        "a broken environment too, on its other account if need be", Failure::Env, |s, prior| {
            prior.tuple = opus(); prior.account_id = CLAUDE_2.into(); s.hold(&[CLAUDE_2]);
        } => "claude-opus-5-5 claude-1", Some(Move);
        "then the normal order", Failure::Env, |s, prior| {
            prior.tuple = opus(); prior.account_id = CLAUDE_2.into();
            s.hold(&[CLAUDE_1, CLAUDE_2]);
        } => SOL_1, Some(New);
        "a corrected brief starts a fresh session", Failure::Brief, |_, prior| {
            prior.tuple = opus(); prior.account_id = CLAUDE_2.into();
        } => "claude-opus-5-5 claude-2", Some(New);
        "a limit moves the tuple to another account", Failure::Limit,
            |_, _| {} => SOL_2, Some(Move);
        "and then follows the table, without the stopped account", Failure::Limit,
            |s, _| s.hold(&[CODEX_2]) => NEON, Some(New);
        "an account an earlier attempt stopped on stays out", Failure::Limit, |s, _| {
            stopped(s, CODEX_1, 1); stopped(s, CODEX_2, 0); s.used(CODEX_1, 95.0, 10.0);
        } => NEON, Some(New);
        "until a later reading shows room in that window", Failure::Limit, |s, _| {
            stopped(s, CODEX_1, 30); s.hold(&[CODEX_2]);
        } => SOL_1, Some(Resume);
        "no capacity blocks the model on every account",
            Failure::Capacity { at: NOW - 10 * MINUTE }, |_, _| {} => NEON, Some(New);
        "for thirty minutes", Failure::Capacity { at: NOW - 30 * MINUTE },
            |_, _| {} => SOL_1, Some(New);
        "also when the model id carries the effort",
            Failure::Capacity { at: NOW - 10 * MINUTE }, |_, prior| {
            prior.kind = Kind::Research;
            prior.tuple = tuple(AccountClient::Antigravity, "gemini-4-neon-high", None);
            prior.account_id = AGY_1.into();
        } => "gemini-4-neon-medium agy-1", Some(New);
        "a billing failure never resumes", Failure::Billing,
            |_, _| {} => SOL_1, Some(New);
        "a safety refusal stops for the lead", Failure::ContentFilter,
            |_, _| {} => "refused content_filter", None;
    };
    for (name, failure, edit, expected, used) in cases {
        let mut setup = Setup::new(Kind::Implementation);
        let mut prior = prior(sol(), 4, CODEX_1);
        edit(&mut setup, &mut prior);
        setup.request.intent = Intent::Retry(prior, *failure);
        let decision = setup.decide();
        assert_eq!(outcome(&decision), *expected, "{name}");
        assert_eq!(session(&decision), *used, "{name}");
    }

    // The block covers the effort that failed and the ones above it.
    let mut setup = Setup::new(Kind::Implementation);
    let options = ["high", "xhigh", "medium"].map(|effort| option("codex", SOL, 4, Some(effort)));
    setup.table("implementation", json!(options));
    setup.snapshot.capacity_blocks = vec![CapacityBlock {
        client: AccountClient::Codex,
        model: SOL.into(),
        effort: Some(Effort::High),
        at: NOW - 10 * MINUTE,
    }];
    let decision = setup.decide();
    assert_eq!(
        blockers(&decision, SOL, CODEX_1),
        [Blocker {
            reason: "capacity_block",
            lifts: Lifts::At(NOW + 20 * MINUTE),
        }]
    );
    let Outcome::Selected(pick) = decision.outcome else {
        panic!("the lower effort has capacity");
    };
    assert_eq!(pick.launch_effort, Some(Effort::Medium));

    // A retry keeps the task's risk and needs, and can only add to them.
    let mut setup = Setup::new(Kind::Helper);
    let mut first = prior(sol(), 4, CODEX_1);
    first.risk = Risk::High;
    first.needs.insert(Need::Web);
    setup.request.risk = Some(Risk::Low);
    setup.request.needs.insert(Need::Shell);
    setup.request.intent = Intent::Retry(first, Failure::Env);
    let decision = setup.decide();
    assert_eq!(decision.risk, Risk::High);
    assert_eq!(decision.needs, [Need::Shell, Need::Web].into());
}

#[test]
fn an_override_is_exact_and_an_exception_lifts_only_the_owner_rules() {
    type Overridden = (
        &'static str,
        Tuple,
        Option<&'static str>,
        Option<Tuple>,
        fn(&mut Setup),
        &'static str,
    );
    let medium_fable = || tuple(AccountClient::ClaudeCode, FABLE, Some(Effort::Medium));
    let cases: &[Overridden] = rows! {
        "a listed tuple", opus(), None, None, |_| {} => "claude-opus-5-5 claude-1";
        "on a named account", opus(), Some(CLAUDE_2), None, |_| {} => "claude-opus-5-5 claude-2";
        "not on another one", opus(), Some(CLAUDE_2), None,
            |s| s.hold(&[CLAUDE_2]) => REFUSED;
        "an unlisted tuple", tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Low)), None, None,
            |_| {} => "refused unlisted_tuple";
        "an unlisted tuple with the owner's word", fable(), None, Some(fable()), |s| {
            s.request.kind = Kind::Research; s.policy["owner"]["effort_ceiling"] = json!("medium");
        } => "claude-fable-5-2 claude-1";
        "the owner's word for another tuple", fable(), None, Some(opus()),
            |s| s.request.kind = Kind::Research => "refused exception_mismatch";
        "a pause outranks the exception", fable(), None, Some(fable()),
            |s| s.pause("claude_code", FABLE) => REFUSED;
        "high risk outranks the exception", medium_fable(), None, Some(medium_fable()),
            |s| s.request.risk = Some(Risk::High) => REFUSED;
        "an overflow account while a primary one has room", sol(), Some(CODEX_3), None,
            |s| s.overflow(CODEX_3) => REFUSED;
        "an overflow account while another model has room in the primary pool",
            sol(), Some(CODEX_3), None, |s| {
            s.overflow(CODEX_3); s.hold(&[CODEX_1, CODEX_2]);
        } => REFUSED;
        "an overflow account after the primary pool", sol(), Some(CODEX_3), None, |s| {
            s.overflow(CODEX_3); s.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]);
        } => "gpt-6.2-sol codex-3";
    };
    for (name, tuple, account, exception, edit, expected) in cases {
        let mut setup = Setup::new(Kind::Implementation);
        edit(&mut setup);
        setup.request.intent = Intent::Override {
            tuple: tuple.clone(),
            account_id: account.map(str::to_owned),
            exception: exception.clone().map(|tuple| Exception {
                id: TASK.into(),
                tuple,
            }),
        };
        let decision = setup.decide();
        assert_eq!(outcome(&decision), *expected, "{name}");
        assert_eq!(
            decision.exception_id.is_some(),
            exception.as_ref() == Some(tuple),
            "{name}"
        );
    }
}

// The snapshot as the store gives it.

fn inputs() -> Inputs {
    Inputs {
        project_id: PROJECT.into(),
        at: NOW,
        room_percent: Room(Some(90)),
        fresh_ms: 300_000,
        profiles: profiles(),
        billing_verified: [CLAUDE_1, CODEX_1, CODEX_2, AGY_1]
            .map(str::to_owned)
            .into(),
        holds: Vec::new(),
        capacity_blocks: Vec::new(),
        review: None,
    }
}

fn decide(fixture: &Fixture, kind: Kind, inputs: Inputs) -> Decision {
    let mut setup = Setup::new(kind);
    setup.snapshot = fixture.with(|store| Snapshot::read(store, inputs)).unwrap();
    setup.decide()
}

#[test]
fn the_weekly_and_five_hour_shares_of_the_plan_gate_a_pick() {
    type Share = (
        Option<u8>,
        Option<u8>,
        Option<u8>,
        (f64, f64),
        Option<(&'static str, i64)>,
    );
    // The weekly share, the five-hour share and the ceiling, at some weekly and five-hour use.
    let cases: &[Share] = rows! {
        Some(50), None, None, (49.9, 10.0) => None;
        Some(50), None, None, (50.0, 10.0) => Some(("share_reached", WEEK_RESET));
        None, Some(30), None, (80.0, 29.9) => None;
        None, Some(30), None, (10.0, 30.0) => Some(("share_reached", NOW + 3 * HOUR));
        None, None, Some(60), (59.9, 10.0) => None;
        None, None, Some(60), (60.0, 10.0) => Some(("ceiling_reached", WEEK_RESET));
    };
    for &(weekly_share, five_hour_share, ceiling, (weekly, five), expected) in cases {
        let fixture = Fixture::new();
        fixture.project(PROJECT, 0, false);
        add_account(&fixture, CODEX_1, AccountClient::Codex, weekly, five);
        add_account(&fixture, CODEX_2, AccountClient::Codex, 10.0, 10.0);
        if let Some(ceiling) = ceiling {
            execute(
                &fixture,
                &format!(
                    "UPDATE accounts SET limit_ceiling_percent = {ceiling} WHERE id = '{CODEX_1}'"
                ),
            );
        }
        let mut plan = managed_plan(&[CODEX_1, CODEX_2], &[]);
        plan.allowed[0].limit_share_percent = weekly_share;
        plan.allowed[0].five_hour_share_percent = five_hour_share;
        save_plan(&fixture, 0, plan);
        let decision = decide(&fixture, Kind::Implementation, inputs());
        let name = format!("{weekly_share:?} {five_hour_share:?} {ceiling:?} {weekly} {five}");
        let found = blockers(&decision, SOL, CODEX_1);
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(reason, reset)| Blocker {
                reason,
                lifts: Lifts::At(reset),
            })
            .collect();
        assert_eq!(found, expected, "{name}");
        let account = if expected.is_empty() {
            "codex-1"
        } else {
            "codex-2"
        };
        assert_eq!(outcome(&decision), format!("{SOL} {account}"), "{name}");
        assert_eq!(decision.plan_revision, 1);
    }
}

#[test]
fn the_effective_plan_is_the_project_s_own_then_the_default_and_never_every_account() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    for (id, client) in [
        (CODEX_1, AccountClient::Codex),
        (CODEX_2, AccountClient::Codex),
        (CLAUDE_1, AccountClient::ClaudeCode),
    ] {
        add_account(&fixture, id, client, 40.0, 10.0);
    }
    let pick = || outcome(&decide(&fixture, Kind::Implementation, inputs()));
    let source = || {
        fixture
            .with(|store| store.effective_account_plan(PROJECT))
            .unwrap()
            .source
    };
    assert_eq!(pick(), REFUSED);

    let mut default = managed_plan(&[CODEX_2, CLAUDE_1], &[]);
    default.allowed[0].limit_share_percent = Some(40);
    fixture
        .service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .set_default_account_plan(0, Some(default))
        .unwrap();
    assert_eq!(source(), AccountPlanSource::Legacy);
    assert_eq!(pick(), REFUSED, "the template applies only at creation");

    fixture.allow(PROJECT, CODEX_1, 0);
    assert_eq!(source(), AccountPlanSource::Legacy);
    assert_eq!(pick(), SOL_1);
    fixture.share_limit(PROJECT, Some(40));
    assert_eq!(pick(), REFUSED, "the saved share holds");

    let revision = fixture
        .with(|store| store.project_account_plan(PROJECT))
        .unwrap()
        .revision;
    let mut plan = managed_plan(&[CODEX_1], &[CODEX_2]);
    plan.overflow[0].maximum = Some(OverflowMaximum {
        window: "seven_day".into(),
        max_percent: 40,
    });
    save_plan(&fixture, revision, plan);
    assert_eq!(source(), AccountPlanSource::Project);
    assert_eq!(pick(), SOL_1);
    execute(
        &fixture,
        &format!("UPDATE accounts SET removed_at = 5 WHERE id = '{CODEX_1}'"),
    );
    assert_eq!(pick(), SOL_2, "overflow at its maximum");
    let mut held = inputs();
    held.holds = vec![Hold {
        account_id: CODEX_2.into(),
        until: NOW + HOUR,
    }];
    let decision = decide(&fixture, Kind::Implementation, held);
    assert_eq!(reasons(&decision, SOL, CODEX_1)[0], "account_removed");
    assert_eq!(reasons(&decision, SOL, CODEX_2), ["account_held"]);
    assert_eq!(retry_at(&decision), Some(NOW + HOUR));
}

#[test]
fn the_template_changes_gates_only_for_a_project_that_copies_it_at_creation() {
    use crate::{accounts::gate, store::Change};

    const NEW_PROJECT: &str = "0198c000-0000-7000-8000-0000000000a2";
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    add_account(&fixture, CODEX_1, AccountClient::Codex, 40.0, 10.0);
    let gates = |project| {
        fixture.with(|store| {
            let row = store.account(CODEX_1).unwrap().unwrap();
            gate::checks(store, &row, Some(project), NOW, 300_000).unwrap()
        })
    };
    let start_refused = |project| {
        fixture.with(|store| {
            let row = store.account(CODEX_1).unwrap().unwrap();
            gate::start_refusal(store, &row, Some(project), NOW, 300_000)
                .unwrap()
                .is_some()
        })
    };
    let before = gates(PROJECT);
    assert!(!start_refused(PROJECT));

    let mut template = managed_plan(&[CODEX_1], &[]);
    template.allowed[0].limit_share_percent = Some(30);
    let handle = fixture.service.store_handle().unwrap();
    let template = handle
        .lock()
        .unwrap()
        .set_default_account_plan(0, Some(template))
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(gates(PROJECT), before);
    assert!(!start_refused(PROJECT));

    fixture.project(NEW_PROJECT, 1, false);
    handle
        .lock()
        .unwrap()
        .apply(&[Change::SnapshotAccountPlan(NEW_PROJECT)])
        .unwrap();
    let saved = fixture
        .with(|store| store.effective_account_plan(NEW_PROJECT))
        .unwrap();
    assert_eq!(saved.source, AccountPlanSource::Project);
    assert_eq!(saved.plan, template);
    assert!(gates(NEW_PROJECT).iter().any(|check| {
        check.kind == LimitGateKind::ProjectShare && check.gate.state == LimitGateState::At
    }));
    assert!(start_refused(NEW_PROJECT));
}

#[test]
fn a_snapshot_reads_billing_starts_and_model_groups() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    add_account(&fixture, CODEX_1, AccountClient::Codex, 10.0, 10.0);
    add_account(&fixture, CODEX_2, AccountClient::Codex, 10.0, 10.0);
    add_account(&fixture, AGY_1, AccountClient::Antigravity, 10.0, 10.0);
    save_plan(&fixture, 0, managed_plan(&[CODEX_1, CODEX_2, AGY_1], &[]));
    let read = || decide(&fixture, Kind::Implementation, inputs());

    // Eight new sessions fill the cap. A resumed one, a failed spawn and an old one do not count.
    let start = |name: &str, minutes_ago: i64| {
        fixture.tab(
            name,
            PROJECT,
            None,
            "running",
            1,
            AccountClient::Codex,
            Some(CODEX_1),
            (NOW - minutes_ago * MINUTE, None),
        );
    };
    for index in 0..8 {
        start(&format!("tab-{index}"), index + 1);
    }
    assert_eq!(reasons(&read(), SOL, CODEX_1), ["burst_cap"]);
    for (index, change) in [
        "launch = json_patch(launch, '{\"adapter\":{\"binding\":{\"session_mode\":\"resume\"}}}')",
        "state = 'ended', end_reason = 'spawn_failed'",
        "started_at = 0",
    ]
    .iter()
    .enumerate()
    {
        execute(
            &fixture,
            &format!("UPDATE generations SET {change} WHERE terminal_id = 'tab-{index}'"),
        );
        assert_eq!(outcome(&read()), SOL_1, "{change}");
        start(&format!("next-{index}"), 1);
        assert_eq!(reasons(&read(), SOL, CODEX_1), ["burst_cap"], "{change}");
    }
    // Seven recent starts are left, and an old one that is still being admitted is the eighth.
    execute(
        &fixture,
        "UPDATE generations SET started_at = 0 WHERE terminal_id = 'next-0'",
    );
    assert_eq!(outcome(&read()), SOL_1);
    execute(
        &fixture,
        "UPDATE generations SET state = 'spawning' WHERE terminal_id = 'tab-2'",
    );
    assert_eq!(reasons(&read(), SOL, CODEX_1), ["burst_cap"]);

    // The account's folder is gone.
    let home = fixture
        .with(|store| store.account(CODEX_2))
        .unwrap()
        .unwrap()
        .canonical;
    std::fs::remove_dir_all(home.as_path()).unwrap();
    assert_eq!(reasons(&read(), SOL, CODEX_2), ["home_missing"]);
    std::fs::create_dir(home.as_path()).unwrap();

    // A sign-in that does not prove the subscription's route.
    execute(
        &fixture,
        &format!(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.method', 'apikey')
             WHERE id = '{CODEX_2}'"
        ),
    );
    assert_eq!(reasons(&read(), SOL, CODEX_2), ["billing_unverified"]);
    assert_eq!(outcome(&read()), NEON);
    execute(&fixture, "UPDATE accounts SET overage = 'unknown'");
    assert_eq!(reasons(&read(), NEON_XHIGH, AGY_1), ["metered"]);
    execute(&fixture, "UPDATE accounts SET overage = 'none'");

    // A used-up group stops its own models and leaves the other group's.
    let mut full = reading(AccountClient::Antigravity, NOW, 10.0, 10.0);
    full.verdict = LimitVerdict::Full;
    full.windows[2] = window("Claude and GPT models.weekly", 10_080, 100.0, WEEK_RESET);
    fixture.with(|store| {
        store
            .connection()
            .execute(
                "UPDATE account_readings SET reading = ?1 WHERE account_id = ?2",
                [serde_json::to_string(&full).unwrap(), AGY_1.to_owned()],
            )
            .unwrap()
    });
    let decision = read();
    assert_eq!(outcome(&decision), NEON);
    assert_eq!(
        reasons(&decision, "claude-opus-5-5-high", AGY_1),
        ["vendor_limit_reached", "no_room"]
    );

    // At exactly 100% with the room limit at 100%, only the vendor's own limit stops the group.
    full.windows[2] = window("Claude and GPT models.weekly", 10_080, 10.0, WEEK_RESET);
    full.windows[0] = window("Gemini Models.weekly", 10_080, 100.0, WEEK_RESET);
    full.windows[0].reached = false;
    fixture.with(|store| {
        store
            .connection()
            .execute(
                "UPDATE account_readings SET reading = ?1 WHERE account_id = ?2",
                [serde_json::to_string(&full).unwrap(), AGY_1.to_owned()],
            )
            .unwrap()
    });
    let mut roomy = inputs();
    roomy.room_percent = Room(Some(100));
    let decision = decide(&fixture, Kind::Implementation, roomy);
    assert_eq!(
        blockers(&decision, NEON_XHIGH, AGY_1),
        [Blocker {
            reason: "vendor_limit_reached",
            lifts: Lifts::At(WEEK_RESET),
        }]
    );
    assert_eq!(outcome(&decision), "claude-opus-5-5-high agy-1");
}

#[test]
fn a_review_reads_its_authors_from_the_task_journal() {
    let fixture = review_fixture();
    execute(
        &fixture,
        &format!(
            "UPDATE tasks SET head = 'aaaa';
             INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor,
               started_at, ended_at)
             VALUES ('fix', '{TASK}', '{AUTHOR}', 'work', 2, '{{\"kind\":\"core\"}}', 3, 4);
             INSERT INTO assignment_generations (assignment_id, terminal_id, generation, client,
               model, vendors, started_at)
             VALUES ('fix', 't2', 1, 'codex', '{SOL}', '[\"openai\"]', 3);"
        ),
    );
    let decision = decide(&fixture, Kind::Review, review_inputs(REVIEWER));
    assert_eq!(outcome(&decision), NEON);
    assert_eq!(
        decision.excluded_makers,
        [TaskVendor::Anthropic, TaskVendor::Openai]
    );
    let decision = decide(&fixture, Kind::Review, review_inputs(AUTHOR));
    assert_eq!(reasons(&decision, NEON_XHIGH, AGY_1), ["same_role"]);

    // An approval counts for its own task alone.
    execute(
        &fixture,
        "DELETE FROM assignment_generations WHERE terminal_id = 't1'",
    );
    let mut approved = review_inputs(REVIEWER);
    let review = approved.review.as_mut().unwrap();
    review.same_maker = approval(TaskVendor::Openai, TaskVendor::Openai);
    assert_eq!(
        outcome(&decide(&fixture, Kind::Review, approved.clone())),
        SOL_1
    );
    let review = approved.review.as_mut().unwrap();
    review.same_maker.as_mut().unwrap().task_id = PROJECT.into();
    let decision = decide(&fixture, Kind::Review, approved);
    assert_eq!(reasons(&decision, SOL, CODEX_1), ["same_vendor"]);

    fixture.project(REVIEWER, 0, false);
    let mut crossed = review_inputs(REVIEWER);
    crossed.project_id = REVIEWER.into();
    let crossed = fixture.with(|store| Snapshot::read(store, crossed));
    assert!(crossed.is_err(), "a task of another project");
}

/// A task Claude worked on, with one review round and nothing offered yet.
fn review_fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    add_account(&fixture, CODEX_1, AccountClient::Codex, 10.0, 10.0);
    add_account(&fixture, CLAUDE_1, AccountClient::ClaudeCode, 10.0, 10.0);
    add_account(&fixture, AGY_1, AccountClient::Antigravity, 10.0, 10.0);
    save_plan(&fixture, 0, managed_plan(&[CODEX_1, CLAUDE_1, AGY_1], &[]));
    execute(
        &fixture,
        &format!(
            "INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
               created_at, opened_at, updated_at, max_review_rounds)
             VALUES ('{TASK}', '{PROJECT}', 'T-1', 'Task', 'implementation', 'open', 'pm',
               '{{\"kind\":\"owner\"}}', 0, 0, 0, 1);
             INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor,
               started_at, ended_at)
             VALUES ('first', '{TASK}', '{AUTHOR}', 'work', 1, '{{\"kind\":\"core\"}}', 1, 2);
             INSERT INTO assignment_generations (assignment_id, terminal_id, generation, client,
               model, vendors, started_at)
             VALUES ('first', 't1', 1, 'claude_code', '{OPUS}', '[\"anthropic\"]', 1);"
        ),
    );
    fixture
}

/// The dispatch verified commit `aaaa`.
fn review_inputs(reviewer: &str) -> Inputs {
    let subject = TaskSubjectRef::Commit {
        head: "aaaa".into(),
    };
    let review = ReviewInput {
        task_id: TASK.into(),
        subject,
        reviewer: holder(reviewer),
        same_maker: None,
        excluded_makers: Vec::new(),
    };
    Inputs {
        review: Some(review),
        ..inputs()
    }
}

// Findings of the first review.

#[test]
fn an_unverified_billing_route_is_never_picked() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    add_account(&fixture, CODEX_1, AccountClient::Codex, 10.0, 10.0);
    add_account(&fixture, CODEX_2, AccountClient::Codex, 10.0, 10.0);
    add_account(&fixture, AGY_1, AccountClient::Antigravity, 10.0, 10.0);
    save_plan(&fixture, 0, managed_plan(&[CODEX_1, CODEX_2, AGY_1], &[]));
    let row = |id: &str| fixture.with(|store| store.account(id)).unwrap().unwrap();
    std::fs::write(
        row(CODEX_1).canonical.as_path().join("config.toml"),
        "model_provider = \"custom\"\n",
    )
    .unwrap();
    // The same check a move makes before its launch. It has no positive answer for Antigravity.
    let env = ade_platform::Environment::new();
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: true,
    };
    let cwd = tempfile::tempdir().unwrap();
    let mut inputs = inputs();
    inputs.billing_verified = [CODEX_1, CODEX_2, AGY_1]
        .into_iter()
        .filter(|id| (fixture.service).move_billing_verified(&row(id), cwd.path(), billing))
        .map(str::to_owned)
        .collect();
    let decision = decide(&fixture, Kind::Implementation, inputs);
    assert_eq!(
        (
            reasons(&decision, SOL, CODEX_1),
            reasons(&decision, NEON_XHIGH, AGY_1),
            outcome(&decision),
        ),
        (
            vec!["billing_unverified"],
            vec!["billing_unverified"],
            SOL_2.to_owned(),
        )
    );
}

#[test]
fn a_model_no_adapter_reports_is_never_picked() {
    let mut setup = Setup::new(Kind::Implementation);
    setup.policy["kinds"]["implementation"][0]["model"] = json!("gpt-6.2-soul");
    let decision = setup.decide();
    assert_eq!(outcome(&decision), NEON);
    assert_eq!(
        reasons(&decision, "gpt-6.2-soul", CODEX_1),
        ["model_unsupported"]
    );
}

#[test]
fn the_owner_s_limits_read_every_model_group() {
    let mut used = reading(AccountClient::Antigravity, NOW, 10.0, 10.0);
    used.windows[2] = window("Claude and GPT models.weekly", 10_080, 60.0, WEEK_RESET);
    let used = serde_json::to_string(&used).unwrap();
    let gated = |ceiling: Option<u8>, plan: AccountPlan| {
        let fixture = Fixture::new();
        fixture.project(PROJECT, 0, false);
        add_account(&fixture, AGY_1, AccountClient::Antigravity, 10.0, 10.0);
        fixture.with(|store| {
            let store = store.connection();
            store
                .execute("UPDATE account_readings SET reading = ?1", [&used])
                .unwrap();
            store
                .execute("UPDATE accounts SET limit_ceiling_percent = ?1", [ceiling])
                .unwrap();
        });
        save_plan(&fixture, 0, plan);
        let decision = decide(&fixture, Kind::Implementation, inputs());
        [NEON_XHIGH, HOSTED_OPUS].map(|model| reasons(&decision, model, AGY_1))
    };
    let mut share = managed_plan(&[AGY_1], &[]);
    share.allowed[0].limit_share_percent = Some(50);
    let mut overflow = managed_plan(&[], &[AGY_1]);
    overflow.overflow[0].maximum = Some(OverflowMaximum {
        window: "Gemini Models.weekly".into(),
        max_percent: 40,
    });
    let mut setup = Setup::new(Kind::Implementation);
    setup.account(AGY_1).pool = Pool::Overflow;
    setup.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2]);
    setup.policy["projects"][PROJECT]["overflow"] =
        json!([{"account_id": AGY_1, "window": "Gemini Models.weekly", "max_used_pct": 40}]);
    let decision = setup.decide();
    assert_eq!(
        [
            gated(Some(50), managed_plan(&[AGY_1], &[])),
            gated(None, share),
            gated(None, overflow),
            [NEON_XHIGH, HOSTED_OPUS].map(|model| reasons(&decision, model, AGY_1)),
        ],
        [
            [vec!["ceiling_reached"], vec!["ceiling_reached"]],
            [vec!["share_reached"], vec!["share_reached"]],
            [vec![], vec![]],
            [vec![], vec![]],
        ]
    );
}

/// The prior of a later attempt, as the first decision recorded it.
fn recorded(decision: &Decision) -> Prior {
    let Outcome::Selected(pick) = &decision.outcome else {
        panic!("expected a pick, got {}", outcome(decision));
    };
    Prior {
        kind: decision.kind,
        risk: decision.risk,
        needs: decision.needs.clone(),
        tuple: pick.tuple.clone(),
        tier: pick.tier,
        account_id: pick.account_id.clone(),
        session_verified: true,
    }
}

#[test]
fn a_later_attempt_keeps_the_effort_and_tier_it_ran_at() {
    let mut setup = Setup::new(Kind::Implementation);
    setup.policy["fallback_kind"] = json!("implementation");
    let options = [None, Some("high")].map(|effort| option("codex", SOL, 4, effort));
    setup.table("implementation", json!(options));
    let first = recorded(&setup.decide());
    let policy = setup.policy.clone();
    fn retiered(policy: &mut Value) {
        policy["kinds"]["implementation"] = json!([
            option("codex", SOL, 1, None),
            option("codex", "gpt-6-luna", 2, Some("high")),
        ]);
    }
    // A continuation after the edit keeps the tier the attempt ran at.
    retiered(&mut setup.policy);
    setup.request.intent = Intent::Continue(first.clone());
    let resumed = recorded(&setup.decide());
    assert_eq!(resumed.tier, Some(4));
    let mut later = |intent: Intent, edit: fn(&mut Value)| {
        setup.policy = policy.clone();
        edit(&mut setup.policy);
        setup.request.intent = intent;
        match setup.decide().outcome {
            Outcome::Selected(pick) => format!("{:?} {:?}", pick.launch_effort, pick.session),
            Outcome::Refused { code, .. } => code.to_owned(),
        }
    };
    let lower = |policy: &mut Value| policy["owner"]["effort_ceiling"] = json!("low");
    assert_eq!(
        [
            later(Intent::Continue(first.clone()), |_| {}),
            later(Intent::Continue(first.clone()), lower),
            later(Intent::Retry(first.clone(), Failure::Env), lower),
            later(Intent::Retry(first.clone(), Failure::Model), |_| {}),
            later(Intent::Retry(first, Failure::Model), retiered),
            later(Intent::Retry(resumed, Failure::Model), retiered),
        ],
        [
            "Some(Medium) Resume",
            "no_eligible_option",
            "Some(Low) New",
            "Some(High) New",
            "no_stronger_option",
            "no_stronger_option",
        ]
    );
}

#[test]
fn a_fresh_overflow_start_waits_for_the_whole_primary_pool() {
    use Kind::Implementation;
    const PRIMARY: &str = SOL_1;
    fn overflowed(setup: &mut Setup) -> Prior {
        setup.overflow(CODEX_3);
        prior(sol(), 4, CODEX_3)
    }
    check(rows! {
        "a corrected brief", Implementation,
            |s| s.request.intent = Intent::Retry(overflowed(s), Failure::Brief) => PRIMARY;
        "an unverified continuation", Implementation, |s| {
            let mut prior = overflowed(s); prior.session_verified = false;
            s.request.intent = Intent::Continue(prior);
        } => PRIMARY;
        "both open the overflow when nothing else can start", Implementation, |s| {
            let mut prior = overflowed(s);
            prior.session_verified = false;
            s.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]);
            s.request.intent = Intent::Continue(prior);
        } => "gpt-6.2-sol codex-3";
        "an override only the overflow pool can run", Implementation, |s| {
            s.account(CLAUDE_2).pool = Pool::Overflow; s.hold(&[CLAUDE_1]);
            s.request.intent = Intent::Override {
                tuple: opus(), account_id: None, exception: None,
            };
        } => REFUSED;
    });
}

#[test]
fn a_projection_ends_where_new_starts_end() {
    use Kind::Implementation;
    // Both accounts are at 40% of a week that resets in 72 hours.
    fn pace(setup: &mut Setup, six_hours_ago: f64) {
        for id in [CODEX_1, CODEX_2] {
            setup.used(id, 40.0, 10.0);
            setup.history(id, &[(6, six_hours_ago)]);
        }
    }
    // The primary pool is out. Codex 3, at 40% of its week, and Antigravity are the overflow.
    fn overflowed(setup: &mut Setup, six_hours_ago: f64) {
        setup.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2]);
        setup.account(AGY_1).pool = Pool::Overflow;
        setup.overflow(CODEX_3);
        setup.used(CODEX_3, 40.0, 10.0);
        setup.history(CODEX_3, &[(6, six_hours_ago)]);
    }
    fn cap(percent: u8) -> AccountPlanGate {
        AccountPlanGate {
            kind: LimitGateKind::OverflowMaximum,
            limit_percent: Some(percent),
            gate: AccountLimitGate {
                state: LimitGateState::Under,
                percent: Some(40),
                window: Some("seven_day".into()),
                resets_at: Some(timestamp(WEEK_RESET)),
            },
            vendor_percent: None,
        }
    }
    const DEMOTED: &str = NEON;
    check(rows! {
        "the high-risk margin, 67 hours away", Implementation, |s| {
            pace(s, 35.5); s.snapshot.room_percent = Room(Some(100)); s.request.risk = Some(Risk::High);
        } => DEMOTED;
        "the room limit, 67 hours away", Implementation, |s| pace(s, 35.5) => DEMOTED;
        "the plan's weekly overflow maximum, 40 hours away", Implementation, |s| {
            overflowed(s, 37.0); s.account(CODEX_3).gates = vec![cap(60)];
        } => NEON;
        "the policy's own overflow maximum, 40 hours away", Implementation, |s| {
            overflowed(s, 37.0);
            s.policy["projects"][PROJECT]["overflow"] = json!([
                {"account_id": CODEX_3, "window": "seven_day", "max_used_pct": 60},
                {"account_id": AGY_1, "window": "Gemini Models.weekly", "max_used_pct": 80},
            ]);
        } => NEON;
        "a maximum the pace stays under", Implementation, |s| {
            overflowed(s, 37.0); s.account(CODEX_3).gates = vec![cap(90)];
        } => "gpt-6.2-sol codex-3";
        "the new worker room, 60 hours away", Implementation, |s| {
            pace(s, 37.0);
            for id in [CODEX_1, CODEX_2] { s.rule(id, json!({"new_worker_room_pct": 30})); }
        } => DEMOTED;
    });
}

#[test]
fn the_claude_reserve_counts_startable_accounts_and_moves_hosted_claude() {
    use Kind::Critical;
    fn scarce(setup: &mut Setup) {
        setup.used(CLAUDE_1, 60.0, 10.0);
        setup.history(CLAUDE_1, &[(13, 20.0)]);
        setup.used(CLAUDE_2, 95.0, 10.0);
    }
    check(rows! {
        "another account at its burst cap", Critical, |s| {
            scarce(s); let mut capped = account(QWEN_1, AccountClient::ClaudeCode, Pool::Primary);
            capped.starts = vec![RecentStart { at: NOW, pending: false, }; 8];
            s.snapshot.accounts.push(capped);
        } => SOL_1;
        "a Claude model of another client", Critical, |s| {
            scarce(s);
            s.table("critical", json!([
                option("antigravity", HOSTED_OPUS, 4, None), option("codex", SOL, 4, Some("high")),
            ]));
        } => SOL_1;
    });
}

#[test]
fn a_review_needs_an_open_task_an_offered_subject_and_a_round() {
    let fixture = review_fixture();
    let review = |change: &str| {
        execute(&fixture, change);
        outcome(&decide(&fixture, Kind::Review, review_inputs(REVIEWER)))
    };
    assert_eq!(
        [
            review(""),
            review("UPDATE tasks SET head = 'aaaa'"),
            review("UPDATE tasks SET head = 'bbbb'"),
            review("UPDATE tasks SET head = NULL, report_id = 'another'"),
            review(&format!(
                "UPDATE tasks SET head = 'aaaa';
                 INSERT INTO review_receipts (id, task_id, assignment_id, round, subject, by_actor,
                   vendors, author_vendors, verdict, report_id, at)
                 VALUES ('r1', '{TASK}', 'first', 1, '{{}}', '{{}}', '[]', '[]', 'changes', 'x', 5)"
            )),
            review("DELETE FROM review_receipts; UPDATE tasks SET state = 'closed'"),
        ],
        [
            "refused review_subject_required",
            SOL_1,
            "refused stale_head",
            "refused other_report",
            "refused round_limit",
            "refused task_closed",
        ]
    );
}

// The two bounds of room, and the pace of an account.

/// Ordinary work goes to one Claude Code model alone.
fn claude_only(setup: &mut Setup) {
    setup.table(
        "implementation",
        json!([option("claude_code", OPUS, 4, Some("high"))]),
    );
}

/// One Claude subscription in the plan and no room percent saved.
fn alone(setup: &mut Setup, weekly: f64) {
    claude_only(setup);
    setup.snapshot.room_percent = Room::default();
    setup.snapshot.accounts.retain(|item| item.id == CLAUDE_1);
    setup.used(CLAUDE_1, weekly, 10.0);
}

/// Two Claude subscriptions, with these weeks used and no room percent saved.
fn weeks(setup: &mut Setup, first: f64, second: f64) {
    claude_only(setup);
    setup.snapshot.room_percent = Room::default();
    setup.used(CLAUDE_1, first, 10.0);
    setup.used(CLAUDE_2, second, 10.0);
}

const OPUS_1: &str = "claude-opus-5-5 claude-1";
const OPUS_2: &str = "claude-opus-5-5 claude-2";

/// The account, the reason, the window, its use and the end.
type Slowed<'a> = (&'a str, SlowReason, &'a str, Option<f64>, Option<i64>);

fn slowed(decision: &Decision) -> Option<Slowed<'_>> {
    let slowed = decision.slowed_from.as_ref()?;
    Some((
        label(&slowed.account_id),
        slowed.reason,
        slowed.window.as_str(),
        slowed.used_percent,
        slowed.until,
    ))
}

#[test]
fn a_start_goes_on_to_98_and_a_move_to_90_when_nothing_is_saved() {
    use Kind::Implementation;
    check(rows! {
        "an ordinary start at 94%", Implementation, |s| alone(s, 94.0) => OPUS_1;
        "a start right below the bound", Implementation, |s| alone(s, 97.9) => OPUS_1;
        "nothing starts at exactly 98%", Implementation, |s| alone(s, 98.0) => REFUSED;
        "the short window counts too", Implementation, |s| {
            alone(s, 10.0); s.used(CLAUDE_1, 10.0, 98.0);
        } => REFUSED;
        "high risk at 94%", Implementation, |s| {
            alone(s, 94.0); s.request.risk = Some(Risk::High);
        } => REFUSED;
        "high risk below 90%", Implementation, |s| {
            alone(s, 89.9); s.request.risk = Some(Risk::High);
        } => OPUS_1;
        "a move at exactly 90%", Implementation, |s| {
            alone(s, 90.0); s.request.purpose = Purpose::Move;
        } => OPUS_1;
        "a move above 90%", Implementation, |s| {
            alone(s, 90.1); s.request.purpose = Purpose::Move;
        } => REFUSED;
    });
}

#[test]
fn a_saved_room_percent_is_both_bounds_with_the_bound_inside() {
    use Kind::Implementation;
    fn saved(setup: &mut Setup, percent: u8, weekly: f64, purpose: Purpose) {
        alone(setup, weekly);
        setup.snapshot.room_percent = Room(Some(percent));
        setup.request.purpose = purpose;
    }
    check(rows! {
        "a start at a saved 90", Implementation, |s| saved(s, 90, 90.0, Purpose::Start) => OPUS_1;
        "a start above a saved 90", Implementation, |s| saved(s, 90, 90.1, Purpose::Start) => REFUSED;
        "a start at a saved 98", Implementation, |s| saved(s, 98, 98.0, Purpose::Start) => OPUS_1;
        "a start at a saved 100", Implementation, |s| saved(s, 100, 99.9, Purpose::Start) => OPUS_1;
        "a move at a saved 95", Implementation, |s| saved(s, 95, 95.0, Purpose::Move) => OPUS_1;
        "a move above a saved 95", Implementation, |s| saved(s, 95, 95.1, Purpose::Move) => REFUSED;
        "a move above a saved 70", Implementation, |s| saved(s, 70, 70.1, Purpose::Move) => REFUSED;
        "high risk keeps its own margin", Implementation, |s| {
            saved(s, 100, 90.0, Purpose::Start); s.request.risk = Some(Risk::High);
        } => REFUSED;
    });
}

#[test]
fn a_nearly_used_claude_week_gives_way_to_one_under_half() {
    use Kind::Implementation;
    check(rows! {
        "another one under 50%", Implementation, |s| weeks(s, 94.0, 49.9) => OPUS_2;
        "from exactly 90%", Implementation, |s| weeks(s, 90.0, 10.0) => OPUS_2;
        "below 90%", Implementation, |s| weeks(s, 89.9, 10.0) => OPUS_1;
        "another one at 50%", Implementation, |s| weeks(s, 94.0, 50.0) => OPUS_1;
        "another one on hold", Implementation, |s| {
            weeks(s, 94.0, 10.0); s.hold(&[CLAUDE_2]);
        } => OPUS_1;
        "another one of the overflow pool", Implementation, |s| {
            weeks(s, 94.0, 10.0); s.account(CLAUDE_2).pool = Pool::Overflow;
        } => OPUS_1;
        "a nearly used short window is not the week", Implementation, |s| {
            weeks(s, 10.0, 10.0); s.used(CLAUDE_1, 10.0, 94.0);
        } => OPUS_1;
        "a role with a saved binding", Implementation, |s| {
            weeks(s, 94.0, 10.0); s.request.intent = Intent::New { unbound_worker: false };
        } => OPUS_1;
        "two Codex accounts keep the plan's order", Implementation, |s| {
            s.snapshot.room_percent = Room::default(); s.used(CODEX_1, 94.0, 10.0);
        } => SOL_1;
    });

    let mut setup = Setup::new(Implementation);
    weeks(&mut setup, 94.0, 10.0);
    let decision = setup.decide();
    let first = (decision.candidates.iter())
        .find(|item| item.account_id.as_deref() == Some(CLAUDE_1))
        .unwrap();
    assert!(first.eligible(), "it stays behind the other one");
    let spare = WeekSpare {
        used_percent: 94.0,
        other_account_id: CLAUDE_2.into(),
        other_used_percent: 10.0,
    };
    assert_eq!(first.week_spare, Some(spare));
    assert_eq!(
        slowed(&decision),
        Some((
            "claude-1",
            SlowReason::ClaudeWeekSpare,
            "seven_day",
            Some(94.0),
            Some(WEEK_RESET)
        ))
    );
}

#[test]
fn a_barely_used_week_is_projected_only_two_days_ahead() {
    use Kind::Implementation;
    /// Both accounts, at this use now and six hours ago. The week resets in 72 hours.
    fn pace(setup: &mut Setup, now: f64, before: f64) {
        for id in [CODEX_1, CODEX_2] {
            setup.used(id, now, 10.0);
            setup.history(id, &[(6, before)]);
        }
    }
    check(rows! {
        "9% with the stop 54 hours away", Implementation, |s| pace(s, 9.0, 0.0) => SOL_1;
        "9% with the stop 34 hours away", Implementation, |s| {
            pace(s, 9.0, 0.0);
            for id in [CODEX_1, CODEX_2] { s.rule(id, json!({"reserve_pct": 40})); }
        } => NEON;
        "10% with the stop 53 hours away", Implementation, |s| pace(s, 10.0, 1.0) => NEON;
    });
}

#[test]
fn a_decision_names_the_candidate_that_slowing_down_put_aside() {
    use Kind::{Critical, Implementation};
    type SlowCase = (
        &'static str,
        Kind,
        fn(&mut Setup),
        &'static str,
        Option<Slowed<'static>>,
    );
    const WEEK: &str = "seven_day";
    let cases: &[SlowCase] = rows! {
        "nothing slowed", Implementation, |_| () => SOL_1, None;
        "no room", Implementation, |s| {
            s.snapshot.room_percent = Room::default(); s.used(CODEX_1, 98.0, 10.0);
        } => SOL_2, Some(("codex-1", SlowReason::NoRoom, WEEK, Some(98.0), Some(WEEK_RESET)));
        "the window that opens last", Implementation, |s| {
            s.snapshot.room_percent = Room::default(); s.used(CODEX_1, 98.5, 99.0);
        } => SOL_2, Some(("codex-1", SlowReason::NoRoom, WEEK, Some(98.5), Some(WEEK_RESET)));
        "a window without a known reset", Implementation, |s| {
            s.used(CODEX_1, 95.0, 10.0); s.week(CODEX_1).resets_at = None;
        } => SOL_2, Some(("codex-1", SlowReason::NoRoom, WEEK, Some(95.0), None));
        "the vendor's limit is no slowdown", Implementation,
            |s| s.used(CODEX_1, 100.0, 10.0) => SOL_2, None;
        "a hold is no slowdown", Implementation, |s| {
            s.used(CODEX_1, 95.0, 10.0); s.hold(&[CODEX_1]);
        } => SOL_2, None;
        "the reserve", Implementation, |s| {
            s.used(CODEX_1, 70.0, 10.0); s.rule(CODEX_1, json!({"reserve_pct": 40}));
        } => SOL_2,
            Some(("codex-1", SlowReason::ReserveReached, WEEK, Some(70.0), Some(WEEK_RESET)));
        "the room for new workers", Implementation, |s| {
            s.used(CODEX_1, 80.0, 10.0); s.rule(CODEX_1, json!({"new_worker_room_pct": 30}));
        } => SOL_2,
            Some(("codex-1", SlowReason::NewWorkerRoom, WEEK, Some(80.0), Some(WEEK_RESET)));
        "the only account refuses important work", Implementation, |s| {
            alone(s, 94.0); s.request.risk = Some(Risk::High);
        } => REFUSED,
            Some(("claude-1", SlowReason::HighRiskMargin, WEEK, Some(94.0), Some(WEEK_RESET)));
        "the pace of the week", Implementation, |s| {
            for id in [CODEX_1, CODEX_2] { s.used(id, 40.0, 10.0); s.history(id, &[(6, 22.0)]); }
        } => NEON,
            Some(("codex-1", SlowReason::WeeklyPace, WEEK, Some(40.0), Some(WEEK_RESET)));
        "the Claude reserve", Critical, |s| {
            s.used(CLAUDE_1, 60.0, 10.0); s.history(CLAUDE_1, &[(13, 20.0)]);
            s.used(CLAUDE_2, 95.0, 10.0);
        } => SOL_1,
            Some(("claude-1", SlowReason::ClaudeReserve, WEEK, Some(60.0), Some(WEEK_RESET)));
    };
    for (name, kind, edit, expected, reason) in cases {
        let mut setup = Setup::new(*kind);
        edit(&mut setup);
        let decision = setup.decide();
        assert_eq!(outcome(&decision), *expected, "{name}");
        assert_eq!(slowed(&decision), *reason, "{name}");
    }
}

/// The vendor reported a window that the reading had to leave out, and the one it kept is above
/// the move bound: the stored verdict says full, and only the mark says the rest is unknown.
#[test]
fn a_reading_that_left_out_a_window_starts_nothing() {
    let mut setup = Setup::new(Kind::Implementation);
    alone(&mut setup, 94.0);
    let reading = setup.account(CLAUDE_1).reading.as_mut().unwrap();
    assert_eq!(reading.verdict, LimitVerdict::Full);
    reading.incomplete = true;
    let decision = setup.decide();
    assert_eq!(outcome(&decision), REFUSED);
    assert_eq!(reasons(&decision, OPUS, CLAUDE_1), ["limits_unknown"]);

    // A window without room is reason enough, and its reset is known.
    setup.week(CLAUDE_1).used_percent = serde_json::Number::from_f64(98.0);
    let decision = setup.decide();
    assert_eq!(reasons(&decision, OPUS, CLAUDE_1), ["no_room"]);
    assert_eq!(retry_at(&decision), Some(WEEK_RESET));
}

/// Without the bound the window that was left out would still keep the first account out.
#[test]
fn an_account_with_a_window_left_out_was_not_put_aside_by_slowing_down() {
    let mut setup = Setup::new(Kind::Implementation);
    weeks(&mut setup, 98.0, 60.0);
    let decision = setup.decide();
    assert_eq!(outcome(&decision), OPUS_2);
    assert_eq!(slowed(&decision).map(|slowed| slowed.0), Some("claude-1"));

    let reading = setup.account(CLAUDE_1).reading.as_mut().unwrap();
    reading.incomplete = true;
    let decision = setup.decide();
    assert_eq!(outcome(&decision), OPUS_2);
    assert_eq!(reasons(&decision, OPUS, CLAUDE_1), ["no_room"]);
    assert_eq!(slowed(&decision), None);
}
