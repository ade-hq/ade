//! The Claude Code of the dialogue is not on the computer, and a restart downloads it. The tab says
//! so for exactly that long (docs/contracts/adapters.md 13.6).
use super::super::super::team_dialogue::{dialogue_package, dialogue_pin};
use super::*;
use crate::runtime_packages::tests::serve_npm_fixture_after;
use tokio::sync::oneshot;

/// The agent `worker` in the dialogue in its second generation, on a computer that can take a package.
/// The registry has one, and answers once the case says so.
struct Waiting {
    case: Case,
    lead: Client,
    role: Working,
    comes: oneshot::Sender<()>,
}

impl Waiting {
    async fn new(works: bool) -> Option<Self> {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        case.core.roomy_disk = true;
        case.core.restart();
        case.owner = case.core.owner().await;
        let (program, version) = dialogue_package(&case.core).await?;
        case.core.machine.register_program(
            program.clone(),
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                        .unwrap();
                    return;
                }
                while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                    ctx.next_event(true, BOUND)
                {}
            }),
        );
        let lead = case.lead().await;
        let role = case.working().await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        let dialogue = json!({"managed": true});
        let second = role.relaunch(&mut case.owner, 1, dialogue).await;
        let stops = stop(ok(&second));
        if !works {
            ok(&case
                .owner
                .mutation("agent.stop", stops, Uuid::now_v7())
                .await);
        }

        fs::remove_file(program).unwrap();
        let (comes, waits) = oneshot::channel();
        let registry = serve_npm_fixture_after(&dialogue_pin().unwrap(), waits).await;
        let service = case.core.service();
        service.claude_test_registry.set(registry).unwrap();
        case.since_the_reading(&case.own, Now::Plan);
        Some(Self {
            case,
            lead,
            role,
            comes,
        })
    }
}

async fn says_it(case: &Case, person: &mut Client, role: &Working) -> bool {
    let project = json!({"project_id": case.project});
    let listed = person.req("terminal.list", project).await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let id = &role.terminal()["id"];
    let tab = tabs.iter().find(|tab| &tab["id"] == id).unwrap();
    tab["dialogue_downloading"] == true
}

async fn waits_until_it_says_so(case: &Case, person: &mut Client, role: &Working) {
    let until = Instant::now() + BOUND;
    while !says_it(case, person, role).await {
        assert!(
            Instant::now() < until,
            "the tab does not say that it downloads"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Event: a lead starts such an agent again, and the client of its account is silent afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_says_that_it_downloads_and_no_longer_once_its_client_is_asked() {
    let Some(waiting) = Waiting::new(false).await else {
        return;
    };
    let Waiting {
        case,
        mut lead,
        role,
        comes,
    } = waiting;
    let mut person = case.core.owner().await;
    *case.answer.lock().unwrap() = Some(HELD);
    let before = asked_who(&case.own);
    let args = role.args(2, json!({}));
    let answer =
        tokio::spawn(async move { lead.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    waits_until_it_says_so(&case, &mut person, &role).await;
    assert_eq!(asked_who(&case.own), before, "asked before the download");

    comes.send(()).unwrap();
    wait("the question to the client", || {
        (asked_who(&case.own) > before).then_some(())
    })
    .await;
    assert!(
        !says_it(&case, &mut person, &role).await,
        "the tab says that it downloads while its client is asked"
    );

    let args = json!({"role_id": role.started["role"]["id"], "expect_generation": 2});
    ok(&person.mutation("agent.stop", args, Uuid::now_v7()).await);
    *case.answer.lock().unwrap() = Some("claude.ai");
    let answer = tokio::time::timeout(BOUND, answer).await.unwrap().unwrap();
    assert_eq!(answer["error"]["code"], "interrupted", "{answer}");
    case.nobody_launched();
}

/// Event: a person does not wait for the download and starts the agent in its terminal. Then the
/// package comes, or the registry goes away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_in_the_terminal_beside_the_download_is_the_only_one() {
    for (package, refusal) in [(true, "generation_mismatch"), (false, "unavailable")] {
        let Some(waiting) = Waiting::new(false).await else {
            return;
        };
        let Waiting {
            mut case,
            role,
            comes,
            ..
        } = waiting;
        let mut person = case.core.owner().await;
        let args = role.args(2, json!({"managed": true}));
        let first = tokio::spawn(async move {
            person
                .mutation("agent.relaunch", args, Uuid::now_v7())
                .await
        });
        let mut person = case.core.owner().await;
        waits_until_it_says_so(&case, &mut person, &role).await;

        let terminal = json!({"managed": false});
        let second = role.relaunch(&mut case.owner, 2, terminal).await;
        assert_account(ok(&second), &case.own);
        last_launch(&case.core);

        if package {
            comes.send(()).unwrap();
        } else {
            drop(comes);
        }
        let first = tokio::time::timeout(BOUND, first).await.unwrap().unwrap();
        assert_eq!(first["error"]["code"], refusal, "{first}");
        assert!(
            !says_it(&case, &mut person, &role).await,
            "the tab still says that it downloads, {refusal}"
        );
        case.nobody_launched();
        assert!(terminal_generation(&case.core, role.terminal(), 3).is_some());
    }
}

/// Event: a person starts an agent again, one that works or one that stands, and stops it while its
/// package is downloaded. Then the package comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_the_download_wins_over_the_restart() {
    for works in [true, false] {
        let Some(waiting) = Waiting::new(works).await else {
            return;
        };
        let Waiting {
            case, role, comes, ..
        } = waiting;
        let mut person = case.core.owner().await;
        let args = role.args(2, json!({"managed": true}));
        let restart = tokio::spawn(async move {
            person
                .mutation("agent.relaunch", args, Uuid::now_v7())
                .await
        });
        let mut person = case.core.owner().await;
        waits_until_it_says_so(&case, &mut person, &role).await;
        let args = json!({"role_id": role.started["role"]["id"], "expect_generation": 2,
            "grace_ms": 0});
        let stopped = person.mutation("agent.stop", args, Uuid::now_v7()).await;
        assert_ne!(ok(&stopped)["outcome"], "pending", "{stopped}");

        comes.send(()).unwrap();
        let answer = tokio::time::timeout(BOUND, restart).await.unwrap().unwrap();
        assert_eq!(
            answer["error"]["code"], "interrupted",
            "the restart goes on after the stop, works: {works}, {answer}"
        );
        case.nobody_launched();
        let next = terminal_generation(&case.core, role.terminal(), 3);
        assert!(next.is_none(), "works: {works}");
    }
}
