#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosted_warmed_claude_start_cost() {
    const WARMUP: usize = 6;
    const SAMPLES: usize = 51;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fs::write(pair.first.home.join("settings.json"), r#"{"model":"opus"}"#).unwrap();
    for (label, model) in [("settings", None), ("explicit", Some(OPUS))] {
        let mut samples = Vec::with_capacity(SAMPLES);
        for sample in 0..WARMUP + SAMPLES {
            fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
            let key = format!("timing-{label}-{sample}");
            let at = std::time::Instant::now();
            let started = start_on(&mut owner, &pair.project, &key, model, Some(&pair.first)).await;
            let ms = at.elapsed().as_secs_f64() * 1000.0;
            let started = ok(&started);
            assert_account(started, &pair.first);
            assert_home(&last_launch(&core), &pair.first);
            let stopped = owner
                .mutation("agent.stop", stop(started), Uuid::now_v7())
                .await;
            ok(&stopped);
            if sample >= WARMUP {
                samples.push(ms);
            }
        }
        samples.sort_by(f64::total_cmp);
        let median = samples[SAMPLES / 2];
        let p95 = samples[(95 * SAMPLES).div_ceil(100) - 1];
        println!("ADE473 start={label} n={SAMPLES} median_ms={median:.3} p95_ms={p95:.3}");
    }
}
