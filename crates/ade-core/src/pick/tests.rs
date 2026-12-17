//! Policy fixtures, snapshot cases as tables, and the snapshot as the store gives it.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::*;
use crate::{
    store::account_plan::{
        AccountOverflowEntry, AccountPlan, AccountPlanEntry, AccountPlanSource, OverflowMaximum,
    },
    usage::fixture::{AccountSpec, Fixture},
    wire::{
        accounts::{
            AccountLimitGate, AccountLimitReading, AccountLimitWindow, AccountPlanGate,
            AccountProjectEntry, LimitGateKind, LimitGateState, LimitSource, LimitVerdict,
        },
        agents::AccountClient,
        tasks::{
            TaskActor, TaskAssignment, TaskAssignmentState, TaskGeneration, TaskHolder,
            TaskIndependence, TaskPurpose, TaskVendor,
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
        used_percent: serde_json::Number::from_f64(used),
        resets_at: Some(crate::supervisor::timestamp(reset)),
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
        source: LimitSource::CodexAppServer,
        read_at: crate::supervisor::timestamp(at),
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

fn quotas(client: AccountClient, reading: &AccountLimitReading) -> Vec<Quota> {
    ModelGroup::of_client(client)
        .iter()
        .map(|group| {
            let mut reading = reading.clone();
            reading.windows.retain(|window| group.governed_by(window));
            Quota {
                group: *group,
                reading: Some(reading),
                gates: Vec::new(),
            }
        })
        .collect()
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
        quotas: quotas(client, &reading(client, NOW, 10.0, 10.0)),
        history: Vec::new(),
    }
}

fn profiles() -> Vec<Profile> {
    AccountClient::ALL
        .into_iter()
        .map(|client| Profile {
            client,
            model: None,
            installed: true,
            capabilities: Capabilities {
                shell: true,
                outside_worktree: true,
                web: true,
                vision: true,
                isolation: true,
                resume: true,
            },
            moves_session: matches!(client, AccountClient::ClaudeCode | AccountClient::Codex),
        })
        .collect()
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
        needs: Capabilities::default(),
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
                room_percent: 90,
                fresh_ms: 300_000,
            },
            request: Request {
                project_id: PROJECT.into(),
                kind,
                risk: None,
                needs: Capabilities::default(),
                image_attachments: false,
                intent: Intent::New {
                    unbound_worker: true,
                },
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
        account.quotas = quotas(
            account.client,
            &reading(account.client, NOW, weekly, five_hour),
        );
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
            independence: TaskIndependence::Vendor,
            assignments: authors.iter().map(|vendors| work(vendors)).collect(),
            reviewer: holder(REVIEWER),
            same_maker_approved: false,
            excluded_makers: Vec::new(),
        })
    }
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
        generations: (!vendors.is_empty())
            .then(|| TaskGeneration {
                terminal_id: TASK.into(),
                generation: 1,
                client: AccountClient::Codex,
                model: None,
                vendors: vendors.to_vec(),
                started_at: crate::supervisor::timestamp(NOW),
                ended_at: None,
            })
            .into_iter()
            .collect(),
        started_at: crate::supervisor::timestamp(NOW),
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
    let policy = ActivePolicy::release();
    for (kind, options) in &policy.kinds {
        for option in options {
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
        load(&|policy| policy["version"] = json!(2)),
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
    use Kind::{Critical, Design, Helper, Implementation, Research, Routine};
    check(&[
        (
            "the first row",
            Implementation,
            |_| {},
            "gpt-6.2-sol codex-1",
        ),
        (
            "plan order breaks a tie",
            Implementation,
            |setup| setup.snapshot.accounts.swap(2, 3),
            "gpt-6.2-sol codex-2",
        ),
        (
            "a held account leaves the tie to the other",
            Implementation,
            |setup| setup.hold(&[CODEX_1]),
            "gpt-6.2-sol codex-2",
        ),
        (
            "an expired hold does not count",
            Implementation,
            |setup| setup.account(CODEX_1).hold_until = Some(NOW),
            "gpt-6.2-sol codex-1",
        ),
        (
            "no account left for the row",
            Implementation,
            |setup| setup.hold(&[CODEX_1, CODEX_2]),
            "gemini-4-neon-xhigh agy-1",
        ),
        (
            "an account that cannot be used",
            Implementation,
            |setup| setup.account(CODEX_1).unavailable = Some("signed_out"),
            "gpt-6.2-sol codex-2",
        ),
        (
            "a paused model",
            Implementation,
            |setup| setup.pause("codex", SOL),
            "gemini-4-neon-xhigh agy-1",
        ),
        (
            "a pause of the same model in another client",
            Implementation,
            |setup| setup.pause("open_code2", SOL),
            "gpt-6.2-sol codex-1",
        ),
        (
            "a pause of this project",
            Implementation,
            |setup| {
                setup.pause("codex", SOL);
                let pauses = setup.policy["paused_models"].take();
                setup.policy["paused_models"] = json!([]);
                setup.policy["projects"][PROJECT]["paused_models"] = pauses;
            },
            "gemini-4-neon-xhigh agy-1",
        ),
        (
            "a pause of another project",
            Implementation,
            |setup| {
                setup.pause("codex", SOL);
                let pauses = setup.policy["paused_models"].take();
                setup.policy["paused_models"] = json!([]);
                setup.policy["projects"][TASK]["paused_models"] = pauses;
            },
            "gpt-6.2-sol codex-1",
        ),
        (
            "a paused project",
            Implementation,
            |setup| setup.policy["projects"][PROJECT]["paused"] = json!(true),
            "refused project_paused",
        ),
        (
            "a project's own table",
            Implementation,
            |setup| {
                setup.policy["projects"][PROJECT]["kinds"]["implementation"] = json!([
                    {"client": "claude_code", "model": OPUS, "tier": 4, "effort": "high"},
                ]);
            },
            "claude-opus-5-5 claude-1",
        ),
        (
            "a client that is not installed",
            Implementation,
            |setup| setup.snapshot.profiles[1].installed = false,
            "gemini-4-neon-xhigh agy-1",
        ),
        (
            "a client without a launch here",
            Implementation,
            |setup| {
                setup.snapshot.profiles.remove(1);
            },
            "gemini-4-neon-xhigh agy-1",
        ),
        (
            "a needed capability",
            Implementation,
            |setup| {
                setup.request.needs.outside_worktree = true;
                setup.snapshot.profiles[1].capabilities.outside_worktree = false;
            },
            "gemini-4-neon-xhigh agy-1",
        ),
        (
            "design needs vision",
            Design,
            |setup| setup.snapshot.profiles[0].capabilities.vision = false,
            "gpt-6.2-sol codex-1",
        ),
        (
            "an image needs vision",
            Implementation,
            |setup| {
                setup.request.image_attachments = true;
                setup.snapshot.profiles[1].capabilities.vision = false;
                setup.snapshot.profiles[3].capabilities.vision = false;
            },
            "claude-sonnet-5-5 claude-1",
        ),
        (
            "vision of the exact model",
            Implementation,
            |setup| {
                setup.request.needs.vision = true;
                setup.hold(&[CODEX_1, CODEX_2]);
                let mut profile = setup.snapshot.profiles[3].clone();
                profile.model = Some(NEON_XHIGH.into());
                profile.capabilities.vision = false;
                setup.snapshot.profiles.push(profile);
            },
            "claude-opus-5-5-high agy-1",
        ),
        (
            "high risk skips the rows that exclude it",
            Research,
            |setup| {
                setup.request.risk = Some(Risk::High);
                setup.hold(&[AGY_1]);
            },
            "claude-sonnet-5-5 claude-1",
        ),
        (
            "high risk needs high effort, so the fallback table is asked",
            Helper,
            |setup| setup.request.risk = Some(Risk::High),
            "claude-opus-5-5 claude-1",
        ),
        (
            "an unavailable table does not open the fallback",
            Helper,
            |setup| setup.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]),
            "refused no_eligible_option",
        ),
        (
            "Fable is off unless the owner allows it",
            Routine,
            |setup| {
                setup.hold(&[CODEX_1, CODEX_2]);
                setup.pause("claude_code", SONNET);
            },
            "refused no_eligible_option",
        ),
        (
            "Fable when allowed",
            Routine,
            |setup| {
                setup.hold(&[CODEX_1, CODEX_2]);
                setup.pause("claude_code", SONNET);
                setup.policy["owner"]["allow_fable"] = json!(true);
            },
            "claude-fable-5-2 claude-1",
        ),
        (
            "the stricter effort ceiling of a client",
            Implementation,
            |setup| setup.policy["owner"]["effort_by_client"]["codex"] = json!("medium"),
            "gemini-4-neon-xhigh agy-1",
        ),
        (
            "an effort in the model id meets the ceiling",
            Implementation,
            |setup| {
                setup.policy["owner"]["effort_ceiling"] = json!("high");
                setup.hold(&[CODEX_1, CODEX_2]);
            },
            "claude-opus-5-5-high agy-1",
        ),
        (
            "Fable's own effort ceiling",
            Critical,
            |setup| {
                setup.policy["owner"]["allow_fable"] = json!(true);
                setup.policy["owner"]["fable_effort_ceiling"] = json!("medium");
                setup.pause("claude_code", OPUS);
            },
            "gpt-6.2-sol codex-1",
        ),
    ]);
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
        setup.policy["kinds"]["client"] =
            json!([{"client": "claude_code", "model": OPUS, "tier": 4, "effort": null}]);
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
            resets_at: reset.map(crate::supervisor::timestamp),
        },
        vendor_percent: None,
    }
}

#[test]
fn quota_reserve_and_burst_limits_hold_at_their_boundaries() {
    use Kind::{Critical, Implementation};
    const FIRST: &str = "gpt-6.2-sol codex-1";
    const SECOND: &str = "gpt-6.2-sol codex-2";
    check(&[
        (
            "room at 90%",
            Implementation,
            |setup| setup.used(CODEX_1, 90.0, 10.0),
            FIRST,
        ),
        (
            "no room above 90%",
            Implementation,
            |setup| setup.used(CODEX_1, 90.1, 10.0),
            SECOND,
        ),
        (
            "no room in the short window",
            Implementation,
            |setup| setup.used(CODEX_1, 10.0, 90.1),
            SECOND,
        ),
        (
            "high risk under 90%",
            Implementation,
            |setup| {
                setup.request.risk = Some(Risk::High);
                setup.used(CODEX_1, 89.9, 10.0);
            },
            FIRST,
        ),
        (
            "high risk at 90%",
            Implementation,
            |setup| {
                setup.request.risk = Some(Risk::High);
                setup.used(CODEX_1, 90.0, 10.0);
            },
            SECOND,
        ),
        (
            "critical work is high risk by default",
            Critical,
            |setup| setup.used(CLAUDE_1, 90.0, 10.0),
            "claude-opus-5-5 claude-2",
        ),
        (
            "a stale reading",
            Implementation,
            |setup| {
                let old = reading(AccountClient::Codex, NOW - 300_001, 10.0, 10.0);
                setup.account(CODEX_1).quotas = quotas(AccountClient::Codex, &old);
            },
            SECOND,
        ),
        (
            "no reading",
            Implementation,
            |setup| setup.account(CODEX_1).quotas[0].reading = None,
            SECOND,
        ),
        (
            "a window without a percentage",
            Implementation,
            |setup| {
                let quota = &mut setup.account(CODEX_1).quotas[0];
                quota.reading.as_mut().unwrap().windows[0].used_percent = None;
            },
            SECOND,
        ),
        (
            "a window that has reset since the reading",
            Implementation,
            |setup| {
                let quota = &mut setup.account(CODEX_1).quotas[0];
                quota.reading.as_mut().unwrap().windows[1].resets_at =
                    Some(crate::supervisor::timestamp(NOW - 1));
            },
            SECOND,
        ),
        (
            "below the reserve",
            Implementation,
            |setup| {
                setup.policy["account_rules"][CODEX_1] = json!({"reserve_pct": 20});
                setup.used(CODEX_1, 79.9, 10.0);
            },
            FIRST,
        ),
        (
            "at the reserve",
            Implementation,
            |setup| {
                setup.policy["account_rules"][CODEX_1] = json!({"reserve_pct": 20});
                setup.used(CODEX_1, 80.0, 10.0);
            },
            SECOND,
        ),
        (
            "new worker room below the reserve",
            Implementation,
            |setup| {
                setup.policy["account_rules"][CODEX_1] =
                    json!({"reserve_pct": 20, "new_worker_room_pct": 10});
                setup.used(CODEX_1, 70.0, 10.0);
            },
            FIRST,
        ),
        (
            "inside the new worker room",
            Implementation,
            |setup| {
                setup.policy["account_rules"][CODEX_1] =
                    json!({"reserve_pct": 20, "new_worker_room_pct": 10});
                setup.used(CODEX_1, 70.1, 10.0);
            },
            SECOND,
        ),
        (
            "a resumed session does not need new worker room",
            Implementation,
            |setup| {
                setup.policy["account_rules"][CODEX_1] =
                    json!({"reserve_pct": 20, "new_worker_room_pct": 10});
                setup.used(CODEX_1, 70.1, 10.0);
                setup.request.intent = Intent::Continue(prior(sol(), 4, CODEX_1));
            },
            FIRST,
        ),
        (
            "seven starts in twenty minutes",
            Implementation,
            |setup| setup.starts(CODEX_1, &[1; 7]),
            FIRST,
        ),
        (
            "eight starts in twenty minutes",
            Implementation,
            |setup| setup.starts(CODEX_1, &[1; 8]),
            SECOND,
        ),
        (
            "the oldest start leaves the window",
            Implementation,
            |setup| setup.starts(CODEX_1, &[20, 1, 1, 1, 1, 1, 1, 1]),
            FIRST,
        ),
        (
            "an old pending admission still counts",
            Implementation,
            |setup| {
                setup.starts(CODEX_1, &[45, 1, 1, 1, 1, 1, 1, 1]);
                setup.account(CODEX_1).starts[0].pending = true;
            },
            SECOND,
        ),
        (
            "a configured cap",
            Implementation,
            |setup| {
                setup.policy["account_rules"][CODEX_1] = json!({"burst_max": 1});
                setup.starts(CODEX_1, &[1]);
            },
            SECOND,
        ),
        (
            "a warm continuation takes no slot",
            Implementation,
            |setup| {
                setup.starts(CODEX_1, &[1; 8]);
                setup.request.intent = Intent::Continue(prior(sol(), 4, CODEX_1));
            },
            FIRST,
        ),
    ]);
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
            setup.account(CODEX_1).quotas[0].gates = vec![gate(kind, state, reset)];
            let decision = setup.decide();
            assert_eq!(outcome(&decision), SECOND, "{kind:?} {state:?}");
            assert_eq!(blockers(&decision, SOL, CODEX_1)[0].lifts, lifts);
        }
        let mut setup = Setup::new(Implementation);
        setup.account(CODEX_1).quotas[0].gates = vec![gate(kind, LimitGateState::Under, None)];
        assert_eq!(outcome(&setup.decide()), FIRST, "{kind:?} under");
    }
}

/// Qwen Code has no probe: its gates stay open without a reading, and a routed start does not.
#[test]
fn a_qwen_start_needs_a_qualified_reading() {
    let mut setup = Setup::new(Kind::Implementation);
    setup.policy["kinds"]["implementation"] =
        json!([{"client": "qwen_code", "model": "qwen4-max", "tier": 3, "effort": "high"}]);
    setup.snapshot.accounts = vec![account(QWEN_1, AccountClient::QwenCode, Pool::Primary)];
    assert_eq!(outcome(&setup.decide()), "qwen4-max qwen-1");
    setup.account(QWEN_1).quotas[0].reading = None;
    setup.account(QWEN_1).quotas[0].gates =
        vec![gate(LimitGateKind::VendorLimit, LimitGateState::None, None)];
    let decision = setup.decide();
    assert_eq!(outcome(&decision), "refused no_eligible_option");
    assert_eq!(reasons(&decision, "qwen4-max", QWEN_1), ["limits_unknown"]);
    assert_eq!(retry_at(&decision), None);
}

#[test]
fn overflow_opens_after_the_primary_pool_and_up_to_its_maximum() {
    use Kind::Implementation;
    fn exhausted(setup: &mut Setup) {
        setup.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]);
        setup.overflow(CODEX_3);
        setup.policy["projects"][PROJECT]["overflow"] =
            json!([{"account_id": CODEX_3, "window": "seven_day", "max_used_pct": 80}]);
    }
    const OVERFLOW: &str = "gpt-6.2-sol codex-3";
    const NONE: &str = "refused no_eligible_option";
    check(&[
        (
            "a later primary row before the first overflow row",
            Implementation,
            |setup| {
                exhausted(setup);
                setup.account(CLAUDE_2).hold_until = None;
            },
            "claude-sonnet-5-5 claude-2",
        ),
        (
            "an exhausted primary pool",
            Implementation,
            exhausted,
            OVERFLOW,
        ),
        (
            "use at the maximum",
            Implementation,
            |setup| {
                exhausted(setup);
                setup.used(CODEX_3, 80.0, 10.0);
            },
            OVERFLOW,
        ),
        (
            "use above the maximum",
            Implementation,
            |setup| {
                exhausted(setup);
                setup.used(CODEX_3, 80.1, 10.0);
            },
            NONE,
        ),
        (
            "a window the reading does not have",
            Implementation,
            |setup| {
                exhausted(setup);
                setup.policy["projects"][PROJECT]["overflow"][0]["window"] = json!("monthly");
            },
            NONE,
        ),
        (
            "an empty list closes the overflow",
            Implementation,
            |setup| {
                exhausted(setup);
                setup.policy["projects"][PROJECT]["overflow"] = json!([]);
            },
            NONE,
        ),
        (
            "without a list the plan's own overflow counts",
            Implementation,
            |setup| {
                exhausted(setup);
                setup.policy["projects"] = json!({});
            },
            OVERFLOW,
        ),
        (
            "the policy orders the overflow accounts",
            Implementation,
            |setup| {
                exhausted(setup);
                setup.overflow(CODEX_4);
                setup.policy["projects"][PROJECT]["overflow"] = json!([
                    {"account_id": CODEX_4, "window": "seven_day", "max_used_pct": 80},
                    {"account_id": CODEX_3, "window": "seven_day", "max_used_pct": 80},
                ]);
            },
            "gpt-6.2-sol codex-4",
        ),
    ]);
}

#[test]
fn a_refusal_names_the_time_only_when_every_obstacle_has_one() {
    type Refusal = (&'static str, fn(&mut Setup), Option<i64>);
    let cases: &[Refusal] = &[
        (
            "the first hold to end; the Fable rows never pass and do not count",
            |setup| setup.account(CLAUDE_2).hold_until = Some(NOW + 30 * MINUTE),
            Some(NOW + 30 * MINUTE),
        ),
        (
            "the last obstacle of an account",
            |setup| setup.used(CLAUDE_2, 95.0, 95.0),
            Some(NOW + HOUR),
        ),
        (
            "both accounts wait for their week",
            |setup| {
                setup.used(CLAUDE_1, 95.0, 95.0);
                setup.used(CLAUDE_2, 95.0, 95.0);
            },
            Some(WEEK_RESET),
        ),
        (
            "an unknown reading could clear at any time",
            |setup| setup.account(CLAUDE_2).quotas[0].reading = None,
            None,
        ),
        (
            "a signed-out account waits for a person",
            |setup| setup.account(CLAUDE_2).unavailable = Some("signed_out"),
            Some(NOW + HOUR),
        ),
        (
            "the next start slot",
            |setup| {
                setup.account(CLAUDE_2).hold_until = None;
                setup.starts(CLAUDE_2, &[15, 1, 1, 1, 1, 1, 1, 1]);
            },
            Some(NOW + 5 * MINUTE),
        ),
        (
            "a cap lowered below the starts waits for more of them",
            |setup| {
                setup.policy["account_rules"][CLAUDE_2] = json!({"burst_max": 2});
                setup.account(CLAUDE_2).hold_until = None;
                setup.starts(CLAUDE_2, &[15, 10, 5]);
            },
            Some(NOW + 10 * MINUTE),
        ),
    ];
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
    // From 22% to 40% in six hours: the other 60% last 20 hours of the 72 left.
    fn fast(setup: &mut Setup, id: &str) {
        setup.used(id, 40.0, 10.0);
        setup.history(id, &[(6, 22.0)]);
    }
    const KEPT: &str = "gpt-6.2-sol codex-1";
    const DEMOTED: &str = "gemini-4-neon-xhigh agy-1";
    check(&[
        (
            "every account runs out",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                fast(setup, CODEX_2);
            },
            DEMOTED,
        ),
        (
            "one account lasts",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                setup.used(CODEX_2, 40.0, 10.0);
                setup.history(CODEX_2, &[(6, 39.0)]);
            },
            KEPT,
        ),
        (
            "one account has no history",
            Implementation,
            |setup| fast(setup, CODEX_1),
            KEPT,
        ),
        (
            "an account that cannot start the row does not count",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                setup.hold(&[CODEX_2]);
            },
            DEMOTED,
        ),
        (
            "no use in the last hours",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                setup.used(CODEX_2, 40.0, 10.0);
                setup.history(CODEX_2, &[(6, 40.0)]);
            },
            KEPT,
        ),
        (
            "history shorter than six hours",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                fast(setup, CODEX_2);
                setup.history(CODEX_2, &[(5, 22.0)]);
            },
            KEPT,
        ),
        (
            "nothing read near the start of the six hours",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                fast(setup, CODEX_2);
                setup.history(CODEX_2, &[(9, 1.0)]);
            },
            KEPT,
        ),
        (
            "samples of the week before",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                fast(setup, CODEX_2);
                for sample in &mut setup.account(CODEX_2).history {
                    sample.windows[0].resets_at = Some(crate::supervisor::timestamp(NOW - HOUR));
                }
            },
            KEPT,
        ),
        (
            "a week without a known reset",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                fast(setup, CODEX_2);
                let account = setup.account(CODEX_2);
                account.quotas[0].reading.as_mut().unwrap().windows[0].resets_at = None;
            },
            KEPT,
        ),
        (
            "the ceiling is the stop",
            Implementation,
            |setup| {
                // 0.5% an hour: 100% is 120 hours away, the 60% ceiling 40.
                setup.hold(&[CODEX_2]);
                setup.used(CODEX_1, 40.0, 10.0);
                setup.history(CODEX_1, &[(6, 37.0)]);
                setup.account(CODEX_1).ceiling = Some(60);
            },
            DEMOTED,
        ),
        (
            "the same pace without the ceiling",
            Implementation,
            |setup| {
                setup.hold(&[CODEX_2]);
                setup.used(CODEX_1, 40.0, 10.0);
                setup.history(CODEX_1, &[(6, 37.0)]);
            },
            KEPT,
        ),
        (
            "the reserve is the stop",
            Implementation,
            |setup| {
                setup.hold(&[CODEX_2]);
                setup.used(CODEX_1, 40.0, 10.0);
                setup.history(CODEX_1, &[(6, 37.0)]);
                setup.policy["account_rules"][CODEX_1] = json!({"reserve_pct": 40});
            },
            DEMOTED,
        ),
        (
            "a demoted row still runs when it is the only one",
            Implementation,
            |setup| {
                fast(setup, CODEX_1);
                fast(setup, CODEX_2);
                setup.hold(&[CLAUDE_1, CLAUDE_2, AGY_1]);
            },
            KEPT,
        ),
        (
            "a row without the mark keeps its place",
            Kind::Review,
            |setup| {
                setup.review(&[&[TaskVendor::Google]]);
                fast(setup, CODEX_1);
                fast(setup, CODEX_2);
            },
            KEPT,
        ),
    ]);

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
    assert!((pace[0].stops_at - (NOW + 20 * HOUR)).abs() <= 1);
}

#[test]
fn the_last_open_claude_account_is_kept_for_the_kinds_that_stay() {
    use Kind::{Critical, Design};
    // Claude 1 went from 20% to 60% in 13 hours and has 13 left. Claude 2 is back in 72.
    fn scarce(setup: &mut Setup) {
        setup.used(CLAUDE_1, 60.0, 10.0);
        setup.history(CLAUDE_1, &[(13, 20.0)]);
        setup.used(CLAUDE_2, 95.0, 10.0);
    }
    const KEPT: &str = "claude-opus-5-5 claude-1";
    const DEMOTED: &str = "gpt-6.2-sol codex-1";
    check(&[
        ("the reserve", Critical, scarce, DEMOTED),
        ("a kind that stays", Design, scarce, KEPT),
        (
            "switched off",
            Critical,
            |setup| {
                scarce(setup);
                setup.policy["claude_reserve"]["enabled"] = json!(false);
            },
            KEPT,
        ),
        (
            "a worker with a saved binding",
            Critical,
            |setup| {
                scarce(setup);
                setup.request.intent = Intent::New {
                    unbound_worker: false,
                };
            },
            KEPT,
        ),
        (
            "less than twelve hours of samples",
            Critical,
            |setup| {
                scarce(setup);
                setup.history(CLAUDE_1, &[(11, 20.0)]);
            },
            KEPT,
        ),
        (
            "below the weekly floor",
            Critical,
            |setup| {
                scarce(setup);
                setup.used(CLAUDE_1, 49.0, 10.0);
                setup.history(CLAUDE_1, &[(13, 1.0)]);
            },
            KEPT,
        ),
        (
            "two accounts with room",
            Critical,
            |setup| {
                scarce(setup);
                setup.used(CLAUDE_2, 10.0, 10.0);
            },
            KEPT,
        ),
        (
            "the other account is held by a person, not by a quota",
            Critical,
            |setup| {
                scarce(setup);
                setup.hold(&[CLAUDE_2]);
            },
            KEPT,
        ),
        (
            "the other account comes back first",
            Critical,
            |setup| {
                scarce(setup);
                setup.used(CLAUDE_2, 10.0, 95.0);
            },
            KEPT,
        ),
        (
            "no other client can start",
            Critical,
            |setup| {
                scarce(setup);
                setup.hold(&[CODEX_1, CODEX_2]);
            },
            KEPT,
        ),
    ]);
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
    assert!((kept.pace.stops_at - (NOW + 13 * HOUR)).abs() <= 1);
}

// Review independence.

#[test]
fn a_review_goes_to_a_maker_that_wrote_none_of_the_work() {
    use Kind::Review as Reviewing;
    use TaskVendor::{Anthropic, Google, Openai, Unknown};
    const GOOGLE: &str = "gemini-4-neon-xhigh agy-1";
    const NONE: &str = "refused no_eligible_option";
    check(&[
        (
            "an OpenAI author",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai]]);
            },
            "claude-opus-5-5-high agy-1",
        ),
        (
            "OpenAI and Anthropic authors leave Google",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai], &[Anthropic]]);
            },
            GOOGLE,
        ),
        (
            "a model changed inside one generation counts",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai, Anthropic]]);
            },
            GOOGLE,
        ),
        (
            "nobody else has room",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai], &[Anthropic]]);
                setup.hold(&[AGY_1]);
            },
            NONE,
        ),
        (
            "an unknown author",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai], &[Unknown]]);
            },
            NONE,
        ),
        (
            "no recorded author",
            Reviewing,
            |setup| {
                setup.review(&[&[]]);
            },
            NONE,
        ),
        (
            "makers the caller excludes come on top",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai]]).excluded_makers = vec![Anthropic];
            },
            GOOGLE,
        ),
        (
            "the journal's approval of the same maker",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai]]).same_maker_approved = true;
            },
            "gpt-6.2-sol codex-1",
        ),
        (
            "independence of the role alone",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai]]).independence = TaskIndependence::Role;
            },
            "gpt-6.2-sol codex-1",
        ),
        (
            "a role does not review its own work",
            Reviewing,
            |setup| {
                let review = setup.review(&[&[Openai]]);
                review.independence = TaskIndependence::Role;
                review.reviewer = holder(AUTHOR);
            },
            NONE,
        ),
        (
            "the task's purpose decides the kind",
            Kind::Helper,
            |setup| {
                setup.review(&[&[Openai], &[Anthropic]]);
            },
            GOOGLE,
        ),
        (
            "the fallback table keeps the exclusion",
            Reviewing,
            |setup| {
                setup.review(&[&[Anthropic]]);
                setup.request.risk = Some(Risk::High);
                setup.policy["kinds"]["review"] = json!([
                    {"client": "codex", "model": "gpt-6-luna", "tier": 1, "effort": "low"},
                ]);
            },
            "gpt-6.2-sol codex-1",
        ),
        (
            "a continuation is checked against the authors of today",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai]]);
                setup.request.intent = Intent::Continue(prior(sol(), 4, CODEX_1));
            },
            NONE,
        ),
        (
            "a retry is checked as well",
            Reviewing,
            |setup| {
                setup.review(&[&[Openai], &[Anthropic]]);
                setup.request.intent = Intent::Retry(prior(sol(), 4, CODEX_1), Failure::Env);
            },
            GOOGLE,
        ),
        (
            "a review needs its task",
            Reviewing,
            |_| {},
            "refused review_subject_required",
        ),
    ]);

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
    let cases: &[Continued] = &[
        (
            "its own account",
            |_, _| {},
            "gpt-6.2-sol codex-2",
            Some(Resume),
        ),
        (
            "another account of the tuple",
            |setup, _| setup.hold(&[CODEX_2]),
            "gpt-6.2-sol codex-1",
            Some(Move),
        ),
        (
            "a client without verified moves starts fresh there",
            |setup, _| {
                setup.hold(&[CODEX_2]);
                setup.snapshot.profiles[1].moves_session = false;
            },
            "gpt-6.2-sol codex-1",
            Some(New),
        ),
        (
            "an unverified session starts fresh",
            |_, prior| prior.session_verified = false,
            "gpt-6.2-sol codex-2",
            Some(New),
        ),
        (
            "never another model",
            |setup, _| setup.hold(&[CODEX_1, CODEX_2]),
            "refused no_eligible_option",
            None,
        ),
        (
            "a verified session goes on with a paused model",
            |setup, _| setup.pause("codex", SOL),
            "gpt-6.2-sol codex-2",
            Some(Resume),
        ),
        (
            "a new session does not",
            |setup, prior| {
                setup.pause("codex", SOL);
                prior.session_verified = false;
            },
            "refused no_eligible_option",
            None,
        ),
        (
            "its overflow account, while a primary one has room",
            |setup, prior| {
                setup.overflow(CODEX_3);
                prior.account_id = CODEX_3.into();
            },
            "gpt-6.2-sol codex-3",
            Some(Resume),
        ),
        (
            "an admitted override outside the table",
            |_, prior| {
                prior.tuple = tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Medium));
                prior.tier = None;
                prior.account_id = CLAUDE_2.into();
            },
            "claude-opus-5-5 claude-2",
            Some(Resume),
        ),
        (
            "the owner's model rule still applies",
            |_, prior| {
                prior.tuple = fable();
                prior.account_id = CLAUDE_2.into();
            },
            "refused no_eligible_option",
            None,
        ),
    ];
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
    fn table(setup: &mut Setup, options: Value) {
        setup.policy["kinds"]["implementation"] = options;
    }
    fn stopped(setup: &mut Setup, account: &str, minutes_ago: i64) {
        setup.request.limit_stops.push(LimitStop {
            account_id: account.into(),
            window: Some("seven_day".into()),
            at: NOW - minutes_ago * MINUTE,
        });
    }
    let cases: &[Retried] = &[
        (
            "a stronger tier, in table order",
            Failure::Model,
            |_, prior| {
                prior.tuple = tuple(AccountClient::ClaudeCode, SONNET, Some(Effort::High));
            },
            "gpt-6.2-sol codex-1",
            Some(New),
        ),
        (
            "more effort at the same tier, from the fallback table",
            Failure::Model,
            |_, _| {},
            "claude-opus-5-5 claude-1",
            Some(New),
        ),
        (
            "a stronger tier goes before more effort",
            Failure::Model,
            |setup, prior| {
                table(
                    setup,
                    json!([
                        {"client": "codex", "model": "gpt-6.1-terra", "tier": 2, "effort": "high"},
                        {"client": "claude_code", "model": SONNET, "tier": 3, "effort": "medium"},
                    ]),
                );
                prior.tuple = tuple(AccountClient::Codex, "gpt-6.1-terra", Some(Effort::Medium));
                prior.tier = Some(2);
            },
            "claude-sonnet-5-5 claude-1",
            Some(New),
        ),
        (
            "nothing is stronger",
            Failure::Model,
            |_, prior| {
                prior.kind = Kind::Critical;
                prior.risk = Risk::High;
                prior.tuple = tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Xhigh));
            },
            "refused no_stronger_option",
            None,
        ),
        (
            "a stronger option without room is not the end of the table",
            Failure::Model,
            |setup, prior| {
                prior.tuple = tuple(AccountClient::ClaudeCode, SONNET, Some(Effort::High));
                setup.hold(&[CLAUDE_1, CLAUDE_2, CODEX_1, CODEX_2, AGY_1]);
            },
            "refused no_eligible_option",
            None,
        ),
        (
            "findings go back to the same session",
            Failure::Review,
            |_, prior| {
                prior.tuple = opus();
                prior.account_id = CLAUDE_2.into();
            },
            "claude-opus-5-5 claude-2",
            Some(Resume),
        ),
        (
            "a broken environment too, on the tuple's other account if need be",
            Failure::Env,
            |setup, prior| {
                prior.tuple = opus();
                prior.account_id = CLAUDE_2.into();
                setup.hold(&[CLAUDE_2]);
            },
            "claude-opus-5-5 claude-1",
            Some(Move),
        ),
        (
            "then the normal order",
            Failure::Env,
            |setup, prior| {
                prior.tuple = opus();
                prior.account_id = CLAUDE_2.into();
                setup.hold(&[CLAUDE_1, CLAUDE_2]);
            },
            "gpt-6.2-sol codex-1",
            Some(New),
        ),
        (
            "a corrected brief starts a fresh session",
            Failure::Brief,
            |_, prior| {
                prior.tuple = opus();
                prior.account_id = CLAUDE_2.into();
            },
            "claude-opus-5-5 claude-2",
            Some(New),
        ),
        (
            "a limit moves the tuple to another account",
            Failure::Limit,
            |_, _| {},
            "gpt-6.2-sol codex-2",
            Some(Move),
        ),
        (
            "and then follows the table, without the stopped account",
            Failure::Limit,
            |setup, _| setup.hold(&[CODEX_2]),
            "gemini-4-neon-xhigh agy-1",
            Some(New),
        ),
        (
            "an account an earlier attempt stopped on stays out",
            Failure::Limit,
            |setup, _| {
                stopped(setup, CODEX_1, 1);
                stopped(setup, CODEX_2, 0);
                setup.used(CODEX_1, 95.0, 10.0);
            },
            "gemini-4-neon-xhigh agy-1",
            Some(New),
        ),
        (
            "until a later reading shows room in that window",
            Failure::Limit,
            |setup, _| {
                stopped(setup, CODEX_1, 30);
                setup.hold(&[CODEX_2]);
            },
            "gpt-6.2-sol codex-1",
            Some(Resume),
        ),
        (
            "no capacity blocks the model on every account",
            Failure::Capacity {
                at: NOW - 10 * MINUTE,
            },
            |_, _| {},
            "gemini-4-neon-xhigh agy-1",
            Some(New),
        ),
        (
            "for thirty minutes",
            Failure::Capacity {
                at: NOW - 30 * MINUTE,
            },
            |_, _| {},
            "gpt-6.2-sol codex-1",
            Some(New),
        ),
        (
            "also when the model id carries the effort",
            Failure::Capacity {
                at: NOW - 10 * MINUTE,
            },
            |_, prior| {
                prior.kind = Kind::Research;
                prior.tuple = tuple(AccountClient::Antigravity, "gemini-4-neon-high", None);
                prior.account_id = AGY_1.into();
            },
            "gemini-4-neon-medium agy-1",
            Some(New),
        ),
        (
            "a billing failure never resumes",
            Failure::Billing,
            |_, _| {},
            "gpt-6.2-sol codex-1",
            Some(New),
        ),
        (
            "a safety refusal stops for the lead",
            Failure::ContentFilter,
            |_, _| {},
            "refused content_filter",
            None,
        ),
    ];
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
    table(
        &mut setup,
        json!([
            {"client": "codex", "model": SOL, "tier": 4, "effort": "high"},
            {"client": "codex", "model": SOL, "tier": 4, "effort": "xhigh"},
            {"client": "codex", "model": SOL, "tier": 4, "effort": "medium"},
        ]),
    );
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
    first.needs.web = true;
    setup.request.risk = Some(Risk::Low);
    setup.request.needs.shell = true;
    setup.request.intent = Intent::Retry(first, Failure::Env);
    let decision = setup.decide();
    assert_eq!(decision.risk, Risk::High);
    assert!(decision.needs.web && decision.needs.shell);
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
    let cases: &[Overridden] = &[
        (
            "a listed tuple",
            opus(),
            None,
            None,
            |_| {},
            "claude-opus-5-5 claude-1",
        ),
        (
            "on a named account",
            opus(),
            Some(CLAUDE_2),
            None,
            |_| {},
            "claude-opus-5-5 claude-2",
        ),
        (
            "not on another one",
            opus(),
            Some(CLAUDE_2),
            None,
            |setup| setup.hold(&[CLAUDE_2]),
            "refused no_eligible_option",
        ),
        (
            "an unlisted tuple",
            tuple(AccountClient::ClaudeCode, OPUS, Some(Effort::Low)),
            None,
            None,
            |_| {},
            "refused unlisted_tuple",
        ),
        (
            "an unlisted tuple with the owner's word",
            fable(),
            None,
            Some(fable()),
            |setup| {
                setup.request.kind = Kind::Research;
                setup.policy["owner"]["effort_ceiling"] = json!("medium");
            },
            "claude-fable-5-2 claude-1",
        ),
        (
            "the owner's word for another tuple",
            fable(),
            None,
            Some(opus()),
            |setup| setup.request.kind = Kind::Research,
            "refused exception_mismatch",
        ),
        (
            "a pause outranks the exception",
            fable(),
            None,
            Some(fable()),
            |setup| setup.pause("claude_code", FABLE),
            "refused no_eligible_option",
        ),
        (
            "high risk outranks the exception",
            tuple(AccountClient::ClaudeCode, FABLE, Some(Effort::Medium)),
            None,
            Some(tuple(
                AccountClient::ClaudeCode,
                FABLE,
                Some(Effort::Medium),
            )),
            |setup| setup.request.risk = Some(Risk::High),
            "refused no_eligible_option",
        ),
        (
            "an overflow account while a primary one has room",
            sol(),
            Some(CODEX_3),
            None,
            |setup| setup.overflow(CODEX_3),
            "refused no_eligible_option",
        ),
        (
            "an overflow account after the primary pool",
            sol(),
            Some(CODEX_3),
            None,
            |setup| {
                setup.overflow(CODEX_3);
                setup.hold(&[CODEX_1, CODEX_2]);
            },
            "gpt-6.2-sol codex-3",
        ),
    ];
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
        room_percent: 90,
        fresh_ms: 300_000,
        profiles: profiles(),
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
    for (weekly_share, five_hour_share, ceiling, (weekly, five), expected) in [
        (Some(50), None, None, (49.9, 10.0), None),
        (
            Some(50),
            None,
            None,
            (50.0, 10.0),
            Some(("share_reached", WEEK_RESET)),
        ),
        (None, Some(30), None, (80.0, 29.9), None),
        (
            None,
            Some(30),
            None,
            (10.0, 30.0),
            Some(("share_reached", NOW + 3 * HOUR)),
        ),
        (None, None, Some(60), (59.9, 10.0), None),
        (
            None,
            None,
            Some(60),
            (60.0, 10.0),
            Some(("ceiling_reached", WEEK_RESET)),
        ),
    ] {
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
    assert_eq!(pick(), "refused no_eligible_option");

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
    assert_eq!(source(), AccountPlanSource::Default);
    assert_eq!(
        pick(),
        "claude-sonnet-5-5 claude-1",
        "the default's share holds"
    );

    fixture.allow(PROJECT, CODEX_1, 0);
    assert_eq!(source(), AccountPlanSource::Legacy);
    assert_eq!(pick(), "gpt-6.2-sol codex-1");
    fixture.share_limit(PROJECT, Some(40));
    assert_eq!(
        pick(),
        "refused no_eligible_option",
        "the saved share holds"
    );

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
    assert_eq!(pick(), "gpt-6.2-sol codex-1");
    execute(
        &fixture,
        &format!("UPDATE accounts SET removed_at = 5 WHERE id = '{CODEX_1}'"),
    );
    assert_eq!(pick(), "gpt-6.2-sol codex-2", "overflow at its maximum");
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
        assert_eq!(outcome(&read()), "gpt-6.2-sol codex-1", "{change}");
        start(&format!("next-{index}"), 1);
        assert_eq!(reasons(&read(), SOL, CODEX_1), ["burst_cap"], "{change}");
    }
    // Seven recent starts are left, and an old one that is still being admitted is the eighth.
    execute(
        &fixture,
        "UPDATE generations SET started_at = 0 WHERE terminal_id = 'next-0'",
    );
    assert_eq!(outcome(&read()), "gpt-6.2-sol codex-1");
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
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.method', 'apikey') WHERE id = '{CODEX_2}'"
        ),
    );
    assert_eq!(reasons(&read(), SOL, CODEX_2), ["billing_unverified"]);
    assert_eq!(outcome(&read()), "gemini-4-neon-xhigh agy-1");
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
    assert_eq!(outcome(&decision), "gemini-4-neon-xhigh agy-1");
    assert_eq!(
        reasons(&decision, "claude-opus-5-5-high", AGY_1),
        ["vendor_limit_reached", "no_room"]
    );
}

#[test]
fn a_review_reads_its_authors_from_the_task_journal() {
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
               created_at, opened_at, updated_at)
             VALUES ('{TASK}', '{PROJECT}', 'T-1', 'Task', 'implementation', 'open', 'pm',
               '{{\"kind\":\"owner\"}}', 0, 0, 0);
             INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor,
               started_at, ended_at)
             VALUES ('first', '{TASK}', '{AUTHOR}', 'work', 1, '{{\"kind\":\"core\"}}', 1, 2),
                    ('fix', '{TASK}', '{AUTHOR}', 'work', 2, '{{\"kind\":\"core\"}}', 3, 4);
             INSERT INTO assignment_generations (assignment_id, terminal_id, generation, client,
               model, vendors, started_at)
             VALUES ('first', 't1', 1, 'codex', '{SOL}', '[\"openai\"]', 1),
                    ('fix', 't2', 1, 'claude_code', '{OPUS}', '[\"anthropic\"]', 3);"
        ),
    );
    let review = |project: &str, reviewer: &str| {
        let mut inputs = inputs();
        inputs.project_id = project.into();
        inputs.review = Some(ReviewInput {
            task_id: TASK.into(),
            reviewer: holder(reviewer),
            same_maker_approved: false,
            excluded_makers: Vec::new(),
        });
        inputs
    };
    let decision = decide(&fixture, Kind::Review, review(PROJECT, REVIEWER));
    assert_eq!(outcome(&decision), "gemini-4-neon-xhigh agy-1");
    assert_eq!(
        decision.excluded_makers,
        [TaskVendor::Anthropic, TaskVendor::Openai]
    );
    let decision = decide(&fixture, Kind::Review, review(PROJECT, AUTHOR));
    assert_eq!(reasons(&decision, NEON_XHIGH, AGY_1), ["same_role"]);

    fixture.project(REVIEWER, 0, false);
    let crossed = fixture.with(|store| Snapshot::read(store, review(REVIEWER, AUTHOR)));
    assert!(crossed.is_err(), "a task of another project");
}

// Findings of the first review.

const HOSTED_OPUS: &str = "claude-opus-5-5-high";

#[test]
fn an_unverified_billing_route_is_never_picked() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    add_account(&fixture, CODEX_1, AccountClient::Codex, 10.0, 10.0);
    add_account(&fixture, CODEX_2, AccountClient::Codex, 10.0, 10.0);
    add_account(&fixture, AGY_1, AccountClient::Antigravity, 10.0, 10.0);
    save_plan(&fixture, 0, managed_plan(&[CODEX_1, CODEX_2, AGY_1], &[]));
    let row = fixture
        .with(|store| store.account(CODEX_1))
        .unwrap()
        .unwrap();
    std::fs::write(
        row.canonical.as_path().join("config.toml"),
        "model_provider = \"custom\"\n",
    )
    .unwrap();
    let decision = decide(&fixture, Kind::Implementation, inputs());
    assert_eq!(
        (
            reasons(&decision, SOL, CODEX_1),
            reasons(&decision, NEON_XHIGH, AGY_1),
            outcome(&decision),
        ),
        (
            vec!["billing_unverified"],
            vec!["billing_unverified"],
            "gpt-6.2-sol codex-2".to_owned(),
        )
    );
}

#[test]
fn a_model_no_adapter_reports_is_never_picked() {
    let mut setup = Setup::new(Kind::Implementation);
    setup.policy["kinds"]["implementation"][0]["model"] = json!("gpt-6.2-soul");
    let decision = setup.decide();
    assert_eq!(outcome(&decision), "gemini-4-neon-xhigh agy-1");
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
        needs: decision.needs,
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
    setup.policy["kinds"]["implementation"] = json!([
        {"client": "codex", "model": SOL, "tier": 4, "effort": null},
        {"client": "codex", "model": SOL, "tier": 4, "effort": "high"},
    ]);
    let first = recorded(&setup.decide());
    let policy = setup.policy.clone();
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
    let retiered = |policy: &mut Value| {
        policy["kinds"]["implementation"] = json!([
            {"client": "codex", "model": SOL, "tier": 1, "effort": null},
            {"client": "codex", "model": "gpt-6-luna", "tier": 2, "effort": "high"},
        ]);
    };
    assert_eq!(
        [
            later(Intent::Continue(first.clone()), |_| {}),
            later(Intent::Continue(first.clone()), lower),
            later(Intent::Retry(first.clone(), Failure::Env), lower),
            later(Intent::Retry(first.clone(), Failure::Model), |_| {}),
            later(Intent::Retry(first, Failure::Model), retiered),
        ],
        [
            "Some(Medium) Resume",
            "no_eligible_option",
            "Some(Low) New",
            "Some(High) New",
            "no_stronger_option",
        ]
    );
}

#[test]
fn a_fresh_overflow_start_waits_for_the_whole_primary_pool() {
    use Kind::Implementation;
    const PRIMARY: &str = "gpt-6.2-sol codex-1";
    fn overflowed(setup: &mut Setup) -> Prior {
        setup.overflow(CODEX_3);
        prior(sol(), 4, CODEX_3)
    }
    check(&[
        (
            "a corrected brief",
            Implementation,
            |setup| setup.request.intent = Intent::Retry(overflowed(setup), Failure::Brief),
            PRIMARY,
        ),
        (
            "an unverified continuation",
            Implementation,
            |setup| {
                let mut prior = overflowed(setup);
                prior.session_verified = false;
                setup.request.intent = Intent::Continue(prior);
            },
            PRIMARY,
        ),
        (
            "an override only the overflow pool can run",
            Implementation,
            |setup| {
                setup.account(CLAUDE_2).pool = Pool::Overflow;
                setup.hold(&[CLAUDE_1]);
                setup.request.intent = Intent::Override {
                    tuple: opus(),
                    account_id: None,
                    exception: None,
                };
            },
            "refused no_eligible_option",
        ),
    ]);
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
    const DEMOTED: &str = "gemini-4-neon-xhigh agy-1";
    check(&[
        (
            "the high-risk margin, 67 hours away",
            Implementation,
            |setup| {
                pace(setup, 35.5);
                setup.snapshot.room_percent = 100;
                setup.request.risk = Some(Risk::High);
            },
            DEMOTED,
        ),
        (
            "the room limit, 67 hours away",
            Implementation,
            |setup| pace(setup, 35.5),
            DEMOTED,
        ),
        (
            "the new worker room, 60 hours away",
            Implementation,
            |setup| {
                pace(setup, 37.0);
                for id in [CODEX_1, CODEX_2] {
                    setup.policy["account_rules"][id] = json!({"new_worker_room_pct": 30});
                }
            },
            DEMOTED,
        ),
    ]);
}

#[test]
fn the_claude_reserve_counts_startable_accounts_and_moves_hosted_claude() {
    use Kind::Critical;
    fn scarce(setup: &mut Setup) {
        setup.used(CLAUDE_1, 60.0, 10.0);
        setup.history(CLAUDE_1, &[(13, 20.0)]);
        setup.used(CLAUDE_2, 95.0, 10.0);
    }
    check(&[
        (
            "another account at its burst cap",
            Critical,
            |setup| {
                scarce(setup);
                let mut capped = account(QWEN_1, AccountClient::ClaudeCode, Pool::Primary);
                capped.starts = vec![
                    RecentStart {
                        at: NOW,
                        pending: false,
                    };
                    8
                ];
                setup.snapshot.accounts.push(capped);
            },
            "gpt-6.2-sol codex-1",
        ),
        (
            "a Claude model of another client",
            Critical,
            |setup| {
                scarce(setup);
                setup.policy["kinds"]["critical"] = json!([
                    {"client": "antigravity", "model": HOSTED_OPUS, "tier": 4, "effort": null},
                    {"client": "codex", "model": SOL, "tier": 4, "effort": "high"},
                ]);
            },
            "gpt-6.2-sol codex-1",
        ),
    ]);
}

#[test]
fn a_review_needs_an_open_task_an_offered_subject_and_a_round() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    add_account(&fixture, CODEX_1, AccountClient::Codex, 10.0, 10.0);
    save_plan(&fixture, 0, managed_plan(&[CODEX_1], &[]));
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
    let review = |change: &str| {
        execute(&fixture, change);
        let mut inputs = inputs();
        inputs.review = Some(ReviewInput {
            task_id: TASK.into(),
            reviewer: holder(REVIEWER),
            same_maker_approved: false,
            excluded_makers: Vec::new(),
        });
        outcome(&decide(&fixture, Kind::Review, inputs))
    };
    assert_eq!(
        [
            review(""),
            review("UPDATE tasks SET head = 'aaaa'"),
            review(&format!(
                "INSERT INTO review_receipts (id, task_id, assignment_id, round, subject, by_actor,
                   vendors, author_vendors, verdict, report_id, at)
                 VALUES ('r1', '{TASK}', 'first', 1, '{{}}', '{{}}', '[]', '[]', 'changes', 'x', 5)"
            )),
            review("DELETE FROM review_receipts; UPDATE tasks SET state = 'closed'"),
        ],
        [
            "refused review_subject_required",
            "gpt-6.2-sol codex-1",
            "refused round_limit",
            "refused task_closed",
        ]
    );
}
