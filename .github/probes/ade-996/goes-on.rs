
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_after_a_successful_turn_does_not_inherit_the_old_limit_date() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let reset = now() + 60 * MINUTE;
    let client = Stays::install(&mut core, (30, reset), Told::Ago(0));
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    allow(&mut owner, &role, "ade", &["crash"], 0).await;
    five_hour(&core, &pair.first, (100, reset), now());
    two_looks(&core).await;
    let terminal = role.terminal["id"].as_str().unwrap().to_owned();
    let mark = |column: &str| -> Option<i64> {
        let query = format!(
            "SELECT {column} FROM recovery_marks WHERE terminal_id = ?1 AND generation = 1"
        );
        core.db()
            .query_row(&query, [&terminal], |row| row.get(0))
            .ok()
            .flatten()
    };
    println!(
        "before exit: live mark reset = {:?}, at_limit = {:?}, expected reset on ADE-996 = {reset}",
        mark("resets_at"),
        mark("at_limit"),
    );
    if REQUIRE_LIVE_MARK {
        assert_eq!(mark("resets_at"), Some(reset));
        assert_eq!(mark("at_limit"), Some(0));
    }

    five_hour(&core, &pair.first, (30, reset), now());
    let mut prompt = json!({"prompt": "Check the build"});
    let mut stop = json!({"background_tasks": []});
    if REPORT_PROMPT_ID {
        prompt["prompt_id"] = json!("check-the-build");
        stop["prompt_id"] = json!("check-the-build");
    }
    role.reports("UserPromptSubmit", prompt).await;
    role.reports("Stop", stop).await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    assert_ne!(role.state(&core), "at_limit");
    let service = core.service();
    let from = core.trace.0.lock().unwrap().len();
    let passes = service.recovery.passes_begun();
    let looked = service.pty.limit_looks();
    struct ExitRecord<F: Fn()>(F);
    impl<F: Fn()> Drop for ExitRecord<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    let role_id = role.id.as_str().expect("the role id").to_owned();
    let record = ExitRecord(|| {
        println!(
            "post-exit duty passes = {}, standing looks = {}, quota questions = {}",
            service.recovery.passes_begun().saturating_sub(passes),
            service.pty.limit_looks().saturating_sub(looked),
            client.asked.load(Ordering::SeqCst),
        );
        let trace = core.trace.0.lock().unwrap().clone();
        let trace = &trace[from..];
        let start = trace.first().map_or(0, |event| event.at.as_millis());
        for event in trace {
            println!(
                "  +{} ms {:?} {}",
                event.at.as_millis().saturating_sub(start),
                event.stage,
                event.tag,
            );
        }

        let db = core.db();
        for (label, id, sql) in [
            ("policy", role_id.as_str(),
             "SELECT json_array(authority, on_crash, on_reset, armed_at, revision)
              FROM role_recovery WHERE role_id = ?1"),
            ("generation", terminal.as_str(),
             "SELECT json_array(n, state, ended_at, end_reason, json(exit_status),
                     json_extract(launch, '$.adapter.binding.state'),
                     json_extract(launch, '$.adapter.binding.gate_stop'))
              FROM generations WHERE terminal_id = ?1 ORDER BY n"),
            ("mark", terminal.as_str(),
             "SELECT json_array(generation, stop_reason, at_limit, resets_at, recorded_at)
              FROM recovery_marks WHERE terminal_id = ?1 ORDER BY generation"),
            ("episode", role_id.as_str(),
             "SELECT json_array(generation, current_generation, cause, state, attempts,
                     wait_reason, due_at, checked_at, target_generation, reason, opened_at, closed_at)
              FROM recovery_episodes WHERE role_id = ?1 ORDER BY opened_at"),
            ("history", role_id.as_str(),
             "SELECT json_array(at, kind, cause, from_generation, to_generation, reason, due_at)
              FROM recovery_history WHERE role_id = ?1 ORDER BY seq"),
            ("first reading", pair.first.id.as_str(),
             "SELECT json_array(read_at, json_extract(reading, '$.verdict'),
                     json_extract(reading, '$.windows')) FROM account_readings WHERE account_id = ?1"),
            ("second reading", pair.second.id.as_str(),
             "SELECT json_array(read_at, json_extract(reading, '$.verdict'),
                     json_extract(reading, '$.windows')) FROM account_readings WHERE account_id = ?1"),
        ] {
            let rows = (|| -> rusqlite::Result<Vec<String>> {
                let mut query = db.prepare(sql)?;
                let rows = query.query_map([id], |row| row.get(0))?;
                rows.collect()
            })();
            println!("  {label}: {rows:?}");
        }
    });
    service.pty.test_type(&terminal, b"exit\r");

    let (_, returned) = comes_back(&core, &[role]).await;
    assert_eq!(
        recovery::<String>(&core, &returned, "cause").as_deref(),
        Some("crash")
    );
    if REQUIRE_LIVE_MARK {
        assert_eq!(mark("at_limit"), Some(0));
    } else {
        assert_ne!(mark("at_limit"), Some(1));
    }
    two_looks(&core).await;
    drop(record);
    client.leaves(&core);
}
