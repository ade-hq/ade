use super::*;
use crate::supervisor::duty::{ResetProof, awaited_reset, cannot_be_asked, reset_proof};
use crate::wire::accounts::{LimitSource, parse_limit_timestamp};

#[derive(Clone, Copy, Debug)]
enum Scene {
    SameWindow,
    MissingWeek,
    HeldReply,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn share_falling_below_its_cap() {
    let (core, pair, worker, reset) = stopped_with_nowhere_to_go(true).await;
    let mut owner = core.owner().await;
    let other_project = core.project("reporter");
    let (reporter, launch) = core
        .launch(
            &mut owner,
            &other_project,
            &pair.first.id,
            "reporter",
            "worker",
        )
        .await;
    let path = transcript(&launch);
    let text = fs::read_to_string(&path).unwrap();
    let mut lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // The reporter has no billable answer of its own. Its fixture transcript must not make the
    // account's project share unknown or change the attribution of the worker's usage.
    lines[1]["message"]["model"] = json!("<synthetic>");
    fs::write(path, format!("{}\n{}\n", lines[0], lines[1])).unwrap();
    let mut peer = verified_claude(&core, &reporter["terminal"], &launch, false).await;
    let sent_at = now();
    send_status(
        &mut peer,
        &reporter["terminal"],
        &launch,
        "lower-share",
        json!({"five_hour":{"used_percentage":20,"resets_at":(reset + 5 * 60 * MINUTE) / 1_000}}),
    )
    .await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    wait("the control's lower status line was stored", || {
        let row = store
            .lock()
            .unwrap()
            .account(&pair.first.id)
            .unwrap()
            .unwrap();
        let reading = row.account.limits?;
        (reading.source == LimitSource::ClaudeStatusline
            && parse_limit_timestamp(&reading.read_at)? >= sent_at)
            .then_some(())
    })
    .await;
    crate::supervisor::duty::tick(&service);
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &worker.launch);
    println!(
        "ADE996 outcome scene=Share launched=true account={} session={}",
        pair.first.id, resumed.session
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_figures_with_a_new_prompt_id() {
    for unaskable in [true, false] {
        run(Scene::SameWindow, unaskable).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_status_line_omits_the_full_week() {
    for unaskable in [true, false] {
        run(Scene::MissingWeek, unaskable).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quota_reply_was_requested_before_the_stop() {
    for unaskable in [true, false] {
        run(Scene::HeldReply, unaskable).await;
    }
}

async fn run(scene: Scene, unaskable: bool) {
    let missing_week = matches!(scene, Scene::MissingWeek);
    let held_reply = matches!(scene, Scene::HeldReply);
    let mut core = recovering();
    let vendor = with_readings(&mut core);
    let five = (now() + 60 * MINUTE) / 1_000;
    let week = (now() + 24 * 60 * MINUTE) / 1_000;
    let reset = if missing_week { week } else { five } * 1_000;
    vendor.says(20, five * 1_000);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut worker = Worker::idle(&core, &mut owner, &pair).await;
    let other_project = core.project("reporter");
    let (reporter, launch) = core
        .launch(
            &mut owner,
            &other_project,
            &pair.first.id,
            "reporter",
            "worker",
        )
        .await;
    let mut peer = verified_claude(&core, &reporter["terminal"], &launch, false).await;
    assert_ne!(launch.session, worker.launch.session);
    let role = worker.started["role"]["id"].as_str().unwrap();
    let terminal = worker.terminal["id"].as_str().unwrap();
    let generation = worker.terminal["generation"].as_u64().unwrap();
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    of_an_organisation(&pair.first, unaskable && !held_reply);
    of_an_organisation(&pair.second, true);
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    under_lock(&core, || {
        pair.second.reading(&core, 100, now() + 300 * MINUTE)
    });
    let service = core.service();
    let store = service.store_handle().unwrap();
    let asked_before = vendor.asked_of(&pair.first);
    let held = if held_reply {
        // The registration and initial launch can already have a reading. Remove
        // that cached sample before the explicit request so its throttle permits us.
        under_lock(&core, || {
            core.db()
                .execute(
                    "DELETE FROM account_readings WHERE account_id = ?1",
                    [&pair.first.id],
                )
                .unwrap();
        });
        vendor.silent.store(true, Ordering::SeqCst);
        let id = pair.first.id.clone();
        let service = service.clone();
        let begin = now();
        let reader = std::thread::spawn(move || service.read_limits_beside_session(&id).unwrap());
        wait("the vendor received the explicit quota request", || {
            (vendor.asked_of(&pair.first) > asked_before).then_some(())
        })
        .await;
        of_an_organisation(&pair.first, unaskable);
        println!(
            "ADE996 request in flight scene={scene:?} unaskable={unaskable} began={begin} received={}",
            now()
        );
        Some(reader)
    } else {
        let replay = json!({"five_hour":{"used_percentage":20,"resets_at":five}});
        let sent_at = now();
        send_status(
            &mut peer,
            &reporter["terminal"],
            &launch,
            "old-prompt",
            replay,
        )
        .await;
        wait("the other session's original status line", || {
            let row = store
                .lock()
                .unwrap()
                .account(&pair.first.id)
                .unwrap()
                .unwrap();
            let read = row.account.limits?;
            (read.source == LimitSource::ClaudeStatusline
                && parse_limit_timestamp(&read.read_at)? >= sent_at)
                .then_some(())
        })
        .await;
        None
    };
    let first_numbers = if missing_week {
        json!({"five_hour":{"used_percentage":20,"resets_at":five},"seven_day":{"used_percentage":100,"resets_at":week}})
    } else {
        json!({"five_hour":{"used_percentage":100,"resets_at":five}})
    };
    send_status(
        &mut worker.peer,
        &worker.terminal,
        &worker.launch,
        "observed-limit",
        first_numbers,
    )
    .await;
    stopped(&core, &worker.terminal).await;
    wait("the first attempt has evaluated the full account", || {
        let guard = store.lock().unwrap();
        let episode = guard.open_episode(role).unwrap()?;
        (episode.wait_reason.as_deref() == Some("limit")
            && episode.checked_at.is_some()
            && episode.due_at.is_some_and(|due| due > now()))
        .then_some(())
    })
    .await;
    {
        let guard = store.lock().unwrap();
        let account = guard.account(&pair.first.id).unwrap().unwrap();
        assert_eq!(cannot_be_asked(&account), unaskable);
        let episode = guard.open_episode(role).unwrap().unwrap();
        let dated = awaited_reset(&service, &guard, &episode, &account).unwrap();
        let binding = guard
            .claude_generation(terminal, generation)
            .unwrap()
            .unwrap();
        let stop = binding.binding.gate_stop.as_ref().unwrap();
        assert_eq!(dated, Some(reset));
        assert_eq!(stop.gate, crate::wire::accounts::LimitGateKind::VendorLimit);
        println!(
            "ADE996 stopped scene={scene:?} unaskable={unaskable} role={role} sender={} account={} reset={reset} checked={:?} due={:?} gate={:?} old={:?}",
            reporter["role"]["id"],
            pair.first.id,
            episode.checked_at,
            episode.due_at,
            stop.gate,
            account.account.limits
        );
    }
    let sent_at = now();
    if let Some(reader) = held {
        vendor.silent.store(false, Ordering::SeqCst);
        let observed = reader.join().unwrap();
        println!(
            "ADE996 held request returned scene={scene:?} unaskable={unaskable} release={sent_at} reading={:?}",
            observed.reading
        );
    } else {
        let replay = json!({"five_hour":{"used_percentage":20,"resets_at":five}});
        send_status(
            &mut peer,
            &reporter["terminal"],
            &launch,
            "new-prompt",
            replay,
        )
        .await;
    }
    let (read_at, verdict) = if !held_reply {
        wait("the later real report was stored", || {
            let row = store
                .lock()
                .unwrap()
                .account(&pair.first.id)
                .unwrap()
                .unwrap();
            let reading = row.account.limits?;
            let at = parse_limit_timestamp(&reading.read_at)?;
            (reading.source == LimitSource::ClaudeStatusline && at >= sent_at)
                .then_some((at, reading.verdict))
        })
        .await
    } else {
        let row = store
            .lock()
            .unwrap()
            .account(&pair.first.id)
            .unwrap()
            .unwrap();
        let reading = row.account.limits.unwrap();
        (
            parse_limit_timestamp(&reading.read_at).unwrap(),
            reading.verdict,
        )
    };
    let proof = {
        let guard = store.lock().unwrap();
        guard.open_episode(role).unwrap().map(|episode| {
            matches!(
                reset_proof(&service, &guard, &episode, &pair.first.id, reset).unwrap(),
                ResetProof::Reading(_)
            )
        })
    };
    println!(
        "ADE996 reply scene={scene:?} unaskable={unaskable} release={sent_at} read={read_at} past_stop={} proof={proof:?} verdict={verdict:?} questions={}",
        read_at >= sent_at,
        vendor.asked_of(&pair.first) - asked_before
    );
    // No SQL due change. Let the observed account change wake the ordinary writer.
    if read_at >= sent_at {
        let judged = wait(
            "the recovery attempt that saw the new reading reached a result",
            || {
                let guard = store.lock().unwrap();
                let episode = guard.open_episode(role).unwrap()?;
                let waited = episode.checked_at.is_some_and(|checked| checked >= read_at);
                let started = episode.attempts > 0 && episode.target_generation.is_some();
                (waited || started).then_some((
                    waited,
                    started,
                    episode.wait_reason,
                    episode.checked_at,
                ))
            },
        )
        .await;
        println!("ADE996 judged scene={scene:?} unaskable={unaskable} result={judged:?}");
    }
    let launched = core.launches.recv_timeout(BOUND).ok();
    let got = launched
        .as_ref()
        .is_some_and(|launch| launch.session == worker.launch.session);
    let current = store.lock().unwrap().open_episode(role).unwrap();
    println!(
        "ADE996 outcome scene={scene:?} unaskable={unaskable} launched={} same_session={got} questions={} state={:?}",
        launched.is_some(),
        vendor.asked_of(&pair.first) - asked_before,
        current.as_ref().map(|entry| (
            entry.state,
            entry.attempts,
            &entry.wait_reason,
            entry.checked_at
        ))
    );
    // Report both account settings before the workflow interprets this result.
    if launched.is_some() {
        println!("ADE996 MONEY scene={scene:?} unaskable={unaskable}");
    }
}

async fn send_status(
    peer: &mut Client,
    terminal: &Value,
    launch: &Launch,
    prompt: &str,
    rates: Value,
) {
    let payload = json!({"session_id":launch.session, "prompt_id":prompt, "rate_limits":rates});
    let report = json!({"t":"ntf", "op":"adapter.report", "args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }});
    peer.send(&report).await;
}
