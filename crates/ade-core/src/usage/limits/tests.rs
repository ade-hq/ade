//! `usage.limits` on synthetic readings and on a seeded store.

use ade_platform::{HostOs, host_os};

use super::*;
use crate::{
    supervisor::now,
    usage::fixture::{AccountSpec, BucketSpec, Fixture, reading, window},
    wire::accounts::AccountSignIn,
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = HOUR_MS;
/// An hour boundary.
const BASE: i64 = 1_800_000_000_000;
const AS_OF: i64 = BASE + 20 * MINUTE;
const FRESH: i64 = 300_000;

fn raw(
    name: &str,
    used: Option<f64>,
    resets_at: Option<i64>,
    minutes: Option<u64>,
    reached: bool,
) -> AccountLimitWindow {
    AccountLimitWindow {
        model: None,
        name: name.into(),
        used_percent: used.and_then(Number::from_f64),
        resets_at: resets_at.map(timestamp),
        window_minutes: minutes,
        reached,
        read_at: None,
    }
}

fn at(fixture: &Fixture, project: Option<&str>, as_of: i64) -> UsageLimitsResult {
    fixture
        .with(|store| {
            compute(
                &fixture.service.platform,
                &fixture.service.accounts.limits,
                store,
                project,
                as_of,
                FRESH,
                None,
            )
        })
        .expect("usage.limits")
}

fn find<'a>(result: &'a UsageLimitsResult, id: &str) -> &'a UsageLimitsAccount {
    result
        .accounts
        .iter()
        .find(|account| account.account_id == id)
        .unwrap_or_else(|| panic!("no account {id}"))
}

fn order(result: &UsageLimitsResult) -> Vec<&str> {
    result
        .accounts
        .iter()
        .map(|account| account.account_id.as_str())
        .collect()
}

fn body(account: &UsageLimitsAccount) -> &UsageReadingWindows {
    match &account.reading {
        UsageLimitsReading::Fresh(body) | UsageLimitsReading::Stale(body) => body,
        other => panic!("no windows in {other:?}"),
    }
}

#[test]
fn a_window_class_comes_from_its_length() {
    let class = |name, minutes| window_class(&raw(name, None, None, minutes, false));
    assert_eq!(
        class("codex.primary", Some(300)),
        UsageWindowClass::FiveHour
    );
    assert_eq!(class("five_hour", None), UsageWindowClass::FiveHour);
    assert_eq!(
        class("codex.secondary", Some(10_080)),
        UsageWindowClass::Week
    );
    assert_eq!(class("seven_day", None), UsageWindowClass::Week);
    assert_eq!(class("seven_day_scoped.1", None), UsageWindowClass::Week);
    assert_eq!(class("quota", None), UsageWindowClass::Other);
    assert_eq!(class("spend_limit", None), UsageWindowClass::Other);
    assert_eq!(class("five_hour", Some(60)), UsageWindowClass::Other);
}

#[test]
fn a_window_resets_at_its_reset_and_ends_at_its_length() {
    let read_at = AS_OF - 10 * MINUTE;
    let by_length = raw("five_hour", Some(10.0), None, None, false);
    let end = read_at + 300 * MINUTE;
    let view = window_view(&by_length, Some(read_at), AS_OF);
    assert_eq!(view.ends_by, UsageEndsBy::Length);
    assert_eq!(view.ends_at, Some(timestamp(end)));
    assert_eq!(view.state, UsageWindowState::Current);
    assert_eq!(
        window_view(&by_length, Some(read_at), end - 1).state,
        UsageWindowState::Current
    );
    assert_eq!(
        window_view(&by_length, Some(read_at), end).state,
        UsageWindowState::Ended
    );

    let by_reset = raw("codex.primary", Some(80.0), Some(AS_OF), Some(300), false);
    let view = window_view(&by_reset, Some(read_at), AS_OF);
    assert_eq!(
        (view.ends_by, view.state),
        (UsageEndsBy::Reset, UsageWindowState::Reset)
    );
    assert_eq!(
        window_view(&by_reset, Some(read_at), AS_OF - 1).state,
        UsageWindowState::Current
    );

    let never = raw("quota", None, None, None, true);
    let view = window_view(&never, Some(read_at), AS_OF + 1000 * HOUR);
    assert_eq!(
        (view.ends_at, view.ends_by, view.state),
        (None, UsageEndsBy::None, UsageWindowState::Current)
    );
}

fn views(windows: &[AccountLimitWindow]) -> Vec<UsageLimitWindow> {
    windows
        .iter()
        .map(|window| window_view(window, Some(AS_OF - MINUTE), AS_OF))
        .collect()
}

#[test]
fn the_headline_is_the_week_of_one_model_only_where_no_other_window_ranks() {
    let far = Some(AS_OF + 3 * HOUR);
    let headline_of = |windows: &[AccountLimitWindow]| headline(&views(windows));
    let common = raw("seven_day", Some(30.0), far, None, false);
    let apps = raw("seven_day_oauth_apps", Some(100.0), far, None, true);
    let mut fable = raw("seven_day_scoped.1", Some(100.0), far, None, true);
    // The vendor can leave out which model it is.
    assert_eq!(
        headline_of(&[fable.clone(), common.clone()]).as_deref(),
        Some("seven_day")
    );
    fable.model = Some("Fable".into());
    assert_eq!(
        headline_of(&[apps.clone(), fable.clone(), common]).as_deref(),
        Some("seven_day")
    );
    let unread = raw("seven_day", None, far, None, false);
    assert_eq!(
        headline_of(&[apps.clone(), unread, fable]).as_deref(),
        Some("seven_day_scoped.1")
    );
    // No agent runs under the week of the connected apps.
    assert_eq!(headline_of(&[apps]), None);
}

#[test]
fn the_headline_prefers_a_reached_window_then_the_higher_percent_then_the_first() {
    let far = Some(AS_OF + 3 * HOUR);
    let headline_of = |windows: Vec<AccountLimitWindow>| headline(&views(&windows));
    assert_eq!(
        headline_of(vec![
            raw("a", Some(50.0), far, None, false),
            raw("b", Some(70.0), far, None, false)
        ]),
        Some("b".into())
    );
    // A tie goes to the window listed first.
    assert_eq!(
        headline_of(vec![
            raw("a", Some(70.0), far, None, false),
            raw("b", Some(70.0), far, None, false)
        ]),
        Some("a".into())
    );
    // A reached window without a percent outranks a window at 99%.
    assert_eq!(
        headline_of(vec![
            raw("a", Some(99.0), far, None, false),
            raw("quota", None, None, None, true)
        ]),
        Some("quota".into())
    );
    // A window with no percent that is not reached does not rank; a window that reset does not.
    assert_eq!(headline_of(vec![raw("a", None, far, None, false)]), None);
    assert_eq!(
        headline_of(vec![
            raw("old", Some(99.0), Some(AS_OF - HOUR), None, false),
            raw("new", Some(10.0), far, None, false)
        ]),
        Some("new".into())
    );
}

fn stored(verdict: LimitVerdict, windows: Vec<AccountLimitWindow>) -> AccountLimitReading {
    reading(LimitSource::ClaudeStatusline, AS_OF, verdict, windows)
}

#[test]
fn completeness_follows_the_verdict_the_reader_stored() {
    let far = Some(AS_OF + HOUR);
    let full = vec![raw("a", Some(10.0), far, None, false)];
    assert_eq!(
        completeness(&stored(LimitVerdict::Room, full.clone()), Some(AS_OF)),
        UsageCompleteness::Complete
    );
    assert_eq!(
        completeness(&stored(LimitVerdict::Unknown, full.clone()), Some(AS_OF)),
        UsageCompleteness::Incomplete
    );
    // A reached window sets `full` before completeness is looked at: nothing is known.
    assert_eq!(
        completeness(&stored(LimitVerdict::Full, full), Some(AS_OF)),
        UsageCompleteness::Unknown
    );
    let without_percent = vec![raw("a", None, far, None, false)];
    assert_eq!(
        completeness(&stored(LimitVerdict::Unknown, without_percent), Some(AS_OF)),
        UsageCompleteness::Unknown
    );
    let reset_before = vec![raw("a", Some(10.0), Some(AS_OF - HOUR), None, false)];
    assert_eq!(
        completeness(&stored(LimitVerdict::Unknown, reset_before), Some(AS_OF)),
        UsageCompleteness::Unknown
    );
}

fn basis_of(
    limit: Option<u8>,
    gate: AccountLimitGate,
    reading: Option<&AccountLimitReading>,
) -> UsageLimitShare {
    share_view(limit, gate, reading)
}

#[test]
fn a_gate_percent_says_what_it_rests_on() {
    let far = Some(AS_OF + 3 * HOUR);
    let current = stored(
        LimitVerdict::Room,
        vec![raw("five_hour", Some(40.0), far, None, false)],
    );
    let gate = gate::ceiling(Some(90), Some(&current), AS_OF).unwrap();
    let share = basis_of(Some(90), gate, Some(&current));
    assert_eq!(share.basis, UsageBasis::Observed);
    assert!(!share.inferred_end);

    let zero = gate::ceiling(Some(0), Some(&current), AS_OF).unwrap();
    assert_eq!(
        basis_of(Some(0), zero, Some(&current)).basis,
        UsageBasis::ZeroLimit
    );

    // The gates count a reached window as 100%, whatever percent it stored.
    let reached = stored(
        LimitVerdict::Full,
        vec![raw("five_hour", Some(80.0), far, None, true)],
    );
    let gate = gate::ceiling(Some(90), Some(&reached), AS_OF).unwrap();
    assert_eq!(gate.percent, Some(100));
    assert_eq!(
        basis_of(Some(90), gate, Some(&reached)).basis,
        UsageBasis::Reached
    );

    // Every window reset: the gate counts 0% and has no window.
    let reset = stored(
        LimitVerdict::Room,
        vec![raw(
            "five_hour",
            Some(40.0),
            Some(AS_OF - HOUR),
            None,
            false,
        )],
    );
    let gate = gate::ceiling(Some(90), Some(&reset), AS_OF).unwrap();
    assert_eq!((gate.percent, gate.window.clone()), (Some(0), None));
    assert_eq!(
        basis_of(Some(90), gate, Some(&reset)).basis,
        UsageBasis::NoCurrentWindow
    );

    let gate = gate::ceiling(Some(90), None, AS_OF).unwrap();
    assert_eq!(basis_of(Some(90), gate, None).basis, UsageBasis::Unknown);

    // A share without a limit keeps its percent and says it was observed.
    let gate = gate::share(None, Some(&current), AS_OF, &mut |_, _| Ok((1, 1))).unwrap();
    assert_eq!(gate.state, LimitGateState::None);
    let share = basis_of(None, gate, Some(&current));
    assert_eq!(
        (share.limit_percent, share.basis),
        (None, UsageBasis::Observed)
    );
}

#[test]
fn an_inferred_end_needs_a_length_and_no_reset() {
    let by_length = stored(
        LimitVerdict::Full,
        vec![raw("codex.primary", Some(95.0), None, Some(300), false)],
    );
    let gate = gate::ceiling(Some(90), Some(&by_length), AS_OF).unwrap();
    assert_eq!(gate.state, LimitGateState::At);
    assert_eq!(gate.resets_at, Some(timestamp(AS_OF + 300 * MINUTE)));
    assert!(basis_of(Some(90), gate, Some(&by_length)).inferred_end);

    let by_reset = stored(
        LimitVerdict::Full,
        vec![raw(
            "five_hour",
            Some(95.0),
            Some(AS_OF + HOUR),
            None,
            false,
        )],
    );
    let gate = gate::ceiling(Some(90), Some(&by_reset), AS_OF).unwrap();
    assert!(gate.resets_at.is_some());
    assert!(!basis_of(Some(90), gate, Some(&by_reset)).inferred_end);

    // Qwen Code's quota: no reset, no length, so the gate is `at` with no time.
    let quota = reading(
        LimitSource::QwenQuotaError,
        AS_OF,
        LimitVerdict::Full,
        vec![raw("quota", None, None, None, true)],
    );
    let gate = gate::ceiling(Some(90), Some(&quota), AS_OF).unwrap();
    assert_eq!(
        (gate.state, gate.resets_at.clone()),
        (LimitGateState::At, None)
    );
    let ceiling = basis_of(Some(90), gate, Some(&quota));
    assert_eq!(
        (ceiling.basis, ceiling.inferred_end),
        (UsageBasis::Reached, false)
    );
    // Its share needs a window start it does not have.
    let gate = gate::share(Some(50), Some(&quota), AS_OF, &mut |_, _| Ok((1, 1))).unwrap();
    assert_eq!(gate.state, LimitGateState::Unknown);
    assert_eq!(
        basis_of(Some(50), gate, Some(&quota)).basis,
        UsageBasis::Unknown
    );
    let gate = gate::share(None, Some(&quota), AS_OF, &mut |_, _| Ok((1, 1))).unwrap();
    assert_eq!((gate.state, gate.percent), (LimitGateState::None, None));
    assert_eq!(
        basis_of(None, gate, Some(&quota)).basis,
        UsageBasis::Unknown
    );
}

fn claude(id: &'static str, created_at: i64) -> AccountSpec {
    AccountSpec::new(id, AccountClient::ClaudeCode, created_at)
}

#[test]
fn a_reading_is_fresh_at_exactly_the_limit_and_stale_one_millisecond_later() {
    let fixture = Fixture::new();
    let mut spec = claude("a1", 1);
    spec.reading = Some(reading(
        LimitSource::ClaudeStatusline,
        AS_OF - FRESH,
        LimitVerdict::Room,
        vec![raw(
            "five_hour",
            Some(10.0),
            Some(AS_OF + 5 * HOUR),
            None,
            false,
        )],
    ));
    fixture.account(spec);

    let result = at(&fixture, None, AS_OF);
    assert!(matches!(
        find(&result, "a1").reading,
        UsageLimitsReading::Fresh(_)
    ));
    assert_eq!(result.next_change_at, Some(timestamp(AS_OF + 1)));
    assert_eq!(result.fresh_ms, FRESH);

    let result = at(&fixture, None, AS_OF + 1);
    assert!(matches!(
        find(&result, "a1").reading,
        UsageLimitsReading::Stale(_)
    ));
    // Nothing is left to change but the window's end.
    assert_eq!(result.next_change_at, Some(timestamp(AS_OF + 5 * HOUR)));
}

#[test]
fn a_qwen_quota_error_stays_fresh_and_its_window_has_no_percent_and_no_end() {
    let fixture = Fixture::new();
    let mut spec = AccountSpec::new("q1", AccountClient::QwenCode, 1);
    spec.reading = Some(reading(
        LimitSource::QwenQuotaError,
        AS_OF - 10 * 24 * HOUR,
        LimitVerdict::Full,
        vec![raw("quota", None, None, None, true)],
    ));
    fixture.account(spec);
    let result = at(&fixture, None, AS_OF);
    let account = find(&result, "q1");
    assert!(matches!(account.reading, UsageLimitsReading::Fresh(_)));
    let body = body(account);
    assert_eq!(body.headline.as_deref(), Some("quota"));
    let quota = &body.windows[0];
    assert_eq!(
        (
            quota.used_percent.clone(),
            quota.reached,
            quota.ends_at.clone(),
            quota.state
        ),
        (None, true, None, UsageWindowState::Current)
    );
    assert_eq!(result.next_change_at, None);
}

#[test]
fn a_stored_reading_without_windows_is_empty() {
    let fixture = Fixture::new();
    let mut spec = AccountSpec::new("x1", AccountClient::Codex, 1);
    spec.reading = Some(reading(
        LimitSource::CodexAppServer,
        AS_OF - HOUR,
        LimitVerdict::Unknown,
        Vec::new(),
    ));
    fixture.account(spec);
    let result = at(&fixture, None, AS_OF);
    assert_eq!(
        find(&result, "x1").reading,
        UsageLimitsReading::Empty {
            source: LimitSource::CodexAppServer,
            read_at: timestamp(AS_OF - HOUR),
            why: Some(UsageNoneWhy::CodexNoWindows),
        }
    );
    assert_eq!(result.next_change_at, None);
}

#[test]
fn every_reason_for_no_reading_in_its_precedence() {
    let fixture = Fixture::new();
    fixture.project("p1", 10, false);
    let mut signed_out = claude("c-out", 1);
    signed_out.sign_in.state = SignInState::SignedOut;
    // A signed-out account is `signed_out` before it is anything else, also a Qwen one.
    let mut qwen_out = AccountSpec::new("q-out", AccountClient::QwenCode, 2);
    qwen_out.sign_in.state = SignInState::Expired;
    let mut blocked = claude("c-blocked", 3);
    blocked.is_default = true;
    let mut ineligible = claude("c-ineligible", 4);
    ineligible.sign_in.method = Some("api_key".into());
    let mut live_blocked = claude("c-live", 5);
    live_blocked.is_default = false;
    let mut agy = AccountSpec::new("g-failed", AccountClient::Antigravity, 8);
    agy.sign_in = AccountSignIn {
        state: SignInState::Unknown,
        checked_at: Some(timestamp(AS_OF - 3 * MINUTE)),
        ..AccountSignIn::default()
    };
    let mut agy_unchecked = AccountSpec::new("g-new", AccountClient::Antigravity, 9);
    agy_unchecked.sign_in.state = SignInState::Unknown;
    for spec in [
        signed_out,
        qwen_out,
        blocked,
        ineligible,
        live_blocked,
        claude("c-plain", 6),
        AccountSpec::new("q1", AccountClient::QwenCode, 7),
        agy,
        agy_unchecked,
        AccountSpec::new("x1", AccountClient::Codex, 10),
    ] {
        fixture.account(spec);
    }
    fixture.block_probe("c-blocked");
    fixture.block_probe("c-live");
    // A live session is the reader's own test: the probe does not run, so nothing blocks it.
    fixture.role("r1", "p1", "dev", "Developer", false);
    fixture.tab(
        "t1",
        "p1",
        Some("r1"),
        "running",
        1,
        AccountClient::ClaudeCode,
        Some("c-live"),
        (0, None),
    );

    let result = at(&fixture, None, AS_OF);
    let why = |id: &str| match &find(&result, id).reading {
        UsageLimitsReading::None { why, checked_at } => (*why, checked_at.clone()),
        other => panic!("{id}: {other:?}"),
    };
    assert_eq!(why("c-out").0, UsageNoneWhy::SignedOut);
    assert_eq!(why("q-out").0, UsageNoneWhy::SignedOut);
    assert_eq!(why("c-live").0, UsageNoneWhy::NoReading);
    if host_os() == HostOs::Windows {
        for id in ["c-blocked", "c-ineligible", "c-plain"] {
            assert_eq!(why(id).0, UsageNoneWhy::ClaudePlatformUnsupported);
        }
    } else {
        assert_eq!(why("c-blocked").0, UsageNoneWhy::ProbeBlocked);
        assert_eq!(why("c-ineligible").0, UsageNoneWhy::ProbeNotEligible);
        assert_eq!(why("c-plain").0, UsageNoneWhy::NoReading);
    }
    assert_eq!(why("q1").0, UsageNoneWhy::QuotaOnly);
    assert_eq!(
        why("g-failed"),
        (
            UsageNoneWhy::AgyNoWindows,
            Some(timestamp(AS_OF - 3 * MINUTE))
        )
    );
    assert_eq!(why("g-new"), (UsageNoneWhy::NoReading, None));
    assert_eq!(why("x1"), (UsageNoneWhy::NoReading, None));
}

fn codex(id: &'static str, created_at: i64) -> AccountSpec {
    AccountSpec::new(id, AccountClient::Codex, created_at)
}

fn seed_relations(fixture: &Fixture) {
    fixture.project("p1", 10, false);
    fixture.project("p2", 20, false);
    fixture.project("p3", 30, true);
    for (index, id) in ["ca", "cb", "cc", "cd", "ce", "cf", "cg", "ch", "ci"]
        .into_iter()
        .enumerate()
    {
        fixture.account(codex(id, index as i64 + 1));
    }
    fixture.allow("p1", "ce", 0);
    fixture.allow("p1", "ca", 1);
    fixture.allow("p1", "ci", 2);
    for (role, terminal, state, account) in [
        ("rb", "tb", "running", "cb"),
        ("re", "te", "starting", "ce"),
        ("rh", "th", "exited", "ch"),
    ] {
        fixture.role(role, "p1", role, role, false);
        fixture.tab(
            terminal,
            "p1",
            Some(role),
            state,
            1,
            AccountClient::Codex,
            Some(account),
            (0, None),
        );
    }
    fixture.role("rc", "p1", "rc", "rc", false);
    fixture.role_account("rc", AccountClient::Codex, "cc");
    fixture.role("re2", "p1", "re2", "re2", false);
    fixture.role_account("re2", AccountClient::Codex, "ce");
    fixture.role("rg", "p1", "rg", "rg", true);
    fixture.role_account("rg", AccountClient::Codex, "cg");
    let oldest = BASE - 719 * HOUR;
    for (terminal, account, hour) in [
        ("ub-cd", "cd", oldest),
        ("ub-ce", "ce", BASE - HOUR),
        ("ub-ci", "ci", oldest),
    ] {
        fixture.bucket(BucketSpec {
            terminal,
            client: AccountClient::Codex,
            ..BucketSpec::new("p1", "rb", Some(account), "m", hour, [1, 0, 0, 1])
        });
    }
}

fn relations(account: &UsageLimitsAccount, project: &str) -> Vec<UsageRelation> {
    account
        .projects
        .iter()
        .find(|related| related.project_id == project)
        .map(|related| related.relations.clone())
        .unwrap_or_default()
}

#[test]
fn an_unbound_codex_role_includes_its_next_launch_account() {
    let fixture = Fixture::new();
    for (index, project) in ["default", "preferred", "saved", "removed"]
        .into_iter()
        .enumerate()
    {
        fixture.project(project, index as i64, false);
        fixture.role(
            project,
            project,
            "development",
            "Development",
            project == "removed",
        );
    }
    fixture.with(|store| {
        store
            .connection()
            .execute("UPDATE roles SET client = 'codex'", [])
            .unwrap();
    });
    fixture.account(AccountSpec {
        is_default: true,
        ..codex("codex-default", 2)
    });
    fixture.account(codex("codex-pinned", 1));
    fixture.allow("preferred", "codex-pinned", 0);
    fixture.role_account("saved", AccountClient::Codex, "codex-pinned");

    for (project, account, other, place) in [
        (
            "default",
            "codex-default",
            "codex-pinned",
            UsagePlace::Saved,
        ),
        (
            "preferred",
            "codex-pinned",
            "codex-default",
            UsagePlace::Allowed,
        ),
        ("saved", "codex-pinned", "codex-default", UsagePlace::Saved),
    ] {
        let resolved = fixture.with(|store| {
            crate::accounts::select(
                store,
                &crate::wire::accounts::ResolveArgs {
                    client: AccountClient::Codex,
                    account_id: None,
                    project_id: Some(project.into()),
                    role_id: Some(project.into()),
                },
            )
            .unwrap()
            .0
        });
        assert_eq!(resolved, account);
        let result = at(&fixture, Some(project), AS_OF);
        assert_eq!(order(&result), [account, other]);
        assert_eq!(find(&result, account).place, Some(place));
        assert_eq!(find(&result, other).place, Some(UsagePlace::Other));
    }

    let removed = at(&fixture, Some("removed"), AS_OF);
    assert_eq!(
        find(&removed, "codex-default").place,
        Some(UsagePlace::Other)
    );
    let global = at(&fixture, None, AS_OF);
    assert_eq!(
        relations(find(&global, "codex-default"), "default"),
        vec![UsageRelation::Saved],
    );
}

#[test]
fn each_relation_alone_and_all_four_together_and_the_order_of_a_projects_accounts() {
    let fixture = Fixture::new();
    seed_relations(&fixture);
    let result = at(&fixture, Some("p1"), AS_OF);
    use UsageRelation::{Allowed, Bound, Saved, Used};
    let rel = |id| relations(find(&result, id), "p1");
    assert_eq!(rel("ca"), vec![Allowed]);
    assert_eq!(rel("cb"), vec![Bound]);
    assert_eq!(rel("cc"), vec![Saved]);
    assert_eq!(rel("cd"), vec![Used]);
    assert_eq!(rel("ce"), vec![Allowed, Bound, Saved, Used]);
    // A removed role's saved account and an exited tab do not count.
    assert_eq!(rel("cg"), vec![]);
    assert_eq!(rel("ch"), vec![]);
    assert_eq!(rel("cf"), vec![]);
    assert_eq!(rel("ci"), vec![Allowed, Used]);
    assert!(find(&result, "cf").projects.is_empty());

    // The allowed list in its order, then bound, saved, used, then the rest in `account.list`
    // order; the id settles a tie of creation time by the store's own order.
    assert_eq!(
        order(&result),
        ["ce", "ca", "ci", "cb", "cc", "cd", "cf", "cg", "ch"]
    );
    let place = |id| find(&result, id).place;
    assert_eq!(place("ce"), Some(UsagePlace::Allowed));
    assert_eq!(place("cb"), Some(UsagePlace::Bound));
    assert_eq!(place("cc"), Some(UsagePlace::Saved));
    assert_eq!(place("cd"), Some(UsagePlace::Used));
    assert_eq!(place("cg"), Some(UsagePlace::Other));

    // The global view has no place and goes by client, then the list.
    let global = at(&fixture, None, AS_OF);
    assert!(
        global
            .accounts
            .iter()
            .all(|account| account.place.is_none())
    );
    assert_eq!(
        order(&global),
        ["ca", "cb", "cc", "cd", "ce", "cf", "cg", "ch", "ci"]
    );
    // A removed project is not listed.
    assert!(
        find(&global, "ce")
            .projects
            .iter()
            .all(|project| project.project_id != "p3")
    );
}

#[test]
fn a_used_flag_lapses_at_its_next_change_alone_and_beside_allowed() {
    let fixture = Fixture::new();
    seed_relations(&fixture);
    let first = at(&fixture, Some("p1"), AS_OF);
    // The oldest bucket sits at H - 719 h; its span ends at H + 1 h.
    assert_eq!(first.next_change_at, Some(timestamp(BASE + HOUR)));
    assert_eq!(
        relations(find(&first, "cd"), "p1"),
        vec![UsageRelation::Used]
    );

    let later = at(&fixture, Some("p1"), BASE + HOUR + 5 * MINUTE);
    assert_eq!(relations(find(&later, "cd"), "p1"), vec![]);
    assert_eq!(find(&later, "cd").place, Some(UsagePlace::Other));
    // Beside `allowed` the flag goes and the place stays.
    assert_eq!(
        relations(find(&later, "ci"), "p1"),
        vec![UsageRelation::Allowed]
    );
    assert_eq!(find(&later, "ci").place, Some(UsagePlace::Allowed));
    assert_eq!(
        relations(find(&later, "ce"), "p1").last(),
        Some(&UsageRelation::Used)
    );
}

#[test]
fn the_global_order_puts_each_clients_default_first_and_settles_ties_by_the_store_order() {
    let fixture = Fixture::new();
    let mut k2 = claude("k2", 2);
    k2.is_default = false;
    let mut k1 = claude("k1", 3);
    k1.is_default = true;
    let mut g1 = AccountSpec::new("g1", AccountClient::Antigravity, 4);
    g1.is_default = true;
    let q1 = AccountSpec::new("q1", AccountClient::QwenCode, 5);
    let x1 = codex("x1", 6);
    // Two accounts created at the same millisecond: the id decides.
    for spec in [k2, k1, g1, q1, x1, claude("m2", 7), claude("m1", 7)] {
        fixture.account(spec);
    }
    let result = at(&fixture, None, AS_OF);
    assert_eq!(order(&result), ["k1", "k2", "m1", "m2", "x1", "q1", "g1"]);
}

#[test]
fn an_unknown_or_removed_project_is_not_found() {
    let fixture = Fixture::new();
    fixture.project("p1", 10, true);
    for id in ["p1", "nobody"] {
        let error = fixture
            .with(|store| {
                compute(
                    &fixture.service.platform,
                    &fixture.service.accounts.limits,
                    store,
                    Some(id),
                    AS_OF,
                    FRESH,
                    None,
                )
            })
            .expect_err("not found");
        assert!(matches!(error, Fail::NotFound("project", _)), "{id}");
    }
}

fn windowed(read_at: i64, five: f64, week: f64) -> AccountLimitReading {
    reading(
        LimitSource::ClaudeStatusline,
        read_at,
        LimitVerdict::Room,
        vec![
            window("five_hour", Some(five), Some(read_at + 3 * HOUR)),
            window("seven_day", Some(week), Some(read_at + 48 * HOUR)),
        ],
    )
}

#[test]
fn ceilings_and_shares_equal_the_ones_account_list_and_account_project_get_return() {
    let fixture = Fixture::new();
    // Windows end at least an hour from the test clock, so both reads see the same state.
    let clock = now();
    let hour = clock.div_euclid(HOUR) * HOUR;
    fixture.project("p1", 10, false);
    fixture.project("p2", 20, false);
    let mut account = claude("k1", 1);
    account.ceiling = Some(90);
    account.reading = Some(windowed(clock, 50.0, 30.0));
    fixture.account(account);
    fixture.share_limit("p1", Some(50));
    fixture.allow("p1", "k1", 0);
    for (terminal, project) in [("b1", "p1"), ("b2", "p2")] {
        fixture.bucket(BucketSpec {
            terminal,
            ..BucketSpec::new(
                project,
                "r",
                Some("k1"),
                "m",
                hour - 2 * HOUR,
                [1000, 0, 0, 1000],
            )
        });
    }

    let result = at(&fixture, None, clock);
    let account = find(&result, "k1");
    let (listed, shares) = fixture.with(|store| {
        (
            fixture.service.list_accounts(store, None).unwrap(),
            [
                fixture.service.project_shares(store, "p1").unwrap(),
                fixture.service.project_shares(store, "p2").unwrap(),
            ],
        )
    });
    let ceiling = account.ceiling.as_ref().expect("a ceiling");
    assert_eq!(Some(&ceiling.gate), listed.accounts[0].ceiling.as_ref());
    assert_eq!(ceiling.limit_percent, Some(90));
    for (index, project) in ["p1", "p2"].into_iter().enumerate() {
        let related = account
            .projects
            .iter()
            .find(|related| related.project_id == project)
            .expect("a related project");
        let share = related.share.as_ref().expect("a subscription has shares");
        let expected = &shares[index][0];
        assert_eq!(expected.account_id, "k1");
        assert_eq!(
            (
                share.gate.state,
                share.gate.percent,
                &share.gate.window,
                &share.gate.resets_at
            ),
            (
                expected.gate.state,
                expected.gate.percent,
                &expected.gate.window,
                &expected.gate.resets_at
            ),
            "{project}"
        );
    }
    // p1 has a limit and p2 has none: `none` with the share as its percent.
    let share = |project| {
        account
            .projects
            .iter()
            .find(|related| related.project_id == project)
            .unwrap()
            .share
            .clone()
            .unwrap()
    };
    assert_eq!(share("p1").limit_percent, Some(50));
    assert_eq!(share("p2").limit_percent, None);
    assert_eq!(share("p2").gate.state, LimitGateState::None);
    assert_eq!(share("p2").basis, UsageBasis::Observed);
}

fn weight_row(project: &str, hour: i64, tokens: [i64; 4]) -> crate::store::WeightRow {
    crate::store::WeightRow {
        account_id: "a".into(),
        project_id: project.into(),
        hour,
        input: tokens[0],
        cache_write: tokens[1],
        cache_read: tokens[2],
        output: tokens[3],
    }
}

#[test]
fn weighted_sums_split_by_project_and_hour_and_refuse_a_number_that_does_not_fit() {
    use crate::store::weighted_sums;
    let rows = [
        weight_row("p", 10, [1, 1, 1, 1]),
        weight_row("p", 5, [100, 0, 0, 0]),
        weight_row("q", 10, [2, 0, 0, 0]),
        weight_row("q", 4, [1000, 0, 0, 0]),
    ];
    // Own from hour 6, the others' from hour 8: 20 + 25 + 2 + 100, and 40.
    assert_eq!(weighted_sums(&rows, "p", (6, 8), 100).unwrap(), (147, 40));

    let limit = i64::MAX / 20;
    // The largest input count whose weight fits is accepted, one more is a store error.
    let fits = [weight_row("p", 0, [limit, 0, 0, 0])];
    assert_eq!(
        weighted_sums(&fits, "p", (0, 0), 100).unwrap().0,
        limit * 20
    );
    for tokens in [
        [limit + 1, 0, 0, 0],
        [0, i64::MAX / 25 + 1, 0, 0],
        [0, 0, i64::MAX / 2 + 1, 0],
        [0, 0, 0, i64::MAX / 100 + 1],
        [limit, 0, 0, 1],
    ] {
        let row = [weight_row("p", 0, tokens)];
        assert!(
            matches!(
                weighted_sums(&row, "p", (0, 0), 100),
                Err(StoreError::InvalidData(_))
            ),
            "{tokens:?}"
        );
    }
    // The sum over rows is checked too.
    let two = [
        weight_row("p", 0, [limit, 0, 0, 0]),
        weight_row("p", 1, [limit, 0, 0, 0]),
    ];
    assert!(weighted_sums(&two, "p", (0, 0), 100).is_err());
}

#[test]
fn an_out_of_range_weight_is_a_store_error_on_both_paths_and_never_a_panic() {
    let fixture = Fixture::new();
    fixture.project("p1", 10, false);
    let mut account = claude("k1", 1);
    account.reading = Some(windowed(AS_OF, 50.0, 30.0));
    fixture.account(account);
    fixture.allow("p1", "k1", 0);
    fixture.bucket(BucketSpec {
        terminal: "t-big",
        ..BucketSpec::new(
            "p1",
            "r1",
            Some("k1"),
            "m",
            BASE,
            [(i64::MAX / 20 + 1) as u64, 0, 0, 0],
        )
    });
    // `usage.limits`: the share needs the weights, which do not fit.
    let failed = fixture.with(|store| {
        compute(
            &fixture.service.platform,
            &fixture.service.accounts.limits,
            store,
            None,
            AS_OF,
            FRESH,
            None,
        )
    });
    assert!(matches!(failed, Err(Fail::Store)), "{failed:?}");
    // The gate of `account.project.get` adds the same rows and fails the same way.
    let gate = fixture.with(|store| store.account_usage_weights("k1", "p1", (BASE, BASE), 100));
    assert!(matches!(gate, Err(StoreError::InvalidData(_))), "{gate:?}");
    // With a count that fits, both paths answer.
    fixture.with(|store| {
        store
            .connection()
            .execute("UPDATE usage_buckets SET input_tokens = 1000", [])
            .unwrap()
    });
    assert!(
        fixture
            .with(|store| compute(
                &fixture.service.platform,
                &fixture.service.accounts.limits,
                store,
                None,
                AS_OF,
                FRESH,
                None
            ))
            .is_ok()
    );
    assert_eq!(
        fixture
            .with(|store| store.account_usage_weights("k1", "p1", (BASE, BASE), 100))
            .unwrap(),
        (20_000, 0)
    );
}

fn forecast_at(samples: &[(i64, f64, i64)]) -> serde_json::Value {
    let fixture = Fixture::new();
    fixture.account(claude("k1", 1));
    {
        let handle = fixture.service.store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        let mut account = store.account("k1").unwrap().unwrap();
        for &(at, used, reset) in samples {
            let observed = reading(
                LimitSource::ClaudeStatusline,
                at,
                LimitVerdict::Room,
                vec![window("five_hour", Some(used), Some(reset))],
            );
            store
                .save_account_limits(&mut account, Some(observed), at)
                .unwrap();
        }
    }
    let result = at(&fixture, None, AS_OF);
    let window = &body(find(&result, "k1")).windows[0];
    serde_json::to_value(window).unwrap()["forecast"].clone()
}

#[test]
fn forecast_with_thin_samples_has_no_projection() {
    let forecast = forecast_at(&[(AS_OF, 70.0, AS_OF + HOUR)]);
    assert_eq!(forecast["verdict"], "not_enough_data");
    assert!(forecast.get("rate_pp_per_hour").is_none());
    assert!(forecast.get("runs_out_at").is_none());
}

#[test]
fn forecast_does_not_mix_observations_across_a_reset() {
    let past_reset = AS_OF - 20 * MINUTE;
    let reset = AS_OF + HOUR;
    let forecast = forecast_at(&[
        (AS_OF - HOUR, 35.0, past_reset),
        (AS_OF - 45 * MINUTE, 60.0, past_reset),
        (AS_OF - 15 * MINUTE, 5.0, reset),
        (AS_OF, 10.0, reset),
    ]);
    assert_eq!(forecast["verdict"], "not_enough_data");
    assert_eq!(forecast["boundary"], "reset");
    assert!(forecast.get("rate_pp_per_hour").is_none());
}

#[test]
fn forecast_with_flat_rate_lasts_until_reset() {
    let reset = AS_OF + HOUR;
    let forecast = forecast_at(&[
        (AS_OF - 30 * MINUTE, 70.0, reset),
        (AS_OF - 15 * MINUTE, 70.0, reset),
        (AS_OF, 70.0, reset),
    ]);
    assert_eq!(forecast["verdict"], "lasts_until_reset");
    assert_eq!(forecast["rate_pp_per_hour"].as_f64(), Some(0.0));
    assert_eq!(forecast["sample_span_ms"], 30 * MINUTE);
    assert!(forecast["runs_out_at"].is_null());
}

#[test]
fn forecast_continues_through_small_reset_time_jitter() {
    let reset = AS_OF + HOUR;
    let forecast = forecast_at(&[
        (AS_OF - 30 * MINUTE, 70.0, reset),
        (AS_OF - 15 * MINUTE, 70.0, reset + 650),
        (AS_OF, 70.0, reset - 350),
    ]);
    assert_eq!(forecast["verdict"], "lasts_until_reset");
    assert_eq!(forecast["rate_pp_per_hour"].as_f64(), Some(0.0));
    assert_eq!(forecast["sample_span_ms"], 30 * MINUTE);
    assert!(forecast.get("boundary").is_none());
}

#[test]
fn forecast_keeps_a_jittered_reset_that_just_passed_in_an_earlier_reading() {
    let forecast = forecast_at(&[
        (AS_OF - 30 * MINUTE, 70.0, AS_OF - 500),
        (AS_OF - 15 * MINUTE, 70.0, AS_OF - 500),
        (AS_OF, 70.0, AS_OF + 500),
    ]);
    assert_eq!(forecast["verdict"], "lasts_until_reset");
    assert!(forecast.get("boundary").is_none());
}

#[test]
fn sampling_keeps_a_new_percentage_gap_without_resampling_an_unreported_window() {
    let reset = AS_OF + HOUR;
    let observed = |at, used| {
        reading(
            LimitSource::ClaudeStatusline,
            at,
            LimitVerdict::Room,
            vec![
                window("five_hour", used, Some(reset)),
                window("spend_limit", None, None),
            ],
        )
    };
    let mut history = Vec::new();
    let first = observed(AS_OF - 3 * MINUTE, Some(70.0));
    let second = observed(AS_OF - 2 * MINUTE, Some(70.0));
    let missing = observed(AS_OF - MINUTE, None);
    let latest = observed(AS_OF, None);
    forecast::sample(&mut history, None, &first);
    forecast::sample(&mut history, Some(&first), &second);
    assert_eq!(history.len(), 1);
    forecast::sample(&mut history, Some(&second), &missing);
    forecast::sample(&mut history, Some(&missing), &latest);
    assert_eq!(
        history
            .iter()
            .map(|sample| &sample.read_at)
            .collect::<Vec<_>>(),
        [&first.read_at, &second.read_at, &missing.read_at],
    );
}

#[test]
fn forecast_with_fast_burn_runs_out_before_reset() {
    let reset = AS_OF + HOUR;
    let forecast = forecast_at(&[
        (AS_OF - 30 * MINUTE, 30.0, reset),
        (AS_OF - 15 * MINUTE, 60.0, reset),
        (AS_OF, 90.0, reset),
    ]);
    assert_eq!(forecast["verdict"], "runs_out_before_reset");
    assert_eq!(forecast["rate_pp_per_hour"].as_f64(), Some(120.0));
    assert_eq!(forecast["runs_out_at"], timestamp(AS_OF + 5 * MINUTE));
    assert_eq!(forecast["uncertainty"], "approximate");
}

#[test]
fn qwen_console_forecasts_its_month_without_setting_cli_limits() {
    use crate::wire::accounts::{QwenConsoleArgs, QwenConsoleReport};
    use crate::wire::usage::{UsageForecastVerdict, UsageLimitsArgs};

    let fixture = Fixture::new();
    fixture.account(AccountSpec::new("q1", AccountClient::QwenCode, 1));
    let service = &fixture.service;
    let clock = now();
    let report = |report| {
        service
            .report_qwen_console(&QwenConsoleArgs {
                account_id: "q1".into(),
                report,
            })
            .unwrap();
    };
    for (age, used) in [(30, 30), (15, 60), (0, 90)] {
        report(QwenConsoleReport::Loading);
        report(QwenConsoleReport::Month {
            read_at_ms: clock - age * MINUTE,
            resets_at_ms: clock + HOUR,
            used_percent: Number::from(used),
        });
    }

    let result = service
        .usage_limits(&UsageLimitsArgs { project_id: None })
        .unwrap();
    let reading = body(find(&result, "q1"));
    assert_eq!(reading.source, LimitSource::QwenConsole);
    assert_eq!(
        reading.windows[0].forecast.as_ref().unwrap().verdict,
        UsageForecastVerdict::RunsOutBeforeReset
    );
    fixture.with(|store| {
        assert!(
            store
                .account("q1")
                .unwrap()
                .unwrap()
                .account
                .limits
                .is_none()
        );
    });
}

#[test]
fn forecasts_and_sampling_follow_moving_resets_on_an_unused_window() {
    let observed = |minutes, shift| {
        reading(
            LimitSource::ClaudeStatusline,
            AS_OF - minutes * MINUTE,
            LimitVerdict::Room,
            vec![window(
                "five_hour",
                Some(0.0),
                Some(AS_OF + HOUR + shift * MINUTE),
            )],
        )
    };
    let first = observed(40, 0);
    let second = observed(39, 1);
    let third = observed(20, 2);
    let current = observed(0, 3);
    let mut history = Vec::new();
    forecast::sample(&mut history, None, &first);
    forecast::sample(&mut history, Some(&first), &second);
    assert_eq!(
        history.len(),
        1,
        "moving an idle reset must not force a sample"
    );
    forecast::sample(&mut history, Some(&second), &third);
    let result = forecast::project(&history, &current, &current.windows[0], AS_OF);
    assert_eq!(
        result.verdict,
        crate::wire::usage::UsageForecastVerdict::LastsUntilReset
    );
    assert_eq!(result.boundary, None);
}

#[test]
fn account_limits_show_saved_project_budgets_without_a_provider_reading() {
    use crate::wire::accounts::{AccountProjectEntry, AccountSpendCap, SpendPeriod};

    let fixture = Fixture::new();
    fixture.project("p", 1, false);
    fixture.account(AccountSpec {
        kind: AccountKind::ApiKey,
        ..AccountSpec::new("api", AccountClient::Codex, 1)
    });
    let cap = AccountSpendCap {
        amount_minor: 2500,
        currency: "USD".into(),
        period: SpendPeriod::Week,
    };
    {
        let handle = fixture.service.store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        let mut settings = store.project_accounts("p").unwrap();
        settings.allowed.push(AccountProjectEntry {
            account_id: "api".into(),
            client: None,
            spend_cap: Some(cap.clone()),
        });
        store.replace_project_accounts(&settings).unwrap();
    }
    let result = at(&fixture, Some("p"), AS_OF);
    let api = find(&result, "api");
    assert_eq!(api.metered, Some(true));
    assert_eq!(api.projects[0].spend_cap.as_ref(), Some(&cap));
    assert!(api.projects[0].share.is_none());
}

fn manage(
    fixture: &Fixture,
    project: &str,
    allowed: Vec<crate::store::account_plan::AccountPlanEntry>,
    overflow: Vec<crate::store::account_plan::AccountOverflowEntry>,
) {
    use crate::store::account_plan::AccountPlan;
    fixture
        .service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .replace_account_plan(
            project,
            0,
            AccountPlan {
                auto_move: true,
                allowed,
                overflow,
            },
        )
        .unwrap();
}

fn primary(
    account: &str,
    week: Option<u8>,
    five_hour: Option<u8>,
) -> crate::store::account_plan::AccountPlanEntry {
    use crate::{store::account_plan::AccountPlanEntry, wire::accounts::AccountProjectEntry};
    AccountPlanEntry {
        account: AccountProjectEntry {
            account_id: account.into(),
            client: None,
            spend_cap: None,
        },
        limit_share_percent: week,
        five_hour_share_percent: five_hour,
    }
}

fn overflow(
    account: &str,
    maximum: Option<u8>,
) -> crate::store::account_plan::AccountOverflowEntry {
    use crate::store::account_plan::{AccountOverflowEntry, OverflowMaximum};
    AccountOverflowEntry {
        account_id: account.into(),
        client: None,
        maximum: maximum.map(|max_percent| OverflowMaximum {
            window: "seven_day".into(),
            max_percent,
        }),
    }
}

fn projected<'a>(
    result: &'a UsageLimitsResult,
    account: &str,
    project: &str,
) -> &'a crate::wire::accounts::AccountPlanLimits {
    find(result, account)
        .projects
        .iter()
        .find(|row| row.project_id == project)
        .unwrap()
        .plan_limits
        .as_ref()
        .unwrap()
}

fn managed_gate(
    limits: &crate::wire::accounts::AccountPlanLimits,
    kind: gate::GateKind,
) -> &crate::wire::accounts::AccountPlanGate {
    limits.gates.iter().find(|gate| gate.kind == kind).unwrap()
}

fn lifecycle_gates(
    fixture: &Fixture,
    project: &str,
    account: &str,
    clock: i64,
) -> Vec<gate::Check> {
    fixture.with(|store| {
        let row = store.account(account).unwrap().unwrap();
        gate::checks(store, &row, Some(project), clock, FRESH).unwrap()
    })
}

#[test]
fn managed_weekly_and_five_hour_shares_agree_across_settings_usage_and_lifecycle() {
    use gate::GateKind::{FiveHourShare, ProjectShare};
    let fixture = Fixture::new();
    let clock = now();
    let hour = clock.div_euclid(HOUR) * HOUR;
    let mut spec = AccountSpec::new("codex", AccountClient::Codex, 1);
    spec.reading = Some(reading(
        LimitSource::CodexAppServer,
        clock,
        LimitVerdict::Room,
        vec![
            raw(
                "codex.primary",
                Some(50.0),
                Some(clock + 3 * HOUR),
                Some(300),
                false,
            ),
            raw(
                "codex.secondary",
                Some(60.0),
                Some(clock + 48 * HOUR),
                Some(10_080),
                false,
            ),
        ],
    ));
    fixture.account(spec);
    for (project, terminal, input, week, five) in [
        ("p1", "t1", 2000, Some(40), None),
        ("p2", "t2", 1000, None, Some(16)),
    ] {
        fixture.project(project, 1, false);
        manage(
            &fixture,
            project,
            vec![primary("codex", week, five)],
            vec![],
        );
        fixture.bucket(BucketSpec {
            terminal,
            client: AccountClient::Codex,
            ..BucketSpec::new(
                project,
                "role",
                Some("codex"),
                "model",
                hour,
                [input, 0, 0, 0],
            )
        });
    }
    let result = at(&fixture, None, clock);
    for (project, kind, estimate, total) in
        [("p1", ProjectShare, 40, 60), ("p2", FiveHourShare, 16, 50)]
    {
        let usage = projected(&result, "codex", project);
        let settings = fixture
            .with(|store| fixture.service.account_project(store, project))
            .unwrap();
        assert_eq!(settings.plan_limits.unwrap(), vec![usage.clone()]);
        let share = managed_gate(usage, kind);
        assert_eq!(
            (share.gate.state, share.gate.percent, share.vendor_percent),
            (LimitGateState::At, Some(estimate), Some(total)),
        );
        assert_eq!(
            share.gate.resets_at,
            Some(timestamp(
                clock
                    + if kind == ProjectShare {
                        48 * HOUR
                    } else {
                        3 * HOUR
                    }
            )),
        );
        let stop = gate::stopping(lifecycle_gates(&fixture, project, "codex", clock)).unwrap();
        assert_eq!((stop.kind, stop.gate), (kind, share.gate.clone()));
    }
    let unlimited = managed_gate(projected(&result, "codex", "p2"), ProjectShare);
    assert_eq!(
        (unlimited.gate.state, unlimited.gate.percent),
        (LimitGateState::None, Some(20))
    );
}

#[test]
fn unlimited_five_hour_share_keeps_the_real_limit_and_ceiling() {
    use gate::GateKind::{Ceiling, FiveHourShare, ProjectShare, VendorLimit};
    let fixture = Fixture::new();
    fixture.project("project", 1, false);
    let mut spec = claude("account", 1);
    spec.ceiling = Some(90);
    spec.reading = Some(windowed(AS_OF, 100.0, 24.0));
    fixture.account(spec);
    manage(
        &fixture,
        "project",
        vec![primary("account", Some(30), None)],
        vec![],
    );
    let result = at(&fixture, Some("project"), AS_OF);
    let limits = projected(&result, "account", "project");
    let week = managed_gate(limits, ProjectShare);
    assert_eq!(
        (week.gate.state, week.gate.percent, week.vendor_percent),
        (LimitGateState::Under, Some(24), Some(24))
    );
    assert_eq!(
        managed_gate(limits, FiveHourShare).gate.state,
        LimitGateState::None
    );
    let checks = lifecycle_gates(&fixture, "project", "account", AS_OF);
    for kind in [Ceiling, VendorLimit] {
        let expected = managed_gate(limits, kind);
        assert_eq!(expected.gate.state, LimitGateState::At);
        assert_eq!(expected.gate.window.as_deref(), Some("five_hour"));
        assert_eq!(
            checks.iter().find(|check| check.kind == kind).unwrap().gate,
            expected.gate
        );
    }
}

#[test]
fn stale_partial_and_unreadable_usage_are_unknown_but_zero_always_stops() {
    use gate::GateKind::{FiveHourShare, ProjectShare};
    let fixture = Fixture::new();
    fixture.project("project", 1, false);
    let mut stale = claude("stale", 1);
    stale.reading = Some(windowed(AS_OF - FRESH - 1, 10.0, 40.0));
    fixture.account(stale);
    let mut partial = claude("partial", 2);
    partial.reading = Some(stored(
        LimitVerdict::Unknown,
        vec![raw(
            "five_hour",
            Some(10.0),
            Some(AS_OF + 3 * HOUR),
            None,
            false,
        )],
    ));
    fixture.account(partial);
    let mut gap = claude("gap", 3);
    gap.reading = Some(windowed(AS_OF, 10.0, 40.0));
    fixture.account(gap);
    fixture.tab(
        "incomplete",
        "project",
        None,
        "exited",
        1,
        AccountClient::ClaudeCode,
        Some("gap"),
        (AS_OF - 24 * HOUR, Some(AS_OF - 12 * HOUR)),
    );
    fixture.with(|store| {
        store.connection().execute(
            r#"UPDATE generations
             SET launch = json_set(launch, '$.adapter', json('{"binding":{"notes":["usage_unreadable"]}}'))
             WHERE terminal_id = 'incomplete'"#,
            [],
        ).unwrap();
    });
    fixture.account(claude("zero", 4));
    manage(
        &fixture,
        "project",
        vec![
            primary("stale", Some(30), Some(20)),
            primary("partial", Some(30), Some(20)),
            primary("gap", Some(30), Some(20)),
            primary("zero", Some(0), None),
        ],
        vec![],
    );
    let result = at(&fixture, None, AS_OF);
    for account in ["stale", "partial", "gap"] {
        let limits = projected(&result, account, "project");
        assert_eq!(
            managed_gate(limits, ProjectShare).gate.state,
            LimitGateState::Unknown
        );
        assert!(gate::stopping(lifecycle_gates(&fixture, "project", account, AS_OF)).is_none());
    }
    let gap = projected(&result, "gap", "project");
    assert_eq!(
        managed_gate(gap, FiveHourShare).gate.state,
        LimitGateState::Under
    );
    let stop = gate::stopping(lifecycle_gates(&fixture, "project", "zero", AS_OF)).unwrap();
    assert_eq!(
        (stop.kind, stop.limit, stop.gate.state),
        (ProjectShare, 0, LimitGateState::At)
    );
}

#[test]
fn overflow_uses_the_named_account_total_and_allows_equality() {
    use gate::GateKind::{OverflowMaximum, VendorLimit};
    let fixture = Fixture::new();
    fixture.project("project", 1, false);
    for (id, week) in [
        ("below", 49.9),
        ("equal", 50.0),
        ("above", 50.01),
        ("unlimited", 75.0),
    ] {
        let mut spec = claude(id, 1);
        spec.reading = Some(windowed(AS_OF, 20.0, week));
        fixture.account(spec);
    }
    let mut missing = claude("missing", 2);
    missing.reading = Some(stored(
        LimitVerdict::Room,
        vec![raw(
            "five_hour",
            Some(25.0),
            Some(AS_OF + 3 * HOUR),
            None,
            false,
        )],
    ));
    fixture.account(missing);
    manage(
        &fixture,
        "project",
        vec![],
        vec![
            overflow("below", Some(50)),
            overflow("equal", Some(50)),
            overflow("above", Some(50)),
            overflow("missing", Some(50)),
            overflow("unlimited", None),
        ],
    );
    let result = at(&fixture, Some("project"), AS_OF);
    assert_eq!(
        order(&result),
        ["below", "equal", "above", "missing", "unlimited"]
    );
    for (account, state, percent) in [
        ("below", LimitGateState::Under, Some(49)),
        ("equal", LimitGateState::Under, Some(50)),
        ("above", LimitGateState::At, Some(50)),
        ("missing", LimitGateState::Unknown, None),
    ] {
        let limits = projected(&result, account, "project");
        let maximum = managed_gate(limits, OverflowMaximum);
        assert_eq!((maximum.gate.state, maximum.gate.percent), (state, percent));
        let checks = lifecycle_gates(&fixture, "project", account, AS_OF);
        assert_eq!(
            checks
                .iter()
                .find(|check| check.kind == OverflowMaximum)
                .unwrap()
                .gate,
            maximum.gate
        );
        assert_eq!(gate::stopping(checks).is_some(), account == "above");
    }
    let unlimited = projected(&result, "unlimited", "project");
    assert_eq!(unlimited.gates.len(), 1);
    assert_eq!(
        managed_gate(unlimited, VendorLimit).gate.state,
        LimitGateState::Under
    );
}

#[test]
fn quota_only_does_not_prove_a_share_and_metered_or_removed_accounts_stay_unavailable() {
    use crate::wire::accounts::AccountPlanUnavailable;
    use gate::GateKind::{ProjectShare, VendorLimit};
    let fixture = Fixture::new();
    fixture.project("project", 1, false);
    let mut qwen = AccountSpec::new("qwen", AccountClient::QwenCode, 1);
    qwen.reading = Some(reading(
        LimitSource::QwenQuotaError,
        AS_OF,
        LimitVerdict::Full,
        vec![raw("quota", None, Some(AS_OF + HOUR), None, true)],
    ));
    fixture.account(qwen);
    let mut metered = claude("metered", 2);
    metered.sign_in.method = Some("api_key".into());
    fixture.account(metered);
    fixture.account(claude("removed", 3));
    manage(
        &fixture,
        "project",
        vec![
            primary("qwen", Some(50), None),
            primary("metered", None, None),
            primary("removed", None, None),
        ],
        vec![],
    );
    fixture.with(|store| {
        store
            .connection()
            .execute(
                "UPDATE accounts SET removed_at = 1 WHERE id = 'removed'",
                [],
            )
            .unwrap();
    });
    let usage = at(&fixture, None, AS_OF);
    let quota = projected(&usage, "qwen", "project");
    assert_eq!(
        managed_gate(quota, ProjectShare).gate.state,
        LimitGateState::None
    );
    assert_eq!(
        managed_gate(quota, VendorLimit).gate.state,
        LimitGateState::At
    );
    let after = at(&fixture, None, AS_OF + HOUR);
    assert_eq!(
        managed_gate(projected(&after, "qwen", "project"), VendorLimit)
            .gate
            .state,
        LimitGateState::None
    );
    assert_eq!(
        projected(&usage, "metered", "project").unavailable,
        Some(AccountPlanUnavailable::Metered),
    );
    let settings = fixture
        .with(|store| fixture.service.account_project(store, "project"))
        .unwrap();
    assert_eq!(
        settings.plan_limits.unwrap()[2].unavailable,
        Some(AccountPlanUnavailable::Removed)
    );
}

#[test]
fn qwen_without_a_reading_can_start_on_an_unlimited_primary_row() {
    let fixture = Fixture::new();
    fixture.project("unlimited", 1, false);
    fixture.project("capped", 2, false);
    fixture.project("zero", 3, false);
    fixture.account(AccountSpec::new("qwen", AccountClient::QwenCode, 1));
    manage(
        &fixture,
        "unlimited",
        vec![primary("qwen", None, None)],
        vec![],
    );
    manage(
        &fixture,
        "capped",
        vec![primary("qwen", Some(50), None)],
        vec![],
    );
    manage(
        &fixture,
        "zero",
        vec![primary("qwen", Some(0), None)],
        vec![],
    );
    fixture.with(|store| {
        let row = store.account("qwen").unwrap().unwrap();
        assert!(
            gate::start_refusal(store, &row, Some("unlimited"), AS_OF, FRESH)
                .unwrap()
                .is_none()
        );
        assert!(
            gate::start_refusal(store, &row, Some("capped"), AS_OF, FRESH)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            fixture.service.recovery_verdict(&row),
            LimitVerdict::Unknown
        );
        // A share of 0 and a ceiling that stands still hold.
        let refused = gate::start_refusal(store, &row, Some("zero"), AS_OF, FRESH)
            .unwrap()
            .unwrap();
        assert_eq!(refused.details["reason"], "share_reached");
        store
            .connection()
            .execute("UPDATE accounts SET limit_ceiling_percent = 50", [])
            .unwrap();
        let row = store.account("qwen").unwrap().unwrap();
        let refused = gate::start_refusal(store, &row, Some("capped"), AS_OF, FRESH)
            .unwrap()
            .unwrap();
        assert_eq!(refused.details["reason"], "ceiling_unknown");
    });
}

/// Event: a person adds an OpenCode account, leaves its kind at "subscription", puts it into the
/// project's plan and starts a role on it by name.
#[test]
fn opencode_in_a_plan_starts_whatever_ade_does_not_know_of_its_limit() {
    let fixture = Fixture::new();
    fixture.project("unlimited", 1, false);
    fixture.project("capped", 2, false);
    let read = |id: &'static str, created: i64, read_at: i64, used: f64| {
        let mut spec = AccountSpec::new(id, AccountClient::OpenCode2, created);
        let end = Some(AS_OF + HOUR);
        spec.reading = Some(reading(
            LimitSource::OpenCode2Console,
            read_at,
            LimitVerdict::Unknown,
            vec![raw(
                "OpenCode Go weekly",
                Some(used),
                end,
                None,
                used >= 100.0,
            )],
        ));
        fixture.account(spec);
    };
    fixture.account(AccountSpec::new("never", AccountClient::OpenCode2, 1));
    read("fresh", 2, AS_OF, 25.0);
    read("stale", 3, AS_OF - 2 * FRESH, 25.0);
    read("full", 4, AS_OF, 100.0);
    let all = ["never", "fresh", "stale", "full"];
    let rows = |share| all.map(|id| primary(id, share, None)).to_vec();
    manage(&fixture, "unlimited", rows(None), vec![]);
    manage(&fixture, "capped", rows(Some(50)), vec![]);
    fixture.project("zero", 3, false);
    manage(&fixture, "zero", rows(Some(0)), vec![]);
    fixture.with(|store| {
        let reason = |id: &str, project| {
            let row = store.account(id).unwrap().unwrap();
            gate::start_refusal(store, &row, Some(project), AS_OF, FRESH)
                .unwrap()
                .map(|refusal| refusal.details["reason"].clone())
        };
        for id in ["never", "fresh", "stale"] {
            assert_eq!(reason(id, "unlimited"), None, "{id}");
            // The person's share does not hold what cannot be measured; a share of 0 does.
            assert_eq!(reason(id, "capped"), None, "{id}");
            assert_eq!(reason(id, "zero").unwrap(), "share_reached", "{id}");
        }
        assert_eq!(reason("full", "unlimited").unwrap(), "vendor_limit_reached");
        assert_eq!(reason("full", "capped").unwrap(), "vendor_limit_reached");
        // A ceiling that stands still holds.
        store
            .connection()
            .execute("UPDATE accounts SET limit_ceiling_percent = 50", [])
            .unwrap();
        for id in ["never", "fresh", "stale"] {
            assert_eq!(reason(id, "capped").unwrap(), "ceiling_unknown", "{id}");
        }
    });
}

#[test]
fn qwen_without_a_reading_can_start_on_an_overflow_row_without_a_maximum() {
    let fixture = Fixture::new();
    fixture.project("unlimited", 1, false);
    fixture.project("capped", 2, false);
    fixture.account(AccountSpec::new("qwen", AccountClient::QwenCode, 1));
    manage(&fixture, "unlimited", vec![], vec![overflow("qwen", None)]);
    manage(&fixture, "capped", vec![], vec![overflow("qwen", Some(50))]);
    fixture.with(|store| {
        let row = store.account("qwen").unwrap().unwrap();
        assert!(
            gate::start_refusal(store, &row, Some("unlimited"), AS_OF, FRESH)
                .unwrap()
                .is_none()
        );
        assert!(
            gate::start_refusal(store, &row, Some("capped"), AS_OF, FRESH)
                .unwrap()
                .is_none()
        );
    });
}

/// accounts.md 4.2: the stored verdict goes by the move bound, and a start compares the windows.
#[test]
fn a_start_compares_the_windows_of_a_whole_reading() {
    use crate::{accounts::limits::Policy, pick::Room};
    let nothing_saved = Policy::default();
    let mut saved = Policy::default();
    saved.room_percent = Room(Some(90));
    let reset = AS_OF + HOUR;
    let read = |policy: &Policy, used: f64, complete: bool| {
        let window = raw("five_hour", Some(used), Some(reset), None, used >= 100.0);
        let reading = policy.reading(LimitSource::ClaudeStatusline, vec![window], complete, AS_OF);
        let start = policy.start_verdict(Some(&reading), AS_OF);
        (reading.verdict, reading.incomplete, start)
    };
    use LimitVerdict::{Full, Room as Open, Unknown};
    assert_eq!(read(&nothing_saved, 90.0, true), (Open, false, Open));
    assert_eq!(read(&nothing_saved, 93.0, true), (Full, false, Open));
    assert_eq!(read(&nothing_saved, 98.0, true), (Full, false, Full));
    assert_eq!(read(&saved, 90.0, true), (Open, false, Open));
    assert_eq!(read(&saved, 93.0, true), (Full, false, Full));
    // A window was left out: nothing says that it has room.
    assert_eq!(read(&nothing_saved, 50.0, false), (Unknown, true, Unknown));
    assert_eq!(read(&nothing_saved, 93.0, false), (Full, true, Unknown));
    assert_eq!(read(&nothing_saved, 98.0, false), (Full, true, Full));

    let window = raw("five_hour", Some(93.0), Some(reset), None, false);
    let reading = nothing_saved.reading(LimitSource::ClaudeStatusline, vec![window], true, AS_OF);
    assert_eq!(
        nothing_saved.start_verdict(Some(&reading), reset + 1),
        Unknown
    );
    assert_eq!(nothing_saved.start_verdict(None, AS_OF), Unknown);
}

/// A window that a newer reading only took over ends by the time at which it was read itself, and
/// tells that time.
#[test]
fn a_window_of_an_older_reading_has_its_own_time() {
    let mut kept = raw("seven_day_scoped.1", Some(100.0), None, None, true);
    let read = AS_OF - 30 * MINUTE;
    kept.read_at = Some(timestamp(read));
    let view = window_view(&kept, Some(AS_OF - MINUTE), AS_OF);
    assert_eq!(view.read_at, Some(timestamp(read)));
    assert_eq!(view.ends_at, Some(timestamp(read + 7 * 24 * HOUR)));
}

/// The week of one model is shown and does not count for the account's ceiling.
#[test]
fn the_ceiling_that_is_shown_does_not_count_the_week_of_one_model() {
    let fixture = Fixture::new();
    let week = AS_OF + 48 * HOUR;
    let mut spec = AccountSpec::new(
        "0198c000-0000-7000-8000-0000000000c1",
        AccountClient::ClaudeCode,
        1,
    );
    let mut fable = raw("seven_day_scoped.1", Some(95.0), Some(week), None, false);
    fable.model = Some("Fable".into());
    let common = raw("seven_day", Some(30.0), Some(week), None, false);
    spec.reading = Some(reading(
        LimitSource::ClaudeUsageControl,
        AS_OF - MINUTE,
        LimitVerdict::Full,
        vec![common, fable],
    ));
    spec.ceiling = Some(80);
    fixture.account(spec);
    let result = at(&fixture, None, AS_OF);
    let account = &result.accounts[0];
    let ceiling = account.ceiling.as_ref().unwrap();
    assert_eq!(ceiling.gate.state, LimitGateState::Under);
    assert_eq!(ceiling.gate.percent, Some(30));
    let UsageLimitsReading::Fresh(shown) = &account.reading else {
        panic!("{:?}", account.reading);
    };
    assert_eq!(shown.windows.len(), 2);
}
