use super::*;

async fn returns_after_reading(new_window_end: impl FnOnce(i64) -> Option<i64>) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, spare, mut peer) = move_at_gate(&core, &mut owner, &pair, now() + 60_000).await;
    keep_model::window_ends(&core, &pair.first, &started, 1);
    let read_at = now();
    let end = new_window_end(read_at);
    pair.first
        .reading_at(&core, 0, end.unwrap_or(read_at + FIVE_HOURS), read_at);
    if end.is_none() {
        core.db()
            .execute(
                "UPDATE account_readings
                 SET reading = json_set(reading, '$.windows[0].resets_at', NULL)
                 WHERE account_id = ?1",
                [&pair.first.id],
            )
            .unwrap();
    }
    let current = json!({"id":started["terminal"]["id"],"generation":2});
    idle(&core, &mut peer, &current, &spare).await;
    check_gates(&core, &pair.project);
    let restored = last_launch(&core);
    assert_resume(&restored, &pair.first, &spare);
    let returned = json!({"id":current["id"],"generation":3});
    let mut peer = verified_claude(&core, &returned, &restored, true).await;
    idle(&core, &mut peer, &returned, &restored).await;
    assert!(!pending_failback(&core, &started));
    check_gates(&core, &pair.project);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_returns_after_an_idle_claude_reading_without_a_reset_time() {
    returns_after_reading(|_| None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_returns_when_claudes_next_window_started_after_the_old_reset() {
    returns_after_reading(|at| Some(at + FIVE_HOURS)).await;
}
