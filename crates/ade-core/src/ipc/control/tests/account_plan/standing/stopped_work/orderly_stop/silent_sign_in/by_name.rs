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

fn at_its_limit(team: &Team) {
    team.core.service().accounts.proofs.age(MINUTE);
    under_lock(&team.core, || {
        team.pair.first.reading(&team.core, 100, now() + 3 * HOUR);
    });
    check_gates(&team.core, &team.pair.project);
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

/// Event: the only other account would cost money. Its client has named a key since the last start,
/// or it is stored as a key, or nobody knows of extra charges past its plan. Only the first is news
/// to the person. The plan's own list has its words for each of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_key_that_the_client_named_is_told_by_the_name_of_the_account() {
    for (stands, on_the_tab, in_the_plan, letters) in [
        ("named", "billing_route_unknown", "billing_unverified", 1),
        ("stored", "billing_route_unknown", "metered", 0),
        ("charges", "metered", "metered", 0),
    ] {
        let (team, role, work) = works().await;
        let account = "UPDATE accounts SET kind = ?2, overage = ?3 WHERE id = ?1";
        let (kind, overage) = match stands {
            "stored" => ("api_key", "none"),
            "charges" => ("subscription", "unknown"),
            _ => ("subscription", "none"),
        };
        under_lock(&team.core, || {
            let set = params![team.pair.second.id, kind, overage];
            assert_eq!(team.core.db().execute(account, set).unwrap(), 1);
        });
        if stands == "named" {
            client_says(&team.pair.second, "api_key");
        }
        at_its_limit(&team);
        is_stopped(&team, &work).await;
        let left_out = second(&team, &role);
        let args = json!({"project_id": team.pair.project, "target": "new_agent",
            "client": "claude_code"});
        let mut picker = directory_test_picker(&team.core).await;
        let shown = ok(&picker.req("account.plan.preview", args).await).clone();
        println!("{stands}: {left_out}, the plan: {shown}");
        assert_no_launch(&team.core);
        assert_eq!(left_out["reason"], on_the_tab, "{stands}: {left_out}");
        let id = json!(team.pair.second.id);
        let listed = shown["skipped"].as_array().unwrap();
        let listed = listed.iter().find(|skip| skip["account_id"] == id);
        assert_eq!(listed.unwrap()["reason"], in_the_plan, "{stands}: {shown}");
        assert_eq!(reads(&team, BY_KEY), letters, "{stands}");
        assert_eq!(reads(&team, "did not say who"), 0, "{stands}");
    }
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
    if !has_a_probe() {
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
        if restarts {
            team.restarts().await;
            listens(&team);
        }
        two_looks(&team.core).await;
        let tries = traced(&team.core, TRIED);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(traced(&team.core, TRIED), tries, "a try with the same file");

        // The new one is asked in a folder where it has kept nothing yet, so that it tells numbers.
        let _ = fs::remove_file(team.pair.second.home.join(".claude.json"));
        if !has_room {
            under_lock(&team.core, || {
                team.pair.second.reading(&team.core, 100, now() + 2 * HOUR);
            });
        }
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
    client_says(&team.pair.second, "claude.ai");
    let launch = last_launch(&team.core);
    assert_resume(&launch, &team.pair.second, &role.launch);
    assert_eq!(questions() - before, 2, "its own look comes at its time");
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
