
/// The scene of `codex_keeps_its_unread_task_at_its_own_limit_on_resume`, with nothing held and
/// nothing judged: it prints when the program was asked about the limits, and what the press met.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watch_who_asks_in_the_plain_scene() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let questions = Arc::new(Mutex::new(Vec::new()));
    let seen = questions.clone();
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method == "account/rateLimits/read" {
            seen.lock().unwrap().push(now());
        }
    });
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    let told = stored(&core, &account);
    let silent = now();
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    let full = now();
    println!("ADE996 watch: before the write {}", stored(&core, &account));
    account.reading(&core, 100, full + 60 * 60_000);
    let args = team
        .assignment(&worker, "Dispatch to Codex at its limit")
        .await;
    ok(&dispatch(&mut team.owner, args).await);
    print_stored(&core, &account, &worker, "watch, right before the press");
    let pressed = now();
    let mut args = stop(&worker);
    args["session"] = json!("resume");
    let answer = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    println!(
        "ADE996 watch: started {told}; silent from {silent}, full {full}, press {pressed}, \
         questions {:?}, answer ok {} reason {} generation {}",
        questions.lock().unwrap(),
        answer["ok"],
        answer["error"]["details"]["reason"],
        answer["result"]["terminal"]["generation"],
    );
}
