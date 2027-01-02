//! Ordinary queued mail after a silent terminal generation.

mod codex_wake_count;

use super::{super::dispatch_wake::terminal_call, *};
use crate::{
    pty::tests_hook::{Gate, park_at},
    store::{
        Change, EpisodeState,
        tasks::{Notice, PlainNotice},
    },
    wire::tasks::{TaskHolder, TaskMailDeliveryState, TaskMailKind, TaskNotice, TaskNoticeEvent},
};

fn queue_ci_notices(core: &Core, project: &str, role: &str, count: usize) -> Vec<String> {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let mut store = shared.lock().unwrap();
    let before = store.role_queued_mail(role).unwrap().len();
    let notices: Vec<_> = (0..count)
        .map(|index| PlainNotice {
            project_id: project.into(),
            task_id: None,
            at: now(),
            notice: Notice {
                to: Some(TaskHolder::Role {
                    role_id: role.into(),
                }),
                text: format!("Build {} failed.", index + 1),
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
        })
        .collect();
    let changes: Vec<_> = notices.iter().map(Change::PutPlainNotice).collect();
    store.apply(&changes).unwrap();
    let mut letters = store.role_queued_mail(role).unwrap();
    letters.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(letters.len(), before + count);
    for letter in &letters {
        assert!(letter.task_id.is_none());
        assert_eq!(letter.kind, TaskMailKind::Notice);
        assert_eq!(
            letter.notice.as_ref().unwrap().event,
            TaskNoticeEvent::CiFinal
        );
        assert_eq!(letter.delivery.state, TaskMailDeliveryState::Queued);
        assert_eq!(letter.delivery.deliveries, 0);
    }
    assert!(!store.has_unread_dispatch(role).unwrap());
    letters.into_iter().map(|letter| letter.id).collect()
}

async fn silent_claude_pm(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    continued: bool,
) -> (Value, Client, Launch) {
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let (pm, first) = start_role(core, owner, pair, "pm", None).await;
    assert_eq!(first_message(&first), None);
    // The common transcript helper seeds a user and assistant exchange if the file is absent.
    seed_empty_transcript(&first);
    let first_peer = verified_claude(core, &pm["terminal"], &first, false).await;
    let (source, mut peer, launch) = if continued {
        ok(&owner
            .mutation("agent.stop", stop(&pm), Uuid::now_v7())
            .await);
        wait("the first PM process exits", || {
            let shared = service.store_handle()?;
            let row = shared
                .lock()
                .unwrap()
                .terminal(pm["terminal"]["id"].as_str()?)
                .unwrap()?;
            (row.state == crate::wire::terminals::State::Exited).then_some(())
        })
        .await;
        drop(first_peer);
        let mut args = stop(&pm);
        args["session"] = json!("resume");
        let reply = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        let resumed = ok(&reply).clone();
        assert_eq!(resumed["terminal"]["id"], pm["terminal"]["id"]);
        assert_eq!(resumed["terminal"]["generation"], 2);
        let launch = last_launch(core);
        assert_resume(&launch, &pair.first, &first);
        let peer = verified_claude(core, &resumed["terminal"], &launch, true).await;
        (resumed, peer, launch)
    } else {
        (pm, first_peer, first)
    };
    assert_eq!(first_message(&launch), None);
    let terminal = &source["terminal"];
    idle(core, &mut peer, terminal, &launch).await;
    let binding = adapter(core, terminal).unwrap();
    assert_eq!(binding["binding"]["state"], "waiting_input");
    assert_eq!(binding["binding"]["session"]["id"], launch.session);
    assert!(binding["last_prompt_submit"].is_null());
    assert!(binding["turn"]["end"].is_null());
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    let shared = service.store_handle().unwrap();
    let store = shared.lock().unwrap();
    let role = source["role"]["id"].as_str().unwrap();
    assert!(store.role_queued_mail(role).unwrap().is_empty());
    assert!(!store.has_unread_dispatch(role).unwrap());
    assert_no_launch(core);
    (source, peer, launch)
}

fn seed_empty_transcript(launch: &Launch) {
    let home = launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap();
    let log = PathBuf::from(home)
        .join("projects/team-fixture")
        .join(format!("{}.jsonl", launch.session));
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(log, "").unwrap();
}

fn establish_quiet(core: &Core, terminal: &Value) {
    let service = core.service();
    let id = terminal["id"].as_str().unwrap();
    // Advance only the existing quiet/deaf look, with the inbox still empty.
    service.pty.test_look_for_wait(&service, id, now() + 61_000);
}

fn regular_look(core: &Core, terminal: &Value, advance_secs: u64) {
    let service = core.service();
    service.pty.test_observe_mail_tab(
        &service,
        terminal["id"].as_str().unwrap(),
        Instant::now() + Duration::from_secs(advance_secs),
    );
}

fn queued_ids(core: &Core, role: &str) -> Vec<String> {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let store = shared.lock().unwrap();
    let mut ids: Vec<_> = store
        .role_queued_mail(role)
        .unwrap()
        .into_iter()
        .map(|letter| {
            assert_eq!(letter.delivery.deliveries, 0);
            letter.id
        })
        .collect();
    ids.sort_unstable();
    ids
}

fn assert_no_replacement_record(core: &Core, terminal: &Value) {
    let id = terminal["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    let service = core.service();
    let shared = service.store_handle().unwrap();
    assert!(
        shared
            .lock()
            .unwrap()
            .generation(id, generation + 1)
            .unwrap()
            .is_none(),
        "there must not even be a replacement generation"
    );
}

fn assert_live_source(core: &Core, terminal: &Value, session: &str) {
    let generation = terminal["generation"].as_u64().unwrap();
    assert!(terminal_generation(core, terminal, generation).is_some());
    assert_eq!(
        adapter(core, terminal).unwrap()["binding"]["session"]["id"],
        session
    );
    assert_no_replacement_record(core, terminal);
}

fn expect_no_launch<T>(launches: &mpsc::Receiver<T>) {
    assert!(
        matches!(
            launches.recv_timeout(BOUND),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "the unchanged source must not launch again"
    );
}

async fn replacement(
    core: &Core,
    owner: &mut Client,
    source: &Value,
    launch: &Launch,
    account: &Account,
    count: u64,
    scene: &str,
) -> (Value, Launch) {
    let terminal = &source["terminal"];
    let next = terminal["generation"].as_u64().unwrap() + 1;
    let replacement = match core.launches.recv_timeout(BOUND) {
        Ok(launch) => launch,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            assert_live_source(core, terminal, &launch.session);
            let row = listed_mailbox_pm(owner, source).await;
            assert_eq!(row["waits"]["reason"], "unread", "{row}");
            assert_eq!(row["unread_mail_count"], count, "{row}");
            assert_eq!(row["read_waiting_mail"], true, "{row}");
            panic!("{scene}: the regular look must resume the untouched PM for queued CI mail");
        }
        Err(other) => panic!("the fixture launch channel failed: {other}"),
    };
    assert_resume(&replacement, account, launch);
    let prompt = first_message(&replacement).expect("the resume carries the mailbox instruction");
    let argument = replacement.args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(replacement.args.len(), argument + 2);
    assert!(prompt.contains(&crate::agents::open_wait::read_mail(count)));
    assert_replacement_prompt(prompt);
    let inbox = crate::agents::open_wait::read_mail(count);
    assert_eq!(prompt, crate::agents::open_wait::first_message(&inbox));
    let (current, later) = prompt.split_once(WAIT).unwrap();
    assert_eq!(current.matches("ade mail ack").count(), 1);
    assert_eq!(later.matches("ade mail ack").count(), 1);
    let tab = wait("the original terminal advances by one generation", || {
        terminal_generation(core, terminal, next)
    })
    .await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    assert_eq!(replacement.input_bytes.load(Ordering::Acquire), 0);
    (tab, replacement)
}

async fn take_late_letters(
    core: &Core,
    owner: &mut Client,
    source: &Value,
    tab: &Value,
    replacement: &Launch,
    queued: &[String],
) -> Client {
    let mut peer = verified_claude(core, tab, replacement, true).await;
    let prompt = first_message(replacement).unwrap();
    hook(
        &mut peer,
        tab,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit","session_id":replacement.session,"prompt":prompt}),
    )
    .await;
    wait("the mailbox turn opens", || {
        let state = adapter(core, tab)?;
        (state["binding"]["state"] == "running" && state["last_prompt_submit"].is_number())
            .then_some(())
    })
    .await;
    let role = source["role"]["id"].as_str().unwrap();
    let (mut recipient, _) = core.capability(replacement).await;
    for (index, id) in queued.iter().enumerate() {
        let remaining = queued.len() - index;
        let row = listed_mailbox_pm(owner, source).await;
        assert_eq!(row["generation"], tab["generation"]);
        assert_eq!(row["waits"]["reason"], "unread", "{row}");
        assert_eq!(row["unread_mail_count"], remaining, "{row}");
        let read = recipient.req("mail.inbox", json!({"limit": 1})).await;
        assert_eq!(ok(&read)["messages"][0]["id"], id.as_str(), "{read}");
        wait("the recipient's delivery is visible before ack", || {
            (queued_ids(core, role) == queued[index + 1..]).then_some(())
        })
        .await;
    }
    let read = listed_mailbox_pm(owner, source).await;
    assert!(read["waits"].is_null(), "{read}");
    assert!(read.get("unread_mail_count").is_none(), "{read}");
    ok(&recipient
        .req("mail.ack", json!({"message_ids":queued}))
        .await);
    peer
}

async fn request_mail_wait(client: &mut Client) {
    client
        .send(&json!({
            "t":"req","id":1,"op":"event.wait","args":{"for":[{"kind":"mail"}],"wait_ms":20_000}
        }))
        .await;
}

async fn assert_wait_took(core: &Core, role: &str, client: &mut Client, id: &str) {
    let delivered = tokio::time::timeout(BOUND, client.read())
        .await
        .expect("the open wait takes the queued notice");
    assert_eq!(ok(&delivered)["state"], "met", "{delivered}");
    assert_eq!(ok(&delivered)["messages"][0]["id"], id, "{delivered}");
    wait("the event wait reply records delivery", || {
        queued_ids(core, role).is_empty().then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_notices_resume_a_persons_silent_claude_continue_once() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, true).await;
    let role = source["role"]["id"].as_str().unwrap();
    let terminal = &source["terminal"];
    establish_quiet(&core, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 2);
    regular_look(&core, terminal, 2);
    let (tab, replacement) = replacement(
        &core,
        &mut owner,
        &source,
        &launch,
        &pair.first,
        2,
        "silent Continue",
    )
    .await;
    let _replacement_peer =
        take_late_letters(&core, &mut owner, &source, &tab, &replacement, &queued).await;

    let (mut listening, _) = core.capability(&replacement).await;
    request_mail_wait(&mut listening).await;
    let service = core.service();
    wait("the resumed PM keeps its open wait", || {
        service
            .mail
            .waits
            .takes_mail_now(role, tab["id"].as_str()?, 3)
            .then_some(())
    })
    .await;
    let next = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, &tab, 2);
    service.mail_tick();
    assert_wait_took(&core, role, &mut listening, &next[0]).await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, &tab, &replacement.session);
    assert_eq!(replacement.input_bytes.load(Ordering::Acquire), 0);
}

async fn restore_silent_claude_pm(
    core: &mut Core,
    owner: &mut Client,
    pair: &Pair,
) -> (Value, Client, Launch, Client) {
    let (first, first_peer, launch) = silent_claude_pm(core, owner, pair, false).await;
    let closed = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
    assert_eq!(ok(&closed)["stopped"][0]["role_id"], first["role"]["id"]);
    drop(first_peer);
    // Keep the original window connected through the restart.
    core.restart_with(|service| {
        service.pty.test_park_periodic_gate_checks();
        service.pty.test_queue_turn_gates();
    });
    let restored_window = mailbox_window(core).await;
    let restored = last_launch(core);
    assert_resume(&restored, &pair.first, &launch);
    assert_eq!(first_message(&restored), None);
    let terminal = wait("the restored generation", || {
        terminal_generation(core, &first["terminal"], 2)
    })
    .await;
    let mut peer = verified_claude(core, &terminal, &restored, true).await;
    idle(core, &mut peer, &terminal, &restored).await;
    let binding = adapter(core, &terminal).unwrap();
    assert_eq!(binding["brought_back"], true);
    assert_eq!(binding["binding"]["state"], "waiting_input");
    assert!(binding["last_prompt_submit"].is_null());
    assert!(binding["turn"]["end"].is_null());
    assert_eq!(restored.input_bytes.load(Ordering::Acquire), 0);
    assert!(queued_ids(core, first["role"]["id"].as_str().unwrap()).is_empty());
    (
        json!({"role":first["role"],"terminal":terminal}),
        restored_window,
        restored,
        peer,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_resumes_a_silently_restored_claude_pm() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, mut restored_window, restored, _peer) =
        restore_silent_claude_pm(&mut core, &mut owner, &pair).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(&core, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    let (tab, resumed) = replacement(
        &core,
        &mut restored_window,
        &source,
        &restored,
        &pair.first,
        1,
        "silent window restore",
    )
    .await;
    let _replacement_peer = take_late_letters(
        &core,
        &mut restored_window,
        &source,
        &tab,
        &resumed,
        &queued,
    )
    .await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, &tab, &resumed.session);
    assert_eq!(resumed.input_bytes.load(Ordering::Acquire), 0);
}

fn record_claude_background_note(launch: &Launch) {
    // The client wrote this to its transcript without submitting a model request.
    let row = json!({
        "type":"user","timestamp":timestamp(now()),"sessionId":launch.session,
        "uuid":Uuid::now_v7(),"promptId":Uuid::now_v7(),"version":"2.1.358",
        "origin":{"kind":"task-notification"},"promptSource":"system","rowSource":"harness",
        "queueTranscriptOnly":true,"queueSkipAttachments":true,
        "message":{"role":"user","content":"Background shell command didn't finish before the previous session ended"}
    });
    append_claude_transcript_entry(launch, &row);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_resumes_a_silent_claude_pm_after_a_background_note() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, mut window, restored, _peer) =
        restore_silent_claude_pm(&mut core, &mut owner, &pair).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    record_claude_background_note(&restored);
    establish_quiet(&core, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    let (tab, resumed) = replacement(
        &core,
        &mut window,
        &source,
        &restored,
        &pair.first,
        1,
        "silent window restore after the Claude background note",
    )
    .await;
    let _replacement_peer =
        take_late_letters(&core, &mut window, &source, &tab, &resumed, &queued).await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, &tab, &resumed.session);
    assert_eq!(resumed.input_bytes.load(Ordering::Acquire), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_after_a_claude_background_note_preserves_a_silent_pm_and_its_letter() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, mut window, restored, _peer) =
        restore_silent_claude_pm(&mut core, &mut owner, &pair).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    record_claude_background_note(&restored);
    input(&mut window, terminal, "eA==").await;
    wait(
        "the live Claude process received the one typed character",
        || (restored.input_bytes.load(Ordering::Acquire) == 1).then_some(()),
    )
    .await;
    establish_quiet(&core, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    expect_no_launch(&core.launches);
    assert_live_source(&core, terminal, &restored.session);
    assert_eq!(queued_ids(&core, role), queued);
    let row = listed_mailbox_pm(&mut window, &source).await;
    assert_eq!(row["waits"]["reason"], "unread", "{row}");
    assert_eq!(row["unread_mail_count"], 1, "{row}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_wakes_a_confirmed_claude_pm_while_recovery_is_still_watching() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, mut peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let role = first["role"]["id"].as_str().unwrap();
    let original = &first["terminal"];
    reboot_policy(&mut owner, &first).await;
    // A completed turn with no standing wait returns silently through the real recovery writer.
    turn(&mut peer, original, &launch, None).await;
    ended(&core, original, 1).await;
    drop(peer);
    core.restart_with(|service| {
        service.pty.test_park_periodic_gate_checks();
        service.pty.test_queue_turn_gates();
    });
    let mut window = mailbox_window(&core).await;
    let restored = last_launch(&core);
    assert_resume(&restored, &pair.first, &launch);
    assert_eq!(first_message(&restored), None);
    let terminal = wait("the silent recovery generation", || {
        terminal_generation(&core, original, 2)
    })
    .await;
    let mut peer = verified_claude(&core, &terminal, &restored, true).await;
    idle(&core, &mut peer, &terminal, &restored).await;
    watched(&core, 2).await;
    let binding = adapter(&core, &terminal).unwrap();
    assert_eq!(binding["binding"]["state"], "waiting_input");
    assert!(binding["last_prompt_submit"].is_null());
    assert!(binding["turn"]["end"].is_null());
    assert!(queued_ids(&core, role).is_empty());
    record_claude_background_note(&restored);
    establish_quiet(&core, &terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    let episode_id = {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let episode = store
            .open_episode(role)
            .unwrap()
            .expect("recovery still owns the watch");
        assert_eq!(episode.cause, RecoveryCause::Reboot);
        assert_eq!(episode.state, EpisodeState::Watching);
        assert_eq!(episode.target_generation, Some(2));
        assert!(episode.confirmed_at.is_some());
        assert!(episode.closed_at.is_none());
        episode.id
    };
    let stopped = ReleaseOnDrop::at(STOPPED, &terminal);
    regular_look(&core, &terminal, 2);
    stopped.reached(STOPPED).await;
    // Let the recovery writer see the ended source before the mail successor is admitted.
    let service = core.service();
    let passes = service.recovery.passes_begun();
    wait(
        "a recovery pass between the stop and the mail successor",
        || {
            crate::supervisor::duty::tick(&service);
            (service.recovery.passes_begun() > passes && service.recovery.try_writer().is_some())
                .then_some(())
        },
    )
    .await;
    drop(stopped);
    let source = json!({"role":first["role"],"terminal":terminal});
    let (tab, resumed) = replacement(
        &core,
        &mut window,
        &source,
        &restored,
        &pair.first,
        1,
        "confirmed silent return with its recovery episode still watching",
    )
    .await;
    let _replacement_peer =
        take_late_letters(&core, &mut window, &source, &tab, &resumed, &queued).await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, &tab, &resumed.session);
    assert_eq!(resumed.input_bytes.load(Ordering::Acquire), 0);
    let db = core.db();
    let superseded: u32 = db
        .query_row(
            "SELECT count(*) FROM recovery_history
             WHERE episode_id = ?1 AND kind = 'cancelled' AND reason = 'superseded'",
            [&episode_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(superseded, 1);
    let attempts: u32 = db
        .query_row(
            "SELECT attempts FROM recovery_episodes WHERE id = ?1 AND closed_at IS NOT NULL",
            [&episode_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attempts, 1, "recovery must not launch a second time");
    let notices: u32 = db
        .query_row(
            "SELECT count(*) FROM recovery_history
             WHERE episode_id = ?1 AND kind IN ('failed', 'owner_notice', 'pm_notice')",
            [&episode_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(notices, 0, "superseding recovery must not report a failure");
}

async fn assert_manual_mail(owner: &mut Client, source: &Value, count: usize) {
    let row = listed_mailbox_pm(owner, source).await;
    assert_eq!(row["generation"], source["terminal"]["generation"], "{row}");
    assert_eq!(row["read_waiting_mail"], true, "{row}");
    assert_eq!(row["unread_mail_count"], count, "{row}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_leaves_a_claude_pm_with_an_earlier_turn_for_the_mailbox_press() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, mut peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    turn(&mut peer, terminal, &launch, None).await;
    ended(&core, terminal, 1).await;
    idle(&core, &mut peer, terminal, &launch).await;
    let observed = adapter(&core, terminal).unwrap();
    assert!(observed["last_prompt_submit"].is_number());
    assert!(!observed["turn"]["end"].is_null());
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    establish_quiet(&core, terminal);
    let role = source["role"]["id"].as_str().unwrap();
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    expect_no_launch(&core.launches);
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(queued_ids(&core, role), queued);
    assert_manual_mail(&mut owner, &source, 1).await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
}

async fn input(owner: &mut Client, terminal: &Value, data: &str) {
    let attached = terminal_call(
        owner,
        "terminal.attach",
        json!({"terminal_id":terminal["id"],"mode":"control"}),
    )
    .await;
    terminal_call(
        owner,
        "terminal.input",
        json!({"stream":attached["stream"],"expect_generation":terminal["generation"],"data":data}),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_leaves_a_claude_pm_with_a_typed_and_cleared_line_for_the_mailbox_press() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, mut peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    input(&mut owner, terminal, "VW5zZW50IHRleHQ=").await; // Unsent text
    let line = listed_mailbox_pm(&mut owner, &source).await;
    assert_eq!(line["unsent_line"], true, "{line}");
    let id = terminal["id"].as_str().unwrap();
    let (position, submissions) = core.service().pty.test_clear_mail_draft(id);
    assert!(position > 0);
    assert_eq!(submissions, 0);
    let before_idle = listed_mailbox_pm(&mut owner, &source).await;
    assert_ne!(
        before_idle["unsent_line"], true,
        "before second idle report: {before_idle}"
    );
    core.service().pty.age_last_write(id, 6_000);
    let written = core
        .service()
        .pty
        .test_prompt_last_write(id)
        .expect("typed before second idle report");
    assert!(
        now().saturating_sub(written) > 5_000,
        "last input still guarded before second idle report"
    );
    idle(&core, &mut peer, terminal, &launch).await;
    let cleared = listed_mailbox_pm(&mut owner, &source).await;
    assert_ne!(cleared["unsent_line"], true, "{cleared}");
    let observed = adapter(&core, terminal).unwrap();
    assert!(observed["last_prompt_submit"].is_null());
    assert!(observed["turn"]["end"].is_null());
    establish_quiet(&core, terminal);
    let role = source["role"]["id"].as_str().unwrap();
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    expect_no_launch(&core.launches);
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(queued_ids(&core, role), queued);
    assert_manual_mail(&mut owner, &source, 1).await;
    assert_eq!(
        launch.input_bytes.load(Ordering::Acquire),
        b"Unsent text".len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_leaves_a_silent_antigravity_pm_for_the_mailbox_press() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let (account, _, _) = failed_answers::agy(&core, &mut owner).await;
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":false}"#,
    )
    .unwrap();
    let (send, launches) = mpsc::channel();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                ctx.write_out(&failed_answers::agy_usage()).unwrap();
            } else if args == ["--output-format", "json", "models"] {
                ctx.exit(1);
            } else {
                send.send(args).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    let project = core.project("team");
    let source = vendor_mailbox_pm(&mut owner, &project, &account).await;
    let argv = launches.recv_timeout(BOUND).unwrap();
    assert!(
        !argv
            .iter()
            .any(|arg| arg.starts_with("--prompt-interactive"))
    );
    let terminal = &source["terminal"];
    let session = unseen_payer::has_a_session(&core, &account, terminal).await;
    mailbox_adapter_report(
        &core,
        &source,
        "antigravity_hook",
        "statusline",
        json!({"conversation_id":session,"agent_state":"idle"}),
    );
    wait("the verified Antigravity session reports idle", || {
        let binding = &adapter(&core, terminal)?["binding"];
        (binding["state"] == "waiting_input" && binding["session"]["id"] == session).then_some(())
    })
    .await;
    establish_quiet(&core, terminal);
    let role = source["role"]["id"].as_str().unwrap();
    let queued = queue_ci_notices(&core, &project, role, 1);
    regular_look(&core, terminal, 2);
    expect_no_launch(&launches);
    assert_live_source(&core, terminal, &session);
    assert_eq!(queued_ids(&core, role), queued);
    assert_manual_mail(&mut owner, &source, 1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_already_covered_by_an_open_wait_stays_on_the_source() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(&core, terminal);
    let (mut listening, _) = core.capability(&launch).await;
    request_mail_wait(&mut listening).await;
    let service = core.service();
    wait("the original PM is listening before the letter", || {
        service
            .mail
            .waits
            .takes_mail_now(role, terminal["id"].as_str()?, 1)
            .then_some(())
    })
    .await;
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    service.mail_tick();
    assert_wait_took(&core, role, &mut listening, &queued[0]).await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, terminal, &launch.session);
    assert!(queued_ids(&core, role).is_empty());
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
}

// These stage hooks belong to the candidate's unattended path. Existing park_at
// keeps this module compilable on the baseline, which has no such path to reach.
const CLAIMED: &str = "late mailbox attempt claimed";
const PROVED: &str = "late mailbox proof ready";
const STOPPED: &str = "late mailbox source stopped";
const FINISHED: &str = "late mailbox attempt finished";

struct ReleaseOnDrop(Arc<Gate>);

impl ReleaseOnDrop {
    fn at(step: &'static str, terminal: &Value) -> Self {
        Self(park_at(step, terminal["id"].as_str().unwrap()))
    }

    async fn reached(&self, step: &str) {
        tokio::time::timeout(BOUND, self.0.arrived())
            .await
            .unwrap_or_else(|_| panic!("the unattended attempt must reach {step}"));
    }
}

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[derive(Clone, Copy, Debug)]
enum AccountChange {
    Full,
    Threshold,
    Key,
    Overage,
}

const PROJECT_THRESHOLD: u8 = 60;
const ABOVE_PROJECT_THRESHOLD: u8 = 80;

async fn change_account(core: &Core, owner: &mut Client, account: &Account, change: AccountChange) {
    match change {
        AccountChange::Full => account.reading(core, 100, now() + FIVE_HOURS),
        AccountChange::Threshold => {
            account.reading(core, ABOVE_PROJECT_THRESHOLD, now() + FIVE_HOURS);
            let service = core.service();
            let shared = service.store_handle().unwrap();
            let row = shared
                .lock()
                .unwrap()
                .account(&account.id)
                .unwrap()
                .unwrap();
            assert_eq!(
                service.start_verdict(&row),
                crate::wire::accounts::LimitVerdict::Room,
                "the project threshold is crossed while the vendor still has room"
            );
        }
        AccountChange::Key => under_lock(core, || {
            let changed = core.db().execute(
                "UPDATE accounts SET sign_in=json_set(sign_in,'$.state','signed_in','$.method','api_key') WHERE id=?1",
                params![account.id],
            ).unwrap();
            assert_eq!(changed, 1);
        }),
        AccountChange::Overage => {
            ok(&owner
                .req(
                    "account.update",
                    json!({"account_id":account.id,"overage":"possible"}),
                )
                .await);
        }
    }
}

async fn assert_no_offer(owner: &mut Client, project: &str) {
    let reply = owner
        .req("control.approval.list", json!({"project_id":project}))
        .await;
    assert_eq!(ok(&reply)["approvals"], json!([]), "{reply}");
}

async fn assert_stopped_mail_work(
    owner: &mut Client,
    source: &Value,
    ended_at: i64,
    generation: u64,
    reason: &str,
) {
    let reply = owner.req("terminal.list", json!({})).await;
    let rows: Vec<_> = ok(&reply)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["agent"]["role_id"] == source["role"]["id"])
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "one tab can supply the stopped work row: {reply}"
    );
    let tab = rows[0];
    assert_eq!(tab["id"], source["terminal"]["id"], "{tab}");
    assert_eq!(tab["generation"], generation, "{tab}");
    assert_eq!(tab["state"], "exited", "{tab}");
    assert_eq!(
        tab["mail_resume_refusal"], reason,
        "the tab gives the stop reason: {tab}"
    );
    assert_eq!(
        tab["mail_work_after"],
        timestamp(ended_at),
        "the Start row is due now, including inside the person's 60-second quiet period: {tab}"
    );
    assert!(
        tab["waits"].is_null(),
        "no competing terminal wait row: {tab}"
    );
    assert_eq!(tab["unread_mail"], true, "{tab}");
    assert_eq!(tab["unread_mail_count"], 1, "{tab}");
    assert_eq!(tab["unread_mail_from_owner"], false, "{tab}");
    assert!(
        tab.get("read_waiting_mail").is_none(),
        "Start replaces the running action: {tab}"
    );
}

async fn rechecks_account(change: AccountChange, after_stop: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    if matches!(change, AccountChange::Threshold) {
        set_project_threshold(&core, &pair.project, PROJECT_THRESHOLD);
    }
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(&core, terminal);
    let stage = if after_stop { STOPPED } else { PROVED };
    let fence = ReleaseOnDrop::at(stage, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    fence.reached(stage).await;
    let ended_at = if after_stop {
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let id = terminal["id"].as_str().unwrap();
        let ended = store.generation(id, 1).unwrap().unwrap();
        assert_eq!(ended.state, crate::store::GenerationState::Ended);
        assert_eq!(ended.survivors, crate::wire::terminals::Survivors::None);
        assert!(store.generation(id, 2).unwrap().is_none());
        Some(ended.ended_at.unwrap())
    } else {
        assert_live_source(&core, terminal, &launch.session);
        None
    };
    change_account(&core, &mut owner, &pair.first, change).await;
    drop(fence);
    finished.reached(FINISHED).await;
    assert_no_launch(&core);
    if let Some(ended_at) = ended_at {
        assert_no_replacement_record(&core, terminal);
        let reason = match change {
            AccountChange::Full | AccountChange::Threshold => "room",
            AccountChange::Key | AccountChange::Overage => "payer",
        };
        let generation = terminal["generation"].as_u64().unwrap();
        assert_stopped_mail_work(&mut owner, &source, ended_at, generation, reason).await;
        let service = core.service();
        let shared = service.store_handle().unwrap();
        assert!(shared.lock().unwrap().person_stop(role).unwrap().is_none());
    } else {
        assert_live_source(&core, terminal, &launch.session);
        let row = listed_mailbox_pm(&mut owner, &source).await;
        assert_eq!(row["state"], "running", "{row}");
        assert!(row.get("mail_work_after").is_none(), "{row}");
        assert!(row.get("mail_resume_refusal").is_none(), "{row}");
    }
    assert_eq!(
        queued_ids(&core, role),
        queued,
        "{change:?} changed mail delivery"
    );
    assert_no_offer(&mut owner, &pair.project).await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_rechecks_claude_room_before_stopping() {
    rechecks_account(AccountChange::Full, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_rechecks_a_claude_key_before_stopping() {
    rechecks_account(AccountChange::Key, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_rechecks_claude_overage_before_stopping() {
    rechecks_account(AccountChange::Overage, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_rechecks_the_project_threshold_before_stopping() {
    rechecks_account(AccountChange::Threshold, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_rechecks_room_threshold_key_and_overage_before_starting() {
    for change in [
        AccountChange::Full,
        AccountChange::Threshold,
        AccountChange::Key,
        AccountChange::Overage,
    ] {
        rechecks_account(change, true).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_preserves_input_written_during_the_claude_proof() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(&core, terminal);
    let proof = ReleaseOnDrop::at(PROVED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    proof.reached(PROVED).await;
    input(&mut owner, terminal, "VW5zZW50IHRleHQ=").await; // Unsent text
    let row = listed_mailbox_pm(&mut owner, &source).await;
    assert_eq!(row["unsent_line"], true, "{row}");
    drop(proof);
    finished.reached(FINISHED).await;
    assert_no_launch(&core);
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(queued_ids(&core, role), queued);
    let row = listed_mailbox_pm(&mut owner, &source).await;
    assert_eq!(row["unsent_line"], true, "{row}");
    assert_eq!(
        launch.input_bytes.load(Ordering::Acquire),
        b"Unsent text".len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_yields_to_a_wait_opened_during_the_claude_proof() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(&core, terminal);
    let proof = ReleaseOnDrop::at(PROVED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    proof.reached(PROVED).await;
    let (mut listening, _) = core.capability(&launch).await;
    request_mail_wait(&mut listening).await;
    core.service().mail_tick();
    assert_wait_took(&core, role, &mut listening, &queued[0]).await;
    assert!(queued_ids(&core, role).is_empty());
    drop(proof);
    finished.reached(FINISHED).await;
    assert_no_launch(&core);
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_retries_a_refusal_only_for_a_newer_letter() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(&core, terminal);
    let proof = ReleaseOnDrop::at(PROVED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let original = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    proof.reached(PROVED).await;
    let next_claim = ReleaseOnDrop::at(CLAIMED, terminal);
    // Revisit the same queue while the first attempt owns the source.
    regular_look(&core, terminal, 4);
    pair.first.reading(&core, 100, now() + FIVE_HOURS);
    drop(proof);
    finished.reached(FINISHED).await;
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(queued_ids(&core, role), original);
    assert_no_offer(&mut owner, &pair.project).await;
    drop(finished);

    // Room returns, but the only queued ID was already attempted on this generation.
    pair.first.reading(&core, 20, now() + FIVE_HOURS);
    regular_look(&core, terminal, 6);
    regular_look(&core, terminal, 8);
    assert!(
        !next_claim.0.parks_within(BOUND),
        "the same newest letter must not create a second claim, even after refusal"
    );
    assert_no_launch(&core);
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(queued_ids(&core, role), original);
    assert_manual_mail(&mut owner, &source, 1).await;
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0], original[0]);
    assert!(queued[1] > original[0]);
    regular_look(&core, terminal, 10);
    next_claim.reached(CLAIMED).await;
    drop(next_claim);
    let (tab, resumed) = replacement(
        &core,
        &mut owner,
        &source,
        &launch,
        &pair.first,
        2,
        "new letter after a refusal",
    )
    .await;
    let _replacement_peer =
        take_late_letters(&core, &mut owner, &source, &tab, &resumed, &queued).await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, &tab, &resumed.session);
}

fn source_end(core: &Core, terminal: &Value) -> i64 {
    let id = terminal["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let store = shared.lock().unwrap();
    let ended = store.generation(id, generation).unwrap().unwrap();
    assert_eq!(ended.state, crate::store::GenerationState::Ended);
    assert_eq!(ended.survivors, crate::wire::terminals::Survivors::None);
    ended.ended_at.unwrap()
}

async fn assert_start_row_hidden(owner: &mut Client, source: &Value) {
    let reply = owner.req("terminal.list", json!({})).await;
    let tab = ok(&reply)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == source["terminal"]["id"])
        .unwrap();
    assert!(
        tab["mail_work_after"].is_null(),
        "the replacement is still in flight: {tab}"
    );
    assert!(
        tab["mail_resume_refusal"].is_null(),
        "the replacement has no outcome yet: {tab}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_exposes_stopped_work_when_the_replacement_spawn_times_out() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let role = source["role"]["id"].as_str().unwrap();
    let next = terminal["generation"].as_u64().unwrap() + 1;
    establish_quiet(&core, terminal);
    let stopped = ReleaseOnDrop::at(STOPPED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    stopped.reached(STOPPED).await;
    let ended_at = source_end(&core, terminal);
    assert_no_replacement_record(&core, terminal);
    assert_start_row_hidden(&mut owner, &source).await;
    // The fake PTY times out after five seconds and abandons the delayed child.
    core.machine
        .set_faults(|faults| faults.spawn_delay = Some(Duration::from_secs(6)));
    drop(stopped);
    finished.reached(FINISHED).await;
    let service = core.service();
    let shared = service.store_handle().unwrap();
    {
        let store = shared.lock().unwrap();
        let failed = store.generation(id, next).unwrap().unwrap();
        assert_eq!(failed.state, crate::store::GenerationState::Ended);
        assert_eq!(
            failed.end_reason,
            Some(crate::store::EndReason::SpawnFailed)
        );
        assert_eq!(failed.survivors, crate::wire::terminals::Survivors::None);
        assert!(store.generation(id, next + 1).unwrap().is_none());
        assert!(store.person_stop(role).unwrap().is_none());
    }
    assert_stopped_mail_work(&mut owner, &source, ended_at, next, "start").await;
    assert_eq!(queued_ids(&core, role), queued);
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    assert_no_offer(&mut owner, &pair.project).await;
    drop(finished);
    expect_no_launch(&core.launches);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_exposes_stopped_work_after_ade_restarts_before_admission() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    establish_quiet(&core, terminal);
    let stopped = ReleaseOnDrop::at(STOPPED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    stopped.reached(STOPPED).await;
    let ended_at = source_end(&core, terminal);
    assert_no_replacement_record(&core, terminal);
    assert_start_row_hidden(&mut owner, &source).await;
    drop(peer);
    let trace = core.trace.clone();
    let first_event = trace.0.lock().unwrap().len();
    let restart = tokio::task::spawn_blocking(move || {
        core.restart_with(|service| service.pty.test_park_periodic_gate_checks());
        core
    });
    wait(
        "the original core begins shutdown before replacement admission",
        || {
            trace.0.lock().unwrap()[first_event..]
                .iter()
                .any(|event| event.stage == ade_platform::Stage::Core("core.stopping"))
                .then_some(())
        },
    )
    .await;
    drop(stopped);
    let core = restart.await.unwrap();
    let mut reopened = mailbox_window(&core).await;
    assert_stopped_mail_work(&mut reopened, &source, ended_at, generation, "start").await;
    assert_eq!(source_end(&core, terminal), ended_at);
    assert_eq!(queued_ids(&core, role), queued);
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    assert_no_offer(&mut reopened, &pair.project).await;
    expect_no_launch(&core.launches);
    assert_no_replacement_record(&core, terminal);
    let service = core.service();
    let shared = service.store_handle().unwrap();
    assert!(shared.lock().unwrap().person_stop(role).unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_window_close_between_stop_and_admission_restores_the_pm_once() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let id = terminal["id"].as_str().unwrap();
    let role = source["role"]["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    establish_quiet(&core, terminal);
    let stopped = ReleaseOnDrop::at(STOPPED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    stopped.reached(STOPPED).await;
    let ended_at = source_end(&core, terminal);
    assert_no_replacement_record(&core, terminal);

    let closed = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&closed)["failures"], json!([]), "{closed}");
    let list = {
        let shared = core.service().store_handle().unwrap();
        shared.lock().unwrap().restore_list().unwrap().unwrap()
    };
    let [entry] = list.roles.as_slice() else {
        panic!("the close must capture the stopped PM for restore: {list:?}");
    };
    assert!(list.committed);
    assert_eq!(entry.role_id, role);
    assert_eq!(entry.terminal_id, id);
    assert_eq!(entry.generation, generation);
    assert_eq!(entry.session.id.as_deref(), Some(launch.session.as_str()));
    drop(stopped);
    finished.reached(FINISHED).await;
    assert_eq!(source_end(&core, terminal), ended_at);
    assert_no_replacement_record(&core, terminal);
    assert_no_launch(&core);
    assert_eq!(queued_ids(&core, role), queued);
    drop(finished);
    drop(peer);

    // Disconnecting the closing owner before shutdown cancels the restore.
    core.restart_with(|service| {
        service.pty.test_park_periodic_gate_checks();
        service.pty.test_queue_turn_gates();
    });
    drop(owner);
    let mut reopened = mailbox_window(&core).await;
    let restored = last_launch(&core);
    assert_resume(&restored, &pair.first, &launch);
    assert_eq!(first_message(&restored), None);
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    let tab = wait("the window restores the PM one generation later", || {
        terminal_generation(&core, terminal, generation + 1)
    })
    .await;
    let mut peer = verified_claude(&core, &tab, &restored, true).await;
    idle(&core, &mut peer, &tab, &restored).await;
    assert_live_source(&core, &tab, &launch.session);
    assert_eq!(adapter(&core, &tab).unwrap()["brought_back"], true);
    assert_no_launch(&core);
    assert_eq!(queued_ids(&core, role), queued);
    let row = listed_mailbox_pm(&mut reopened, &source).await;
    assert_eq!(row["state"], "running", "{row}");
    assert!(row["mail_work_after"].is_null(), "{row}");
    assert!(row["mail_resume_refusal"].is_null(), "{row}");

    // The same quiet look that normally follows the idle report can wake the restored PM.
    let service = core.service();
    service.pty.test_look_for_wait(&service, id, now() + 61_000);
    let source = json!({"role":source["role"],"terminal":tab});
    let (tab, resumed) = replacement(
        &core,
        &mut reopened,
        &source,
        &restored,
        &pair.first,
        1,
        "window restore after a mail stop",
    )
    .await;
    let _replacement_peer =
        take_late_letters(&core, &mut reopened, &source, &tab, &resumed, &queued).await;
    assert_live_source(&core, &tab, &launch.session);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_waits_while_a_vendor_stop_stands_after_the_last_room_reading() {
    use crate::{
        accounts::gate::{self, Gates},
        wire::accounts::LimitVerdict,
    };

    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Claude's standalone quota reader is unavailable there, so this undated stop
        // does not hold a non-metered subscription through StrictHandover.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    assert_home(&launch, &pair.first);
    establish_quiet(&core, terminal);

    let witness_project = core.project("limit-witness");
    let (witness, witness_launch) = core
        .launch(
            &mut owner,
            &witness_project,
            &pair.first.id,
            "witness",
            "worker",
        )
        .await;
    let witness_tab = &witness["terminal"];
    let witness_id = witness_tab["id"].as_str().unwrap();
    assert_ne!(witness["role"]["id"], source["role"]["id"]);
    assert_home(&witness_launch, &pair.first);
    let mut witness_peer = verified_claude(&core, witness_tab, &witness_launch, false).await;

    let read_at = now() - 1;
    pair.first
        .reading_at(&core, 20, read_at + FIVE_HOURS, read_at);
    extra_usage::store_program_no(&core, &pair.first, read_at);
    hook(
        &mut witness_peer,
        witness_tab,
        "UserPromptSubmit",
        json!({"hook_event_name":"UserPromptSubmit", "session_id":witness_launch.session,
            "prompt":"Work"}),
    )
    .await;
    hook(
        &mut witness_peer,
        witness_tab,
        "StopFailure",
        json!({"hook_event_name":"StopFailure", "session_id":witness_launch.session,
            "error":"rate_limit"}),
    )
    .await;
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let stop = wait(
        "the witness records a vendor stop after the room reading",
        || {
            let store = shared.lock().unwrap();
            store
                .newest_limit_stop(&pair.first.id, Some(read_at), now())
                .unwrap()
        },
    )
    .await;
    assert!(stop.is_of(witness_id));
    assert!(stop.since > read_at);
    assert!(stop.resets_at.is_none());
    let state = adapter(&core, witness_tab).unwrap();
    assert_eq!(state["binding"]["state"], "at_limit");
    assert_eq!(state["binding"]["limit"]["kind"], "rate_limit");

    let proof = ReleaseOnDrop::at(PROVED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let original = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    proof.reached(PROVED).await;
    {
        let store = shared.lock().unwrap();
        let row = store.account(&pair.first.id).unwrap().unwrap();
        let reading = row.account.limits.as_ref().unwrap();
        let at = now();
        assert_eq!(
            store.limit_evidence_at(&pair.first.id, reading).unwrap(),
            Some(read_at)
        );
        assert!(
            reading
                .age_ms(at)
                .is_some_and(|age| age <= service.accounts.limits.fresh_ms)
        );
        assert_eq!(service.start_verdict(&row), LimitVerdict::Room);
        assert!(
            row.reads_undated_limits(),
            "the quota reader must be available"
        );
        assert!(
            gate::used_up(&row, at).is_none(),
            "no full window can mask the vendor stop"
        );
        let check = |gates| {
            gate::check_person_start_with_account(
                &service,
                &store,
                &row,
                Some(&pair.project),
                gates,
                (true, false),
            )
        };
        assert!(check(Gates::Strict).is_ok());
        let held = check(Gates::StrictHandover).unwrap_err();
        assert_eq!(held.details["reason"], "vendor_limit_unknown");
    }
    drop(proof);
    finished.reached(FINISHED).await;
    assert_no_launch(&core);
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(queued_ids(&core, role), original);
    assert_manual_mail(&mut owner, &source, 1).await;
    assert_no_offer(&mut owner, &pair.project).await;
    drop(finished);

    let renewed_at = wait("a room reading can be strictly newer than the stop", || {
        let at = now();
        (at > stop.since).then_some(at)
    })
    .await;
    pair.first
        .reading_at(&core, 20, renewed_at + FIVE_HOURS, renewed_at);
    {
        let store = shared.lock().unwrap();
        let row = store.account(&pair.first.id).unwrap().unwrap();
        assert!(
            gate::check_person_start_with_account(
                &service,
                &store,
                &row,
                Some(&pair.project),
                Gates::StrictHandover,
                (true, false),
            )
            .is_ok(),
            "a newer room reading must release the vendor gate"
        );
    }
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    assert_eq!(queued.len(), 2);
    assert_eq!(queued[0], original[0]);
    assert!(queued[1] > original[0]);
    regular_look(&core, terminal, 4);
    let (tab, resumed) = replacement(
        &core,
        &mut owner,
        &source,
        &launch,
        &pair.first,
        2,
        "room after the vendor stop",
    )
    .await;
    let _replacement_peer =
        take_late_letters(&core, &mut owner, &source, &tab, &resumed, &queued).await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, &tab, &resumed.session);
}

fn remove_mail_source_from_plan(core: &Core, pair: &Pair, source: &Value) {
    let role = source["role"]["id"].as_str().unwrap();
    assert_eq!(
        all_accounts::person_choice(core, source),
        Some(pair.first.id.clone())
    );
    plan(core, &pair.project, &[(&pair.second, None)], &[], true);
    assert_eq!(all_accounts::person_choice(core, source), None);
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let saved = store.project_account_plan(&pair.project).unwrap();
    assert_eq!(
        saved.mode,
        crate::store::account_plan::AccountPlanMode::Managed
    );
    assert!(saved.plan.accounts.is_none());
    assert!(store.account(&pair.first.id).unwrap().is_some());
    assert!(
        store
            .outside_plan(&saved.plan, role, &pair.first.id)
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_leaves_a_pm_whose_account_left_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    assert_home(&launch, &pair.first);
    establish_quiet(&core, terminal);
    remove_mail_source_from_plan(&core, &pair, &source);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    expect_no_launch(&core.launches);
    assert_live_source(&core, terminal, &launch.session);
    assert_eq!(queued_ids(&core, role), queued);
    assert_manual_mail(&mut owner, &source, 1).await;
    assert_no_offer(&mut owner, &pair.project).await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_does_not_start_on_an_account_removed_between_stop_and_admission() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    assert_home(&launch, &pair.first);
    establish_quiet(&core, terminal);
    let stopped = ReleaseOnDrop::at(STOPPED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    stopped.reached(STOPPED).await;
    let ended_at = source_end(&core, terminal);
    assert_no_replacement_record(&core, terminal);
    assert_start_row_hidden(&mut owner, &source).await;
    remove_mail_source_from_plan(&core, &pair, &source);
    drop(stopped);
    finished.reached(FINISHED).await;
    assert_no_replacement_record(&core, terminal);
    assert_no_launch(&core);
    assert_stopped_mail_work(&mut owner, &source, ended_at, generation, "start").await;
    assert_eq!(queued_ids(&core, role), queued);
    assert_no_offer(&mut owner, &pair.project).await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    drop(finished);
    drop(peer);

    let retry = ReleaseOnDrop::at(CLAIMED, terminal);
    core.restart_with(|service| {
        service.pty.test_park_periodic_gate_checks();
        service.pty.test_queue_turn_gates();
    });
    let mut reopened = mailbox_window(&core).await;
    assert_stopped_mail_work(&mut reopened, &source, ended_at, generation, "start").await;
    assert_eq!(source_end(&core, terminal), ended_at);
    assert_eq!(queued_ids(&core, role), queued);
    assert_eq!(all_accounts::person_choice(&core, &source), None);
    assert_no_offer(&mut reopened, &pair.project).await;
    assert!(
        !retry.0.parks_within(BOUND),
        "the restarted core must not claim the same letter"
    );
    assert_no_launch(&core);
    assert_no_replacement_record(&core, terminal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_keeps_the_source_after_a_live_key_is_remembered() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(&core, terminal);
    let proof = ReleaseOnDrop::at(PROVED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    proof.reached(PROVED).await;

    let service = core.service();
    let shared = service.store_handle().unwrap();
    let account = || {
        shared
            .lock()
            .unwrap()
            .account(&pair.first.id)
            .unwrap()
            .unwrap()
    };
    let before = account();
    let mark = service.sign_in_mark(&before);
    assert_eq!(before.account.sign_in.method.as_deref(), Some("claude.ai"));
    assert!(!service.accounts.proofs.names_a_key(&before));
    fs::write(pair.first.home.join("auth-method"), "api_key").unwrap();
    let cwd = core.root.path().join("team");
    let probe = service.clone();
    let refused = tokio::task::spawn_blocking(move || {
        let env = probe.platform.shells.base_environment(false).unwrap().env;
        let billing = crate::accounts::moves::BillingCheck {
            env: &env,
            codex_openai_thread: false,
        };
        probe.time_route(&before, &cwd, billing).is_err()
    })
    .await
    .unwrap();
    assert!(refused);
    let current = account();
    assert!(service.accounts.proofs.names_a_key(&current));
    assert_eq!(current.account.sign_in.method.as_deref(), Some("claude.ai"));
    assert!(mark.is_still(&service.sign_in_mark(&current)));

    drop(proof);
    finished.reached(FINISHED).await;
    assert_live_source(&core, terminal, &launch.session);
    assert_no_launch(&core);
    assert_eq!(queued_ids(&core, role), queued);
    assert_no_offer(&mut owner, &pair.project).await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
}

#[derive(Default)]
struct MailMounts(Mutex<Vec<Vec<PathBuf>>>);

impl ade_platform::Sandbox for MailMounts {
    fn capability(&self) -> ade_platform::SandboxCapability {
        ade_platform::SandboxCapability::Bubblewrap {
            program: PathBuf::from("fixture-bwrap"),
            version: "fixture".into(),
        }
    }

    fn worktree_unavailable(
        &self,
        _: &dyn ade_platform::PtySystem,
        _: bool,
    ) -> Option<&'static str> {
        None
    }

    fn is_socket(&self, _: &Path) -> bool {
        true
    }

    fn wrap(
        &self,
        spec: &ade_platform::LaunchSpec,
        profile: &ade_platform::SandboxProfile,
    ) -> Result<ade_platform::LaunchSpec, ade_platform::PlatformError> {
        let sources = profile.mounts.iter().filter_map(|mount| match mount {
            ade_platform::SandboxMount::Bind {
                source,
                access: ade_platform::MountAccess::ReadWrite,
                ..
            } => Some(source.clone()),
            _ => None,
        });
        self.0.lock().unwrap().push(sources.collect());
        Ok(spec.clone())
    }

    fn confirm(
        &self,
        _: &ade_platform::LaunchSpec,
        _: &dyn ade_platform::ProcessTree,
    ) -> Result<Option<u32>, ade_platform::PlatformError> {
        Ok(None)
    }
}

// The fake Git process needs the working folder to query the real fixture checkout.
const MAIL_GIT_CWD: &str = "ADE_FIXTURE_GIT_FOLDER";

struct MailGit(Arc<dyn ade_platform::ProcessSupervisor>);

impl ade_platform::ProcessSupervisor for MailGit {
    fn spawn_piped(
        &self,
        spec: &ade_platform::LaunchSpec,
        stdio: ade_platform::PipedStdio,
    ) -> Result<ade_platform::PipedChild, ade_platform::PlatformError> {
        let mut spec = spec.clone();
        spec.env.set(MAIL_GIT_CWD, &spec.cwd);
        self.0.spawn_piped(&spec, stdio)
    }

    fn recorded_cgroup_contains(&self, path: &str, pid: u32) -> Option<bool> {
        self.0.recorded_cgroup_contains(path, pid)
    }

    fn find_survivors(
        &self,
        recorded: &[ade_platform::RecordedTree],
    ) -> Result<Vec<ade_platform::Survivors>, ade_platform::PlatformError> {
        self.0.find_survivors(recorded)
    }

    fn kill_survivor(
        &self,
        survivor: &ade_platform::ExactSurvivor,
    ) -> Result<ade_platform::KillOutcome, ade_platform::PlatformError> {
        self.0.kill_survivor(survivor)
    }

    fn current(&self) -> Result<ade_platform::ProcessIdentity, ade_platform::PlatformError> {
        self.0.current()
    }

    fn boot_id(&self) -> ade_platform::BootId {
        self.0.boot_id()
    }

    fn current_user(&self) -> ade_platform::UserId {
        self.0.current_user()
    }

    fn processes_in(
        &self,
        dir: &ade_platform::CanonicalPath,
    ) -> Option<Vec<ade_platform::ProcessIn>> {
        self.0.processes_in(dir)
    }
}

struct SandboxedMailbox {
    core: Core,
    owner: Client,
    pair: Pair,
    source: Value,
    launch: Launch,
    _peer: Client,
    mounts: Arc<MailMounts>,
    worktree: PathBuf,
    remotes: PathBuf,
}

impl SandboxedMailbox {
    async fn start() -> Self {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        drop(core.owner().await);
        let mounts = Arc::new(MailMounts::default());
        let bin = core.root.path().canonicalize().unwrap().join("bin");
        assert_eq!(
            core.lifetime.stop(BOUND).unwrap(),
            ade_platform::Stopped::Graceful
        );
        core.thread.take().unwrap().join().unwrap().unwrap();
        let mut platform = core.machine.another_instance();
        platform.sandbox = mounts.clone();
        platform.processes = Arc::new(MailGit(platform.processes));
        let ade_platform::EndpointAddress::UnixSocket(socket) = platform.ipc.address().unwrap()
        else {
            panic!("the Linux fixture listens on a Unix socket");
        };
        let (service, thread) = Core::serve_with(
            platform,
            &bin,
            core.program_files.as_deref(),
            core.without_program_files,
            |service| {
                service.pty.test_park_periodic_gate_checks();
                service.pty.test_queue_turn_gates();
            },
        );
        core.service = service;
        core.thread = Some(thread);
        let mut owner = mailbox_window(&core).await;
        fs::write(socket, b"").unwrap();

        let pair = Pair::claude(&core, &mut owner, false).await;
        let (tree, worktree) = linked_checkout(&core, &pair.project);
        let root = core.root.path().canonicalize().unwrap();
        let common = root.join("team/.git");
        let admin = common.join("worktrees/linked");
        let branch = "mail-sandbox-fixture";
        let switched = std::process::Command::new("/usr/bin/git")
            .current_dir(&worktree)
            .env_clear()
            .args(["-c", "core.hooksPath=/dev/null", "switch", "-c", branch])
            .output()
            .unwrap();
        assert!(switched.status.success());
        assert!(admin.is_dir());
        core.db().execute(
            "UPDATE worktrees SET branch=?2, admin_dir=?3, seen_at=?4, updated_at=?4 WHERE id=?1",
            params![tree, branch, admin.to_str().unwrap(), now()],
        ).unwrap();
        core.machine.register_program(
            bin.join("git"),
            Arc::new(|process, args| {
                let env = process.environment();
                let output = std::process::Command::new("/usr/bin/git")
                    .current_dir(env.get(OsStr::new(MAIL_GIT_CWD)).unwrap())
                    .env_clear()
                    .envs(env.iter())
                    .env("PATH", "/usr/bin:/bin")
                    .args(args)
                    .output()
                    .unwrap();
                let _ = process.write_out(&output.stdout);
                process.exit(output.status.code().unwrap_or(1) as u32);
            }),
        );

        let reply = owner.mutation("agent.start", json!({
            "project_id":pair.project,"role":{"key":"pm","title":"PM"},"client":"claude_code",
            "account_id":pair.first.id,"cwd":{"kind":"worktree","worktree_id":tree},
            "control":{"set":"pm"},"managed":false,"sandbox":"worktree",
        }), Uuid::now_v7()).await;
        let source = ok(&reply).clone();
        assert_eq!(source["terminal"]["generation"], 1);
        assert_eq!(source["terminal"]["worktree_id"], tree);
        assert_eq!(source["terminal"]["agent"]["sandbox"], "worktree");
        let launch = last_launch(&core);
        assert_eq!(first_message(&launch), None);
        seed_empty_transcript(&launch);
        let terminal = &source["terminal"];
        let mut peer = verified_claude(&core, terminal, &launch, false).await;
        idle(&core, &mut peer, terminal, &launch).await;
        let observed = adapter(&core, terminal).unwrap();
        assert_eq!(observed["binding"]["state"], "waiting_input");
        assert!(observed["last_prompt_submit"].is_null());
        assert!(observed["turn"]["end"].is_null());
        establish_quiet(&core, terminal);

        let fixture = Self {
            core,
            owner,
            pair,
            source,
            launch,
            _peer: peer,
            mounts,
            worktree,
            remotes: common.join("logs/refs/remotes"),
        };
        fixture.assert_mounts(1);
        fixture
    }

    fn assert_mounts(&self, count: usize) {
        let mounts = self.mounts.0.lock().unwrap();
        assert_eq!(mounts.len(), count, "{mounts:?}");
        for sources in mounts.iter() {
            assert!(sources.contains(&self.worktree) && sources.contains(&self.remotes));
        }
    }

    fn assert_source_running(&self, original: &ade_platform::ProcessIdentity, queued: &[String]) {
        use crate::store::GenerationState;

        let terminal = &self.source["terminal"];
        let id = terminal["id"].as_str().unwrap();
        let service = self.core.service();
        let shared = service.store_handle().unwrap();
        {
            let store = shared.lock().unwrap();
            let source = store.generation(id, 1).unwrap().unwrap();
            let replacement = store.generation(id, 2).unwrap();
            assert_eq!(
                source.state,
                GenerationState::Running,
                "the mount fault must leave generation 1 running; generation 2 end reason: {:?}",
                replacement.as_ref().and_then(|row| row.end_reason)
            );
            assert_eq!(source.process.as_ref(), Some(original));
            assert!(source.ended_at.is_none());
            assert!(replacement.is_none());
            assert_eq!(
                store.generation_sandbox(id, 1).unwrap(),
                crate::wire::agents::SandboxMode::Worktree
            );
        }
        assert_live_source(&self.core, terminal, &self.launch.session);
        assert_eq!(
            queued_ids(&self.core, self.source["role"]["id"].as_str().unwrap()),
            queued
        );
        assert_no_launch(&self.core);
        self.assert_mounts(1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_keeps_the_sandboxed_pm_when_a_mount_source_is_redirected() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return;
    }
    let mut fixture = SandboxedMailbox::start().await;
    let terminal = &fixture.source["terminal"];
    let role = fixture.source["role"]["id"].as_str().unwrap();
    let service = fixture.core.service();
    let shared = service.store_handle().unwrap();
    let original = shared
        .lock()
        .unwrap()
        .generation(terminal["id"].as_str().unwrap(), 1)
        .unwrap()
        .unwrap()
        .process
        .unwrap();
    let proof = ReleaseOnDrop::at(PROVED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&fixture.core, &fixture.pair.project, role, 1);
    regular_look(&fixture.core, terminal, 2);
    proof.reached(PROVED).await;
    fixture.assert_source_running(&original, &queued);

    let elsewhere = fixture.core.root.path().join("redirected-remotes");
    fs::create_dir(&elsewhere).unwrap();
    fs::remove_dir(&fixture.remotes).unwrap();
    ade_platform::fixture_fs::link_directory(&elsewhere, &fixture.remotes).unwrap();
    // The background attempt has no IPC reply. The explicit restart checks the same paths.
    let reply = fixture
        .owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":role,"expect_generation":1,"session":"new","sandbox":"worktree",
                "account_id":fixture.pair.first.id,
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "spawn_failed", "{reply}");
    assert_eq!(reply["error"]["admitted"], false, "{reply}");
    assert_eq!(
        reply["error"]["details"]["platform_code"], "sandbox_launch_failed",
        "{reply}"
    );
    assert_eq!(
        reply["error"]["message"], "A sandbox path was moved or redirected",
        "{reply}"
    );

    drop(proof);
    finished.reached(FINISHED).await;
    fixture.assert_source_running(&original, &queued);
    drop(finished);
    regular_look(&fixture.core, terminal, 2);
    expect_no_launch(&fixture.core.launches);
    fixture.assert_source_running(&original, &queued);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_resumes_a_sandboxed_pm_with_intact_mount_sources() {
    if ade_platform::host_os() != ade_platform::HostOs::Linux {
        ade_platform::fixture_fs::left_out("the test exercises Linux bubblewrap sandbox behavior");
        return;
    }
    let mut fixture = SandboxedMailbox::start().await;
    let terminal = &fixture.source["terminal"];
    let role = fixture.source["role"]["id"].as_str().unwrap();
    let proof = ReleaseOnDrop::at(PROVED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&fixture.core, &fixture.pair.project, role, 1);
    regular_look(&fixture.core, terminal, 2);
    proof.reached(PROVED).await;
    fixture.assert_mounts(1);
    drop(proof);
    finished.reached(FINISHED).await;
    drop(finished);
    let (tab, resumed) = replacement(
        &fixture.core,
        &mut fixture.owner,
        &fixture.source,
        &fixture.launch,
        &fixture.pair.first,
        1,
        "sandbox mounts intact",
    )
    .await;
    let _recipient = take_late_letters(
        &fixture.core,
        &mut fixture.owner,
        &fixture.source,
        &tab,
        &resumed,
        &queued,
    )
    .await;
    assert_live_source(&fixture.core, &tab, &resumed.session);
    let seen = listed_mailbox_pm(&mut fixture.owner, &fixture.source).await;
    assert_eq!(seen["generation"], 2);
    assert_eq!(seen["agent"]["sandbox"], "worktree");
    regular_look(&fixture.core, &tab, 2);
    expect_no_launch(&fixture.core.launches);
    fixture.assert_mounts(2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_ci_mail_wakes_a_role_on_its_own_chosen_account_in_the_list() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, true).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    {
        let shared = core.service().store_handle().unwrap();
        let store = shared.lock().unwrap();
        let saved = store.project_account_plan(&pair.project).unwrap();
        assert_eq!(
            saved.mode,
            crate::store::account_plan::AccountPlanMode::Managed
        );
        assert!(saved.plan.accounts.is_none());
        let listed: Vec<_> = saved
            .plan
            .allowed
            .iter()
            .map(|entry| &entry.account.account_id)
            .collect();
        assert_eq!(listed, [&pair.second.id, &pair.first.id]);
    }
    assert_eq!(
        all_accounts::person_choice(&core, &source),
        Some(pair.first.id.clone())
    );
    assert_home(&launch, &pair.first);
    establish_quiet(&core, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    let (tab, resumed) = replacement(
        &core,
        &mut owner,
        &source,
        &launch,
        &pair.first,
        1,
        "owner-chosen account in the plan",
    )
    .await;
    let _replacement_peer =
        take_late_letters(&core, &mut owner, &source, &tab, &resumed, &queued).await;
    expect_no_launch(&core.launches);
    assert_live_source(&core, &tab, &launch.session);
    assert_eq!(
        all_accounts::person_choice(&core, &source),
        Some(pair.first.id.clone())
    );
}

async fn claude_with_an_earlier_mailbox_turn(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
) -> (Value, Client, Launch) {
    let (source, mut peer, launch) = silent_claude_pm(core, owner, pair, false).await;
    let terminal = &source["terminal"];
    turn(&mut peer, terminal, &launch, None).await;
    ended(core, terminal, 1).await;
    idle(core, &mut peer, terminal, &launch).await;
    let observed = adapter(core, terminal).unwrap();
    assert!(observed["last_prompt_submit"].is_number());
    assert!(!observed["turn"]["end"].is_null());
    assert_home(&launch, &pair.first);
    (source, peer, launch)
}

fn assert_removed_mailbox_account(core: &Core, project: &str, role: &str, account: &Account) {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let store = shared.lock().unwrap();
    let saved = store.project_account_plan(project).unwrap();
    assert_eq!(
        saved.mode,
        crate::store::account_plan::AccountPlanMode::Managed
    );
    assert!(saved.plan.accounts.is_none());
    assert!(store.outside_plan(&saved.plan, role, &account.id).unwrap());
    let registered = store.account(&account.id).unwrap().unwrap();
    assert_eq!(
        registered.account.kind,
        crate::wire::accounts::AccountKind::Subscription
    );
    assert!(crate::accounts::moves::metered_refusal(&registered).is_none());
    assert_eq!(
        service.start_verdict(&registered),
        crate::wire::accounts::LimitVerdict::Room
    );
}

async fn prepare_membership_mailbox_press(
    core: &Core,
    owner: &mut Client,
    source: &Value,
    project: &str,
    account: &Account,
    session: &str,
) -> (Value, Vec<String>) {
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    establish_quiet(core, terminal);
    let queued = queue_ci_notices(core, project, role, 1);
    regular_look(core, terminal, 2);
    assert_live_source(core, terminal, session);
    assert_eq!(queued_ids(core, role), queued);
    let tab = listed_mailbox_pm(owner, source).await;
    assert_eq!(tab["state"], "running", "{tab}");
    assert_eq!(tab["generation"], terminal["generation"], "{tab}");
    assert_eq!(tab["read_waiting_mail"], true, "{tab}");
    assert_eq!(tab["unread_mail_count"], 1, "{tab}");
    assert_eq!(tab["waits"]["reason"], "unread", "{tab}");
    assert_eq!(tab["accounts"][0]["account_id"], account.id, "{tab}");
    let args = json!({
        "role_id": role,
        "expect_generation": tab["generation"],
        "session": "resume",
        "read_mail": session,
        "expect_account_id": account.id,
    });
    (args, queued)
}

#[track_caller]
fn assert_mailbox_account_refusal(reply: &Value, account: &Account) {
    assert_eq!(
        reply["ok"], false,
        "the mailbox press must refuse a source removed from the project: {reply}"
    );
    assert_eq!(reply["error"]["code"], "account_unusable", "{reply}");
    assert_eq!(
        reply["error"]["details"]["reason"], "outside_plan",
        "{reply}"
    );
    assert_eq!(
        reply["error"]["details"]["account_id"], account.id,
        "{reply}"
    );
}

async fn assert_mailbox_source_preserved(
    core: &Core,
    owner: &mut Client,
    source: &Value,
    account: &Account,
    session: &str,
    queued: &[String],
) {
    let terminal = &source["terminal"];
    assert_live_source(core, terminal, session);
    assert_eq!(
        queued_ids(core, source["role"]["id"].as_str().unwrap()),
        queued
    );
    let tab = listed_mailbox_pm(owner, source).await;
    assert_eq!(tab["id"], terminal["id"], "{tab}");
    assert_eq!(tab["generation"], terminal["generation"], "{tab}");
    assert_eq!(tab["state"], "running", "{tab}");
    assert_eq!(tab["accounts"][0]["account_id"], account.id, "{tab}");
    assert_eq!(tab["unread_mail_count"], queued.len(), "{tab}");
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    let generation = store
        .generation(
            terminal["id"].as_str().unwrap(),
            terminal["generation"].as_u64().unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(generation.state, crate::store::GenerationState::Running);
    assert!(generation.ended_at.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mailbox_press_refuses_an_antigravity_source_removed_from_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let (account, _, _) = failed_answers::agy(&core, &mut owner).await;
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":false}"#,
    )
    .unwrap();
    let other =
        Account::register(&core, &mut owner, "other", AccountClient::ClaudeCode, false).await;
    let project = core.project("team");
    plan(
        &core,
        &project,
        &[(&account, None), (&other, None)],
        &[],
        true,
    );
    let (send, launches) = mpsc::channel();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                ctx.write_out(&failed_answers::agy_usage()).unwrap();
            } else if args == ["--output-format", "json", "models"] {
                ctx.exit(1);
            } else {
                let input = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                send.send((args, Arc::clone(&input))).unwrap();
                loop {
                    match ctx.next_event(true, BOUND) {
                        Ok(Event::Input(bytes)) => {
                            input.fetch_add(bytes.len(), Ordering::AcqRel);
                        }
                        Ok(Event::Resize(_) | Event::Tick) => {}
                        Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                    }
                }
            }
        }),
    );
    let source = vendor_mailbox_pm(&mut owner, &project, &account).await;
    let (args, input) = launches.recv_timeout(BOUND).unwrap();
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--prompt-interactive"))
    );
    let terminal = &source["terminal"];
    let session = unseen_payer::has_a_session(&core, &account, terminal).await;
    mailbox_adapter_report(
        &core,
        &source,
        "antigravity_hook",
        "statusline",
        json!({"conversation_id":session,"agent_state":"idle"}),
    );
    wait(
        "the Antigravity source is idle before its first turn",
        || {
            let observed = adapter(&core, terminal)?;
            (observed["binding"]["state"] == "waiting_input"
                && observed["binding"]["session"]["id"] == session)
                .then_some(())
        },
    )
    .await;
    {
        let shared = service.store_handle().unwrap();
        let store = shared.lock().unwrap();
        let observed = store
            .claude_generation(
                terminal["id"].as_str().unwrap(),
                terminal["generation"].as_u64().unwrap(),
            )
            .unwrap()
            .unwrap();
        assert!(observed.last_prompt_submit.is_none());
        assert!(observed.turn.reported_end().is_none());
    }
    // Save membership before the independent project gate starts enforcing the edit.
    plan(&core, &project, &[(&other, None)], &[], true);
    let role = source["role"]["id"].as_str().unwrap();
    assert_removed_mailbox_account(&core, &project, role, &account);
    let (press, queued) =
        prepare_membership_mailbox_press(&core, &mut owner, &source, &project, &account, &session)
            .await;
    let before = input.load(Ordering::Acquire);
    assert_eq!(before, 0);
    let reply = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    assert_mailbox_account_refusal(&reply, &account);
    expect_no_launch(&launches);
    assert_mailbox_source_preserved(&core, &mut owner, &source, &account, &session, &queued).await;
    assert_eq!(input.load(Ordering::Acquire), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mailbox_press_refuses_a_claude_source_removed_from_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) =
        claude_with_an_earlier_mailbox_turn(&core, &mut owner, &pair).await;
    remove_mail_source_from_plan(&core, &pair, &source);
    let role = source["role"]["id"].as_str().unwrap();
    assert_removed_mailbox_account(&core, &pair.project, role, &pair.first);
    let (press, queued) = prepare_membership_mailbox_press(
        &core,
        &mut owner,
        &source,
        &pair.project,
        &pair.first,
        &launch.session,
    )
    .await;
    let before = launch.input_bytes.load(Ordering::Acquire);
    assert_eq!(before, 0);
    let reply = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    assert_mailbox_account_refusal(&reply, &pair.first);
    expect_no_launch(&core.launches);
    assert_mailbox_source_preserved(
        &core,
        &mut owner,
        &source,
        &pair.first,
        &launch.session,
        &queued,
    )
    .await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mailbox_press_resumes_on_the_roles_chosen_account_in_the_plan() {
    for use_all_accounts in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = mailbox_window(&core).await;
        let pair = Pair::claude(&core, &mut owner, true).await;
        if use_all_accounts {
            all_accounts::works_on_all(&core, &pair.project);
        }
        let (source, _peer, launch) =
            claude_with_an_earlier_mailbox_turn(&core, &mut owner, &pair).await;
        let role = source["role"]["id"].as_str().unwrap();
        assert_eq!(
            all_accounts::person_choice(&core, &source),
            Some(pair.first.id.clone())
        );
        {
            let shared = core.service().store_handle().unwrap();
            let store = shared.lock().unwrap();
            let saved = store.project_account_plan(&pair.project).unwrap();
            assert_eq!(
                saved.mode,
                crate::store::account_plan::AccountPlanMode::Managed
            );
            if use_all_accounts {
                assert_eq!(
                    saved.plan.accounts,
                    Some(crate::store::account_plan::AccountPlanAccounts::All)
                );
            } else {
                assert!(saved.plan.accounts.is_none());
                let listed: Vec<_> = saved
                    .plan
                    .allowed
                    .iter()
                    .map(|entry| &entry.account.account_id)
                    .collect();
                assert_eq!(listed, [&pair.second.id, &pair.first.id]);
            }
            assert!(
                !store
                    .outside_plan(&saved.plan, role, &pair.first.id)
                    .unwrap()
            );
        }
        let (press, queued) = prepare_membership_mailbox_press(
            &core,
            &mut owner,
            &source,
            &pair.project,
            &pair.first,
            &launch.session,
        )
        .await;
        let reply = owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await;
        assert_mail_replacement(&reply, &source);
        let tab = &ok(&reply)["terminal"];
        assert_eq!(tab["accounts"][0]["account_id"], pair.first.id, "{tab}");
        let resumed = last_launch(&core);
        assert_resume(&resumed, &pair.first, &launch);
        assert_replacement_prompt(first_message(&resumed).unwrap());
        assert_eq!(queued_ids(&core, role), queued);
        let _replacement_peer =
            take_late_letters(&core, &mut owner, &source, tab, &resumed, &queued).await;
        assert_live_source(&core, tab, &launch.session);
        assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
        assert_eq!(resumed.input_bytes.load(Ordering::Acquire), 0);
        assert!(matches!(
            core.launches.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
    }
}

// Road 1 of the linked key (ADE-924): the button that reads the letters would stop the running
// source first, so a key with no spending limit is named before anything is stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mailbox_press_on_a_linked_key_with_spending_off_starts_nobody() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) =
        claude_with_an_earlier_mailbox_turn(&core, &mut owner, &pair).await;
    let (press, queued) = prepare_membership_mailbox_press(
        &core,
        &mut owner,
        &source,
        &pair.project,
        &pair.first,
        &launch.session,
    )
    .await;
    key_without_limit::mark_key_without_limit(&core, &pair.first);
    let before = launch.input_bytes.load(Ordering::Acquire);

    let reply = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;

    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["code"], "account_unusable", "{reply}");
    assert_eq!(
        reply["error"]["details"]["reason"], "key_spending_off",
        "the key's own reason comes before the words for a paid account: {reply}"
    );
    assert_eq!(
        reply["error"]["details"]["account_id"], pair.first.id,
        "{reply}"
    );
    expect_no_launch(&core.launches);
    linked_key_roads::assert_no_key_handed_out(&core);
    assert_mailbox_source_preserved(
        &core,
        &mut owner,
        &source,
        &pair.first,
        &launch.session,
        &queued,
    )
    .await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), before);
}

// Road 2 of the linked key (ADE-924): the source is already stopped for its letters when its
// account turns out to be a key with no spending limit. Nobody resumes by itself, the letter
// stays unread, and the person's own Start names the key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_mail_on_a_linked_key_with_spending_off_resumes_nobody_and_names_the_key() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = mailbox_window(&core).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (source, _peer, launch) = silent_claude_pm(&core, &mut owner, &pair, false).await;
    let terminal = &source["terminal"];
    let role = source["role"]["id"].as_str().unwrap();
    let generation = terminal["generation"].as_u64().unwrap();
    assert_home(&launch, &pair.first);
    establish_quiet(&core, terminal);
    let stopped = ReleaseOnDrop::at(STOPPED, terminal);
    let finished = ReleaseOnDrop::at(FINISHED, terminal);
    let queued = queue_ci_notices(&core, &pair.project, role, 1);
    regular_look(&core, terminal, 2);
    stopped.reached(STOPPED).await;
    let ended_at = source_end(&core, terminal);
    assert_no_replacement_record(&core, terminal);
    key_without_limit::mark_key_without_limit(&core, &pair.first);
    drop(stopped);
    finished.reached(FINISHED).await;

    assert_no_replacement_record(&core, terminal);
    assert_no_launch(&core);
    linked_key_roads::assert_no_key_handed_out(&core);
    // The tab keeps the general words for a start that did not happen.
    assert_stopped_mail_work(&mut owner, &source, ended_at, generation, "start").await;
    assert_eq!(queued_ids(&core, role), queued);
    assert_no_offer(&mut owner, &pair.project).await;
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    drop(finished);

    let mut start = stop(&source);
    start["session"] = json!("resume");
    let refused = owner
        .mutation("agent.relaunch", start, Uuid::now_v7())
        .await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "key_spending_off",
        "the person's Start names the key: {refused}"
    );
    assert_eq!(
        refused["error"]["details"]["account_id"], pair.first.id,
        "{refused}"
    );
    expect_no_launch(&core.launches);
    assert_no_replacement_record(&core, terminal);
    assert_eq!(source_end(&core, terminal), ended_at);
    assert_eq!(queued_ids(&core, role), queued);
    linked_key_roads::assert_no_key_handed_out(&core);
}
