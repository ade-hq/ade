//! The agent that a yes started past its stop is at work. Nobody knows yet whether the account has
//! room again, so a press on another agent asks until that turn has ended well.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_codex_asks_while_the_agent_of_the_yes_is_at_work() {
    for approval in [false, true] {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        scene.program.fail(&scene.account);
        let press = scene.args(Road::Resume);
        let answer = scene.press(&press).await;
        let offer = scene.unknown(&answer);
        let answer = scene.press(&scene.yes(&press, &offer)).await;
        let launch = scene.started_once(&answer);
        let resumed = ok(&answer).clone();
        let terminal = &resumed["terminal"];
        prove_codex(&scene.core, terminal, &launch, true).await;
        after(now()).await;
        codex_turn(
            &scene.core,
            &scene.account,
            &resumed,
            &launch,
            "task_started",
        )
        .await;
        if approval {
            let asks = json!({"session_id":launch.session});
            codex_native_event(&scene.core, terminal, &launch, "PermissionRequest", asks);
            let state = &adapter(&scene.core, terminal).unwrap()["binding"]["state"];
            assert_eq!(state, "waiting_approval");
        }

        let other = scene.args(Road::Start);
        let answer = scene.press(&other).await;
        println!("ADE1105 beside Codex at work, approval {approval}: {answer}");
        scene.unknown(&answer);

        after(now()).await;
        codex_turn(
            &scene.core,
            &scene.account,
            &resumed,
            &launch,
            "task_complete",
        )
        .await;
        let answer = scene.press(&other).await;
        println!("ADE1105 after the good turn of Codex, approval {approval}: {answer}");
        assert_eq!(answer["ok"], true, "a good turn did not end the stop");
        scene.started_once(&answer);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_claude_asks_while_the_agent_of_the_yes_is_at_work() {
    for approval in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::start(&core).await;
        let (account, worker, _peer) = claude_stops_without_a_date(&core, &mut team).await;
        let terms = json!({"account_id":account.id, "overage":"unknown"});
        ok(&team.owner.req("account.update", terms).await);
        let mut args = stop(&worker);
        args["session"] = json!("resume");
        let owner = &mut team.owner;
        let asked = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        let offer = &asked["error"]["details"][OFFER]["offer_id"];
        assert!(offer.is_string(), "started without a question: {asked}");
        args[OFFER] = json!({"offer_id":offer, "confirm_extra_charge":true});
        args["expect_account_id"] = json!(account.id);
        let started = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        let resumed = ok(&started).clone();
        let launch = core.launches.recv_timeout(BOUND).unwrap();
        let terminal = &resumed["terminal"];
        let mut peer = verified_claude(&core, terminal, &launch, true).await;
        let prompt = json!({"hook_event_name":"UserPromptSubmit", "session_id":launch.session,
            "prompt":"Go on"});
        hook(&mut peer, terminal, "UserPromptSubmit", prompt).await;
        let mut state = "running";
        if approval {
            let asks = json!({"hook_event_name":"PermissionRequest",
                "session_id":launch.session, "tool_name":"Bash", "tool_input":{"command":"ls"}});
            hook(&mut peer, terminal, "PermissionRequest", asks).await;
            state = "waiting_approval";
        }
        wait("the agent is at work", || {
            (adapter(&core, terminal)?["binding"]["state"] == state).then_some(())
        })
        .await;

        let other = json!({"project_id":team.project, "role":{"key":"other","title":"other"},
            "client":"claude_code", "account_id":account.id, "cwd":{"kind":"project"},
            "control":{"set":"worker"}});
        let answer = owner
            .mutation("agent.start", other.clone(), Uuid::now_v7())
            .await;
        println!("ADE1105 beside Claude Code at work, approval {approval}: {answer}");
        assert_eq!(answer["ok"], false, "started without a question: {answer}");
        assert!(
            core.launches.try_recv().is_err(),
            "started without a question"
        );
        let details = &answer["error"]["details"];
        assert_eq!(details["account_id"], account.id, "{answer}");
        assert_eq!(details[OFFER]["may_charge_extra"], true, "{answer}");

        let end = json!({"hook_event_name":"Stop", "session_id":launch.session});
        hook(&mut peer, terminal, "Stop", end).await;
        wait("the good turn", || {
            (adapter(&core, terminal)?["binding"]["state"] == "waiting_input").then_some(())
        })
        .await;
        let answer = owner.mutation("agent.start", other, Uuid::now_v7()).await;
        println!("ADE1105 after the good turn of Claude Code, approval {approval}: {answer}");
        assert_eq!(answer["ok"], true, "a good turn did not end the stop");
        core.launches.recv_timeout(BOUND).unwrap();
    }
}

/// The person types on in the stopped tab itself, so no start and no yes tells of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_asks_while_codex_goes_on_in_its_stopped_tab() {
    for (approval, end) in [
        (false, "task_complete"),
        (true, "task_complete"),
        (false, "turn_aborted"),
        (true, "turn_aborted"),
    ] {
        let mut scene = Scene::new(Failure::NoNetwork).await;
        scene.program.fail(&scene.account);
        after(now()).await;
        let (core, account) = (&scene.core, &scene.account);
        codex_turn(core, account, &scene.worker, &scene.first, "task_started").await;
        if approval {
            let asks = json!({"session_id":scene.first.session});
            let terminal = &scene.worker["terminal"];
            codex_native_event(core, terminal, &scene.first, "PermissionRequest", asks);
            let state = &adapter(core, terminal).unwrap()["binding"]["state"];
            assert_eq!(state, "waiting_approval");
        }

        let other = scene.args(Road::Start);
        let answer = scene.press(&other).await;
        println!("ADE1105 beside Codex in its stopped tab, approval {approval}: {answer}");
        let offer = scene.unknown(&answer);

        after(now()).await;
        let (core, account) = (&scene.core, &scene.account);
        codex_turn(core, account, &scene.worker, &scene.first, end).await;
        if approval && end == "turn_aborted" {
            // The end of that turn is no other stop, so the yes to the question before it holds.
            let answer = scene.press(&scene.yes(&other, &offer)).await;
            assert_eq!(answer["ok"], true, "a fair yes was refused: {answer}");
            scene.started_once(&answer);
            continue;
        }
        let answer = scene.press(&other).await;
        println!("ADE1105 after {end} in the stopped tab of Codex: {answer}");
        if end == "turn_aborted" {
            scene.unknown(&answer);
        } else {
            assert_eq!(answer["ok"], true, "a good turn did not end the stop");
            scene.started_once(&answer);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_asks_while_claude_goes_on_in_its_stopped_tab() {
    for (approval, end) in [(false, "Stop"), (true, "Stop"), (false, "Interrupt")] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::start(&core).await;
        let (account, worker, mut peer) = claude_stops_without_a_date(&core, &mut team).await;
        let terms = json!({"account_id":account.id, "overage":"unknown"});
        ok(&team.owner.req("account.update", terms).await);
        let terminal = &worker["terminal"];
        let session = adapter(&core, terminal).unwrap()["binding"]["session"]["id"].clone();
        let mut says = async |event: &str, mut payload: Value, state: &str| {
            payload["hook_event_name"] = json!(event);
            payload["session_id"] = session.clone();
            payload["prompt_id"] = json!("typed-in-the-tab");
            hook(&mut peer, terminal, event, payload).await;
            wait(state, || {
                (adapter(&core, terminal)?["binding"]["state"] == state).then_some(())
            })
            .await;
        };
        says("UserPromptSubmit", json!({"prompt":"Go on"}), "running").await;
        if approval {
            let asks = json!({"tool_name":"Bash", "tool_input":{"command":"ls"}});
            says("PermissionRequest", asks, "waiting_approval").await;
        }

        let other = json!({"project_id":team.project, "role":{"key":"other","title":"other"},
            "client":"claude_code", "account_id":account.id, "cwd":{"kind":"project"},
            "control":{"set":"worker"}});
        let asks = |answer: &Value| {
            assert_eq!(answer["ok"], false, "started without a question: {answer}");
            assert!(
                core.launches.try_recv().is_err(),
                "started without a question"
            );
            let details = &answer["error"]["details"];
            assert_eq!(details["account_id"], account.id, "{answer}");
            assert_eq!(details[OFFER]["may_charge_extra"], true, "{answer}");
        };
        let owner = &mut team.owner;
        let answer = owner
            .mutation("agent.start", other.clone(), Uuid::now_v7())
            .await;
        println!("ADE1105 beside Claude Code in its stopped tab, approval {approval}: {answer}");
        asks(&answer);

        says(end, json!({}), "waiting_input").await;
        let answer = owner.mutation("agent.start", other, Uuid::now_v7()).await;
        println!("ADE1105 after {end} in the stopped tab of Claude Code: {answer}");
        if end == "Interrupt" {
            asks(&answer);
        } else {
            assert_eq!(answer["ok"], true, "a good turn did not end the stop");
            core.launches.recv_timeout(BOUND).unwrap();
        }
    }
}
