//! The person says yes after the question has expired. The page sends that yes with its own fields.
//! The stop still stands, so the press gets a new question, starts nothing and ends no agent.
use super::*;
use crate::ipc::control::tests::account_plan::{choice::choose, team_dialogue::dialogue_package};

/// What the project and the role say about the account of the session.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    /// The project has no plan of accounts.
    Unplanned,
    NoChoice,
    OwnChoice,
    /// The saved choice is an account of another client, where this session cannot go.
    OtherClient,
}

fn forget_choice(core: &Core, role: &Value) {
    let forget = "DELETE FROM role_accounts WHERE role_id = ?1";
    under_lock(core, || core.db().execute(forget, [role.as_str()]).unwrap());
}

fn expire(core: &Core) {
    core.service().accounts.unknown_limits.test_expire();
}

impl Order {
    /// Who settles the account of a press that names none.
    fn settles(self) -> Settled {
        match self {
            Self::Unplanned | Self::OwnChoice => Settled::Account,
            Self::NoChoice | Self::OtherClient => Settled::Plan,
        }
    }

    async fn holds(self, core: &Core, team: &mut Team, account: &Account, role: &Value) {
        if self == Self::Unplanned {
            return;
        }
        plan(core, &team.project, &[(account, None)], &[], false);
        forget_choice(core, role);
        match self {
            Self::Unplanned | Self::NoChoice => {}
            Self::OwnChoice => choose(core, role, account),
            Self::OtherClient => {
                let client = AccountClient::ClaudeCode;
                let owner = &mut team.owner;
                let other = Account::register(core, owner, "other", client, false).await;
                choose(core, role, &other);
            }
        }
    }
}

async fn asks_anew(road: Road, order: Order) {
    let mut scene = Scene::new(Failure::NoNetwork).await;
    scene.program.fail(&scene.account);
    let role = scene.worker["role"]["id"].clone();
    order
        .holds(&scene.core, &mut scene.team, &scene.account, &role)
        .await;
    let press = scene.args(road);
    let settled = match road {
        Road::Start => Settled::Account, // It names the account.
        Road::Resume | Road::New => order.settles(),
    };
    let asked = scene.press(&press).await;
    println!("ADE1105 {road:?}, {order:?}, the question: {asked}");
    let offer = scene.unknown_from(&asked, settled);

    expire(&scene.core);
    let late = scene.press(&scene.pages_yes(&press, &offer)).await;
    println!("ADE1105 {road:?}, {order:?}, the late yes: {late}");
    // A yes names the account of its question.
    let fresh = scene.unknown(&late);
    assert_ne!(fresh, offer, "the old question came back: {late}");
    assert!(
        terminal_generation(&scene.core, &scene.worker["terminal"], 1).is_some(),
        "a late yes ended the agent: {late}"
    );

    let answer = scene.press(&scene.pages_yes(&press, &fresh)).await;
    println!("ADE1105 {road:?}, {order:?}, the yes in time: {answer}");
    scene.started_once(&answer);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_resume_gets_a_new_question() {
    asks_anew(Road::Resume, Order::Unplanned).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_resume_in_a_plan_gets_a_new_question() {
    asks_anew(Road::Resume, Order::NoChoice).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_resume_on_the_chosen_account_gets_a_new_question() {
    asks_anew(Road::Resume, Order::OwnChoice).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_resume_beside_a_choice_of_another_client_gets_a_new_question() {
    asks_anew(Road::Resume, Order::OtherClient).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_new_session_gets_a_new_question() {
    for order in [Order::Unplanned, Order::NoChoice, Order::OwnChoice] {
        asks_anew(Road::New, order).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_start_gets_a_new_question() {
    for order in [Order::Unplanned, Order::NoChoice] {
        asks_anew(Road::Start, order).await;
    }
}

/// The person has since put the role on another account of the same client. The session would go
/// there, so no yes about the first account holds, in time or late.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_a_resume_ends_when_the_person_chooses_another_account() {
    for late in [false, true] {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        scene.program.fail(&scene.account);
        let role = scene.worker["role"]["id"].clone();
        Order::NoChoice
            .holds(&scene.core, &mut scene.team, &scene.account, &role)
            .await;
        let press = scene.args(Road::Resume);
        let asked = scene.press(&press).await;
        let offer = scene.unknown_from(&asked, Order::NoChoice.settles());

        let second = Account::create_codex(&mut scene.team.owner, "codex-two").await;
        second.catalogue(&["gpt-6.2-sol"]);
        let at = now();
        answered(&scene.core, &second, 60, Some(at + HOUR), at);
        let accounts = [(&scene.account, None), (&second, None)];
        plan(&scene.core, &scene.team.project, &accounts, &[], false);
        choose(&scene.core, &role, &second);
        if late {
            expire(&scene.core);
        }
        let answer = scene.press(&scene.pages_yes(&press, &offer)).await;
        println!("ADE1105 another choice, late {late}: {answer}");
        scene.nothing_starts(&answer);
        let details = &answer["error"]["details"];
        assert_eq!(details["reason"], "account_changed", "{answer}");
        assert_eq!(details["account_id"], second.id, "{answer}");
        assert!(
            terminal_generation(&scene.core, &scene.worker["terminal"], 1).is_some(),
            "a yes that does not hold ended the agent: {answer}"
        );
    }
}

/// Each session that starts in the dialogue. Its program is not the `claude` of `Core::launches`.
async fn dialogue_launches(core: &Core) -> Option<mpsc::Receiver<Launch>> {
    let (program, version) = dialogue_package(core).await?;
    let (send, launches) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(format!("{version} (Claude Code)\n").as_bytes())
                    .unwrap();
                return;
            }
            let session = args
                .windows(2)
                .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                .unwrap()[1]
                .clone();
            send.send(Launch {
                pid: ctx.pid(),
                env: ctx.environment().clone(),
                session,
                args,
                input_bytes: Arc::default(),
            })
            .unwrap();
            while let Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    Some(launches)
}

/// Claude Code, which nobody can ask here. `dialogue`: the button for the dialogue of an agent
/// that has ended.
async fn claude_asks_anew(dialogue: bool, order: Order) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let in_dialogue = if dialogue {
        let Some(launches) = dialogue_launches(&core).await else {
            eprintln!("this system has no package for the dialogue");
            return;
        };
        Some(launches)
    } else {
        None
    };
    let mut team = Team::start(&core).await;
    let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
    let terms = json!({"account_id":account.id, "overage":"unknown"});
    ok(&team.owner.req("account.update", terms).await);
    let mut args = stop(&worker);
    if dialogue {
        let ended = args.clone();
        ok(&team
            .owner
            .mutation("agent.stop", ended, Uuid::now_v7())
            .await);
        args["managed"] = json!(true);
    }
    order
        .holds(&core, &mut team, &account, &worker["role"]["id"])
        .await;
    args["session"] = json!("resume");
    let owner = &mut team.owner;
    let row = || -> (i64, String) {
        let row = "SELECT generation, state FROM terminals WHERE id = ?1";
        let id = worker["terminal"]["id"].as_str().unwrap();
        core.db()
            .query_row(row, [id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
    };
    let before = row();
    let begun = starts(&core, 0).len();
    let no_launch = || {
        let mut all = std::iter::once(&core.launches).chain(&in_dialogue);
        all.all(|launches| launches.try_recv().is_err())
    };
    let asks = |answer: &Value, settled: Settled| {
        assert!(no_launch(), "started: {answer}");
        began_nothing(&core, begun, answer);
        assert_eq!(row(), before, "the agent did not stay as it was: {answer}");
        question(answer, &account, "claude-stopped", settled)
    };
    // A session in a dialogue stays on its account, whatever the plan has.
    let settled = if dialogue {
        Settled::Account
    } else {
        order.settles()
    };
    let yes = |offer: &Value| {
        let mut args = args.clone();
        args["expect_account_id"] = json!(account.id);
        args["by_plan"] = json!(false);
        args[OFFER] = json!({"offer_id":offer, "confirm_extra_charge":true});
        args
    };
    let op = "agent.relaunch";
    let asked = owner.mutation(op, args.clone(), Uuid::now_v7()).await;
    println!("ADE1105 Claude Code, dialogue {dialogue}, {order:?}, the question: {asked}");
    let offer = asks(&asked, settled);

    expire(&core);
    let late = owner.mutation(op, yes(&offer), Uuid::now_v7()).await;
    println!("ADE1105 Claude Code, dialogue {dialogue}, {order:?}, the late yes: {late}");
    let fresh = asks(&late, Settled::Account);
    assert_ne!(fresh, offer, "the old question came back: {late}");

    let answer = owner.mutation(op, yes(&fresh), Uuid::now_v7()).await;
    println!("ADE1105 Claude Code, dialogue {dialogue}, {order:?}, the yes in time: {answer}");
    assert_eq!(ok(&answer)["terminal"]["generation"], 2, "{answer}");
    let launches = in_dialogue.as_ref().unwrap_or(&core.launches);
    let launch = launches.recv_timeout(BOUND);
    assert!(launch.is_ok(), "the yes launched nothing: {answer}");
    assert!(no_launch(), "one yes starts once: {answer}");
    began_once(&core, begun, &answer);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_resume_of_claude_gets_a_new_question() {
    for order in [Order::Unplanned, Order::NoChoice, Order::OwnChoice] {
        claude_asks_anew(false, order).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_enable_the_dialogue_gets_a_new_question() {
    for order in [Order::Unplanned, Order::NoChoice, Order::OwnChoice] {
        claude_asks_anew(true, order).await;
    }
}
