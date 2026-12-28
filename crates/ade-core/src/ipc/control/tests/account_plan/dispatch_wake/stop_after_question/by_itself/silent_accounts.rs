//! The person opens the window again with agents of three accounts in one project. An agent has
//! stopped at the limit on two of them since their last answer, and these two say nothing.
use super::*;

/// The one term in which the accounts of a window are asked.
const TERM: Duration = Duration::from_secs(5);
const SAYS_NOTHING: &str = "says-nothing";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Third {
    /// Its last answer shows room, and nobody has stopped there since.
    HasRoom,
    /// An agent has stopped there too, and it answers at once with room.
    AnswersWithRoom,
}

struct Accounts {
    core: Core,
    launches: mpsc::Receiver<Launch>,
    /// Whose client was asked and when, in the order of the questions.
    questions: Arc<Mutex<Vec<(PathBuf, Instant)>>>,
    accounts: Vec<Account>,
    /// One for each account, in the order in which the window stopped them.
    agents: Vec<Value>,
}

impl Accounts {
    async fn closed(third: Third) -> Self {
        Self::closed_with(third, (12_000, 30_000)).await
    }

    /// `times`: how long a client may take, and how soon it is asked again.
    async fn closed_with(third: Third, times: (u32, u32)) -> Self {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            &format!(
                "recovery_tick_ms = 600000\nvendor_command_timeout_ms = {}\n\
                 reading_min_interval_ms = {}\n",
                times.0, times.1
            ),
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        let questions: Arc<Mutex<Vec<(PathBuf, Instant)>>> = Arc::default();
        let heard = questions.clone();
        let launches = fake_codex_with_requests(&core, move |ctx, method| {
            if method != "account/rateLimits/read" {
                return;
            }
            let home = ctx.environment().get(OsStr::new("CODEX_HOME"));
            let home = home.map(PathBuf::from).unwrap_or_default();
            heard.lock().unwrap().push((home.clone(), Instant::now()));
            if home.join(SAYS_NOTHING).exists() {
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        });
        let mut owner = core.owner().await;
        let team = core.project("team");
        let others = core.project("others");
        let (mut accounts, mut agents) = (Vec::new(), Vec::new());
        for (n, name) in ["one", "two", "three"].into_iter().enumerate() {
            let account = Account::create_codex(&mut owner, &format!("codex-{name}")).await;
            account.catalogue(&["gpt-6.2-sol"]);
            let mut roles = Vec::new();
            for (project, key) in [(&team, name.to_owned()), (&others, format!("other-{name}"))] {
                let role = start_codex(&mut owner, project, &account, &key).await;
                let launch = launches.recv_timeout(BOUND).unwrap();
                write_codex_rollout(&account, &launch);
                prove_codex(&core, &role["terminal"], &launch, false).await;
                can_go_on(&core, &role).await;
                roles.push((role, launch));
            }
            let asked_at = now();
            answered(&core, &account, 20, Some(asked_at + HOUR), asked_at);
            after(asked_at).await;
            let (other, launch) = roles.pop().unwrap();
            if n < 2 || third == Third::AnswersWithRoom {
                codex_reaches_limit(&core, &account, &other, &launch).await;
            }
            // The person has stopped that one, so the window does not bring it back.
            ok(&owner
                .mutation("agent.stop", stop(&other), Uuid::now_v7())
                .await);
            credits(&core, &account, Money::TopUpUnknown);
            let role = roles.pop().unwrap().0;
            under_lock(&core, || {
                let waits = core.db().execute(
                    "UPDATE generations
                     SET launch = json_set(launch, '$.adapter.binding.state', 'waiting_input')
                     WHERE terminal_id = ?1 AND n = 1",
                    [role["terminal"]["id"].as_str()],
                );
                assert_eq!(waits.unwrap(), 1);
            });
            let answer = json!({"rateLimits":{"limitId":"codex","primary":{
                "usedPercent":20,"windowDurationMins":300,"resetsAt":now()/1000+3600,
            }}});
            fs::write(account.home.join(CODEX_LIMIT_ANSWER), answer.to_string()).unwrap();
            if n < 2 {
                fs::write(account.home.join(SAYS_NOTHING), "").unwrap();
            }
            accounts.push(account);
            agents.push(role);
        }
        let closed = owner
            .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
            .await;
        assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
        assert_eq!(
            ok(&closed)["stopped"].as_array().unwrap().len(),
            3,
            "{closed}"
        );
        questions.lock().unwrap().clear();
        Self {
            core,
            launches,
            questions,
            accounts,
            agents,
        }
    }

    fn line<'a>(&self, summary: &'a [Value], agent: usize) -> Option<&'a Value> {
        let terminal = &self.agents[agent]["terminal"]["id"];
        summary.iter().find(|line| line["terminal_id"] == *terminal)
    }
}

/// The page of a core that has just started, once the core is ready. The bound is longer than the
/// questions would take one after another, so that a window that waits for them fails by its own
/// words below.
async fn ready(core: &Core) -> Client {
    let mut page = new_page(core).await;
    let until = Instant::now() + 3 * BOUND;
    loop {
        let status = page.req("core.status", json!({})).await;
        if status["result"]["core"]["state"] == "ready" {
            return page;
        }
        assert!(Instant::now() < until, "{status}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn wait_for_whole(page: &mut Client) {
    let until = Instant::now() + BOUND;
    loop {
        let status = page.req("core.status", json!({})).await;
        if ok(&status)["restore_pending"].is_null() {
            return;
        }
        assert!(Instant::now() < until, "still pending: {status}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_silent_accounts_hold_neither_the_window_nor_the_third_one() {
    for third in [Third::HasRoom, Third::AnswersWithRoom] {
        let mut scene = Accounts::closed(third).await;
        scene.core.restart();
        let mut page = ready(&scene.core).await;
        let status = page.req("core.status", json!({})).await;
        assert_eq!(ok(&status)["restore_pending"], true, "{third:?}: {status}");
        // A page from before that field would not know it.
        let old = scene.core.owner().await.req("core.status", json!({})).await;
        assert!(ok(&old)["restore_pending"].is_null(), "{third:?}: {old}");
        let first = lines(&mut page).await;
        for silent in [0, 1] {
            assert_eq!(
                scene.line(&first, silent),
                None,
                "{third:?}: the window waited for a silent account: {first:?}"
            );
        }

        let launch = scene.launches.recv_timeout(BOUND).unwrap();
        let so_far = lines(&mut page).await;
        assert_eq!(
            launch.env.get(OsStr::new("CODEX_HOME")).map(PathBuf::from),
            Some(scene.accounts[2].home.clone()),
            "{third:?}: another agent began"
        );
        for silent in [0, 1] {
            assert_eq!(
                scene.line(&so_far, silent),
                None,
                "{third:?}: the third agent waited for a silent account: {so_far:?}"
            );
        }

        let summary = whole_summary(&mut page, 3).await;
        let whole = Instant::now();
        // The field goes right after the summary is whole.
        wait_for_whole(&mut page).await;
        let questions = scene.questions.lock().unwrap().clone();
        let asked = |agent: usize| -> Vec<Instant> {
            let home = &scene.accounts[agent].home;
            let mine = questions.iter().filter(|(asked, _)| asked == home);
            mine.map(|(_, at)| *at).collect()
        };
        let (one, two) = (asked(0), asked(1));
        assert_eq!((one.len(), two.len()), (1, 1), "{third:?}: {questions:?}");
        assert_eq!(
            asked(2).len(),
            usize::from(third == Third::AnswersWithRoom),
            "{third:?}: {questions:?}"
        );
        let (begun, last) = (one[0].min(two[0]), one[0].max(two[0]));
        println!(
            "ADE1108 {third:?}: the second question {:?} after the first, the whole after {:?}",
            last - begun,
            whole - begun
        );
        assert!(
            last - begun < TERM,
            "{third:?}: one account waited for the other"
        );
        assert!(
            whole - begun < 2 * TERM,
            "{third:?}: the whole took longer than one term"
        );

        // The order in which the window stopped them.
        let terminals: Vec<_> = summary.iter().map(|line| &line["terminal_id"]).collect();
        let expected: Vec<_> = (scene.agents.iter())
            .map(|agent| &agent["terminal"]["id"])
            .collect();
        assert_eq!(terminals, expected, "{summary:?}");
        let states: Vec<_> = summary.iter().map(|line| &line["state"]).collect();
        assert_eq!(
            states,
            ["limit_unknown", "limit_unknown", "continued"],
            "{third:?}: {summary:?}"
        );
        assert!(
            scene.launches.try_recv().is_err(),
            "an agent of a silent account began"
        );
        for (agent, generation) in [(0, None), (1, None), (2, Some(()))] {
            let begun = terminal_generation(&scene.core, &scene.agents[agent]["terminal"], 2);
            assert_eq!(begun.map(|_| ()), generation, "agent {agent}");
        }
    }
}

/// adehq is closed while the two accounts are still asked. Their agents are not lost: the next
/// start asks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_the_questions_leaves_the_agents_for_the_next_start() {
    let mut scene = Accounts::closed_with(Third::HasRoom, (6_000, 1)).await;
    scene.core.restart();
    let _page = ready(&scene.core).await;
    let launch = scene.launches.recv_timeout(BOUND);
    crate::probe_1108_causes::record(
        "fixture.interrupt_first_launch",
        format_args!(
            "pid={:?} expected_third={}",
            launch.as_ref().ok().map(|launch| launch.pid),
            scene.agents[2]["terminal"]["id"]
        ),
    );
    launch.unwrap();
    wait("both questions", || {
        (scene.questions.lock().unwrap().len() >= 2).then_some(())
    })
    .await;
    for account in &scene.accounts[..2] {
        fs::remove_file(account.home.join(SAYS_NOTHING)).unwrap();
    }
    scene.core.restart();
    let _page = ready(&scene.core).await;
    let mut back = Vec::new();
    while back.len() < 2 {
        let launch = scene
            .launches
            .recv_timeout(BOUND)
            .expect("an agent is lost");
        let home = launch.env.get(OsStr::new("CODEX_HOME")).map(PathBuf::from);
        // The third one was at work as adehq stopped, and its return is not looked at here.
        if home.as_ref() != Some(&scene.accounts[2].home) {
            back.push(home.unwrap());
        }
    }
    back.sort();
    let mut expected: Vec<_> = (scene.accounts[..2].iter())
        .map(|account| account.home.clone())
        .collect();
    expected.sort();
    assert_eq!(back, expected, "an agent began twice");
}
