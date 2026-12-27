//! The same where Claude Code is not asked for the limits of the account (docs/contracts/accounts.md
//! 5.3).
use super::*;

/// Event: an agent of Codex comes to the limit of its account, and the next one in the plan is of
/// Claude Code, so its work goes on there in a new session. The person has signed that account in with
/// a key outside adehq, after its numbers were read. Only the client knows it, and nobody is silent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_new_session_begins_after_a_stop_on_a_key_where_the_limits_are_not_asked() {
    for now_stands in [Now::Plan, Now::Key] {
        let mut case = Case::new(AccountClient::Codex).await;
        pack_git(&case.core, true);
        let (by_plan, keys) = methods(AccountClient::ClaudeCode);
        let says: Answer = Arc::new(Mutex::new(Some(by_plan)));
        fake_claude(&mut case.core, says.clone());
        let client = AccountClient::ClaudeCode;
        let next = Account::register(&case.core, &mut case.owner, "next", client, false).await;
        let check = json!({"account_id": next.id});
        ok(&case.owner.req("account.check_sign_in", check).await);
        let role = case.working().await;

        // An organisation's settings: nobody asks Claude Code for its limits in this folder.
        fs::write(next.home.join("remote-settings.json"), "{}").unwrap();
        next.reading(&case.core, 20, now() + HOUR);
        if now_stands == Now::Key {
            *says.lock().unwrap() = Some(keys[0]);
        }
        assert_said(&case.core, &next, ("subscription", "none", Some(by_plan)));
        let both = [(&case.own, None), (&next, None)];
        plan(&case.core, &case.project, &both, &[], true);
        case.own.reading(&case.core, 100, now() + HOUR);
        check_gates(&case.core, &case.project);

        let skipped = || -> Option<String> {
            let found = "SELECT skipped FROM account_move_blocks
                         WHERE terminal_id = ?1 AND cleared_at IS NULL";
            let terminal = [role.terminal()["id"].as_str()];
            (case.core.db())
                .query_row(found, terminal, |row| row.get(0))
                .ok()
        };
        let started = wait("a start or the reason why there is none", || {
            let started = terminal_generation(&case.core, role.terminal(), 2).is_some();
            (started || skipped().is_some()).then_some(started)
        })
        .await;
        println!(
            "{now_stands:?}: started {started}, left out {:?}",
            skipped()
        );
        if now_stands == Now::Plan {
            assert!(started, "the plan pays there");
            assert_home(&last_launch(&case.core), &next);
            continue;
        }
        assert!(!started, "no session starts there: a key pays");
        let skipped = skipped().unwrap();
        assert!(skipped.contains("\"metered\""), "{skipped}");
        case.nobody_launched();
    }
}
