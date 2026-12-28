use super::*;

mod cut_off;
mod review;

const WAIT: &str = "extra_charges_unanswered";

fn look(core: &Core) {
    crate::supervisor::duty::tick(&core.service());
}

/// Other account tests use an empty .git placeholder. Reconciliation at startup
/// needs a real repository in that same folder.
pub(super) fn recovery_repo(core: &Core) {
    recovery_repo_in(core, "team");
}

fn recovery_repo_in(core: &Core, project: &str) {
    let root = core.root.path();
    let project_dir = root.join(project);
    let config = root.join("recovery-gitconfig");
    fs::write(&config, "").unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&project_dir)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?} in {project_dir:?} exited with {}\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--quiet", "--template=", "--initial-branch=main"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--quiet",
        "--allow-empty",
        "-m",
        "Fixture",
    ]);
}

async fn restart_and_look(core: &mut Core) {
    core.restart();
    let _owner = core.owner().await;
    look(core);
}

async fn recover_after_reboot(owner: &mut Client, started: &Value) {
    ok(&owner.req("role.recovery.set", json!({
        "role_id":started["role"]["id"], "on_reboot":true, "on_reset":false, "on_crash":false,
        "authority":"ade", "expect_revision":0
    })).await);
}

fn next_look(core: &Core, account: &Account) -> (i64, i64) {
    core.db()
        .query_row(
            "SELECT json_extract(extra_charge_evidence, '$.recovery_wait.asked_at'),
                json_extract(extra_charge_evidence, '$.recovery_wait.next_at')
         FROM accounts WHERE id = ?1",
            [&account.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
}

fn move_due_look_into_the_past(core: &Core, account: &Account, ago: i64) {
    let db = core.db();
    let then = now() - ago;
    db.execute(
        "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
            '$.recovery_wait.next_at', ?2) WHERE id = ?1",
        params![account.id, then],
    )
    .unwrap();
    db.execute(
        "UPDATE recovery_episodes SET due_at = ?2 WHERE account_id = ?1 AND wait_reason = ?3",
        params![account.id, then, WAIT],
    )
    .unwrap();
}

async fn claude_wait_scene() -> (Core, Arc<Vendor>, Client, Pair) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let scene = with_pair(core).await;
    recovery_repo(&scene.0);
    scene.1.updated.store(true, Ordering::SeqCst);
    scene.1.says(30, now() + 60 * MINUTE);
    scene
}

async fn start_claude_for_reboot(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    key: &str,
) -> (Value, Client) {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(core, terminal, &launch, false).await;
    idle(core, &mut peer, terminal, &launch).await;
    recover_after_reboot(owner, &started).await;
    (started, peer)
}

async fn know_charges(owner: &mut Client, account: &Account, answer: &str) {
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id, "overage":answer}),
        )
        .await);
}

fn waiting_role(core: &Core, started: &Value) -> crate::store::Episode {
    let id = started["role"]["id"].as_str().unwrap();
    let waiting = store(core).lock().unwrap().open_episode(id);
    let waiting = waiting.unwrap().expect("silence keeps the recovery open");
    assert_eq!(waiting.wait_reason.as_deref(), Some(WAIT));
    waiting
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silent_charge_read_retries_once_for_two_recoveries_after_a_restart() {
    if !has_a_probe() {
        return;
    }
    let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let _trace = crate::accounts::limits::QuestionTrace::watch(&account.id);
    let mut agents = Vec::new();
    for key in ["first", "second"] {
        agents.push(start_claude_for_reboot(&core, &mut owner, &pair, key).await);
    }
    know_charges(&mut owner, account, "unknown").await;
    let before = vendor.asked_of(account);
    restart_and_look(&mut core).await;

    for (started, _) in &agents {
        let record = waiting_role(&core, started);
        assert_eq!(record.attempts, 0);
        assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
    }
    assert_eq!(
        vendor.asked_of(account),
        before + 1,
        "one initial question for both roles"
    );
    let first = next_look(&core, account);
    assert_eq!(first.1 - first.0, MINUTE);

    restart_and_look(&mut core).await;
    assert_eq!(next_look(&core, account), first, "restart kept the cadence");
    assert_eq!(vendor.asked_of(account), before + 1);

    move_due_look_into_the_past(&core, account, 30 * MINUTE);
    look(&core);
    let second = next_look(&core, account);
    assert_eq!(
        vendor.asked_of(account),
        before + 2,
        "one question after a long sleep"
    );
    assert_eq!(second.1 - second.0, 5 * MINUTE);
    look(&core);
    assert_eq!(vendor.asked_of(account), before + 2);

    let old = now() - 30 * MINUTE;
    let delivery = "notifications.recovery_waiting_for_charges";
    let notices = traced(&core, delivery);
    core.db()
        .execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
            '$.recovery_wait.started_at', ?2) WHERE id = ?1",
            params![account.id, old],
        )
        .unwrap();
    look(&core);
    look(&core);
    assert_eq!(
        traced(&core, delivery),
        notices + 1,
        "one notice for both roles"
    );
    restart_and_look(&mut core).await;
    assert_eq!(
        traced(&core, delivery),
        notices + 1,
        "the notice stays recorded across restart"
    );

    vendor
        .extra_usage
        .lock()
        .unwrap()
        .insert(account.home.clone(), false);
    move_due_look_into_the_past(&core, account, 1);
    look(&core);
    look(&core);
    for (started, _) in &agents {
        wait("the agent came back on a clean answer", || {
            terminal_generation(&core, &started["terminal"], 2)
        })
        .await;
        assert!(terminal_generation(&core, &started["terminal"], 3).is_none());
    }
    let row = store(&core)
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    let program = row.charges.evidence.program;
    eprintln!(
        "RECOVERY clean answer account={} at={} before={before} questions={} program={program:?} age_ms={:?} reading={:?}",
        account.id,
        now(),
        vendor.asked_of(account),
        program.map(|observation| now() - observation.at),
        row.account.limits,
    );
    assert_eq!(
        vendor.asked_of(account),
        before + 3,
        "the clean answer also serves both roles"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_charge_wait_notice_names_its_only_agent_and_opens_that_tab() {
    if !has_a_probe() {
        return;
    }
    assert_charge_wait_notice(
        &["one"],
        "en",
        "one, team",
        "Claude Code has not said for half an hour whether “first” has extra charges. adehq will ask again, or start the agent yourself.",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_charge_wait_notice_counts_three_agents_and_opens_the_first() {
    if !has_a_probe() {
        return;
    }
    assert_charge_wait_notice(
        &["one", "two", "three"],
        "ru",
        "Агенты ждут: 3",
        "Claude Code полчаса не отвечает, есть ли доплата на «first». adehq спросит ещё, или запустите сами.",
    )
    .await;
}

async fn assert_charge_wait_notice(keys: &[&str], language: &str, title: &str, text: &str) {
    let (mut core, _, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let mut agents = Vec::new();
    for key in keys {
        agents.push(start_claude_for_reboot(&core, &mut owner, &pair, key).await);
    }
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let first = agents
        .iter()
        .map(|(started, _)| waiting_role(&core, started))
        .min_by_key(|episode| (episode.opened_at, episode.id.clone()))
        .unwrap();
    let service = core.service();
    let paths = service.platform.paths.as_ref();
    crate::lan::records::save_json(
        paths,
        &paths.dirs().state.join("ui-settings.json"),
        &json!({"language":language}),
    )
    .unwrap();
    service.notifications.test_capture(&service);
    core.db()
        .execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
                '$.recovery_wait.started_at', ?2) WHERE id = ?1",
            params![account.id, now() - 30 * MINUTE],
        )
        .unwrap();
    look(&core);
    look(&core);
    let notices = service.notifications.test_desktop_notices();
    assert_eq!(notices.len(), 1, "one charge notice for the account");
    let notice = &notices[0];
    assert_eq!(notice.title, title, "charge notice title");
    assert_eq!(notice.text, text, "charge notice body");
    assert_eq!(
        notice.address,
        Some(format!(
            "?project={}&tab=worktree&terminal={}",
            pair.project, first.terminal_id
        )),
        "pressing the charge notice opens the first waiting agent"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_off_the_waiting_recovery_prevents_its_charge_notice() {
    if !has_a_probe() {
        return;
    }
    let (mut core, _, mut owner, pair) = claude_wait_scene().await;
    let account = &pair.first;
    let (started, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "worker").await;
    know_charges(&mut owner, account, "unknown").await;
    restart_and_look(&mut core).await;
    let waiting = waiting_role(&core, &started);
    let mut owner = core.owner().await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":waiting.role_id, "on_reboot":false, "on_reset":false, "on_crash":false,
                "authority":"ade", "expect_revision":waiting.revision
            }),
        )
        .await);
    let old = now() - 31 * MINUTE;
    core.db()
        .execute(
            "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence,
            '$.recovery_wait.started_at', ?2) WHERE id = ?1",
            params![account.id, old],
        )
        .unwrap();
    look(&core);
    let last = store(&core)
        .lock()
        .unwrap()
        .episode_of(&waiting.role_id, 1)
        .unwrap()
        .unwrap();
    assert_eq!(last.reason.as_deref(), Some("policy_off"));
    assert_eq!(
        traced(&core, "notifications.recovery_waiting_for_charges"),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_or_removing_the_last_waiter_resets_the_charge_retry_interval() {
    if !has_a_probe() {
        return;
    }
    for remove in [false, true] {
        let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
        let account = &pair.first;
        let (old, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "old").await;
        know_charges(&mut owner, account, "unknown").await;
        restart_and_look(&mut core).await;
        let old_episode = waiting_role(&core, &old);
        move_due_look_into_the_past(&core, account, 1);
        look(&core);
        let (asked_at, next_at) = next_look(&core, account);
        assert_eq!(next_at - asked_at, 5 * MINUTE);
        let mut owner = core.owner().await;
        let (op, args) = if remove {
            ("role.remove", json!({"role_id":old_episode.role_id}))
        } else {
            (
                "agent.stop",
                json!({"role_id":old_episode.role_id, "expect_generation":old["terminal"]["generation"], "grace_ms":0}),
            )
        };
        ok(&owner.mutation(op, args, Uuid::now_v7()).await);
        assert!(
            store(&core)
                .lock()
                .unwrap()
                .open_episode(&old_episode.role_id)
                .unwrap()
                .is_none()
        );

        know_charges(&mut owner, account, "none").await;
        let (new, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "new").await;
        know_charges(&mut owner, account, "unknown").await;
        let before = vendor.asked_of(account);
        restart_and_look(&mut core).await;
        waiting_role(&core, &new);
        let (asked_at, next_at) = next_look(&core, account);
        assert_eq!(
            vendor.asked_of(account),
            before + 1,
            "the new wait gets its first question"
        );
        assert_eq!(
            next_at - asked_at,
            MINUTE,
            "the new wait starts at one minute"
        );
    }
}

async fn codex_reboot_scene() -> (Core, Account, Value, Arc<AtomicUsize>) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 60000\n",
        None,
    );
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let launches = fake_codex_with_requests(&core, move |_, method| {
        if method == "account/rateLimits/read" {
            seen.fetch_add(1, Ordering::SeqCst);
        }
    });
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    recovery_repo(&core);
    let account = Account::create_codex(&mut owner, "only").await;
    account.catalogue(&["gpt-6.2-sol"]);
    crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks(&core, &account);
    let seeded = now() - 2 * MINUTE;
    let reset = now() + 60 * MINUTE;
    account.reading_at(&core, 20, reset, seeded);
    plan(&core, &project, &[(&account, None)], &[], false);
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launched = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launched);
    prove_codex(&core, terminal, &launched, false).await;
    codex_notify(&mut owner, terminal, &launched.session).await;
    recover_after_reboot(&mut owner, &started).await;
    let service = core.service();
    service.pty.gates_due(&account.id, now());
    wait("the old core's gate read is saved", || {
        let read_at = store(&core)
            .lock()
            .unwrap()
            .limits_stored_at(&account.id)
            .unwrap()?;
        (read_at > seeded && requests.load(Ordering::SeqCst) > 0).then_some(())
    })
    .await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id, "overage":"unknown"}),
        )
        .await);
    // Recovery's first look must be due past the same reader interval.
    account.reading_at(&core, 20, reset, now() - 2 * MINUTE);
    (core, account, started, requests)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_reply_without_credits_waits_and_confirmed_credits_end_the_wait() {
    use crate::ipc::control::tests::account_plan::extra_usage::codex_probe;

    let (mut core, account, started, requests) = codex_reboot_scene().await;
    let terminal = &started["terminal"];
    let before = requests.load(Ordering::SeqCst);
    restart_and_look(&mut core).await;

    let role = started["role"]["id"].as_str().unwrap();
    let waiting = store(&core).lock().unwrap().open_episode(role);
    let waiting = waiting
        .unwrap()
        .expect("a missing credits block keeps recovery open");
    assert_eq!(waiting.wait_reason.as_deref(), Some(WAIT));
    assert_eq!(requests.load(Ordering::SeqCst), before + 1);
    let paid = codex_probe(
        &core,
        json!({"hasCredits":true, "balance":"14", "unlimited":false}),
    );
    account.reading_at(&core, 20, now() + 60 * MINUTE, now() - 2 * MINUTE);
    move_due_look_into_the_past(&core, &account, 1);
    look(&core);
    let last = store(&core)
        .lock()
        .unwrap()
        .episode_of(role, 1)
        .unwrap()
        .unwrap();
    assert_eq!(last.state, crate::store::EpisodeState::Failed);
    assert_eq!(last.reason.as_deref(), Some("metered"));
    assert_eq!(paid.load(Ordering::SeqCst), 1);
    assert!(terminal_generation(&core, terminal, 2).is_none());
}
