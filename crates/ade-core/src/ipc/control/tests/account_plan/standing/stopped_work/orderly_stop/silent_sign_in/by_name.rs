//! What keeps an account from a stopped agent until the person acts is told by the name of the
//! account, once (docs/contracts/accounts.md 5.3): its client has named a key, or the installed
//! Claude Code does not tell the limits.
use super::*;

pub(super) const BY_KEY: &str = "The agent did not move to the account “second”: Claude Code runs \
    on an API key there, and the key would pay. If that suits you, start the agent yourself.";
const TOO_OLD: &str = "The agent did not move to the account “second”: the installed version of \
    Claude Code does not tell how much of its limit is left. Update Claude Code to 2.1.318 or \
    later, and adehq will check this account by itself.";
const SCENE: &str = "recovery_tick_ms = 50\nmove_confirm_ms = 5000\nreading_min_interval_ms = 1\n";

/// A worker with its turn over, and a person who reads English.
async fn works() -> (Team, Role, Work) {
    let mut team = Team::of(SCENE).await;
    let state = team.core.service().platform.paths.dirs().state.clone();
    fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
    listens(&team);
    let (role, work) = team.works("worker").await;
    (team, role, work)
}

/// Keeps what the running core tells the person from here on.
fn listens(team: &Team) {
    let service = team.core.service();
    service.notifications.test_capture(&service);
}

fn reads(team: &Team, words: &str) -> usize {
    let shown = team.core.service().notifications.test_shown();
    shown.iter().filter(|text| text.contains(words)).count()
}

/// The reset of that limit.
fn at_its_limit(team: &Team) -> i64 {
    let reset = now() + 3 * HOUR;
    team.core.service().accounts.proofs.age(MINUTE);
    under_lock(&team.core, || {
        team.pair.first.reading(&team.core, 100, reset);
    });
    check_gates(&team.core, &team.pair.project);
    reset
}

async fn is_stopped(team: &Team, work: &Work) {
    wait("the word about the stop", || {
        (!work.told(&team.core).is_empty()).then_some(())
    })
    .await;
    two_looks(&team.core).await;
}

/// How the block that stands names the second account.
fn second(team: &Team, role: &Role) -> Value {
    let skipped = skipped(&team.core, &role.terminal);
    let second = json!(team.pair.second.id);
    let second = (skipped.into_iter()).find(|skip| skip["account_id"] == second);
    second.unwrap_or_default()
}

/// How the only other account stands when the agent comes to its limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Other {
    /// Its client has named a key since the last start.
    NamedKey,
    StoredKey,
    /// Nobody knows of extra charges past its plan.
    ExtraCharges,
}

/// The only other account would cost money. The tab says nothing of it, since the agent does not wait
/// for it: it has the limit of the agent's own account with its reset. The plan's list says why, and
/// only what is news goes to the person.
async fn an_account_that_costs_money(stands: Other, in_the_plan: &str, letters: usize) {
    let (mut team, role, work) = works().await;
    let account = "UPDATE accounts SET kind = ?2, overage = ?3 WHERE id = ?1";
    let (kind, overage) = match stands {
        Other::StoredKey => ("api_key", "none"),
        Other::ExtraCharges => ("subscription", "unknown"),
        Other::NamedKey => ("subscription", "none"),
    };
    under_lock(&team.core, || {
        let set = params![team.pair.second.id, kind, overage];
        assert_eq!(team.core.db().execute(account, set).unwrap(), 1);
    });
    if stands == Other::NamedKey {
        client_says(&team.pair.second, "api_key");
    }
    let reset = at_its_limit(&team);
    is_stopped(&team, &work).await;
    let project = json!({"project_id": team.pair.project});
    let tabs = ok(&team.owner.req("terminal.list", project).await)["terminals"].clone();
    let tabs = tabs.as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    let tab = tab.unwrap();
    let args = json!({"project_id": team.pair.project, "target": "new_agent",
        "client": "claude_code"});
    let mut picker = directory_test_picker(&team.core).await;
    let shown = ok(&picker.req("account.plan.preview", args).await).clone();
    println!("{stands:?}: {tab}, the plan: {shown}");
    assert_no_launch(&team.core);
    assert!(tab["account_move_blocked"].is_null(), "{stands:?}: {tab}");
    let stop = &tab["agent"]["gate_stop"];
    assert_eq!(stop["gate"], "vendor_limit", "{stands:?}: {tab}");
    assert_eq!(stop["resets_at"], timestamp(reset), "{stands:?}: {tab}");
    let id = json!(team.pair.second.id);
    let listed = shown["skipped"].as_array().unwrap();
    let listed = listed.iter().find(|skip| skip["account_id"] == id);
    assert_eq!(
        listed.unwrap()["reason"],
        in_the_plan,
        "{stands:?}: {shown}"
    );
    assert_eq!(reads(&team, BY_KEY), letters, "{stands:?}");
    assert_eq!(reads(&team, "did not say who"), 0, "{stands:?}");
}

/// Event: the client of the only other account has named a key since the last start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_that_the_client_named_is_told_by_the_name_of_the_account() {
    an_account_that_costs_money(Other::NamedKey, "billing_unverified", 1).await;
}

/// Event: the only other account is stored as a key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_that_was_known_before_is_no_news() {
    // Nobody has fetched the models of this key, and the list names that before what the account
    // costs, as it did before ADE-967. The case is about the letter, which does not come.
    an_account_that_costs_money(Other::StoredKey, "account_model_unavailable", 0).await;
}

/// Event: nobody knows of extra charges past the plan of the only other account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extra_charges_that_nobody_ruled_out_are_no_news() {
    an_account_that_costs_money(Other::ExtraCharges, "metered", 0).await;
}

const MAIL_KEY: &str = "The agent did not move to another account: Claude Code runs on an API key \
    there, and the key would pay. Only the person can start it there.";
const MAIL_POSSIBLE: &str = "Extra charges beyond the subscription are possible here.";
const MAIL_UNCHECKED: &str =
    "Nobody has checked whether this account can charge extra after the limit.";
const MAIL_FULL: &str = "Its limit is used up and no other account has room.";

fn set_overage(core: &Core, account: &Account, overage: &str) {
    assert_eq!(
        core.db()
            .execute(
                "UPDATE accounts SET overage = ?2 WHERE id = ?1",
                params![account.id, overage],
            )
            .unwrap(),
        1
    );
}

async fn stop_letter(team: &Team, work: &Work) -> String {
    at_its_limit(team);
    is_stopped(team, work).await;
    let record = work.ended(&team.core);
    assert_eq!(record["reason"], "no_account", "{record}");
    assert_eq!(record["goes_on"], Value::Null, "{record}");
    assert_no_launch(&team.core);
    let mut told = work.told(&team.core);
    assert_eq!(told.len(), 1, "{told:?}");
    told.remove(0).1
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_names_the_key_on_the_only_spare() {
    let (team, _, work) = works().await;
    client_says(&team.pair.second, "api_key");
    let mail = stop_letter(&team, &work).await;
    assert!(
        mail.contains(MAIL_KEY),
        "the spare's key must be named: {mail}"
    );
    assert!(!mail.contains(MAIL_FULL), "{mail}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_names_possible_extra_charges() {
    let (team, _, work) = works().await;
    under_lock(&team.core, || {
        set_overage(&team.core, &team.pair.second, "possible")
    });
    let mail = stop_letter(&team, &work).await;
    assert!(
        mail.contains(MAIL_POSSIBLE),
        "possible extra charges must be named: {mail}"
    );
    assert!(!mail.contains(MAIL_FULL), "{mail}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_names_unchecked_extra_charges() {
    let (team, _, work) = works().await;
    under_lock(&team.core, || {
        set_overage(&team.core, &team.pair.second, "unknown")
    });
    let mail = stop_letter(&team, &work).await;
    assert!(
        mail.contains(MAIL_UNCHECKED),
        "unchecked extra charges must be named: {mail}"
    );
    assert!(!mail.contains(MAIL_FULL), "{mail}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_names_each_spare_with_its_own_reason() {
    let (mut team, _, work) = works().await;
    let third = Account::register(
        &team.core,
        &mut team.owner,
        "third",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let accounts = [&team.pair.first, &team.pair.second, &third].map(|one| (one, None));
    plan(&team.core, &team.pair.project, &accounts, &[], true);
    under_lock(&team.core, || {
        third.reading(&team.core, 20, now() + HOUR);
        set_overage(&team.core, &team.pair.second, "possible");
        set_overage(&team.core, &third, "unknown");
    });
    let mail = stop_letter(&team, &work).await;
    assert!(
        mail.contains("No other account can take it by itself."),
        "the mixed decision: {mail}"
    );
    assert!(
        mail.lines()
            .any(|line| line == format!("second: {MAIL_POSSIBLE}")),
        "{mail}"
    );
    assert!(
        mail.lines()
            .any(|line| line == format!("third: {MAIL_UNCHECKED}")),
        "{mail}"
    );
    assert!(!mail.contains(MAIL_FULL), "{mail}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_still_says_when_all_accounts_are_full() {
    let (team, _, work) = works().await;
    under_lock(&team.core, || {
        team.pair.second.reading(&team.core, 100, now() + HOUR)
    });
    let mail = stop_letter(&team, &work).await;
    assert!(
        mail.contains(MAIL_FULL),
        "the full accounts must still be named: {mail}"
    );
}

/// When the recovery looked at the accounts last.
fn looked(team: &Team) -> i64 {
    let looked = "SELECT coalesce(max(checked_at), 0) FROM recovery_episodes
                  WHERE closed_at IS NULL";
    (team.core.db())
        .query_row(looked, [], |row| row.get(0))
        .unwrap()
}

/// New numbers of the second account wake the recovery, and it has looked again.
async fn looks_again(team: &Team) {
    tokio::time::sleep(Duration::from_millis(5)).await;
    let before = looked(team);
    under_lock(&team.core, || {
        team.pair.second.reading(&team.core, 20, now() + HOUR);
    });
    wait("the next look of the recovery", || {
        (looked(team) > before).then_some(())
    })
    .await;
}

/// Event: the agent's recovery is on, so it waits and looks again and again. The client is silent at
/// the stop and names a key later. The person reads of it once, also after adehq was started again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_recovery_is_on_tells_of_a_key_once_in_all_its_looks() {
    let (mut team, role, _work) = works().await;
    allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
    client_says(&team.pair.second, "silent");
    at_its_limit(&team);
    wait("the first look of the recovery", || {
        (looked(&team) > 0).then_some(())
    })
    .await;
    assert_eq!(reads(&team, BY_KEY), 0, "nobody knows of a key yet");
    client_says(&team.pair.second, "api_key");
    let mut letters = Vec::new();
    for _ in 0..3 {
        looks_again(&team).await;
        letters.push(reads(&team, BY_KEY));
    }
    println!("after each look: {letters:?}, {}", second(&team, &role));
    assert_eq!(letters, [1, 1, 1], "letters after each look");
    team.restarts().await;
    listens(&team);
    looks_again(&team).await;
    looks_again(&team).await;
    assert_eq!(reads(&team, BY_KEY), 0, "a new core tells it again");
    assert_no_launch(&team.core);
}

/// Another Claude Code is installed: its file is another one.
fn installs(team: &Team, version: &str) {
    let bin = team.core.root.path().canonicalize().unwrap().join("bin");
    fs::write(bin.join("claude-version"), version).unwrap();
    fs::write(bin.join("claude"), version).unwrap();
}

/// Event: the installed Claude Code is too old to tell the limits of the other account. The person
/// reads that once and updates it, also after adehq was started again. adehq then goes on by itself
/// where the account has room, and says nothing new where it has none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_claude_code_is_told_once_and_a_new_one_brings_the_next_try() {
    if !require_probe() {
        // Nobody asks for the limits there, whatever the version.
        return;
    }
    for (restarts, has_room) in [(false, true), (true, true), (false, false)] {
        let (mut team, role, work) = works().await;
        installs(&team, "2.1.317");
        under_lock(&team.core, || {
            let read = now() - 10 * MINUTE;
            (team.pair.second).reading_at(&team.core, 20, now() + HOUR, read);
        });
        at_its_limit(&team);
        is_stopped(&team, &work).await;
        let left_out = second(&team, &role);
        println!("restarts {restarts}, room {has_room}: {left_out}");
        assert_eq!(left_out["client_version"], "too_old", "{left_out}");
        assert_eq!(left_out["until"], Value::Null, "{left_out}");
        assert_eq!(reads(&team, TOO_OLD), 1);
        assert_no_launch(&team.core);
        let before = traced(&team.core, TRIED);
        if restarts {
            team.restarts().await;
            listens(&team);
        }
        two_looks(&team.core).await;
        if restarts {
            // A new core does not know which file was tried, so it asks that account once. That
            // try can end after the two looks.
            wait("the one try of the new core", || {
                (traced(&team.core, TRIED) > before).then_some(())
            })
            .await;
        }
        let tries = traced(&team.core, TRIED);
        assert!(!restarts || tries == before + 1, "{tries} after {before}");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(traced(&team.core, TRIED), tries, "a try with the same file");

        // The new one is asked in a folder where it has kept nothing yet, so that it tells numbers.
        let _ = fs::remove_file(team.pair.second.home.join(".claude.json"));
        if !has_room {
            under_lock(&team.core, || {
                team.pair.second.reading(&team.core, 100, now() + 2 * HOUR);
            });
        }
        approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
        installs(&team, "2.1.341");
        if has_room {
            let launch = last_launch(&team.core);
            assert_resume(&launch, &team.pair.second, &role.launch);
        } else {
            wait("the try with the new version", || {
                (traced(&team.core, TRIED) > tries).then_some(())
            })
            .await;
            two_looks(&team.core).await;
            assert_no_launch(&team.core);
            let left_out = second(&team, &role);
            assert_eq!(left_out["client_version"], Value::Null, "{left_out}");
        }
        assert_eq!(reads(&team, TOO_OLD), usize::from(!restarts));
        assert_eq!(reads(&team, "did not say who"), 0);
    }
}

/// Another agent works on the second account, and its session stays open.
async fn a_session_on_the_second(team: &mut Team) -> (Value, Launch, Client) {
    let (project, account) = (team.pair.project.clone(), team.pair.second.id.clone());
    let (started, launch) = (team.core)
        .launch(&mut team.owner, &project, &account, "beside", "worker")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&team.core, &terminal, &launch, false).await;
    idle(&team.core, &mut peer, &terminal, &launch).await;
    (terminal, launch, peer)
}

/// What is stored of the second account's limits: how much is used, and why there is no more.
fn stored_numbers(team: &Team) -> (Option<f64>, Option<crate::wire::usage::UsageNoneWhy>) {
    let handle = team.core.service().store_handle().unwrap();
    let row = handle.lock().unwrap().account(&team.pair.second.id);
    let row = row.unwrap().unwrap();
    let used = row.account.limits.as_ref().map(|reading| {
        let windows = json!(reading)["windows"].clone();
        windows[0]["used_percent"].as_f64().unwrap()
    });
    (used, row.limit_failure.map(|(why, _)| why))
}

/// Event: the installed Claude Code is too old, and another agent works on the account to which the
/// stopped one would go. The numbers of that session stay, the person reads of the version, and a
/// new one brings the next try, also when the session has told its numbers since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_claude_code_is_told_also_beside_a_session_of_the_account() {
    if !require_probe() {
        return;
    }
    let (mut team, role, work) = works().await;
    let (terminal, launch, mut peer) = a_session_on_the_second(&mut team).await;
    installs(&team, "2.1.317");
    under_lock(&team.core, || {
        let read = now() - 10 * MINUTE;
        (team.pair.second).reading_at(&team.core, 20, now() + HOUR, read);
    });
    at_its_limit(&team);
    is_stopped(&team, &work).await;
    let left_out = second(&team, &role);
    println!("after the stop: {left_out}, {:?}", stored_numbers(&team));
    assert_eq!(left_out["client_version"], "too_old", "{left_out}");
    assert_eq!(stored_numbers(&team).0, Some(20.0), "the numbers went");
    assert_eq!(reads(&team, TOO_OLD), 1);
    assert_no_launch(&team.core);

    let shown = json!({"session_id": launch.session, "prompt_id": "turn-1",
        "rate_limits": {"five_hour": {"used_percentage": 21, "resets_at": now() / 1000 + 3600}}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": shown,
        "truncated": false, "payload_bytes": shown.to_string().len()}});
    peer.send(&line).await;
    wait("the numbers that the session has told", || {
        (stored_numbers(&team).0 == Some(21.0)).then_some(())
    })
    .await;
    let left_out = second(&team, &role);
    assert_eq!(left_out["client_version"], "too_old", "{left_out}");

    let _ = fs::remove_file(team.pair.second.home.join(".claude.json"));
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    installs(&team, "2.1.341");
    assert_resume(&last_launch(&team.core), &team.pair.second, &role.launch);
    assert_eq!(reads(&team, TOO_OLD), 1);
}

/// A person opens the limits of the account that the stopped agent has left. The installed Claude
/// Code is too old to tell them, so what was known of the limit is gone.
async fn the_limits_of_the_first_are_opened(team: &mut Team) {
    let first = team.pair.first.id.clone();
    let args = json!({"account_id": first});
    ok(&team.owner.req("account.read_limits", args).await);
    let handle = team.core.service().store_handle().unwrap();
    let row = handle.lock().unwrap().account(&first).unwrap().unwrap();
    let known = json!(row.account.limits);
    println!("the first account after the look: {known}");
    let why = row.limit_failure.map(|(why, _)| why);
    let too_old = crate::wire::usage::UsageNoneWhy::ClaudeVersionUnsupported;
    assert_eq!(why, Some(too_old), "the old client was not asked");
    let windows = known["windows"].as_array().map_or(0, Vec::len);
    assert_eq!(windows, 0, "the numbers of the first account stay: {known}");
}

/// An agent stopped at its limit, with an installed Claude Code that is too old for either account.
async fn stopped_beside_an_old_client() -> (Team, Role) {
    let (team, role, work) = works().await;
    stops_beside_an_old_client(team, role, work).await
}

async fn stops_beside_an_old_client(mut team: Team, role: Role, work: Work) -> (Team, Role) {
    installs(&team, "2.1.317");
    under_lock(&team.core, || {
        let read = now() - 10 * MINUTE;
        (team.pair.second).reading_at(&team.core, 20, now() + HOUR, read);
    });
    at_its_limit(&team);
    is_stopped(&team, &work).await;
    let left_out = second(&team, &role);
    assert_eq!(left_out["client_version"], "too_old", "{left_out}");
    the_limits_of_the_first_are_opened(&mut team).await;
    assert_no_launch(&team.core);
    let _ = fs::remove_file(team.pair.second.home.join(".claude.json"));
    (team, role)
}

/// Event: the person opens the limits of the account that the stopped agent has left, and updates
/// Claude Code after that. The limit that stopped the agent has not reset, so it goes on where there
/// is room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_brings_the_next_try_also_after_a_look_at_the_limits_that_were_reached() {
    if !require_probe() {
        return;
    }
    let (team, role) = stopped_beside_an_old_client().await;
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    installs(&team, "2.1.341");
    assert_resume(&last_launch(&team.core), &team.pair.second, &role.launch);
    assert_eq!(reads(&team, TOO_OLD), 1);
}

/// Event: the same in a project on all accounts, as a new one is, and nobody has checked the agent's
/// own account for extra charges. The plan does not count a limit there that nobody knows now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_brings_the_next_try_also_where_the_plan_does_not_count_the_unknown_limit() {
    if !require_probe() {
        return;
    }
    let (mut team, role, work) = works().await;
    crate::ipc::control::tests::account_plan::all_accounts::works_on_all(
        &team.core,
        &team.pair.project,
    );
    let unchecked = json!({"account_id": team.pair.first.id, "overage": "unknown"});
    ok(&team.owner.req("account.update", unchecked).await);
    let (team, role) = stops_beside_an_old_client(team, role, work).await;
    let first = {
        let handle = team.core.service().store_handle().unwrap();
        let store = handle.lock().unwrap();
        store.account(&team.pair.first.id).unwrap().unwrap()
    };
    let unchecked = crate::wire::accounts::AccountOverage::Unknown;
    assert_eq!(first.account.overage, unchecked, "somebody has checked it");
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    installs(&team, "2.1.341");
    assert_resume(&last_launch(&team.core), &team.pair.second, &role.launch);
    assert_eq!(reads(&team, TOO_OLD), 1);
}

const NOT_AT_LIMIT: &str = "account.updated_try_not_at_limit";

/// The new version has been tried and nobody started. adehq tries it once more at the most, and
/// says no longer that Claude Code is too old.
async fn the_update_moves_nobody(team: &Team, role: &Role, why: &str) {
    let mut started = false;
    wait("the try with the new version", || {
        started |= team.core.launches.try_recv().is_ok();
        (started || traced(&team.core, NOT_AT_LIMIT) > 0).then_some(())
    })
    .await;
    assert!(!started, "{why}");
    wait("the end of the words about the old version", || {
        second(team, role)["client_version"].is_null().then_some(())
    })
    .await;
    two_looks(&team.core).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let tries = traced(&team.core, NOT_AT_LIMIT);
    println!("tries: {tries}, the second account: {}", second(team, role));
    assert_eq!(tries, 2, "tries for one new version");
    assert_eq!(second(team, role), Value::Null, "it has room now");
    assert_no_launch(&team.core);
}

/// Event: the same, but the limit that stopped the agent has reset by the time of the update.
/// Nothing says any more that its account is at a limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_moves_nobody_from_an_account_whose_limit_has_reset() {
    if !require_probe() {
        return;
    }
    let (team, role) = stopped_beside_an_old_client().await;
    under_lock(&team.core, || {
        let stop = "UPDATE generations
                    SET launch = json_set(launch, '$.adapter.binding.gate_stop.resets_at', ?2)
                    WHERE terminal_id = ?1
                    AND json_extract(launch, '$.adapter.binding.gate_stop.resets_at') IS NOT NULL";
        let passed = params![role.terminal["id"].as_str(), timestamp(now() - MINUTE)];
        assert_eq!(team.core.db().execute(stop, passed).unwrap(), 1);
    });
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    installs(&team, "2.1.341");
    let why = "the agent left an account whose limit has reset";
    the_update_moves_nobody(&team, &role, why).await;
}

/// Event: the account that the stopped agent has left shows room. Only what was asked for after the
/// stop says that the limit is over. Room from before the stop is older than the limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_room_that_was_read_after_the_stop_keeps_the_agent_from_another_account() {
    if !require_probe() {
        return;
    }
    // The last one: that room was read long ago, but still after the stop.
    for (after, ago) in [(false, 0), (true, 0), (true, 10 * MINUTE)] {
        let (team, role) = stopped_beside_an_old_client().await;
        under_lock(&team.core, || {
            let id = role.terminal["id"].as_str();
            let ended = "UPDATE generations SET ended_at = ended_at - ?2 WHERE terminal_id = ?1
                         RETURNING ended_at";
            let ended: i64 = (team.core.db())
                .query_row(ended, params![id, ago], |row| row.get(0))
                .unwrap();
            let read = if after { ended + 1 } else { ended - 1 };
            (team.pair.first).reading_at(&team.core, 20, now() + HOUR, read);
        });
        approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
        installs(&team, "2.1.341");
        if after {
            let why = "the agent left an account that has room again";
            the_update_moves_nobody(&team, &role, why).await;
        } else {
            let launch = last_launch(&team.core);
            assert_resume(&launch, &team.pair.second, &role.launch);
        }
    }
}

/// Event: the same room, before the reset that the stop named. Both tries of the update have ended
/// without a start and without a word, so the tab has to say the rest: nothing starts the agent any
/// more, and its limit is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_the_last_silent_try_the_tab_leaves_the_start_to_the_person() {
    use super::super::super::no_account::{stopped_limit_tab, window_with_limit_answer};
    if !require_probe() {
        return;
    }
    let (team, role) = stopped_beside_an_old_client().await;
    let mut window = window_with_limit_answer(&team.core).await;
    let project = &team.pair.project;
    let waits = stopped_limit_tab(&mut window, project, &role.terminal).await;
    assert_eq!(waits["limit_goes_on"], true, "before the update: {waits}");
    assert!(waits.get("limit_room").is_none(), "{waits}");

    under_lock(&team.core, || {
        (team.pair.first).reading(&team.core, 20, now() + HOUR);
    });
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    installs(&team, "2.1.341");
    let why = "the agent left an account that has room again";
    the_update_moves_nobody(&team, &role, why).await;
    let tab = stopped_limit_tab(&mut window, project, &role.terminal).await;
    let reset = &tab["agent"]["gate_stop"]["resets_at"];
    let ahead = millis(reset) > now();
    assert!(ahead, "the named reset has passed: {tab}");
    assert!(tab["account_move_blocked"].is_null(), "{tab}");
    assert_eq!(tab["limit_goes_on"], false, "nothing starts it: {tab}");
    assert_eq!(tab["limit_room"], true, "its limit is over: {tab}");
}

/// Event: the installed Claude Code is known to be too old, so nobody can renew the numbers of the
/// account. adehq takes an agent there by itself only by stored numbers with room, and where they do
/// not say so it asks the client nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_nobody_pressed_needs_stored_numbers_where_the_client_is_too_old() {
    use crate::accounts::moves::{BillingCheck, TargetRequest};
    if !require_probe() {
        return;
    }
    let mut came = Vec::new();
    for (percent, age) in [(20, 0), (100, 0), (20, 10 * MINUTE)] {
        let (team, role, _work) = works().await;
        client_says(&team.pair.second, "claude.ai");
        installs(&team, "2.1.317");
        let handle = team.core.service().store_handle().unwrap();
        under_lock(&team.core, || {
            let (reset, read) = (now() + HOUR, now() - age);
            (team.pair.second).reading_at(&team.core, percent, reset, read);
        });
        {
            let mut store = handle.lock().unwrap();
            let mut row = store.account(&team.pair.second.id).unwrap().unwrap();
            let kept = row.account.limits.clone();
            let why = crate::wire::usage::UsageNoneWhy::ClaudeVersionUnsupported;
            store
                .save_claude_limits(&mut row, kept, Some(why), now())
                .unwrap();
        }
        let questions = || fs::read(team.pair.second.home.join("asked")).map_or(0, |all| all.len());
        let before = questions();
        let (service, cwd) = (team.core.service(), team.core.root.path().join("team"));
        let ids = [&team.pair.first.id, &team.pair.second.id].map(Clone::clone);
        let (key, project) = (
            role.id.as_str().unwrap().to_owned(),
            team.pair.project.clone(),
        );
        let answer = tokio::task::spawn_blocking(move || {
            let env = service.platform.shells.base_environment(false).unwrap().env;
            let [source, target] = &ids;
            let request = TargetRequest {
                role_key: &key,
                source,
                target,
                client: AccountClient::ClaudeCode,
                cwd: &cwd,
                project: Some(&project),
                confirm_spend: false,
                billing: Some(BillingCheck {
                    env: &env,
                    codex_openai_thread: false,
                }),
                permission: crate::wire::agents::RolePermission::default(),
                by_hand: false,
                by_agent: false,
            };
            let admitted = service.admit_managed_move_target(&request);
            admitted.map_or_else(
                |refusal| refusal.details["skipped"]["reason"].clone(),
                |_| json!("goes there"),
            )
        });
        let answer = answer.await.unwrap();
        println!(
            "{percent}, {age}: {answer}, {} questions",
            questions() - before
        );
        came.push((answer, questions() - before));
    }
    let expected = [
        (json!("goes there"), 1),
        (json!("reading_full"), 0),
        (json!("reading_unknown"), 0),
    ];
    assert_eq!(came, expected);
}

/// Event: the agent's recovery is on, and the installed Claude Code is too old for the only other
/// account. The recovery looks again and again, and the person reads of the version once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_recovery_is_on_tells_of_an_old_claude_code_once_in_all_its_looks() {
    if !require_probe() {
        return;
    }
    let (mut team, role, _work) = works().await;
    allow(&mut team.owner, &role, "ade", &["reset"], 0).await;
    installs(&team, "2.1.317");
    let old_numbers = |percent| {
        under_lock(&team.core, || {
            let read = now() - 10 * MINUTE;
            (team.pair.second).reading_at(&team.core, percent, now() + HOUR, read);
            // Old numbers wake nobody. An edit of the account does.
            let edit = "UPDATE accounts SET updated_at = ?2 WHERE id = ?1";
            let edited = params![team.pair.second.id, now()];
            assert_eq!(team.core.db().execute(edit, edited).unwrap(), 1);
        });
    };
    old_numbers(20);
    at_its_limit(&team);
    wait("the first look of the recovery", || {
        (looked(&team) > 0).then_some(())
    })
    .await;
    let mut letters = vec![reads(&team, TOO_OLD)];
    for percent in [21, 22] {
        tokio::time::sleep(Duration::from_millis(5)).await;
        let before = looked(&team);
        old_numbers(percent);
        wait("the next look of the recovery", || {
            (looked(&team) > before).then_some(())
        })
        .await;
        letters.push(reads(&team, TOO_OLD));
    }
    println!("after each look: {letters:?}, {}", second(&team, &role));
    assert_eq!(letters, [1, 1, 1], "letters after each look");
    assert_no_launch(&team.core);
}

/// Event: the agent waits for the client of one account and for the end of a reserve on another. The
/// reserve ends first, and its try finds no room. The silent client keeps its own look.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_for_another_account_does_not_ask_the_silent_client_before_its_time() {
    let (mut team, role, _work) = works().await;
    pack_git(&team.core, true);
    let claude = AccountClient::ClaudeCode;
    let third = Account::register(&team.core, &mut team.owner, "third", claude, false).await;
    let accounts = [&team.pair.first, &team.pair.second, &third].map(|one| (one, None));
    plan(&team.core, &team.pair.project, &accounts, &[], true);
    // Such a folder gets one more look, six seconds after the first.
    fs::write(team.pair.second.home.join("remote-settings.json"), "{}").unwrap();
    client_says(&team.pair.second, "silent");
    under_lock(&team.core, || {
        nearly_used(&team.core, &third, 94, now() + 2 * HOUR);
    });
    let questions = || fs::read(team.pair.second.home.join("asked")).map_or(0, |all| all.len());
    let before = questions();
    at_its_limit(&team);
    let waits_for = |account: &Account| {
        let known = skipped(&team.core, &role.terminal);
        (known.iter())
            .any(|skip| skip["account_id"] == json!(account.id) && skip["until"].is_string())
    };
    wait("the two accounts that the agent waits for", || {
        (waits_for(&team.pair.second) && waits_for(&third)).then_some(())
    })
    .await;
    assert_eq!(questions() - before, 1, "one question at the stop");
    let tries = traced(&team.core, TRIED);
    under_lock(&team.core, || {
        let block = "SELECT block_id, skipped FROM account_move_blocks
                     WHERE terminal_id = ?1 AND cleared_at IS NULL";
        let id = role.terminal["id"].as_str();
        let (block, skipped): (String, String) = (team.core.db())
            .query_row(block, [id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        let mut skipped: Vec<Value> = serde_json::from_str(&skipped).unwrap();
        for skip in &mut skipped {
            if skip["account_id"] == json!(third.id) {
                skip["until"] = json!(timestamp(now() - 1));
            }
        }
        let ended = "UPDATE account_move_blocks SET skipped = ?2 WHERE block_id = ?1";
        let ended = (team.core.db()).execute(ended, params![block, json!(skipped).to_string()]);
        assert_eq!(ended.unwrap(), 1);
    });
    wait("the try for the third account", || {
        (traced(&team.core, TRIED) > tries).then_some(())
    })
    .await;
    println!("after that try: {} questions", questions() - before);
    assert_eq!(
        questions() - before,
        1,
        "the silent client was asked too early"
    );
    assert_no_launch(&team.core);
    approve_claude_copy(&team.core, &team.pair.project, &[&team.pair.second]);
    client_says(&team.pair.second, "claude.ai");
    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.second, &role.launch);
    assert_eq!(questions() - before, 2, "its own look comes at its time");
}

/// Changes how the block that stands names each account.
fn renames(db: &rusqlite::Connection, terminal: &Value, change: impl Fn(&mut Value)) {
    let block = "SELECT block_id, skipped FROM account_move_blocks
                 WHERE terminal_id = ?1 AND cleared_at IS NULL";
    let (block, skipped): (String, String) = db
        .query_row(block, [terminal["id"].as_str()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    let mut skipped: Vec<Value> = serde_json::from_str(&skipped).unwrap();
    skipped.iter_mut().for_each(change);
    let changed = "UPDATE account_move_blocks SET skipped = ?2 WHERE block_id = ?1";
    let changed = db.execute(changed, params![block, json!(skipped).to_string()]);
    assert_eq!(changed.unwrap(), 1);
}

/// Event: the one more look at the silent client passes while the agent still waits for the reserve
/// of a third account, or adehq is closed for that night. By the end of the reserve another agent has
/// used that account up. The try there asks the silent client nothing, and says once that the agent
/// stays down. Where the person's own check has heard of a key since, it is told by the key alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reserve_that_ends_after_the_one_look_and_has_no_room_ends_the_wait_with_a_word() {
    for (closed, key) in [(false, false), (true, false), (false, true)] {
        let (mut team, role, work) = works().await;
        pack_git(&team.core, true);
        let claude = AccountClient::ClaudeCode;
        let third = Account::register(&team.core, &mut team.owner, "third", claude, false).await;
        let accounts = [&team.pair.first, &team.pair.second, &third].map(|one| (one, None));
        plan(&team.core, &team.pair.project, &accounts, &[], true);
        // Nobody can ask for numbers there on any system, so it gets one more look.
        fs::write(team.pair.second.home.join("remote-settings.json"), "{}").unwrap();
        client_says(&team.pair.second, "silent");
        under_lock(&team.core, || {
            nearly_used(&team.core, &third, 94, now() + 2 * HOUR);
        });
        let asked = team.pair.second.home.join("asked");
        let questions = || fs::read(&asked).map_or(0, |all| all.len());
        let before = questions();
        at_its_limit(&team);
        let third_waits = |team: &Team| {
            (skipped(&team.core, &role.terminal).iter())
                .any(|skip| skip["account_id"] == json!(third.id) && skip["until"].is_string())
        };
        wait("the two accounts that the agent waits for", || {
            (second(&team, &role)["until"].is_string() && third_waits(&team)).then_some(())
        })
        .await;
        assert_eq!(questions() - before, 1, "one question at the stop");
        if !closed {
            within_the_hour("the one more look", || {
                let second = second(&team, &role);
                second["unanswered"].is_object() && second["until"].is_null()
            })
            .await;
            two_looks(&team.core).await;
            assert!(third_waits(&team), "the agent still waits for the third");
            assert_eq!(traced(&team.core, ASKED_LAST), 0);
            assert_eq!(work.told(&team.core).len(), 1);
        }
        assert_eq!(questions() - before, if closed { 1 } else { 2 });
        if key {
            client_says(&team.pair.second, "api_key");
            let check = json!({"account_id": team.pair.second.id});
            ok(&team.owner.req("account.check_sign_in", check).await);
        }
        let asks = questions() - before;
        under_lock(&team.core, || {
            third.reading(&team.core, 100, now() + 3 * HOUR);
        });
        let ago = |ms| json!(timestamp(now() - ms));
        let (since, asked_at) = (ago(9 * HOUR), ago(9 * HOUR - MINUTE));
        let (id, ended) = (json!(third.id), ago(MINUTE));
        let ends = move |skip: &mut Value| {
            if skip["account_id"] == id {
                skip["until"] = ended.clone();
            } else if closed && skip["unanswered"].is_object() {
                skip["unanswered"]["since"] = since.clone();
                skip["until"] = asked_at.clone();
            }
        };
        if closed {
            let terminal = role.terminal.clone();
            team.restarts_after(move |db| renames(db, &terminal, ends))
                .await;
        } else {
            under_lock(&team.core, || {
                renames(&team.core.db(), &role.terminal, ends);
            });
        }
        within_the_hour("the end of the wait", || {
            traced(&team.core, ASKED_LAST) > 0 || key && work.told(&team.core).len() > 1
        })
        .await;
        // Longer than until another look.
        tokio::time::sleep(Duration::from_secs(8)).await;
        println!(
            "closed {closed}, a key {key}: {} questions, {:?}",
            questions() - before,
            work.told(&team.core)
        );
        if !closed {
            let shown = team.core.service().notifications.test_shown();
            println!(
                "a key {key}, the person has read {}: {shown:?}",
                shown.len()
            );
        }
        assert_eq!(questions() - before, asks, "no further question");
        let block = skipped(&team.core, &role.terminal);
        let named = (block.iter()).filter(|skip| skip["account_id"] == team.pair.second.id);
        assert_eq!(named.count(), 1, "{block:?}");
        if key {
            assert_no_launch(&team.core);
            assert_eq!(traced(&team.core, ASKED_LAST), 0);
            let told = work.told(&team.core);
            assert_eq!(told.len(), 2, "{told:?}");
            assert!(!told[1].1.contains("did not say"), "{told:?}");
            assert!(!told[1].1.contains("will try again"), "{told:?}");
            assert_eq!(work.ended(&team.core)["goes_on"], Value::Null);
            let second = second(&team, &role);
            assert_eq!(second["reason"], "billing_route_unknown", "{second}");
        } else {
            stays_down(&team, &role, &work);
        }
        if !closed {
            assert_eq!(reads(&team, STAYS), usize::from(!key));
            assert_eq!(reads(&team, BY_KEY), usize::from(key));
        }
    }
}

/// Event: an agent that comes back after a restart by itself would cost money on its account: the
/// settings hold a key and nobody knows of extra charges, or it works on OpenCode.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_would_cost_money_after_a_restart_is_told_with_that_word() {
    use crate::ipc::control::tests::account_plan::open_code::on_opencode;
    for opencode in [false, true] {
        let mut team = Team::of(WATCHES).await;
        let (role, _work) = team.works("worker").await;
        allow(&mut team.owner, &role, "ade", &["reboot"], 0).await;
        // No other account of the plan can take the agent over.
        let only = [(&team.pair.first, None)];
        plan(&team.core, &team.pair.project, &only, &[], true);
        if opencode {
            let started = json!({"role": {"id": role.id}, "terminal": role.terminal});
            on_opencode(&team.core, &started, &team.pair);
        }
        let first = team.pair.first.id.clone();
        let settings = team.pair.first.home.join("settings.json");
        team.restarts_after(move |db| {
            if opencode {
                return;
            }
            let unknown = "UPDATE accounts SET overage = 'unknown' WHERE id = ?1";
            assert_eq!(db.execute(unknown, [&first]).unwrap(), 1);
            let key = json!({"env": {"ANTHROPIC_API_KEY": "fixture"}});
            fs::write(settings, key.to_string()).unwrap();
        })
        .await;
        let ended = "SELECT reason FROM recovery_episodes WHERE closed_at IS NOT NULL";
        let reason: String = wait("the end of the recovery", || {
            (team.core.db()).query_row(ended, [], |row| row.get(0)).ok()
        })
        .await;
        assert_eq!(reason, "metered", "OpenCode {opencode}");
        let told = "SELECT text FROM messages WHERE kind = 'notice'
                    AND json_extract(notice, '$.event') = 'recovery_failed'";
        let told: Vec<String> = {
            let db = team.core.db();
            let mut rows = db.prepare(told).unwrap();
            let rows = rows.query_map([], |row| row.get(0)).unwrap();
            rows.collect::<Result<_, _>>().unwrap()
        };
        println!("OpenCode {opencode}: {told:?}");
        assert!(!told.is_empty());
        for text in told {
            assert!(
                text.contains("work on this account can cost money"),
                "{text}"
            );
        }
        assert_no_launch(&team.core);
    }
}
