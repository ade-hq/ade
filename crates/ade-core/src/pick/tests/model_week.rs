//! A subscription whose one model has used up its own week (accounts.md 4.4): the other models start
//! there, by the plan's choice and by every number that it compares.
use super::*;

const CLAUDE: AccountClient = AccountClient::ClaudeCode;
const FABLE_1: &str = "claude-fable-5-2 claude-1";
const FABLE_2: &str = "claude-fable-5-2 claude-2";
const OPUS_1: &str = "claude-opus-5-5 claude-1";

fn fable_week(used: f64) -> AccountLimitWindow {
    AccountLimitWindow {
        model: Some("Fable".into()),
        ..window("seven_day_scoped.1", 10_080, used, WEEK_RESET)
    }
}

/// The reading as it is stored: its verdict is of every window.
fn with_fable(used: f64) -> AccountLimitReading {
    let mut reading = reading(CLAUDE, NOW, 10.0, 10.0);
    reading.windows.push(fable_week(used));
    if used > 90.0 {
        reading.verdict = LimitVerdict::Full;
    }
    reading
}

fn setup() -> Setup {
    let mut setup = Setup::new(Kind::Implementation);
    let table = [FABLE, OPUS].map(|model| {
        let mut row = option("claude_code", model, 4, Some("high"));
        row["while_lasts"] = json!(true);
        row
    });
    setup.table("implementation", json!(table));
    setup.policy["owner"]["allow_fable"] = json!(true);
    setup
}

#[test]
fn a_used_up_model_leaves_the_account_to_the_others() {
    let mut setup = setup();
    assert_eq!(outcome(&setup.decide()), FABLE_1);
    setup.account(CLAUDE_1).reading = Some(with_fable(100.0));
    let decision = setup.decide();
    assert_eq!(outcome(&decision), FABLE_2);
    assert!(!reasons(&decision, FABLE, CLAUDE_1).is_empty());
    assert_eq!(reasons(&decision, OPUS, CLAUDE_1), Vec::<&str>::new());

    setup.account(CLAUDE_2).reading = Some(with_fable(100.0));
    assert_eq!(outcome(&setup.decide()), OPUS_1);
}

/// The rate at which one model's week is used slows that model alone.
#[test]
fn the_pace_of_one_models_week_does_not_slow_the_others() {
    let mut setup = setup();
    setup.hold(&[CLAUDE_2]);
    let account = setup.account(CLAUDE_1);
    // From 22% to 40% in six hours, and 72 hours are left.
    account.reading = Some(with_fable(40.0));
    account.history = vec![AccountLimitReading {
        read_at: timestamp(NOW - 6 * HOUR),
        ..with_fable(22.0)
    }];
    let paces = |decision: &Decision, model: &str| {
        let mut items = decision.candidates.iter();
        let found = items
            .find(|item| item.tuple.model == model && item.account_id.as_deref() == Some(CLAUDE_1));
        !found.unwrap().pace.is_empty()
    };
    let decision = setup.decide();
    assert!(paces(&decision, FABLE));
    assert!(!paces(&decision, OPUS));
    assert_eq!(outcome(&decision), OPUS_1);
}

/// The same from the store, where a ceiling and an overflow maximum are judged as well.
#[test]
fn a_ceiling_and_a_maximum_go_by_the_windows_of_the_model() {
    let fixture = Fixture::new();
    fixture.project(PROJECT, 0, false);
    add_account(&fixture, CLAUDE_1, CLAUDE, 10.0, 10.0);
    let stored = |reading: &AccountLimitReading| {
        let reading = serde_json::to_string(reading).unwrap();
        fixture.with(|store| {
            let changed = store.connection().execute(
                "UPDATE account_readings SET reading = ?1 WHERE account_id = ?2",
                [reading, CLAUDE_1.to_owned()],
            );
            assert_eq!(changed.unwrap(), 1);
        });
    };
    stored(&with_fable(85.0));
    execute(&fixture, "UPDATE accounts SET limit_ceiling_percent = 80");
    save_plan(&fixture, 0, managed_plan(&[CLAUDE_1], &[]));
    let read = || {
        let mut setup = setup();
        setup.snapshot = fixture
            .with(|store| Snapshot::read(store, inputs()))
            .unwrap();
        setup.decide()
    };
    let decision = read();
    assert!(reasons(&decision, FABLE, CLAUDE_1).contains(&"ceiling_reached"));
    assert_eq!(outcome(&decision), OPUS_1);

    execute(&fixture, "UPDATE accounts SET limit_ceiling_percent = NULL");
    let mut plan = managed_plan(&[], &[CLAUDE_1]);
    plan.overflow[0].maximum = Some(OverflowMaximum {
        window: "seven_day_scoped.1".into(),
        max_percent: 50,
    });
    save_plan(&fixture, 1, plan);
    let decision = read();
    assert!(reasons(&decision, FABLE, CLAUDE_1).contains(&"overflow_maximum_exceeded"));
    assert_eq!(outcome(&decision), OPUS_1);
}
