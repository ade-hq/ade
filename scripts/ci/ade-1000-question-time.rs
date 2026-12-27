
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn question_cost_before_accepting_a_saved_full_account() {
    let mut core = recovering();
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (reporter, launch, mut peer) = second_reporter(&core, &pair.first).await;
    let reset = (now() + 60 * MINUTE) / 1_000;
    send_status(
        &mut peer,
        &reporter["terminal"],
        &launch,
        "observed-full",
        json!({"five_hour":{"used_percentage":100,"resets_at":reset}}),
    )
    .await;
    let store = core.service().store_handle().unwrap();
    wait("a full status line before the press", || {
        let account = store.lock().unwrap().account(&pair.first.id).unwrap()?;
        let reading = account.account.limits?;
        (reading.source == LimitSource::ClaudeStatusline
            && reading.windows.iter().any(|window| window.used_percent == Some(100.into())))
        .then_some(())
    })
    .await;
    let before = vendor.asked_of(&pair.first);
    vendor.says(20, reset * 1_000);
    let begin = Instant::now();
    let answer = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "role":{"key":"direct","title":"Direct"},
                "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"},
                "control":{"set":"worker"}
            }),
            Uuid::now_v7(),
        )
        .await;
    println!(
        "ADE1000 positive quota question: questions={} elapsed_ms={}",
        vendor.asked_of(&pair.first) - before,
        begin.elapsed().as_millis()
    );
    assert_eq!(vendor.asked_of(&pair.first) - before, 1);
    assert_eq!(stored(&core, &pair.first)["source"], "claude_usage_control");
    assert_eq!(stored(&core, &pair.first)["verdict"], "room");
    assert_eq!(ok(&answer)["terminal"]["generation"], 1);
    let launched = last_launch(&core);
    assert_eq!(
        launched.env.get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR")).unwrap(),
        pair.first.home.as_os_str()
    );
}
