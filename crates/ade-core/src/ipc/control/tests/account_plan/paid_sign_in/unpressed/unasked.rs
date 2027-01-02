//! The same where Claude Code is not asked for the limits of the account (docs/contracts/accounts.md
//! 5.3).
use super::*;

/// A session of Codex with a turn of conversation: without one no work goes on in a new session.
fn has_a_conversation(account: &Account, launch: &Launch) {
    write_codex_rollout(account, launch);
    let folder = account.home.join("sessions/2026/12/18");
    let file = format!("rollout-2026-12-18T00-00-00-{}.jsonl", launch.session);
    let path = folder.join(file);
    let mut text = fs::read_to_string(&path).unwrap();
    for (role, kind, words) in [
        ("user", "input_text", "Fix the project build"),
        ("assistant", "output_text", "The build is fixed."),
    ] {
        let row = json!({"type": "response_item", "timestamp": timestamp(now()), "payload": {
            "type": "message", "role": role, "content": [{"type": kind, "text": words}]}});
        text.push_str(&format!("{row}\n"));
    }
    fs::write(path, text).unwrap();
}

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
        has_a_conversation(&case.own, &role.launch);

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

        // The gate is done with the agent once it has stopped it and moves it no more.
        let id = role.terminal()["id"].as_str().unwrap();
        let ended = wait("the end of the stop at the limit", || {
            let reason: Option<String> = (case.core.db())
                .query_row(
                    "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            reason.filter(|_| !case.core.service().pty.gate_moves(id))
        })
        .await;
        let started = terminal_generation(&case.core, role.terminal(), 2).is_some();
        println!("{now_stands:?}: started {started}, the first one ended by {ended}");
        if now_stands == Now::Plan {
            assert!(started, "the plan pays there");
            assert_home(&last_launch(&case.core), &next);
            continue;
        }
        assert!(!started, "no session starts there: a key pays");
        case.nobody_launched();
    }
}
