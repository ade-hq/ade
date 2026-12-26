//! Gate arithmetic of accounts.md 4.4 on synthetic readings and ledgers.

use std::collections::HashMap;

use serde_json::Number;

use super::*;
use crate::wire::accounts::LimitSource;

const READ_AT: i64 = 1_800_000_000_000;
const RESET: i64 = READ_AT + 2 * HOUR_MS;

fn window(name: &str, used: Option<f64>, resets_at: Option<i64>) -> AccountLimitWindow {
    AccountLimitWindow {
        model: None,
        name: name.into(),
        used_percent: used.and_then(Number::from_f64),
        resets_at: resets_at.map(timestamp),
        window_minutes: None,
        reached: false,
        read_at: None,
    }
}

fn reading(verdict: LimitVerdict, windows: Vec<AccountLimitWindow>) -> AccountLimitReading {
    AccountLimitReading {
        codex_credits: None,
        codex_reset_grants: None,
        source: LimitSource::ClaudeStatusline,
        read_at: timestamp(READ_AT),
        verdict,
        windows,
        incomplete: false,
        set_aside: Vec::new(),
    }
}

fn five_hour(used: f64) -> AccountLimitReading {
    reading(
        LimitVerdict::Full,
        vec![window("five_hour", Some(used), Some(RESET))],
    )
}

fn state(gate: &AccountLimitGate) -> LimitGateState {
    gate.state
}

#[test]
fn a_reading_that_crosses_the_ceiling_is_at_the_ceiling_until_the_window_resets() {
    let under = ceiling(Some(90), Some(&five_hour(89.5)), READ_AT).unwrap();
    assert_eq!(
        under,
        AccountLimitGate {
            state: LimitGateState::Under,
            percent: Some(89),
            window: Some("five_hour".into()),
            resets_at: None,
        }
    );
    let at = ceiling(Some(90), Some(&five_hour(90.0)), READ_AT).unwrap();
    assert_eq!(
        at,
        AccountLimitGate {
            state: LimitGateState::At,
            percent: Some(90),
            window: Some("five_hour".into()),
            resets_at: Some(timestamp(RESET)),
        }
    );
    // A reached window counts as full even without a percent.
    let mut reached = window("five_hour", None, Some(RESET));
    reached.reached = true;
    let reached = reading(LimitVerdict::Full, vec![reached]);
    assert_eq!(
        state(&ceiling(Some(99), Some(&reached), READ_AT).unwrap()),
        LimitGateState::At
    );
}

#[test]
fn the_window_reset_lifts_the_ceiling() {
    let full = five_hour(95.0);
    assert_eq!(
        state(&ceiling(Some(90), Some(&full), RESET - 1).unwrap()),
        LimitGateState::At
    );
    let lifted = ceiling(Some(90), Some(&full), RESET).unwrap();
    assert_eq!(lifted.state, LimitGateState::Under);
    assert_eq!(lifted.percent, Some(0));
    // Without a reset time the window ends one length after the reading.
    let unstamped = reading(
        LimitVerdict::Full,
        vec![window("five_hour", Some(95.0), None)],
    );
    let end = READ_AT + 300 * MINUTE_MS;
    let held = ceiling(Some(90), Some(&unstamped), end - 1).unwrap();
    assert_eq!(held.resets_at, Some(timestamp(end)));
    assert_eq!(
        state(&ceiling(Some(90), Some(&unstamped), end).unwrap()),
        LimitGateState::Under
    );
}

#[test]
fn the_ceiling_lifts_when_the_last_blocking_window_resets() {
    let later = RESET + 24 * HOUR_MS;
    let both = reading(
        LimitVerdict::Full,
        vec![
            window("five_hour", Some(95.0), Some(RESET)),
            window("seven_day", Some(92.0), Some(later)),
        ],
    );
    let gate = ceiling(Some(90), Some(&both), READ_AT).unwrap();
    assert_eq!(gate.window.as_deref(), Some("seven_day"));
    assert_eq!(gate.resets_at, Some(timestamp(later)));
    // An unknown end never lifts by time.
    let spend = reading(
        LimitVerdict::Full,
        vec![
            window("five_hour", Some(95.0), Some(RESET)),
            window("spend_limit", Some(91.0), None),
        ],
    );
    let gate = ceiling(Some(90), Some(&spend), READ_AT).unwrap();
    assert_eq!(
        (gate.window.as_deref(), gate.resets_at),
        (Some("spend_limit"), None)
    );
}

#[test]
fn an_unknown_reading_is_never_under_the_ceiling() {
    let unknown = |reading: Option<&AccountLimitReading>| {
        state(&ceiling(Some(90), reading, READ_AT).unwrap())
    };
    assert_eq!(unknown(None), LimitGateState::Unknown);
    assert_eq!(
        unknown(Some(&reading(LimitVerdict::Unknown, Vec::new()))),
        LimitGateState::Unknown
    );
    let missing = reading(
        LimitVerdict::Unknown,
        vec![
            window("five_hour", Some(10.0), Some(RESET)),
            window("seven_day", None, Some(RESET)),
        ],
    );
    assert_eq!(unknown(Some(&missing)), LimitGateState::Unknown);
    // A reading that left out a reported window keeps its unknown verdict.
    let partial = reading(
        LimitVerdict::Unknown,
        vec![window("five_hour", Some(10.0), Some(RESET))],
    );
    assert_eq!(unknown(Some(&partial)), LimitGateState::Unknown);
    // A known window at the ceiling still decides.
    let over = reading(
        LimitVerdict::Full,
        vec![
            window("five_hour", Some(95.0), Some(RESET)),
            window("seven_day", None, Some(RESET)),
        ],
    );
    assert_eq!(unknown(Some(&over)), LimitGateState::At);
}

#[test]
fn raising_the_ceiling_lifts_it_and_zero_blocks_the_account() {
    let full = five_hour(95.0);
    assert_eq!(
        state(&ceiling(Some(90), Some(&full), READ_AT).unwrap()),
        LimitGateState::At
    );
    assert_eq!(
        state(&ceiling(Some(96), Some(&full), READ_AT).unwrap()),
        LimitGateState::Under
    );
    assert_eq!(ceiling(None, Some(&full), READ_AT), None);
    assert_eq!(
        ceiling(Some(0), None, READ_AT),
        Some(AccountLimitGate {
            state: LimitGateState::At,
            percent: None,
            window: None,
            resets_at: None,
        })
    );
}

/// Two projects' weighted tokens per bucket hour on one account.
struct Ledger(HashMap<&'static str, Vec<(i64, i64)>>);

impl Ledger {
    /// The store's sums: the project's own from `from`, the others' from `others_from`.
    fn weights(&self, project: &str, from: i64, others_from: i64) -> (i64, i64) {
        let sum = |name: &str, from: i64| -> i64 {
            self.0[name]
                .iter()
                .filter(|(hour, _)| *hour >= from)
                .map(|(_, weight)| weight)
                .sum()
        };
        let others = self
            .0
            .keys()
            .filter(|name| **name != project)
            .map(|name| sum(name, others_from))
            .sum();
        (sum(project, from), others)
    }

    fn share(
        &self,
        project: &'static str,
        limit: Option<u8>,
        reading: &AccountLimitReading,
        at: i64,
    ) -> AccountLimitGate {
        share(limit, Some(reading), at, &mut |from, others_from| {
            Ok(self.weights(project, from, others_from))
        })
        .unwrap()
    }
}

#[test]
fn project_a_reaches_its_share_while_project_b_stays_under() {
    // The five-hour window started at RESET - 5 h; the hour before it is outside.
    let start = RESET - 300 * MINUTE_MS;
    let ledger = Ledger(HashMap::from([
        (
            "a",
            vec![
                (start - HOUR_MS, 1_000),
                (start, 300),
                (start + HOUR_MS, 300),
            ],
        ),
        ("b", vec![(start, 200), (start + HOUR_MS, 200)]),
    ]));
    let reading = five_hour(80.0);
    // A: 80 × 600 / 1000 = 48, B: 80 × 400 / 1000 = 32.
    let a = ledger.share("a", Some(48), &reading, READ_AT);
    assert_eq!(
        a,
        AccountLimitGate {
            state: LimitGateState::At,
            percent: Some(48),
            window: Some("five_hour".into()),
            resets_at: Some(timestamp(RESET)),
        }
    );
    let b = ledger.share("b", Some(48), &reading, READ_AT);
    assert_eq!((b.state, b.percent), (LimitGateState::Under, Some(32)));
    // The comparison is exact: 48.99 is under 49, and the display rounds down.
    let a = ledger.share("a", Some(49), &five_hour(81.65), READ_AT);
    assert_eq!((a.state, a.percent), (LimitGateState::Under, Some(48)));
    // The window reset lifts the share.
    assert_eq!(
        ledger.share("a", Some(48), &reading, RESET).state,
        LimitGateState::Under
    );
}

#[test]
fn all_limits_never_stops_and_zero_always_stops() {
    let start = RESET - 300 * MINUTE_MS;
    let ledger = Ledger(HashMap::from([("a", vec![(start, 500)]), ("b", vec![])]));
    let all = ledger.share("a", None, &five_hour(100.0), READ_AT);
    assert_eq!(
        all,
        AccountLimitGate {
            state: LimitGateState::None,
            percent: Some(100),
            window: Some("five_hour".into()),
            resets_at: None,
        }
    );
    let unknown = ledger.share(
        "a",
        None,
        &reading(LimitVerdict::Unknown, Vec::new()),
        READ_AT,
    );
    assert_eq!(
        (unknown.state, unknown.percent),
        (LimitGateState::None, None)
    );
    assert_eq!(
        ledger.share("b", Some(0), &five_hour(0.0), READ_AT).state,
        LimitGateState::At
    );
}

#[test]
fn use_outside_ade_is_charged_pro_rata_and_unknown_shares_never_pass() {
    let start = RESET - 300 * MINUTE_MS;
    // A alone on the account carries the whole reading; B, with no use of its
    // own beside A's, carries none of it.
    let alone = Ledger(HashMap::from([("a", vec![(start, 5)]), ("b", vec![])]));
    let a = alone.share("a", Some(50), &five_hour(60.0), READ_AT);
    assert_eq!((a.state, a.percent), (LimitGateState::At, Some(60)));
    let b = alone.share("b", Some(50), &five_hour(60.0), READ_AT);
    assert_eq!((b.state, b.percent), (LimitGateState::Under, Some(0)));
    // A window with no known length has no start, so the share is unknown.
    let spend = reading(
        LimitVerdict::Room,
        vec![window("spend_limit", Some(10.0), Some(RESET))],
    );
    assert_eq!(
        alone.share("a", Some(50), &spend, READ_AT).state,
        LimitGateState::Unknown
    );
    assert_eq!(
        alone
            .share(
                "a",
                Some(50),
                &reading(LimitVerdict::Unknown, Vec::new()),
                READ_AT
            )
            .state,
        LimitGateState::Unknown
    );
}

#[test]
fn without_ade_use_in_the_window_each_project_carries_the_whole_reading() {
    let start = RESET - 300 * MINUTE_MS;
    // A's use before the window started is outside it: ADE recorded nothing
    // in the window, so all of the reading was used outside ADE.
    let ledger = Ledger(HashMap::from([
        ("a", vec![(start - HOUR_MS, 400)]),
        ("b", vec![]),
    ]));
    let a = ledger.share("a", Some(50), &five_hour(80.0), READ_AT);
    assert_eq!(
        a,
        AccountLimitGate {
            state: LimitGateState::At,
            percent: Some(80),
            window: Some("five_hour".into()),
            resets_at: Some(timestamp(RESET)),
        }
    );
    let b = ledger.share("b", Some(90), &five_hour(80.0), READ_AT);
    assert_eq!((b.state, b.percent), (LimitGateState::Under, Some(80)));
    let unused = ledger.share("b", Some(50), &five_hour(0.0), READ_AT);
    assert_eq!(
        (unused.state, unused.percent),
        (LimitGateState::Under, Some(0))
    );
}

#[test]
fn checks_put_the_ceiling_before_the_share_and_only_at_stops() {
    let check = |kind, state| Check {
        kind,
        limit: 50,
        gate: gate(state),
    };
    assert_eq!(
        stopping(vec![
            check(GateKind::Ceiling, LimitGateState::Unknown),
            check(GateKind::ProjectShare, LimitGateState::At),
        ])
        .map(|check| check.kind),
        Some(GateKind::ProjectShare)
    );
    assert_eq!(
        stopping(vec![
            check(GateKind::Ceiling, LimitGateState::Unknown),
            check(GateKind::ProjectShare, LimitGateState::Unknown),
        ]),
        None
    );
    let refusal = check(GateKind::Ceiling, LimitGateState::Unknown)
        .refusal("account")
        .unwrap();
    assert_eq!(refusal.details["reason"], "ceiling_unknown");
    assert_eq!(refusal.details["limit_percent"], 50);
    assert!(
        check(GateKind::ProjectShare, LimitGateState::Under)
            .refusal("account")
            .is_none()
    );
}
