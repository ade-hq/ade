//! After a reset, where the settings name another payer than the plan or cannot be read
//! (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::{Names, assert_stays_in, assert_value_stays_in};

/// Event: a person has put a key, a gateway's address or a bearer token into the settings, or the
/// file is damaged. The agent in the dialogue gets no line, the row names the file, and what stands
/// in it is told nowhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_no_line_to_a_dialogue_where_the_settings_name_another_payer() {
    for names in Names::PAYERS {
        let (core, _vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = dialogue.limited(&core, &mut owner, &pair).await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        let file = names.written(&core, &pair.first);
        has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
        println!("{names:?}");
        decided(&core, &role, &["account"]).await;
        let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
        two_looks(&core).await;
        assert_eq!(reasons(&core, &role), ["account"], "{names:?}");
        assert_eq!(dialogue.told(), 0, "{names:?}");
        assert_value_stays_in(&file, &core, &[&wait]);
        names.is_named(&wait["paid_elsewhere"], &file);
        assert_eq!(wait["obstacle"], Value::Null, "only a terminal has one");
    }
}

/// Event: the token of the person's own subscription stands in the settings, alone. It pays for the
/// agent that is there already.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_writes_the_line_to_a_dialogue_where_the_settings_hold_the_persons_own_token() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = dialogue.limited(&core, &mut owner, &pair).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    let file = Names::Token.written(&core, &pair.first);
    has_room_after(&core, &pair, &role, now() - 30 * MINUTE).await;
    decided(&core, &role, &["sent", "delivered"]).await;
    assert_eq!(dialogue.told(), 1);
    assert_value_stays_in(&file, &core, &[]);
}

/// The same in a terminal, which gets no restart: the row has the old reason, and names the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_that_no_reset_sends_on_names_the_file_with_the_other_payer() {
    if !require_probe() {
        return;
    }
    for names in [Names::ProjectKey, Names::Address, Names::Unreadable] {
        let (core, _vendor, mut owner, pair) =
            with_pair(looks_often("reading_min_interval_ms = 1000\n")).await;
        let role = Role::limited(&core, &mut owner, &pair, "worker").await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        let file = names.written(&core, &pair.first);
        has_room(&core, &pair, &role, now() - 30 * MINUTE).await;
        println!("{names:?}");
        let wait = held_back(&core, &mut owner, &pair, &role, "metered").await;
        assert_value_stays_in(&file, &core, &[&wait]);
        names.is_named(&wait["paid_elsewhere"], &file);
        assert!(lines(&core, &role).is_empty());
    }
}

/// Event: the agent works in Codex's default folder, the person's own, and its settings send the work
/// to another service by now. No reset sends the agent on there, and the row names that very file.
/// Without such a setting it goes on as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_sends_no_agent_on_in_the_default_codex_folder_where_its_settings_name_another_payer()
 {
    // Put together here, as the value of `payer_files`.
    let value = ["https://fixture", "reset.invalid"].join("-");
    for paid in [true, false] {
        let core = looks_often("");
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let codex = AccountClient::Codex;
        let pair = Pair {
            project: core.project("team"),
            first: Account::in_the_default_folder(&core, &mut owner, codex).await,
            second: Account::create_codex(&mut owner, "second").await,
        };
        let file = pair.first.home.join("config.toml");
        let chooses = || {
            if paid {
                let before = fs::read_to_string(&file).unwrap();
                fs::write(&file, format!("openai_base_url = \"{value}\"\n{before}")).unwrap();
            }
        };
        let role = codex_after_its_reset(&core, &mut owner, &pair, &launches, chooses).await;
        if paid {
            let shown = tokio::select! {
                biased;
                launch = wait("a start", || launches.try_recv().ok()) => {
                    panic!("the reset started {} where another payer is named", launch.session)
                }
                shown = held_back(&core, &mut owner, &pair, &role, "metered") => shown,
            };
            println!("another payer: {shown}");
            Names::Way.is_named(&shown["paid_elsewhere"], &file);
            assert_stays_in(&value, &file, &core, &[&shown]);
            assert!(launches.try_recv().is_err());
        } else {
            let again = launches.recv_timeout(BOUND);
            if again.is_err() {
                print_seen(&core, &mut owner, &pair, &role, "nobody went on").await;
            }
            assert_eq!(again.unwrap().session, role.launch.session);
        }
    }
}
