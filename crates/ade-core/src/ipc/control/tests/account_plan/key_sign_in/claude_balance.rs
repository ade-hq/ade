//! An exhausted Anthropic key waits only in the generation using adehq's linked key.

use super::*;
use std::io::Write;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_billing_failure_waits_only_for_a_linked_key_account() {
    for linked in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        drop(core.owner().await);
        let features = [FEATURES, &["key_balance_wait"]].concat();
        let mut owner = core.hello(core.owner_pid, None, &features).await.0;
        let pair = Pair::claude(&core, &mut owner, false).await;
        plan(
            &core,
            &pair.project,
            &[(&pair.first, None), (&pair.second, None)],
            &[],
            false,
        );
        let mut session = Session::start(&core, &mut owner, &pair, linked).await;
        if linked {
            super::codex_check::mark_handoff(&core, &pair.first, session.terminal());
        }
        session
            .reports("UserPromptSubmit", json!({"prompt":"Review the change"}))
            .await;
        let prompt = wait("the admitted Claude prompt", || {
            adapter(&core, session.terminal())?["last_prompt_submit"].as_i64()
        })
        .await;

        write_billing_record(&session, prompt, 400);
        session
            .reports("StopFailure", json!({"error":"billing_error"}))
            .await;
        wait("the admitted Claude billing failure", || {
            let state = adapter(&core, session.terminal())?;
            (state["turn"]["end"]["code"] == "billing_error").then_some(())
        })
        .await;
        let tab = session.tab(&mut owner).await;
        assert!(tab["key_sign_in_refusal"].is_null());
        if linked {
            assert_eq!(
                tab["waits"]["reason"], "key_balance",
                "the measured Claude billing failure waits on the linked key account"
            );
            assert_eq!(tab["key_balance_refusal"]["account_id"], pair.first.id);
            assert_eq!(tab["key_balance_refusal"]["kind"], "balance");
        } else {
            assert_ne!(tab["waits"]["reason"], "key_balance");
            assert!(tab["key_balance_refusal"].is_null());
        }
    }
}

pub(super) fn write_billing_record(session: &Session, prompt: i64, status: u16) {
    // Real adehq with Claude Code 2.1.345 and 2.1.358 emitted these fields after the signed
    // low-credit HTTP 400. Hosted run 52218408125, jobs 161478349103 and 161478349621.
    let path = transcript(&session.launch);
    let mut record = fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(
        record,
        "{}",
        json!({
            "type":"assistant",
            "sessionId":session.launch.session,
            "timestamp":timestamp(now().max(prompt)),
            "uuid":Uuid::now_v7(),
            "isSidechain":false,
            "isApiErrorMessage":true,
            "apiErrorStatus":status,
            "error":"billing_error",
            "message":{
                "role":"assistant",
                "content":[{"type":"text","text":"Credit balance too low"}]
            }
        })
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_completed_claude_turn_clears_the_balance_wait() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    drop(core.owner().await);
    let features = [FEATURES, &["key_balance_wait"]].concat();
    let mut owner = core.hello(core.owner_pid, None, &features).await.0;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    let mut session = Session::start(&core, &mut owner, &pair, true).await;
    super::codex_check::mark_handoff(&core, &pair.first, session.terminal());
    session
        .reports("UserPromptSubmit", json!({"prompt":"Review the change"}))
        .await;
    let prompt = wait("the admitted Claude prompt", || {
        adapter(&core, session.terminal())?["last_prompt_submit"].as_i64()
    })
    .await;
    write_billing_record(&session, prompt, 400);
    session
        .reports("StopFailure", json!({"error":"billing_error"}))
        .await;
    let refused = wait("the balance refusal was recorded", || {
        adapter(&core, session.terminal())?["key_balance_refusal"]["at"].as_i64()
    })
    .await;
    wait("the next Claude turn begins later", || {
        (now() > refused).then_some(())
    })
    .await;
    session
        .reports("UserPromptSubmit", json!({"prompt":"Try again"}))
        .await;
    wait("the new prompt was admitted", || {
        let at = adapter(&core, session.terminal())?["last_prompt_submit"].as_i64()?;
        (at > refused).then_some(())
    })
    .await;
    session.reports("Stop", json!({"agent_id":null})).await;
    wait("the Claude turn completed", || {
        let at = adapter(&core, session.terminal())?["last_stop"].as_i64()?;
        (at > refused).then_some(())
    })
    .await;
    let tab = session.tab(&mut owner).await;
    assert!(
        tab["key_balance_refusal"].is_null(),
        "a successfully completed turn releases the balance wait"
    );
    assert_ne!(tab["waits"]["reason"], "key_balance");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_balance_hook_needs_a_400_record_and_the_current_slot() {
    for (status, changed_slot) in [(None, false), (Some(429), false), (Some(400), true)] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        drop(core.owner().await);
        let features = [FEATURES, &["key_balance_wait"]].concat();
        let mut owner = core.hello(core.owner_pid, None, &features).await.0;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut session = Session::start(&core, &mut owner, &pair, true).await;
        super::codex_check::mark_handoff(&core, &pair.first, session.terminal());
        if changed_slot {
            key_without_limit::mark_key_without_limit(&core, &pair.first);
        }
        session
            .reports("UserPromptSubmit", json!({"prompt":"Review the change"}))
            .await;
        let prompt = wait("the admitted prompt", || {
            adapter(&core, session.terminal())?["last_prompt_submit"].as_i64()
        })
        .await;
        if let Some(status) = status {
            write_billing_record(&session, prompt, status);
        }
        session
            .reports("StopFailure", json!({"error":"billing_error"}))
            .await;
        wait("the named failure ended the turn", || {
            (adapter(&core, session.terminal())?["turn"]["end"]["code"] == "billing_error")
                .then_some(())
        })
        .await;
        let tab = session.tab(&mut owner).await;
        assert!(
            tab["key_balance_refusal"].is_null(),
            "{status:?}, changed_slot={changed_slot}"
        );
        assert_ne!(tab["waits"]["reason"], "key_balance");
    }
}
