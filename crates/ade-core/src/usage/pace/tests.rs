//! The pace of a subscription as Limits shows it, and the choice made from the same readings.

use serde_json::{Value, json};

use super::*;
use crate::{
    pick::{
        ActivePolicy, Effort, Inputs, Intent, Kind, Need, Outcome, POLICY_FILE, Profile, Purpose,
        Request, Risk, Room, Snapshot, evaluate,
    },
    store::account_plan::{AccountPlan, AccountPlanEntry},
    supervisor::now,
    usage::{
        fixture::{AccountSpec, Fixture, reading, window},
        limits,
    },
    wire::{
        accounts::{
            AccountClient, AccountLimitWindow, AccountProjectEntry, LimitSource, LimitVerdict,
            parse_limit_timestamp,
        },
        usage::{UsageLimitsAccount, UsageLimitsArgs},
    },
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const AS_OF: i64 = 1_800_000_000_000;
const FRESH: i64 = 300_000;
const SOON: i64 = AS_OF + 3 * HOUR;
const WEEK_END: i64 = AS_OF + 72 * HOUR;

const PROJECT: &str = "0198c000-0000-7000-8000-0000000000a1";
const FIRST: &str = "0198c000-0000-7000-8000-0000000000c1";
const SECOND: &str = "0198c000-0000-7000-8000-0000000000c2";
const CODEX: &str = "0198c000-0000-7000-8000-0000000000d1";

const OPUS: &str = "claude-opus-5-5";
const SOL: &str = "gpt-6.2-sol";

use UsagePaceReasonCode::{
    ClaudeWeekSpare, HighRiskMargin, NewWorkerRoom, NoRoom, ReserveReached, WeeklyPace,
};

/// The release policy with some of it changed.
fn policy(edit: impl FnOnce(&mut Value)) -> ActivePolicy {
    let mut document = serde_json::to_value(&*ActivePolicy::release()).unwrap();
    edit(&mut document);
    ActivePolicy::parse(document.to_string().as_bytes()).unwrap()
}

fn rule(reserve: u8, new_worker_room: u8) -> ActivePolicy {
    policy(|policy| {
        policy["account_rules"][FIRST] =
            json!({"reserve_pct": reserve, "new_worker_room_pct": new_worker_room});
    })
}

/// A five-hour window and a week with this use.
fn used(five_hour: f64, week: f64) -> Vec<AccountLimitWindow> {
    vec![
        window("five_hour", Some(five_hour), Some(SOON)),
        window("seven_day", Some(week), Some(WEEK_END)),
    ]
}

fn spec(
    id: &'static str,
    client: AccountClient,
    read_at: i64,
    windows: Vec<AccountLimitWindow>,
) -> AccountSpec {
    let mut spec = AccountSpec::new(id, client, 1);
    if client == AccountClient::Codex {
        spec.sign_in.method = Some("chatgpt".into());
    }
    let source = match client {
        AccountClient::Codex => LimitSource::CodexAppServer,
        _ => LimitSource::ClaudeStatusline,
    };
    spec.reading = Some(reading(source, read_at, LimitVerdict::Room, windows));
    spec
}

fn claude(windows: Vec<AccountLimitWindow>) -> AccountSpec {
    spec(FIRST, AccountClient::ClaudeCode, AS_OF, windows)
}

/// The use of the week six hours before `read_at`, in the same windows.
fn six_hours_before(fixture: &Fixture, id: &str, read_at: i64, week: f64) {
    let earlier = reading(
        LimitSource::CodexAppServer,
        read_at - 6 * HOUR,
        LimitVerdict::Room,
        used(10.0, week),
    );
    fixture.with(|store| {
        store
            .connection()
            .execute(
                "UPDATE account_readings SET reading = json_set(reading, '$.history', json(?2))
                 WHERE account_id = ?1",
                rusqlite::params![id, serde_json::to_string(&[earlier]).unwrap()],
            )
            .unwrap()
    });
}

fn limits(fixture: &Fixture, policy: &ActivePolicy, room: Room) -> UsageLimitsResult {
    let rules = ForNewWorkers {
        policy,
        room,
        at: AS_OF,
    };
    fixture.with(|store| {
        let mut result = limits::compute(
            &fixture.service.platform,
            &fixture.service.accounts.limits,
            store,
            None,
            AS_OF,
            FRESH,
            None,
        )
        .unwrap();
        add(store, &rules, &mut result).unwrap();
        result
    })
}

/// One account with nothing saved for the bounds of room.
fn one(spec: AccountSpec, policy: &ActivePolicy) -> UsageLimitsAccount {
    with_room(spec, policy, Room(None))
}

fn with_room(spec: AccountSpec, policy: &ActivePolicy, room: Room) -> UsageLimitsAccount {
    let fixture = Fixture::new();
    fixture.account(spec);
    limits(&fixture, policy, room).accounts.remove(0)
}

fn reasons(account: &UsageLimitsAccount) -> Vec<(UsagePaceReasonCode, &str)> {
    let pace = account.pace.as_ref().expect("a subscription has a pace");
    assert_eq!((pace.mode, &pace.until), (UsagePaceMode::Slowed, &None));
    (pace.reasons.iter())
        .map(|reason| (reason.reason, reason.window.as_str()))
        .collect()
}

/// The room of each window, to a tenth of a point.
fn room(account: &UsageLimitsAccount) -> Vec<Option<f64>> {
    let (UsageLimitsReading::Fresh(body) | UsageLimitsReading::Stale(body)) = &account.reading
    else {
        panic!("no windows in {:?}", account.reading);
    };
    (body.windows.iter())
        .map(|window| {
            let room = window.room_percent.as_ref()?.as_f64()?;
            Some((room * 10.0).round() / 10.0)
        })
        .collect()
}

#[test]
fn each_reason_is_given_from_its_own_bound() {
    const FIVE: &str = "five_hour";
    const WEEK: &str = "seven_day";
    /// The rule, the use of both windows and the reasons.
    type Case = (
        &'static str,
        (u8, u8),
        (f64, f64),
        &'static [(UsagePaceReasonCode, &'static str)],
    );
    let cases: &[Case] = &[
        ("far from every bound", (0, 0), (10.0, 40.0), &[]),
        ("the start bound", (0, 0), (98.0, 40.0), &[(NoRoom, FIVE)]),
        (
            "just below the start bound",
            (0, 0),
            (97.9, 40.0),
            &[(HighRiskMargin, FIVE)],
        ),
        (
            "the reserve",
            (15, 0),
            (85.0, 40.0),
            &[(ReserveReached, FIVE)],
        ),
        ("below the reserve", (15, 0), (84.9, 40.0), &[]),
        (
            "the room of started work",
            (5, 15),
            (80.1, 40.0),
            &[(NewWorkerRoom, FIVE)],
        ),
        ("at that room", (5, 15), (80.0, 40.0), &[]),
        (
            "important work",
            (0, 0),
            (90.0, 40.0),
            &[(HighRiskMargin, FIVE)],
        ),
        (
            "a nearly used Claude week",
            (0, 0),
            (10.0, 90.0),
            &[(HighRiskMargin, WEEK), (ClaudeWeekSpare, WEEK)],
        ),
        ("below that week", (0, 0), (20.0, 89.9), &[]),
        (
            "that week up to the start bound",
            (0, 0),
            (20.0, 97.9),
            &[(HighRiskMargin, WEEK), (ClaudeWeekSpare, WEEK)],
        ),
        (
            "a week at the start bound",
            (0, 0),
            (20.0, 98.0),
            &[(NoRoom, WEEK)],
        ),
        (
            "two windows with different reasons",
            (0, 0),
            (99.0, 92.0),
            &[
                (NoRoom, FIVE),
                (HighRiskMargin, WEEK),
                (ClaudeWeekSpare, WEEK),
            ],
        ),
        (
            "the stronger reason alone",
            (5, 10),
            (10.0, 99.0),
            &[(NoRoom, WEEK)],
        ),
        (
            "the reserve before the room of started work",
            (5, 10),
            (10.0, 96.0),
            &[(ReserveReached, WEEK)],
        ),
    ];
    for &(name, (reserve, new), (five, week), expected) in cases {
        let account = one(claude(used(five, week)), &rule(reserve, new));
        assert_eq!(reasons(&account), expected, "{name}");
    }
}

#[test]
fn a_full_group_of_models_leaves_the_other_group_its_starts() {
    let windows = |client, name: &str| {
        let mut windows = used(10.0, 99.0);
        windows[1].name = name.into();
        windows[1].window_minutes = Some(10_080);
        windows.push(window("Claude and GPT models.weekly", Some(20.0), None));
        let mut spec = spec(FIRST, client, AS_OF, windows);
        spec.reading.as_mut().unwrap().source = LimitSource::AgyUsage;
        one(spec, &rule(0, 0))
    };
    let said = |account: &UsageLimitsAccount| {
        let reasons = &account.pace.as_ref().unwrap().reasons;
        let said = reasons.iter();
        said.map(|reason| (reason.reason, reason.window.clone(), reason.some_models))
            .collect::<Vec<_>>()
    };
    let gemini = "Gemini Models.weekly";
    let account = windows(AccountClient::Antigravity, gemini);
    assert_eq!(said(&account), [(NoRoom, gemini.into(), true)]);
    assert_eq!(room(&account), [Some(88.0), Some(0.0), Some(78.0)]);
    // A group the core does not know binds every model, as every window of another client does.
    for (client, name) in [
        (AccountClient::Antigravity, "New models.weekly"),
        (AccountClient::ClaudeCode, gemini),
    ] {
        assert_eq!(said(&windows(client, name)), [(NoRoom, name.into(), false)]);
    }
}

#[test]
fn a_reason_names_its_use_and_the_reset_of_its_window() {
    let account = one(claude(used(99.0, 92.0)), &rule(0, 0));
    let said: Vec<_> = (account.pace.unwrap().reasons.into_iter())
        .map(|reason| {
            assert_eq!(reason.runs_out_at, None);
            (reason.used_percent.as_f64(), reason.until)
        })
        .collect();
    let (soon, week) = (Some(timestamp(SOON)), Some(timestamp(WEEK_END)));
    assert_eq!(
        said,
        [
            (Some(99.0), soon),
            (Some(92.0), week.clone()),
            (Some(92.0), week)
        ]
    );

    // An end taken from the length of the window is no reset the vendor named.
    let account = one(
        claude(vec![window("five_hour", Some(99.0), None)]),
        &rule(0, 0),
    );
    assert_eq!(reasons(&account), [(NoRoom, "five_hour")]);
    assert_eq!(account.pace.unwrap().reasons[0].until, None);
}

#[test]
fn the_room_counts_to_the_lowest_bound_and_never_below_zero() {
    let room_of = |windows, policy: &ActivePolicy| room(&one(claude(windows), policy));
    let plain = rule(0, 0);
    assert_eq!(room_of(used(10.0, 40.5), &plain), [Some(88.0), Some(57.5)]);
    assert_eq!(room_of(used(98.0, 100.0), &plain), [Some(0.0), Some(0.0)]);
    assert_eq!(
        room_of(used(10.0, 40.0), &rule(5, 15)),
        [Some(70.0), Some(40.0)]
    );

    // A saved bound is the room, and is itself still inside.
    let saved = |week| with_room(claude(used(10.0, week)), &plain, Room(Some(80)));
    assert_eq!(room(&saved(70.0)), [Some(70.0), Some(10.0)]);
    assert_eq!(reasons(&saved(80.0)), []);
    assert_eq!(reasons(&saved(80.1)), [(NoRoom, "seven_day")]);

    // The ceiling takes the room away and has its own line, so it is no reason here.
    let mut capped = claude(used(10.0, 70.0));
    capped.ceiling = Some(60);
    let account = one(capped, &plain);
    assert_eq!(room(&account), [Some(50.0), Some(0.0)]);
    assert_eq!(reasons(&account), []);
}

#[test]
fn a_window_that_is_over_or_has_no_percent_has_no_room_and_no_reason() {
    let plain = rule(0, 0);
    let over = vec![
        window("five_hour", Some(99.0), Some(AS_OF - HOUR)),
        window("seven_day", Some(99.0), Some(AS_OF)),
    ];
    let account = one(claude(over), &plain);
    assert_eq!((reasons(&account), room(&account)), (vec![], vec![None; 2]));

    let account = one(claude(vec![window("five_hour", None, Some(SOON))]), &plain);
    assert_eq!((reasons(&account), room(&account)), (vec![], vec![None]));

    // Used up without a percent: the vendor's word is enough for the reason.
    let mut reached = window("five_hour", None, Some(SOON));
    reached.reached = true;
    let account = one(claude(vec![reached]), &plain);
    assert_eq!(reasons(&account), [(NoRoom, "five_hour")]);
    assert_eq!(room(&account), [None]);

    let mut unread = claude(Vec::new());
    unread.reading = None;
    assert_eq!(reasons(&one(unread, &plain)), []);
}

#[test]
fn the_weekly_pace_is_said_for_a_client_that_is_used_while_its_week_lasts() {
    let shown = |client, read_at, week, before| {
        let fixture = Fixture::new();
        let id = if client == AccountClient::Codex {
            CODEX
        } else {
            FIRST
        };
        let mut spec = spec(id, client, read_at, used(10.0, week));
        if let Some(reading) = &mut spec.reading {
            reading.source = LimitSource::CodexAppServer;
        }
        fixture.account(spec);
        six_hours_before(&fixture, id, read_at, before);
        limits(&fixture, &rule(0, 0), Room(None)).accounts.remove(0)
    };
    // Four points an hour: 98% comes 14.5 hours after the reading, long before the reset.
    let account = shown(AccountClient::Codex, AS_OF, 40.0, 16.0);
    assert_eq!(reasons(&account), [(WeeklyPace, "seven_day")]);
    let reason = &account.pace.as_ref().unwrap().reasons[0];
    assert_eq!(reason.until, Some(timestamp(WEEK_END)));
    let out = parse_limit_timestamp(reason.runs_out_at.as_ref().unwrap()).unwrap();
    let expected = AS_OF + 14 * HOUR + 30 * MINUTE;
    assert!((out - expected).abs() < 1_000, "{out} and {expected}");

    let nearly = shown(AccountClient::Codex, AS_OF, 92.0, 80.0);
    assert_eq!(
        reasons(&nearly),
        [(HighRiskMargin, "seven_day"), (WeeklyPace, "seven_day")]
    );
    let lasts = shown(AccountClient::Codex, AS_OF, 40.0, 39.0);
    assert_eq!(reasons(&lasts), []);
    // An old reading does not tell the rate now, and no work uses Claude only while it lasts.
    let stale = shown(AccountClient::Codex, AS_OF - HOUR, 40.0, 16.0);
    assert_eq!(reasons(&stale), []);
    let claude = shown(AccountClient::ClaudeCode, AS_OF, 40.0, 16.0);
    assert_eq!(reasons(&claude), []);
}

fn save_plan(fixture: &Fixture, accounts: &[&str]) {
    let entry = |id: &&str| AccountPlanEntry {
        account: AccountProjectEntry {
            account_id: (*id).into(),
            client: None,
            spend_cap: None,
        },
        limit_share_percent: None,
        five_hour_share_percent: None,
    };
    let plan = AccountPlan {
        auto_move: false,
        allowed: accounts.iter().map(entry).collect(),
        overflow: Vec::new(),
    };
    fixture.project(PROJECT, 0, false);
    let store = fixture.service.store_handle().unwrap();
    (store.lock().unwrap())
        .replace_account_plan(PROJECT, 0, plan)
        .unwrap();
}

/// The account a new worker of the project gets.
fn chosen(fixture: &Fixture, policy: &ActivePolicy, room: Room, risk: Risk) -> Option<String> {
    let profile = |client, model: &str| Profile {
        client,
        model: model.into(),
        installed: true,
        capabilities: [Need::Shell, Need::Resume].into(),
        efforts: Effort::ALL.into(),
        moves_session: true,
    };
    let inputs = Inputs {
        project_id: PROJECT.into(),
        at: AS_OF,
        room_percent: room,
        fresh_ms: FRESH,
        profiles: vec![
            profile(AccountClient::ClaudeCode, OPUS),
            profile(AccountClient::Codex, SOL),
        ],
        billing_verified: [FIRST, SECOND, CODEX].map(str::to_owned).into(),
        listed: Default::default(),
        holds: Vec::new(),
        capacity_blocks: Vec::new(),
        review: None,
    };
    let snapshot = fixture.with(|store| Snapshot::read(store, inputs)).unwrap();
    let request = Request {
        project_id: PROJECT.into(),
        kind: Kind::Implementation,
        risk: Some(risk),
        needs: Default::default(),
        image_attachments: false,
        intent: Intent::New {
            unbound_worker: true,
        },
        purpose: Purpose::Start,
        limit_stops: Vec::new(),
    };
    match evaluate(policy, &request, &snapshot).outcome {
        Outcome::Selected(selection) => Some(selection.account_id),
        Outcome::Refused { .. } => None,
    }
}

/// Implementation runs on these rows alone.
fn rows(reserve: u8, new_worker_room: u8, rows: Value) -> ActivePolicy {
    policy(|policy| {
        policy["kinds"]["implementation"] = rows;
        policy["account_rules"][FIRST] =
            json!({"reserve_pct": reserve, "new_worker_room_pct": new_worker_room});
    })
}

#[test]
fn the_account_called_slowed_is_the_one_the_choice_avoids() {
    let opus = json!([{"client": "claude_code", "model": OPUS, "tier": 5, "effort": "high"}]);
    /// The first account's rule and use, the saved bound and the reasons.
    type Case = (
        (u8, u8),
        (f64, f64),
        Option<u8>,
        &'static [UsagePaceReasonCode],
    );
    let cases: &[Case] = &[
        ((0, 0), (10.0, 40.0), None, &[]),
        ((0, 0), (98.0, 40.0), None, &[NoRoom]),
        ((0, 0), (97.0, 40.0), None, &[HighRiskMargin]),
        ((0, 0), (81.0, 40.0), Some(80), &[NoRoom]),
        ((0, 0), (80.0, 40.0), Some(80), &[]),
        ((15, 0), (86.0, 40.0), None, &[ReserveReached]),
        ((0, 15), (85.0, 40.0), None, &[]),
        ((0, 15), (85.1, 40.0), None, &[NewWorkerRoom]),
        (
            (0, 0),
            (10.0, 91.0),
            None,
            &[HighRiskMargin, ClaudeWeekSpare],
        ),
    ];
    for &((reserve, new), (five, week), saved, expected) in cases {
        let fixture = Fixture::new();
        fixture.account(claude(used(five, week)));
        fixture.account(spec(
            SECOND,
            AccountClient::ClaudeCode,
            AS_OF,
            used(10.0, 20.0),
        ));
        save_plan(&fixture, &[FIRST, SECOND]);
        let policy = rows(reserve, new, opus.clone());
        let result = limits(&fixture, &policy, Room(saved));
        let shown = |id: &str| {
            let mut accounts = result.accounts.iter();
            let account = accounts.find(|account| account.account_id == id).unwrap();
            let codes = reasons(account).into_iter().map(|(code, _)| code);
            codes.collect::<Vec<_>>()
        };
        let case = format!("{expected:?} at {five} and {week}");
        assert_eq!(shown(FIRST), expected, "{case}");
        assert_eq!(shown(SECOND), [], "{case}");

        // Ordinary work passes the account over for every reason but the high-risk margin.
        let ordinary = expected.iter().any(|reason| *reason != HighRiskMargin);
        for (risk, avoided) in [(Risk::Medium, ordinary), (Risk::High, !expected.is_empty())] {
            let choice = chosen(&fixture, &policy, Room(saved), risk);
            let wanted = if avoided { SECOND } else { FIRST };
            assert_eq!(choice.as_deref(), Some(wanted), "{case}, {risk:?}");
        }
    }
}

#[test]
fn a_week_that_will_not_last_sends_new_work_to_the_other_model() {
    let table = json!([
        {"client": "codex", "model": SOL, "tier": 5, "effort": "high", "while_lasts": true},
        {"client": "claude_code", "model": OPUS, "tier": 5, "effort": "high"},
    ]);
    for (before, expected, wanted) in [(16.0, vec![WeeklyPace], FIRST), (39.0, vec![], CODEX)] {
        let fixture = Fixture::new();
        fixture.account(spec(CODEX, AccountClient::Codex, AS_OF, used(10.0, 40.0)));
        fixture.account(claude(used(10.0, 20.0)));
        six_hours_before(&fixture, CODEX, AS_OF, before);
        save_plan(&fixture, &[CODEX, FIRST]);
        let policy = rows(0, 0, table.clone());
        let result = limits(&fixture, &policy, Room(None));
        let mut accounts = result.accounts.iter();
        let codex = accounts.find(|account| account.account_id == CODEX);
        let codes = reasons(codex.unwrap()).into_iter().map(|(code, _)| code);
        assert_eq!(codes.collect::<Vec<_>>(), expected);
        let choice = chosen(&fixture, &policy, Room(None), Risk::Medium);
        assert_eq!(choice.as_deref(), Some(wanted), "{before}");
    }
}

#[test]
fn the_view_goes_by_the_saved_policy_and_is_silent_without_a_valid_one() {
    let fixture = Fixture::new();
    let at = now();
    let near = || vec![window("five_hour", Some(60.0), Some(at + HOUR))];
    fixture.account(spec(FIRST, AccountClient::ClaudeCode, at, near()));
    let mut key = spec(SECOND, AccountClient::ClaudeCode, at, near());
    key.kind = AccountKind::ApiKey;
    fixture.account(key);
    let config = fixture.service.platform.paths.dirs().config.clone();
    std::fs::create_dir_all(&config).unwrap();
    let view = |file: &str| {
        std::fs::write(config.join(POLICY_FILE), file).unwrap();
        let args = UsageLimitsArgs { project_id: None };
        let result = fixture.service.usage_limits(&args).unwrap();
        let of = |id: &str| {
            let mut accounts = result.accounts.iter();
            (accounts.find(|account| account.account_id == id).cloned()).unwrap()
        };
        (of(FIRST), of(SECOND))
    };

    let saved = serde_json::to_string(&*rule(40, 0)).unwrap();
    let (subscription, key) = view(&saved);
    assert_eq!(reasons(&subscription), [(ReserveReached, "five_hour")]);
    assert_eq!(room(&subscription), [Some(0.0)]);
    // Other kinds keep no part of a limit back.
    assert_eq!((&key.pace, room(&key)), (&None, vec![None]));

    let (subscription, _) = view("{}");
    assert_eq!(
        (&subscription.pace, room(&subscription)),
        (&None, vec![None])
    );
}
