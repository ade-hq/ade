//! What a team's role in Claude Code's terminal is told about its open wait at a launch
//! (docs/contracts/tasks.md 2.3, handover.md 2.2, recovery.md, going on with the work).
use super::*;
use crate::{
    agents::continuation,
    notifications::Language,
    wire::agents::{AdapterRole, RecoveryCause},
};

const LINES: &str = "Keep one wait open: run \"ade event wait\" in the background, exactly this command.\nWhen it ends, read what it brought and confirm each letter with \"ade mail ack <id>\" or a reply.\nStart it again before you end your turn.";
const RUSSIAN: &str = "В любом случае держи открытым одно ожидание: запусти в фоне ade event wait, именно эту команду. Когда оно закончится, прочитай, что пришло, и запусти его снова до конца хода.";
const ENGLISH: &str = "In any case keep one wait open: run ade event wait in the background, exactly this command. When it ends, read what it brought, and start it again before you end your turn.";

async fn start_role(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    set: &str,
    prompt: Option<&str>,
) -> (Value, Launch) {
    let mut args = json!({
        "project_id": pair.project, "role": {"key": set, "title": set}, "client": "claude_code",
        "account_id": pair.first.id, "cwd": {"kind": "project"}, "control": {"set": set},
    });
    if let Some(prompt) = prompt {
        args["prompt"] = json!(prompt);
    }
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    (ok(&response).clone(), last_launch(core))
}

pub(super) fn addition(_core: &Core) -> &'static str {
    ENGLISH
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simultaneous_starts_reserve_distinct_english_titles() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let args = |key: &str| {
        json!({
            "project_id": pair.project, "role": {"key": key},
            "client": "claude_code", "account_id": pair.first.id, "cwd": {"kind": "project"},
        })
    };
    let mut saved = args("saved");
    saved["role"]["title"] = json!("Worker");
    let saved = owner.mutation("agent.start", saved, Uuid::now_v7()).await;
    let saved = ok(&saved);
    assert_eq!(saved["role"]["title"], "Worker");
    ok(&owner
        .mutation(
            "agent.stop",
            json!({"role_id": saved["role"]["id"], "expect_generation": 1}),
            Uuid::now_v7(),
        )
        .await);
    ok(&owner
        .mutation(
            "role.remove",
            json!({"role_id": saved["role"]["id"]}),
            Uuid::now_v7(),
        )
        .await);

    let mut other = core.owner().await;
    let (first, second) = tokio::join!(
        owner.mutation("agent.start", args("first"), Uuid::now_v7()),
        other.mutation("agent.start", args("second"), Uuid::now_v7()),
    );
    let mut titles =
        [ok(&first), ok(&second)].map(|result| result["role"]["title"].as_str().unwrap());
    titles.sort_unstable();
    assert_eq!(titles, ["Worker 2", "Worker 3"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_role_of_a_team_in_claudes_terminal_gets_the_lines_with_its_first_message() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    for (set, told) in [
        ("pm", true),
        ("lead", true),
        ("worker", true),
        ("reviewer", true),
        ("duty", true),
        ("agent", false),
    ] {
        let prompt = "Read your rules.\n";
        let (_, launch) = start_role(&core, &mut owner, &pair, set, Some(prompt)).await;
        let expected = if told {
            format!("Read your rules.\n{LINES}")
        } else {
            prompt.into()
        };
        assert_eq!(first_message(&launch), Some(expected.as_str()), "{set}");
    }

    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    other.catalogue(&["gpt-6.2-sol"]);
    other.reading(&core, 20, now() + 3_600_000);
    let args = json!({"project_id": pair.project, "role": {"key": "second", "title": "second"},
        "client": "codex", "account_id": other.id, "model": "gpt-6.2-sol", "effort": "high",
        "cwd": {"kind": "project"}, "control": {"set": "lead"}, "prompt": "Read your rules."});
    ok(&owner.mutation("agent.start", args, Uuid::now_v7()).await);
    let launch = codex.recv_timeout(BOUND).unwrap();
    assert!(
        !launch.args.iter().any(|arg| arg.contains("ade event wait")),
        "{:?}",
        launch.args
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_without_a_message_gets_none_for_the_lines() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, launch) = start_role(&core, &mut owner, &pair, "lead", None).await;
    assert_eq!(first_message(&launch), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_new_session_of_a_leads_handover_gets_the_lines_at_its_end() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    core.service().pty.test_queue_turn_gates();
    let (started, launch) = start_role(&core, &mut owner, &pair, "lead", None).await;
    let mut peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    idle(&core, &mut peer, &started["terminal"], &launch).await;
    let args = json!({
        "role_id": started["role"]["id"], "expect_generation": 1, "grace_ms": 0, "session": "new",
        "handover": {"note": "skip", "confirm": false},
    });
    let pressed =
        tokio::spawn(async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = last_launch(&core);
    let message = first_message(&launch).unwrap();
    assert!(message.ends_with(&format!("\n{LINES}")), "{message}");
    assert_eq!(message.matches("ade event wait").count(), 1);
    let current = json!({"id": started["terminal"]["id"], "generation": 2});
    let _proof = verified_claude(&core, &current, &launch, false).await;
    ok(&pressed.await.unwrap());
}

const WAIT: &str = "ade event wait";

/// A turn of the session, whose end names `command` as the client's background work.
async fn turn(peer: &mut Client, terminal: &Value, launch: &Launch, command: Option<&str>) {
    let session = &launch.session;
    let prompt = json!({"hook_event_name": "UserPromptSubmit", "session_id": session,
        "prompt": "Take ALPHA-1"});
    hook(peer, terminal, "UserPromptSubmit", prompt).await;
    let tasks = command.map_or(
        json!([]),
        |command| json!([{"id": "b1", "type": "shell", "status": "running", "command": command}]),
    );
    let stop = json!({"hook_event_name": "Stop", "session_id": session,
        "background_tasks": tasks});
    hook(peer, terminal, "Stop", stop).await;
}

async fn ended(core: &Core, terminal: &Value, generation: u64) {
    let terminal = json!({"id": terminal["id"], "generation": generation});
    wait("the end of the turn", || {
        (!adapter(core, &terminal)?["last_stop"].is_null()).then_some(())
    })
    .await;
}

/// The recovery has taken the proof of `generation` on its tick. A core that stops before that
/// leaves a failed attempt, and the next one waits ten seconds (recovery.md, attempts).
async fn watched(core: &Core, generation: i64) {
    wait("the watch after the proof", || {
        let watching: bool = core
            .db()
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM recovery_episodes
                 WHERE state = 'watching' AND target_generation = ?1)",
                [generation],
                |row| row.get(0),
            )
            .unwrap();
        watching.then_some(())
    })
    .await;
}

/// Restarts the computer's core and gives the message of the launch that brings the role back.
async fn brought_back(core: &mut Core, peer: Client) -> (Launch, Option<String>) {
    drop(peer);
    core.restart();
    let launch = last_launch(core);
    let message = first_message(&launch).map(str::to_owned);
    (launch, message)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_tells_a_lead_whose_ended_turn_had_a_wait_and_each_restart_costs_one_turn() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, source) = start_role(&core, &mut owner, &pair, "lead", None).await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&core, &terminal, &source, false).await;
    reboot_policy(&mut owner, &started).await;
    turn(&mut peer, &terminal, &source, Some(WAIT)).await;
    ended(&core, &terminal, 1).await;

    let line = format!("{} {}", restart_line(&core), addition(&core));
    let (launch, message) = brought_back(&mut core, peer).await;
    assert_resume(&launch, &pair.first, &source);
    assert_eq!(message.as_deref(), Some(line.as_str()));

    // The line arrived, and its turn has not ended: the next restart sends no second one.
    let row = json!({"type": "user", "timestamp": timestamp(now()), "sessionId": launch.session,
        "uuid": Uuid::now_v7(), "message": {"role": "user", "content": line}});
    let mut record = fs::OpenOptions::new()
        .append(true)
        .open(transcript(&launch))
        .unwrap();
    std::io::Write::write_all(&mut record, format!("{row}\n").as_bytes()).unwrap();
    let second = json!({"id": terminal["id"], "generation": 2});
    let peer = verified_claude(&core, &second, &launch, true).await;
    watched(&core, 2).await;
    let (launch, message) = brought_back(&mut core, peer).await;
    assert_eq!(message, None);

    // Its turn has ended with the wait open again, so a later restart costs one more turn.
    let third = json!({"id": terminal["id"], "generation": 3});
    let mut peer = verified_claude(&core, &third, &launch, true).await;
    watched(&core, 3).await;
    turn(&mut peer, &third, &launch, Some(WAIT)).await;
    ended(&core, &terminal, 3).await;
    let (_, message) = brought_back(&mut core, peer).await;
    assert_eq!(message.as_deref(), Some(line.as_str()));
    assert_no_launch(&core);
}

/// The agent wrapped the command, so the client's list shows a command like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_tells_a_lead_whose_open_wait_only_the_core_knew() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, launch) = start_role(&core, &mut owner, &pair, "lead", None).await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&core, &terminal, &launch, false).await;
    reboot_policy(&mut owner, &started).await;

    let (mut open, _) = core.capability(&launch).await;
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": 20_000});
    open.send(&json!({"t": "req", "id": 1, "op": "event.wait", "args": args}))
        .await;
    let (role, id) = (&started["role"]["id"], &terminal["id"]);
    wait("the open wait", || {
        let waits = &core.service().mail.waits;
        waits
            .takes_mail_now(role.as_str()?, id.as_str()?, 1)
            .then_some(())
    })
    .await;
    let wrapped = format!("cd /tmp && {WAIT}");
    turn(&mut peer, &terminal, &launch, Some(&wrapped)).await;
    ended(&core, &terminal, 1).await;

    let line = format!("{} {}", restart_line(&core), addition(&core));
    let (_, message) = brought_back(&mut core, peer).await;
    assert_eq!(message.as_deref(), Some(line.as_str()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_continues_a_stopped_claude_pm_with_a_queued_ci_notice() {
    use crate::{
        store::{
            Change,
            tasks::{Notice, PlainNotice},
        },
        wire::tasks::{
            TaskHolder, TaskMailDeliveryState, TaskMailKind, TaskNotice, TaskNoticeEvent,
        },
    };

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (pm, source) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let terminal = &pm["terminal"];
    let _proof = verified_claude(&core, terminal, &source, false).await;
    let role_id = pm["role"]["id"].as_str().unwrap();
    let stopped = owner
        .mutation("agent.stop", stop(&pm), Uuid::now_v7())
        .await;
    ok(&stopped);
    wait("the PM terminal exits", || {
        let state: String = core
            .db()
            .query_row(
                "SELECT state FROM terminals WHERE id = ?1",
                [terminal["id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        (state == "exited").then_some(())
    })
    .await;

    let shared = core.service().store_handle().unwrap();
    {
        let mut store = shared.lock().unwrap();
        store
            .apply(&[Change::PutPlainNotice(&PlainNotice {
                project_id: pair.project.clone(),
                task_id: None,
                at: now(),
                notice: Notice {
                    to: Some(TaskHolder::Role {
                        role_id: role_id.into(),
                    }),
                    text: "The build failed.".into(),
                    event_index: 0,
                    data: TaskNotice {
                        queued_dispatch_id: None,
                        error: None,
                        subject: None,
                        message_id: None,
                        event: TaskNoticeEvent::CiFinal,
                        n: None,
                        assignment_id: None,
                        receipt_id: Some(Uuid::now_v7().to_string()),
                        result: Some("failed".into()),
                        run: None,
                    },
                },
            })])
            .unwrap();
        let mail = store.role_queued_mail(role_id).unwrap();
        assert_eq!(mail.len(), 1);
        assert_eq!(mail[0].kind, TaskMailKind::Notice);
        assert_eq!(
            mail[0].notice.as_ref().unwrap().event,
            TaskNoticeEvent::CiFinal
        );
        assert_eq!(mail[0].delivery.state, TaskMailDeliveryState::Queued);
        assert_eq!(mail[0].delivery.deliveries, 0);
        assert!(!store.has_unread_dispatch(role_id).unwrap());
    }
    assert_no_launch(&core);

    let mut args = stop(&pm);
    args["session"] = json!("resume");
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let resumed = ok(&response);
    assert_eq!(resumed["role"]["id"], role_id);
    assert_eq!(resumed["terminal"]["id"], terminal["id"]);
    assert_eq!(resumed["terminal"]["generation"], 2);
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.first, &source);
    assert_no_launch(&core);

    let message = first_message(&launch)
        .expect("owner Continue must carry a mailbox prompt for the queued CI notice");
    assert!(message.contains(&crate::agents::open_wait::read_mail(1)));
    assert!(message.contains(WAIT));
}

/// The person resumes such a role, and nothing begins a turn in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_with_recovery_off_gets_no_line_after_a_restart_and_is_deaf() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (lead, source) = start_role(&core, &mut owner, &pair, "lead", None).await;
    let (pm, other) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let mut peers = Vec::new();
    for (started, launch) in [(&lead, &source), (&pm, &other)] {
        let terminal = &started["terminal"];
        let mut peer = verified_claude(&core, terminal, launch, false).await;
        turn(&mut peer, terminal, launch, Some(WAIT)).await;
        ended(&core, terminal, 1).await;
        peers.push(peer);
    }
    reboot_policy(&mut owner, &pm).await;

    // Recovery looks at every role before it starts one, so the PM's line proves its look.
    let line = format!("{} {}", restart_line(&core), addition(&core));
    let peer = peers.pop().unwrap();
    drop(peers);
    let (launch, message) = brought_back(&mut core, peer).await;
    assert_resume(&launch, &pair.first, &other);
    assert_eq!(message.as_deref(), Some(line.as_str()));
    let episodes: i64 = core
        .db()
        .query_row(
            "SELECT COUNT(*) FROM recovery_episodes WHERE role_id = ?1",
            [lead["role"]["id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(episodes, 0);

    let mut owner = core.owner().await;
    let args = json!({"role_id": lead["role"]["id"], "expect_generation": 1,
        "session": "resume", "account_id": pair.first.id});
    ok(&owner.mutation("agent.relaunch", args, Uuid::now_v7()).await);
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.first, &source);
    assert_eq!(first_message(&launch), None);

    let terminal = json!({"id": lead["terminal"]["id"], "generation": 2});
    let _proof = verified_claude(&core, &terminal, &launch, true).await;
    let (service, id) = (core.service(), terminal["id"].as_str().unwrap());
    let later = now() + 61_000;
    assert!(service.pty.test_look_for_wait(&service, id, later));
    let list = owner.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == id).unwrap();
    assert_eq!(tab["deaf"], true);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_continued_pm_keeps_its_row_until_both_letters_are_taken() {
    use crate::{
        store::{
            Change,
            tasks::{NewMail, Notice, PlainNotice},
        },
        wire::tasks::{
            TaskActor, TaskHolder, TaskMailDeliveryState, TaskMailKind, TaskMailbox, TaskNotice,
            TaskNoticeEvent,
        },
    };

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    drop(core.owner().await);
    let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
    let (mut owner, _) = core.hello(core.owner_pid, None, &features).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (pm, source) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let terminal = &pm["terminal"];
    let role_id = pm["role"]["id"].as_str().unwrap();
    let terminal_id = terminal["id"].as_str().unwrap();
    let _proof = verified_claude(&core, terminal, &source, false).await;
    let shared = core.service().store_handle().unwrap();

    ok(&owner
        .mutation("agent.stop", stop(&pm), Uuid::now_v7())
        .await);
    let wait_for_exit = || {
        let row = shared.lock().unwrap().terminal(terminal_id).unwrap()?;
        (row.state == crate::wire::terminals::State::Exited).then_some(())
    };
    wait("the PM terminal exits", wait_for_exit).await;
    let queued = {
        let mut store = shared.lock().unwrap();
        let letter = NewMail {
            id: Uuid::now_v7().to_string(),
            project_id: pair.project.clone(),
            task_id: None,
            from: TaskActor::Owner,
            owner_source: None,
            to: TaskMailbox::Role {
                role_id: role_id.into(),
            },
            kind: TaskMailKind::Note,
            text: "Check the build.".into(),
            reply_to: None,
            sent_at: now(),
        };
        let notice = PlainNotice {
            project_id: pair.project.clone(),
            task_id: None,
            at: now(),
            notice: Notice {
                to: Some(TaskHolder::Role {
                    role_id: role_id.into(),
                }),
                text: "The build failed.".into(),
                event_index: 0,
                data: TaskNotice {
                    queued_dispatch_id: None,
                    error: None,
                    subject: None,
                    message_id: None,
                    event: TaskNoticeEvent::CiFinal,
                    n: None,
                    assignment_id: None,
                    receipt_id: Some(Uuid::now_v7().to_string()),
                    result: Some("failed".into()),
                    run: None,
                },
            },
        };
        store
            .apply(&[Change::PutMail(&letter), Change::PutPlainNotice(&notice)])
            .unwrap();
        let mut queued = store.role_queued_mail(role_id).unwrap();
        queued.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(queued.len(), 2);
        assert!(queued.iter().all(|mail| mail.task_id.is_none()
            && mail.delivery.state == TaskMailDeliveryState::Queued
            && mail.delivery.deliveries == 0));
        assert!(!store.has_unread_dispatch(role_id).unwrap());
        queued
    };
    let mut args = stop(&pm);
    args["session"] = json!("resume");
    let resumed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let resumed = ok(&resumed);
    let terminal = &resumed["terminal"];
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.first, &source);
    let prompt = first_message(&launch).unwrap();
    assert!(prompt.contains(&crate::agents::open_wait::read_mail(2)));
    assert_eq!(prompt.matches("ade mail inbox").count(), 1);
    assert_eq!(prompt.matches(WAIT).count(), 1);
    assert_eq!(terminal["waits"]["reason"], "unread", "{terminal}");
    assert_eq!(terminal["unread_mail_count"], 2, "{terminal}");
    assert_eq!(terminal["unread_mail_from_owner"], true, "{terminal}");

    let mut peer = verified_claude(&core, terminal, &launch, true).await;
    hook(
        &mut peer,
        terminal,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit","session_id":launch.session,
            "prompt":prompt}),
    )
    .await;
    wait("the first prompt begins a turn", || {
        let state = adapter(&core, terminal)?;
        (state["binding"]["state"] == "running" && state["last_prompt_submit"].is_number())
            .then_some(())
    })
    .await;
    let list = owner.req("terminal.list", json!({})).await;
    let read_tab = |value: &Value| {
        ok(value)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == terminal_id)
            .unwrap()
            .clone()
    };
    let tab = read_tab(&list);
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
    assert_eq!(tab["unread_mail_count"], 2, "{tab}");

    let (mut inbox, _) = core.capability(&launch).await;
    for (index, letter) in queued.iter().enumerate() {
        let id = &letter.id;
        let read = inbox.req("mail.inbox", json!({"limit": 1})).await;
        assert_eq!(ok(&read)["messages"][0]["id"], id.as_str(), "{read}");
        let remaining = 1 - index;
        wait("the inbox reply records delivery", || {
            let mail = shared.lock().unwrap().role_queued_mail(role_id).unwrap();
            (mail.len() == remaining).then_some(())
        })
        .await;
        let list = owner.req("terminal.list", json!({})).await;
        let tab = read_tab(&list);
        if remaining == 1 {
            assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
            assert_eq!(tab["unread_mail_count"], 1, "{tab}");
            assert_eq!(
                tab["unread_mail_from_owner"],
                queued[1].from == TaskActor::Owner,
                "{tab}"
            );
        } else {
            assert_eq!(tab["waits"], Value::Null, "{tab}");
            assert!(tab.get("unread_mail_from_owner").is_none(), "{tab}");
        }
        let ack = inbox.req("mail.ack", json!({"message_ids": [id]})).await;
        ok(&ack);
    }
    assert_no_launch(&core);

    ok(&owner
        .mutation("agent.stop", stop(resumed), Uuid::now_v7())
        .await);
    wait("the PM terminal exits again", wait_for_exit).await;
    let mut args = stop(resumed);
    args["session"] = json!("resume");
    ok(&owner.mutation("agent.relaunch", args, Uuid::now_v7()).await);
    let empty = last_launch(&core);
    assert_resume(&empty, &pair.first, &source);
    assert_eq!(first_message(&empty), None);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ended_turn_without_a_wait_gets_no_line_after_a_restart_and_a_workers_wait_gets_it() {
    for (set, command) in [("lead", None), ("worker", Some(WAIT))] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (started, launch) = start_role(&core, &mut owner, &pair, set, None).await;
        let terminal = started["terminal"].clone();
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        reboot_policy(&mut owner, &started).await;
        turn(&mut peer, &terminal, &launch, command).await;
        ended(&core, &terminal, 1).await;
        let line = format!("{} {}", restart_line(&core), addition(&core));
        let expected = command.map(|_| line);
        let (_, message) = brought_back(&mut core, peer).await;
        assert_eq!(message, expected, "{set}");
    }
}

#[test]
fn a_recovery_line_goes_on_in_its_own_language() {
    for cause in [
        RecoveryCause::Reboot,
        RecoveryCause::Reset,
        RecoveryCause::Crash,
    ] {
        for (language, addition) in [(Language::Russian, RUSSIAN), (Language::English, ENGLISH)] {
            let line = continuation::line(cause, language);
            let told = continuation::with_open_wait(&line);
            assert_eq!(told, format!("{line} {addition}"));
        }
    }
    assert_eq!(
        continuation::with_open_wait("Go on"),
        format!("Go on\n{LINES}")
    );
}

/// The record of a session can hold the line with the addition or without it: the role's set can
/// change between two launches.
#[test]
fn a_later_launch_knows_the_line_with_and_without_the_addition() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("record.jsonl");
    let session = Uuid::now_v7().to_string();
    let arrived = |text: &str| {
        let row = json!({"type": "user", "timestamp": timestamp(now()), "sessionId": session,
            "uuid": Uuid::now_v7(), "message": {"role": "user", "content": text}});
        fs::write(&path, format!("{row}\n")).unwrap();
        let client = crate::wire::agents::AccountClient::ClaudeCode;
        continuation::arrived(client, &path, RecoveryCause::Reboot, now() - 60_000)
    };
    for language in [Language::Russian, Language::English] {
        let line = continuation::line(RecoveryCause::Reboot, language);
        assert!(arrived(&line));
        assert!(arrived(&continuation::with_open_wait(&line)));
        assert!(!arrived(&format!("{line} And more.")));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_russian_interface_sends_the_english_recovery_message() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let settings = core
        .service()
        .platform
        .paths
        .dirs()
        .state
        .join("ui-settings.json");
    fs::write(settings, r#"{"language":"ru"}"#).unwrap();
    assert_eq!(Language::chosen(&core.service()), Language::Russian);

    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, source) = start_role(&core, &mut owner, &pair, "lead", None).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    reboot_policy(&mut owner, &started).await;
    turn(&mut peer, terminal, &source, Some(WAIT)).await;
    ended(&core, terminal, 1).await;

    let (launch, message) = brought_back(&mut core, peer).await;
    assert_resume(&launch, &pair.first, &source);
    let line = continuation::line(RecoveryCause::Reboot, Language::English);
    assert_eq!(message.unwrap(), format!("{line} {ENGLISH}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_can_ask_to_turn_the_idle_development_worker_into_the_lead() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, pm) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let (mut pm, _) = core.capability(&pm).await;
    let worker = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "role":{"key":"development","title":"Development"},
                "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"},
                "control":{"set":"worker"},
            }),
            Uuid::now_v7(),
        )
        .await;
    let worker = ok(&worker);
    let source = last_launch(&core);
    let terminal = &worker["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    idle(&core, &mut peer, terminal, &source).await;
    let id = terminal["id"].as_str().unwrap();
    let service = core.service();
    service.pty.test_look_for_wait(&service, id, now() + 61_000);
    let tabs = owner
        .req("terminal.list", json!({"project_id":pair.project}))
        .await;
    assert!(
        ok(&tabs)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tab| tab["id"] == id && tab["deaf"] == true)
    );

    let task = pm
        .mutation(
            "task.create",
            json!({"project_id":pair.project, "kind":"routine", "title":"Coordinate the next task"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&task)["task"]["id"];
    let args = json!({
        "project_id":pair.project, "role":{"key":"development","title":"Development"},
        "control":{"set":"lead"}, "task":{"task_id":task,"purpose":"lead"},
    });
    let mut without_task = args.clone();
    without_task.as_object_mut().unwrap().remove("task");
    let denied = pm
        .mutation("agent.start", without_task, Uuid::now_v7())
        .await;
    assert_eq!(denied["error"]["code"], "approval_required", "{denied}");
    let decision = owner
        .req(
            "control.approval.decide",
            json!({
                "approval_id":denied["error"]["details"]["approval_id"], "decision":"deny",
            }),
        )
        .await;
    assert_eq!(ok(&decision)["approval"]["state"], "denied");
    assert_no_launch(&core);

    let op_id = Uuid::now_v7();
    let requested = pm.mutation("agent.start", args.clone(), op_id).await;
    assert_eq!(
        requested["error"]["code"], "approval_required",
        "{requested}"
    );
    let approval = &requested["error"]["details"]["approval_id"];
    let decision = owner
        .req(
            "control.approval.decide",
            json!({"approval_id":approval,"decision":"approve"}),
        )
        .await;
    assert_eq!(
        ok(&decision)["approval"]["reasons"],
        json!(["standing_role"])
    );

    pm.id += 1;
    pm.send(
        &json!({"t":"req","id":pm.id,"op":"agent.start","op_id":op_id,
        "approval":{"approval_id":approval},"args":args}),
    )
    .await;
    let response = pm.read().await;
    let promoted = ok(&response);
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &source);
    assert_eq!(promoted["role"]["id"], worker["role"]["id"]);
    assert_eq!(promoted["role"]["control"]["set"], "lead");
    assert_eq!(promoted["terminal"]["id"], id);
    assert_eq!(promoted["terminal"]["generation"], 2);
    assert!(
        first_message(&resumed)
            .unwrap()
            .contains("Coordinate the next task")
    );
    let roles = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    assert_eq!(ok(&roles)["roles"].as_array().unwrap().len(), 2);
    let task = owner
        .req("task.get", json!({"task":{"task_id":task}}))
        .await;
    let assignments = ok(&task)["task"]["assignments"].as_array().unwrap();
    assert_eq!(assignments.len(), 2); // The PM's planning assignment and the lead's work.
    let leads: Vec<_> = assignments
        .iter()
        .filter(|row| row["purpose"] == "lead")
        .collect();
    assert_eq!(leads.len(), 1);
    assert_eq!(leads[0]["holder"]["role_id"], worker["role"]["id"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_promotion_asks_about_the_role_and_server_before_discovery() {
    if crate::agents::opencode::local::available().is_err() {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, pm) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let (mut pm, _) = core.capability(&pm).await;
    let (worker, source) = start_role(&core, &mut owner, &pair, "worker", None).await;
    let _peer = verified_claude(&core, &worker["terminal"], &source, false).await;
    ok(&pm
        .mutation("agent.stop", stop(&worker), Uuid::now_v7())
        .await);

    let server = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    server.set_nonblocking(true).unwrap();
    let local =
        json!({"address":format!("http://{}/v1", server.local_addr().unwrap()),"model":"work"});
    kept_on_server(&core, &worker, &local);
    // The stopped local session has an OpenCode binding and no vendor account.
    let db = core.db();
    assert_eq!(
        db.execute(
            "UPDATE roles SET session = json_set(session, '$.client', 'open_code2') WHERE id = ?1",
            [worker["role"]["id"].as_str().unwrap()],
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.execute(
            "UPDATE generations SET launch = json_remove(json_set(launch,
                 '$.adapter.binding.client', 'open_code2',
                 '$.adapter.binding.session.client', 'open_code2'), '$.account_id')
             WHERE terminal_id = ?1 AND n = 1",
            [worker["terminal"]["id"].as_str().unwrap()],
        )
        .unwrap(),
        1
    );
    drop(db);
    let pending = pm
        .mutation(
            "agent.start",
            json!({"project_id":pair.project,"role":{"key":"worker"},"control":{"set":"lead"}}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(pending["error"]["code"], "approval_required", "{pending}");
    let id = &pending["error"]["details"]["approval_id"];
    let response = owner.req("control.approval.list", json!({})).await;
    let card = ok(&response)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == *id)
        .unwrap();
    let reasons = card["reasons"].as_array().unwrap();
    assert!(reasons.contains(&json!("standing_role")), "{card}");
    assert!(reasons.contains(&json!("local_server")), "{card}");
    assert_eq!(card["subject"]["terms"]["local"], local, "{card}");
    assert_eq!(card["subject"]["text"], "Promote this role to lead.");
    assert_eq!(
        server.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "the server was asked before approval"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_never_started_worker_has_no_session_to_promote() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, pm) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let (mut pm, _) = core.capability(&pm).await;
    waiting_development(&core, &pair.project, None);
    let response = pm
        .mutation(
            "agent.start",
            json!({"project_id":pair.project,"role":{"key":"development"},"control":{"set":"lead"}}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(response["error"]["code"], "not_resumable", "{response}");
    assert_eq!(response["error"]["details"]["reason"], "pending");
    assert_no_launch(&core);
}

fn waiting_development(core: &Core, project: &str, first_prompt: Option<&str>) -> String {
    waiting_role(core, project, "development", "Development", first_prompt)
}

fn waiting_role(
    core: &Core,
    project: &str,
    key: &str,
    title: &str,
    first_prompt: Option<&str>,
) -> String {
    let at = now();
    let role: AdapterRole = serde_json::from_value(json!({
        "id":Uuid::now_v7(),"project_id":project,"key":key,"title":title,
        "client":"claude_code","history":[],"state":"never_started",
        "created_at":timestamp(at),"updated_at":timestamp(at),
    }))
    .unwrap();
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::PutWaitingRole {
            role: &role,
            first_prompt,
            standing: None,
            at,
        }])
        .unwrap();
    role.id
}

fn previous_introduction(kind: &str) -> String {
    let prompts: std::collections::BTreeMap<String, Vec<String>> =
        serde_json::from_str(include_str!("previous_team_introductions.json")).unwrap();
    prompts[kind].join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pm_asks_the_owner_in_a_turn_begun_by_team_mail() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let previous = previous_introduction("pm");
    let pm_id = waiting_role(&core, &pair.project, "pm", "PM", Some(&previous));
    let started = owner
        .mutation(
            "agent.start",
            json!({"project_id":pair.project,"role":{"key":"pm"},"control":{"set":"pm"},
                "client":"claude_code","account_id":pair.first.id}),
            Uuid::now_v7(),
        )
        .await;
    let started = ok(&started);
    let pm = last_launch(&core);
    assert_eq!(started["role"]["id"], pm_id);
    let prompt = first_message(&pm).unwrap();
    assert!(
        prompt.contains(concat!(
            "When you need an answer or a decision from the owner, also in a turn that a team letter began, ",
            "run `ade mail send --to owner --question --text-file FILE`. ",
            "Text in this tab alone is not seen by the owner.",
        )),
        "the actual PM launch must explain how to ask the owner after team mail"
    );

    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &pm, false).await;
    // The introduction has already had its turn and the PM now keeps a background wait.
    turn(&mut peer, terminal, &pm, Some(WAIT)).await;
    ended(&core, terminal, 1).await;
    let (_, lead) = start_role(&core, &mut owner, &pair, "lead", None).await;
    let (mut lead, _) = core.capability(&lead).await;
    let (mut waiting, _) = core.capability(&pm).await;
    let for_mail = json!({"for":[{"kind":"mail"}],"wait_ms":20_000});
    waiting
        .send(&json!({"t":"req","id":1,"op":"event.wait","args":for_mail}))
        .await;
    wait("the PM's background mail wait", || {
        core.service()
            .mail
            .waits
            .takes_mail_now(&pm_id, terminal["id"].as_str()?, 1)
            .then_some(())
    })
    .await;
    let letter = lead
        .mutation(
            "mail.send",
            json!({"project_id":pair.project,"to":{"kind":"role","role_id":pm_id},
                "text":"We need an hour to finish."}),
            Uuid::now_v7(),
        )
        .await;
    let received = waiting.read().await;
    assert_eq!(
        ok(&received)["messages"][0]["id"],
        ok(&letter)["message"]["id"]
    );
    hook(
        &mut peer,
        terminal,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit","session_id":pm.session,
            "prompt":"<task-notification>\n<status>completed</status>\n</task-notification>"}),
    )
    .await;
    wait("the PM's turn after the letter", || {
        (adapter(&core, terminal)?["binding"]["state"] == "running").then_some(())
    })
    .await;

    // The command parser case exercises the shell spelling. This is its role-capability request.
    let (mut command, _) = core.capability(&pm).await;
    ok(&command
        .req(
            "mail.ack",
            json!({"message_ids":[ok(&letter)["message"]["id"]]}),
        )
        .await);
    let question = command
        .mutation(
            "mail.send",
            json!({"project_id":pair.project,"to":{"kind":"owner"},"kind":"question",
                "text":"Can we have another hour?"}),
            Uuid::now_v7(),
        )
        .await;
    let question = &ok(&question)["message"];
    let overview = json!({
        "project_id":pair.project,"to_owner":true,"unanswered":true,"limit":200,
    });
    let read = owner.req("mail.list", overview.clone()).await;
    let rows = ok(&read)["messages"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], question["id"]);
    assert_eq!(rows[0]["kind"], "question");
    assert_eq!(rows[0]["from"]["role_id"], pm_id);
    let notices = || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|event| event.stage == Stage::Core("notifications.owner_question"))
            .count()
    };
    assert_eq!(notices(), 1);

    let answer = owner
        .mutation(
            "mail.send",
            json!({"project_id":pair.project,"to":{"kind":"role","role_id":pm_id},
                "kind":"answer","reply_to":question["id"],"text":"Yes, one more hour."}),
            Uuid::now_v7(),
        )
        .await;
    let received = command.req("event.wait", for_mail).await;
    let replies = ok(&received)["messages"].as_array().unwrap();
    assert_eq!(replies.len(), 1, "the PM receives one answer");
    let reply = &replies[0];
    assert_eq!(reply["id"], ok(&answer)["message"]["id"]);
    assert_eq!(reply["reply_to"], question["id"]);
    assert_eq!(reply["text"], "Yes, one more hour.");
    let read = owner.req("mail.list", overview).await;
    assert_eq!(ok(&read)["messages"], json!([]));
    assert_eq!(notices(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_lead_default_is_updated_and_a_custom_pm_brief_is_kept() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let lead = previous_introduction("lead");
    let custom = format!(
        "{}\nRead the release checklist first.",
        previous_introduction("pm")
    );
    for (key, title, saved) in [("lead", "Lead", &lead), ("pm", "PM", &custom)] {
        let id = waiting_role(&core, &pair.project, key, title, Some(saved));
        let response = owner
            .mutation(
                "agent.start",
                json!({"project_id":pair.project,"role":{"key":key},"control":{"set":key},
                    "client":"claude_code","account_id":pair.first.id}),
                Uuid::now_v7(),
            )
            .await;
        assert_eq!(ok(&response)["role"]["id"], id);
        let launch = last_launch(&core);
        let prompt = first_message(&launch).unwrap();
        if key == "lead" {
            assert!(prompt.contains(
                "Ask your PM quick questions through mail. Use a proposal for choices the owner must make."
            ));
        } else {
            assert_eq!(prompt, format!("{custom}\n{LINES}"));
        }
        let store = core.service().store_handle().unwrap();
        assert_eq!(
            store.lock().unwrap().first_prompt(&id).unwrap().as_deref(),
            Some(saved.as_str())
        );
    }
}

fn legacy_worker_brief() -> String {
    include_str!("../../../../../../../ui/src/i18n/introductions/ru.ts")
        .split_once("  worker: [\n")
        .unwrap()
        .1
        .split_once("  ].join(")
        .unwrap()
        .0
        .lines()
        .map(|line| serde_json::from_str::<String>(line.trim().trim_end_matches(',')).unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_role_sends_the_english_brief_without_rewriting_the_saved_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let original = legacy_worker_brief();
    let english = crate::agents::introductions::team(&original);
    assert_ne!(english, original);
    let id = waiting_development(&core, &pair.project, Some(&original));

    let response = owner
        .mutation(
            "agent.start",
            json!({"project_id":pair.project,"role":{"key":"development"},
                "control":{"set":"worker"},"client":"claude_code","account_id":pair.first.id}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&response)["role"]["id"], id);
    let expected = format!("{english}\n{LINES}");
    assert_eq!(first_message(&last_launch(&core)), Some(expected.as_str()));
    let store = core.service().store_handle().unwrap();
    assert_eq!(
        store.lock().unwrap().first_prompt(&id).unwrap().as_deref(),
        Some(original.as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handover_replaces_only_the_exact_saved_russian_role_brief() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (worker, _) = start_role(&core, &mut owner, &pair, "worker", None).await;
    let id = worker["role"]["id"].as_str().unwrap();
    let original = legacy_worker_brief();
    let english = crate::agents::introductions::team(&original);
    assert_ne!(english, original);
    let edited = format!("{original}\nПроверь сборку для телефона.");
    for (saved, delivered) in [(&edited, edited.as_str()), (&original, english.as_ref())] {
        let changed = core
            .db()
            .execute(
                "UPDATE roles SET first_prompt = ?1 WHERE id = ?2",
                params![saved, id],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let preview = owner
            .req(
                "agent.handover_pack",
                json!({"role_id":id,"target":{"session":"new"},"text":true}),
            )
            .await;
        let brief = ok(&preview)["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["name"] == "task.md")
            .unwrap();
        assert_eq!(brief["text"], delivered);
        let store = core.service().store_handle().unwrap();
        assert_eq!(
            store.lock().unwrap().first_prompt(id).unwrap().as_deref(),
            Some(saved.as_str())
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pm_cannot_promote_a_busy_worker_or_add_a_second_lead() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, pm) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let (mut pm, _) = core.capability(&pm).await;
    let (worker, source) = start_role(&core, &mut owner, &pair, "worker", None).await;
    let terminal = &worker["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    let prompt = json!({"hook_event_name":"UserPromptSubmit","session_id":source.session,
        "prompt":"Update the build notes"});
    hook(&mut peer, terminal, "UserPromptSubmit", prompt).await;
    wait("the worker is working", || {
        (adapter(&core, terminal)?["binding"]["state"] == "running").then_some(())
    })
    .await;

    let args = json!({"project_id":pair.project,"role":{"key":"worker"},"control":{"set":"lead"}});
    let busy = pm
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(busy["error"]["code"], "not_idle", "{busy}");
    assert_no_launch(&core);

    idle(&core, &mut peer, terminal, &source).await;
    start_role(&core, &mut owner, &pair, "lead", None).await;
    let second = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(second["error"]["code"], "invalid_argument", "{second}");
    assert_eq!(second["error"]["details"]["reason"], "set_fixed");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_default_reserves_its_english_role_title_in_the_core() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let args = |key: &str, title: Option<&str>| {
        let mut role = json!({"key":key});
        if let Some(title) = title {
            role["title"] = json!(title);
        }
        json!({
            "project_id":pair.project, "role":role, "client":"claude_code",
            "account_id":pair.first.id, "cwd":{"kind":"project"}, "control":{"set":"worker"},
        })
    };
    for (key, title) in [
        ("old-dev", "Разработка"),
        ("old-worker", "Исполнитель"),
        ("new-reviewer", "Reviewer"),
    ] {
        let opened = owner
            .mutation("agent.start", args(key, Some(title)), Uuid::now_v7())
            .await;
        assert_eq!(ok(&opened)["role"]["title"], title);
    }
    let service = core.service();
    let db = rusqlite::Connection::open(service.platform.paths.dirs().state.join("ade.sqlite3"))
        .unwrap();
    db.execute(
        "UPDATE roles SET legacy_title = CASE key WHEN 'old-dev' THEN 'Development' ELSE 'Worker' END
         WHERE project_id = ?1 AND key IN ('old-dev', 'old-worker')",
        [pair.project.to_string()],
    )
    .unwrap();
    let taken = owner
        .mutation(
            "agent.start",
            args("new-dev", Some("Development")),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        taken["error"]["details"]["reason"], "role_title_taken",
        "{taken}"
    );
    let generated = owner
        .mutation("agent.start", args("new-worker", None), Uuid::now_v7())
        .await;
    assert_eq!(ok(&generated)["role"]["title"], "Worker 2");

    let reversed = owner
        .mutation(
            "agent.start",
            args("old-reviewer", Some("Ревьюер")),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&reversed)["role"]["title"], "Ревьюер");
    assert!(ok(&reversed)["role"].get("legacy_title").is_none());

    let roles = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    let saved = ok(&roles)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["key"] == "old-worker")
        .unwrap();
    ok(&owner
        .mutation(
            "agent.stop",
            json!({"role_id": saved["id"], "expect_generation": 1}),
            Uuid::now_v7(),
        )
        .await);
    ok(&owner
        .mutation(
            "role.remove",
            json!({"role_id": saved["id"]}),
            Uuid::now_v7(),
        )
        .await);
    for key in ["first-worker", "second-worker"] {
        let opened = owner
            .mutation("agent.start", args(key, Some("Worker")), Uuid::now_v7())
            .await;
        assert_eq!(ok(&opened)["role"]["title"], "Worker");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_promotion_request_reads_the_displayed_role_title() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (_, pm) = start_role(&core, &mut owner, &pair, "pm", None).await;
    let (mut pm, _) = core.capability(&pm).await;
    let worker = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "role":{"key":"development","title":"Разработка"},
                "client":"claude_code", "account_id":pair.first.id, "cwd":{"kind":"project"},
                "control":{"set":"worker"},
            }),
            Uuid::now_v7(),
        )
        .await;
    let service = core.service();
    rusqlite::Connection::open(service.platform.paths.dirs().state.join("ade.sqlite3"))
        .unwrap()
        .execute(
            "UPDATE roles SET legacy_title = 'Development' WHERE project_id = ?1 AND key = 'development'",
            [pair.project.to_string()],
        )
        .unwrap();
    let terminal = &ok(&worker)["terminal"];
    let source = last_launch(&core);
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    idle(&core, &mut peer, terminal, &source).await;
    let request = pm
        .mutation(
            "agent.start",
            json!({
                "project_id":pair.project, "role":{"key":"development"}, "control":{"set":"lead"},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(request["error"]["code"], "approval_required", "{request}");
    let approval = &request["error"]["details"]["approval_id"];
    let listed = owner.req("control.approval.list", json!({})).await;
    let card = ok(&listed)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == *approval)
        .unwrap();
    assert_eq!(card["subject"]["role_title"], "Development");
    let roles = owner
        .req("role.list", json!({"project_id":pair.project}))
        .await;
    let development = ok(&roles)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["key"] == "development")
        .unwrap();
    assert_eq!(development["title"], "Разработка");
    assert_eq!(development["control"]["set"], "worker");
}
