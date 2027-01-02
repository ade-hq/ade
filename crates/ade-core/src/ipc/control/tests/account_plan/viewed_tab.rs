//! A worker's hand-in can stop at a turn boundary after someone only viewed its tab.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::OptionalExtension as _;

use crate::wire::tasks::TaskDispatchQueueReason;

use super::{
    super::return_dispatch::{approve_dispatch, dispatch, mutate, settled},
    dispatch_wake::terminal_call,
    paid_sign_in::other_folders::fake_qwen,
    *,
};

// SGR events from the terminal's mouse and keyboard test.
const WHEEL: &[u8] = b"\x1b[<64;2;2M";
const CLICK_DOWN: &[u8] = b"\x1b[<0;2;2M";
const CLICK_UP: &[u8] = b"\x1b[<0;2;2m";
const MOUSE: &[&[u8]] = &[WHEEL, CLICK_DOWN, CLICK_UP];
const NEXT_TASK: &str = "Count the rows again";

struct Worker {
    role: Value,
    launch: Launch,
    hook: Option<Client>,
}

impl Worker {
    fn terminal(&self) -> &Value {
        &self.role["terminal"]
    }

    async fn claude_stop(&mut self) {
        hook(
            self.hook.as_mut().unwrap(),
            &self.role["terminal"],
            "Stop",
            json!({"session_id":self.launch.session,"hook_event_name":"Stop"}),
        )
        .await;
    }

    async fn end_turn(
        &mut self,
        owner: &mut Client,
        client: AccountClient,
        core: &Core,
        stop_free: bool,
    ) -> bool {
        let idle = match client {
            AccountClient::ClaudeCode => {
                self.claude_stop().await;
                self.confirm_claude_idle(core, stop_free).await
            }
            AccountClient::Codex => {
                let report = codex_notify(owner, self.terminal(), &self.launch.session).await;
                report["met"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|met| met["condition"] == "turn_ended")
            }
            AccountClient::QwenCode => {
                self.qwen_report(core, "Stop", qwen_turn(&self.launch.session));
                adapter(core, self.terminal()).unwrap_or_default()["binding"]["state"]
                    == "waiting_input"
            }
            _ => unreachable!(),
        };
        let closed = ended(core, self.terminal());
        println!("{client:?} idle_confirmed={idle} already_ended={closed}");
        assert!(
            idle || closed,
            "the client's end of the turn must be observed"
        );
        idle
    }

    async fn confirm_claude_idle(&mut self, core: &Core, stop_free: bool) -> bool {
        let terminal = &self.role["terminal"];
        let id = terminal["id"].as_str().unwrap();
        // Claude rejects idle notifications within five seconds of a write.
        let service = core.service();
        wait("Claude's input guard to elapse", || {
            service
                .pty
                .test_prompt_last_write(id)
                .is_none_or(|last| now().saturating_sub(last) >= 5_000)
                .then_some(())
        })
        .await;
        if stop_free {
            self.idle_before_stop().await;
            let terminal = self.terminal();
            // The ordinary stop clears idle before committing the generation's end.
            return wait("the client's end of the turn to be observed", || {
                let (idle, closed): (bool, bool) = core
                    .db()
                    .query_row(
                        "SELECT json_type(launch, '$.adapter.binding.idle_confirmed_at') IS 'text',
                                end_reason IS 'closed'
                         FROM generations WHERE terminal_id = ?1 AND n = ?2",
                        rusqlite::params![terminal["id"].as_str(), terminal["generation"].as_i64()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap();
                (idle || closed).then_some(idle)
            })
            .await;
        }
        self.claude_idle_report().await;
        adapter(core, self.terminal()).unwrap_or_default()["binding"]["idle_confirmed_at"]
            .is_string()
    }

    // This idle report can let the pending stop finish. Revocation
    // precedes the store write. The bounded check below still requires generation 1 closed.
    async fn idle_before_stop(&mut self) {
        use crate::ipc::{Carrier, Local};

        let peer = self.hook.as_mut().unwrap();
        report_idle(peer, &self.role["terminal"], &self.launch).await;
        peer.id += 1;
        let request = json!({"t":"req","id":peer.id,"op":"core.status","args":{}});
        let sent = Local::new(&mut peer.stream)
            .send(&request.to_string())
            .await;
        let reply = peer.read().await;
        if reply["t"] == "bye" {
            assert_eq!(reply["code"], "capability_revoked", "{reply}");
            if let Err(error) = sent {
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            }
        } else {
            sent.unwrap();
            assert_eq!(reply["t"], "res", "{reply}");
            assert_eq!(reply["id"], peer.id, "{reply}");
            reason(&reply, "capability_required");
        }
    }

    async fn claude_idle_report(&mut self) {
        let peer = self.hook.as_mut().unwrap();
        report_idle(peer, &self.role["terminal"], &self.launch).await;
        reason(
            &peer.req("core.status", json!({})).await,
            "capability_required",
        );
    }

    fn qwen_report(&self, core: &Core, event: &str, mut payload: Value) {
        payload["session_id"] = json!(self.launch.session);
        payload["hook_event_name"] = json!(event);
        let report = serde_json::from_value(json!({
            "terminal_id":self.terminal()["id"],"generation":self.terminal()["generation"],
            "source":"qwen_hook","event":event,"payload_bytes":payload.to_string().len(),
            "payload":payload,"truncated":false,
        }))
        .unwrap();
        let service = core.service();
        service.pty.adapter_report(&service, &report, None);
    }
}

fn qwen_turn(session: &str) -> Value {
    json!({"prompt_id":format!("{session}########1"),"background_tasks":[],"crons":[]})
}

async fn open_worker(
    core: &Core,
    owner: &mut Client,
    project: &str,
    claude: &str,
    client: AccountClient,
) -> (Worker, Option<mpsc::Receiver<Launch>>) {
    match client {
        AccountClient::ClaudeCode => {
            let (role, launch) = core
                .launch(owner, project, claude, "worker", "worker")
                .await;
            let hook = verified_claude(core, &role["terminal"], &launch, false).await;
            (
                Worker {
                    role,
                    launch,
                    hook: Some(hook),
                },
                None,
            )
        }
        AccountClient::Codex => {
            let launches = fake_codex(core);
            let account = Account::create_codex(owner, "codex-worker").await;
            account.catalogue(&["gpt-6.2-sol"]);
            let role = start_codex(owner, project, &account, "worker").await;
            let launch = launches
                .recv_timeout(BOUND)
                .expect("the Codex worker starts");
            write_codex_rollout(&account, &launch);
            prove_codex(core, &role["terminal"], &launch, false).await;
            (
                Worker {
                    role,
                    launch,
                    hook: None,
                },
                Some(launches),
            )
        }
        AccountClient::QwenCode => {
            let launches = fake_qwen(core);
            let account = Account::in_the_default_folder(core, owner, client).await;
            let role = mutate(
                owner,
                "agent.start",
                json!({"project_id":project,"client":client,"account_id":account.id,
                    "role":{"key":"worker","title":"Worker"},"cwd":{"kind":"project"},
                    "control":{"set":"worker"},"prompt":"Fixture brief"}),
            )
            .await;
            let launch = launches
                .recv_timeout(BOUND)
                .expect("the Qwen worker starts");
            let folder = account.home.join("projects/-fixture/chats");
            fs::create_dir_all(&folder).unwrap();
            let record = folder.join(format!("{}.jsonl", launch.session));
            let line = json!({"uuid":Uuid::now_v7(),"sessionId":launch.session,"type":"user",
                "timestamp":timestamp(now()),"message":{"role":"user","parts":[{"text":"Fixture brief"}]}});
            fs::write(&record, format!("{line}\n")).unwrap();
            let worker = Worker {
                role,
                launch,
                hook: None,
            };
            worker.qwen_report(
                core,
                "SessionStart",
                json!({"source":"startup","transcript_path":record}),
            );
            (worker, Some(launches))
        }
        _ => unreachable!(),
    }
}

async fn visit_tab(core: &Core, terminal: &Value, chunks: &[&[u8]]) {
    let mut window = core.owner().await;
    let attached = terminal_call(
        &mut window,
        "terminal.attach",
        json!({"terminal_id":terminal["id"],"mode":"control"}),
    )
    .await;
    for chunk in chunks {
        let result = terminal_call(
            &mut window,
            "terminal.input",
            json!({"stream":attached["stream"],"expect_generation":terminal["generation"],
                "data":STANDARD.encode(chunk)}),
        )
        .await;
        assert_eq!(result["written"], chunk.len());
    }
    terminal_call(
        &mut window,
        "terminal.detach",
        json!({"stream":attached["stream"]}),
    )
    .await;
}

fn pending(core: &Core, terminal: &Value) -> Option<i64> {
    core.db()
        .query_row(
            "SELECT owner_input FROM task_return_stops WHERE terminal_id = ?1 AND generation = 1",
            [terminal["id"].as_str()],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
}

fn ended(core: &Core, terminal: &Value) -> bool {
    core.db()
        .query_row(
            "SELECT end_reason = 'closed' FROM generations WHERE terminal_id = ?1 AND n = 1",
            [terminal["id"].as_str()],
            |row| row.get::<_, Option<bool>>(0),
        )
        .unwrap()
        .unwrap_or(false)
}

enum AfterInput {
    Stops,
    Waits,
    ReportPrompt(&'static str),
    DismissQuestion,
    InputBeforeIdle(&'static [&'static [u8]]),
    DraftWarning,
    LaterPersonStop,
    InterruptWarning,
    LateInput {
        chunks: &'static [&'static [u8]],
        warn: bool,
    },
}

async fn returned_worker(client: AccountClient, chunks: &[&[u8]], after: AfterInput) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = core.account(&mut owner).await;
    let (_, pm) = core.launch(&mut owner, &project, &claude, "pm", "pm").await;
    let (lead_role, lead) = core
        .launch(&mut owner, &project, &claude, "lead", "lead")
        .await;
    let (mut pm, _) = core.capability(&pm).await;
    let (mut lead, _) = core.capability(&lead).await;
    let (mut worker, launches) = open_worker(&core, &mut owner, &project, &claude, client).await;
    let terminal = worker.terminal().clone();
    wait("the worker has a resumable session", || {
        (adapter(&core, &terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;

    let task = mutate(
        &mut pm,
        "task.create",
        json!({"project_id":project,"kind":"research","title":"Count the rows"}),
    )
    .await;
    let task_key = task["task"]["key"].as_str().unwrap();
    let expected_notice =
        format!("Task {task_key} has been waiting for more than two minutes for “worker” to stop.");
    let task = task["task"]["id"].clone();
    mutate(
        &mut pm,
        "task.dispatch",
        dispatch(&task, &lead_role, "lead", "Coordinate the count"),
    )
    .await;
    mutate(
        &mut lead,
        "task.dispatch",
        dispatch(&task, &worker.role, "work", "Count the rows"),
    )
    .await;
    if matches!(after, AfterInput::DismissQuestion) {
        hook(
            worker.hook.as_mut().unwrap(),
            &terminal,
            "PermissionRequest",
            json!({"hook_event_name":"PermissionRequest","session_id":worker.launch.session,
                "tool_name":crate::agents::managed::QUESTION_TOOL}),
        )
        .await;
        wait("the worker's open question", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "waiting_approval").then_some(())
        })
        .await;
    }
    visit_tab(&core, &terminal, chunks).await;
    if chunks == [b"\x1b".as_slice()] {
        let service = core.service();
        assert!(
            service
                .pty
                .test_prompt_last_write(terminal["id"].as_str().unwrap())
                .is_some(),
            "a standalone Escape must count as activity immediately"
        );
        let tabs = owner
            .req("terminal.list", json!({"project_id":project}))
            .await;
        let tab = ok(&tabs)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == terminal["id"])
            .expect("the worker's tab");
        assert!(tab["unsent_line"].is_null(), "Escape does not add a draft");
    }
    if matches!(after, AfterInput::DismissQuestion) {
        let peer = worker.hook.as_mut().unwrap();
        hook(
            peer,
            &terminal,
            "Interrupt",
            json!({"hook_event_name":"Interrupt","session_id":worker.launch.session,
                "source":"user","reason":"interrupt","via":"terminal"}),
        )
        .await;
        wait("Escape dismisses the question", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "waiting_input").then_some(())
        })
        .await;
        hook(
            peer,
            &terminal,
            "UserPromptSubmit",
            json!({"hook_event_name":"UserPromptSubmit","session_id":worker.launch.session,
                "prompt":"Continue the count"}),
        )
        .await;
    }
    if matches!(after, AfterInput::InterruptWarning) {
        hook(
            worker.hook.as_mut().unwrap(),
            &terminal,
            "UserPromptSubmit",
            json!({"hook_event_name":"UserPromptSubmit","session_id":worker.launch.session,
                "prompt":"Count the rows"}),
        )
        .await;
        wait("the worker's turn before hand-in", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "running").then_some(())
        })
        .await;
    }
    let (mut assigned, _) = core.capability(&worker.launch).await;
    mutate(
        &mut assigned,
        "task.return",
        json!({"task_id":task,"result":"ready","summary":"Ready","report":"Two rows"}),
    )
    .await;
    assert!(
        pending(&core, &terminal).is_some(),
        "the hand-in armed a stop"
    );

    let op_id = Uuid::now_v7();
    let queued = lead
        .mutation(
            "task.dispatch",
            dispatch(&task, &worker.role, "work", NEXT_TASK),
            op_id,
        )
        .await;
    assert_eq!(ok(&queued)["queued_dispatch"]["reason"], "author_running");
    if let AfterInput::ReportPrompt(text) = after {
        hook(
            worker.hook.as_mut().unwrap(),
            &terminal,
            "UserPromptSubmit",
            json!({"hook_event_name":"UserPromptSubmit","session_id":worker.launch.session,"prompt":text}),
        )
        .await;
    }
    let warning = match after {
        AfterInput::LateInput { warn: true, .. } | AfterInput::InputBeforeIdle(_) => {
            Some("one notice for the queued task held by the stale Claude idle report")
        }
        AfterInput::DraftWarning => Some("one notice for the queued task held by a draft"),
        AfterInput::InterruptWarning => {
            Some("one notice for the queued task held by an interrupted turn")
        }
        _ => None,
    };
    let service = core.service();
    let id = terminal["id"].as_str().unwrap();
    if warning.is_some()
        || matches!(
            after,
            AfterInput::LateInput { .. } | AfterInput::LaterPersonStop
        )
    {
        ok(&owner
            .req("settings.set", json!({"id":"language","value":"en"}))
            .await);
        service.notifications.test_capture(&service);
    }
    let mut idle = match after {
        AfterInput::LateInput { chunks, .. } => {
            let watcher = service.clone();
            let id = id.to_owned();
            let (held, wait_held) = tokio::sync::oneshot::channel();
            let (release, wait_release) = tokio::sync::oneshot::channel();
            let fence = tokio::spawn(async move {
                watcher
                    .pty
                    .test_hold_return_input(&id, held, wait_release)
                    .await;
            });
            tokio::time::timeout(BOUND, wait_held)
                .await
                .unwrap()
                .unwrap();
            assert!(worker.end_turn(&mut owner, client, &core, false).await);
            visit_tab(&core, &terminal, chunks).await;
            release.send(()).unwrap();
            fence.await.unwrap();
            true
        }
        AfterInput::InputBeforeIdle(chunks) => {
            worker.claude_stop().await;
            wait("the Claude turn ends before the tab input", || {
                let adapter = adapter(&core, &terminal)?;
                (adapter["binding"]["state"] == "waiting_input"
                    && adapter["turn"]["end"]["outcome"] == "done")
                    .then_some(())
            })
            .await;
            visit_tab(&core, &terminal, chunks).await;
            worker.claude_idle_report().await;
            assert!(
                adapter(&core, &terminal).unwrap()["binding"]["idle_confirmed_at"].is_null(),
                "the idle report must arrive inside Claude's input guard"
            );
            false
        }
        AfterInput::InterruptWarning => {
            assert_eq!(
                adapter(&core, &terminal).unwrap()["binding"]["state"],
                "running"
            );
            visit_tab(&core, &terminal, &[b"\x1b"]).await;
            hook(
                worker.hook.as_mut().unwrap(),
                &terminal,
                "Interrupt",
                json!({"hook_event_name":"Interrupt","session_id":worker.launch.session,
                    "source":"user","reason":"interrupt","via":"terminal"}),
            )
            .await;
            wait("the turn interrupted after hand-in", || {
                let adapter = adapter(&core, &terminal)?;
                (adapter["binding"]["state"] == "waiting_input"
                    && adapter["turn"]["end"]["outcome"] == "interrupted")
                    .then_some(())
            })
            .await;
            false
        }
        _ => {
            let stop_free = matches!(
                after,
                AfterInput::Stops | AfterInput::DismissQuestion | AfterInput::ReportPrompt(_)
            );
            worker.end_turn(&mut owner, client, &core, stop_free).await
        }
    };
    let launches = launches.as_ref().unwrap_or(&core.launches);
    let holds = matches!(
        after,
        AfterInput::Waits | AfterInput::DraftWarning | AfterInput::InterruptWarning
    );
    if holds || warning.is_some() {
        assert_eq!(
            adapter(&core, &terminal).unwrap()["binding"]["state"],
            "waiting_input"
        );
        if matches!(after, AfterInput::Waits | AfterInput::DraftWarning) {
            assert!(
                idle,
                "the draft must be tested at a confirmed idle boundary"
            );
        }
        let blocked = !service.pty.test_retry_return_stop(&service, id);
        if matches!(after, AfterInput::LateInput { warn: true, .. }) {
            assert!(blocked, "a click or Escape requires a new idle report");
        } else {
            assert!(blocked, "the pending input must hold the stop");
        }
        assert!(terminal_generation(&core, &terminal, 1).is_some());
        assert!(pending(&core, &terminal).is_some());
        assert!(launches.try_recv().is_err());
    }
    if matches!(after, AfterInput::LaterPersonStop) {
        assert!(idle, "the draft must be at a confirmed idle boundary");
        let op_id = op_id.to_string();
        let shared = service.store_handle().unwrap();
        let mut snapshot = shared
            .lock()
            .unwrap()
            .queued_dispatch(&op_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            snapshot.view.reason,
            Some(TaskDispatchQueueReason::AuthorRunning)
        );
        assert!(snapshot.idle_input.is_none());
        // Age the watcher's snapshot without making the background queue warn before Stop.
        snapshot.view.created_at = timestamp(now() - 120_001);

        let stopped = mutate(
            &mut owner,
            "agent.stop",
            json!({"role_id":worker.role["role"]["id"],"expect_generation":terminal["generation"]}),
        )
        .await;
        assert_eq!(stopped["outcome"], "pending");
        assert_eq!(stopped["terminal"]["state"], "running");
        assert_eq!(stopped["terminal"]["unsent_line"], true);
        assert_eq!(stopped["terminal"]["return_stop_pending"], true);
        let held = shared
            .lock()
            .unwrap()
            .queued_dispatch(&op_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            held.view.reason,
            Some(TaskDispatchQueueReason::StoppedByPerson)
        );
        assert_eq!(held.target_generation, snapshot.target_generation);
        assert_eq!(held.idle_input, snapshot.idle_input);

        service.pty.test_warn_return_stop(&service, &snapshot);
        let notices: i64 = core
            .db()
            .query_row(
                "SELECT count(*) FROM messages WHERE to_role_id = ?1
                AND json_extract(notice, '$.queued_dispatch_id') = ?2
                AND json_extract(notice, '$.event') = 'worker_warning'
                AND json_extract(notice, '$.result') = 'return_stop_wait'",
                params![lead_role["role"]["id"].as_str(), op_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            notices, 0,
            "a later personal stop suppresses the dispatcher warning"
        );
        assert!(
            service
                .notifications
                .test_shown()
                .iter()
                .all(|notice| notice != &expected_notice),
            "a later personal stop suppresses the desktop warning"
        );
        return;
    }
    if let Some(expected) = warning {
        let shown = || {
            service
                .notifications
                .test_shown()
                .into_iter()
                .filter(|notice| notice == &expected_notice)
                .count()
        };
        assert_eq!(shown(), 0, "the newly queued dispatch must not notify");
        core.db()
            .execute(
                "UPDATE task_dispatch_queue SET created_at = ?1 WHERE op_id = ?2",
                params![now() - 120_001, op_id.to_string()],
            )
            .unwrap();
        wait(expected, || (shown() > 0).then_some(())).await;
        let notice = service
            .notifications
            .test_desktop_notices()
            .into_iter()
            .find(|notice| notice.text == expected_notice)
            .expect("the notice opens the worker's tab");
        assert_eq!(
            notice.address,
            Some(crate::remote::terminal_address(id, &project))
        );
        assert!(
            !ended(&core, &terminal),
            "the warning leaves the worker running"
        );
        service
            .pty
            .test_repeat_return_stop_warning(&service, &op_id.to_string());
        if !holds {
            idle = worker.confirm_claude_idle(&core, true).await;
        }
        let notices: i64 = core
            .db()
            .query_row(
                "SELECT count(*) FROM messages WHERE to_role_id = ?1
                AND json_extract(notice, '$.queued_dispatch_id') = ?2
                AND json_extract(notice, '$.event') = 'worker_warning'
                AND json_extract(notice, '$.result') = 'return_stop_wait'",
                params![lead_role["role"]["id"].as_str(), op_id.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(notices, 1, "the lead hears it once");
        assert_eq!(shown(), 1, "the owner hears it once");
    }
    if holds {
        return;
    }

    let stop = tokio::time::timeout(BOUND, async {
        while !ended(&core, &terminal) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        stop.is_ok(),
        "the idle worker must stop after the hand-in: pending={}, adapter_state={}, idle_confirmed={}",
        pending(&core, &terminal).is_some(),
        adapter(&core, &terminal).unwrap_or_default()["binding"]["state"],
        idle,
    );
    // The record belongs to generation 1 and is retained. The stopped tab has no active stop.
    let stopped = owner
        .req("terminal.list", json!({"project_id":project}))
        .await;
    let stopped = ok(&stopped)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal["id"])
        .expect("the stopped worker's tab");
    assert_eq!(stopped["state"], "exited", "{stopped}");
    assert!(
        stopped["return_stop_pending"].is_null(),
        "the stopped tab must clear its pending stop"
    );
    let approval = if client == AccountClient::ClaudeCode {
        true
    } else {
        wait(
            "the queued dispatch requests approval or is admitted",
            || {
                let (state, reason): (String, Option<String>) = core
                    .db()
                    .query_row(
                        "SELECT state, reason FROM task_dispatch_queue WHERE op_id = ?1",
                        [op_id.to_string()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap();
                match (state.as_str(), reason.as_deref()) {
                    ("queued", Some("approval_pending")) => Some(true),
                    ("queued", Some("author_running")) => None,
                    ("admitted", _) => Some(false),
                    _ => panic!("unexpected queued dispatch state: {state}, {reason:?}"),
                }
            },
        )
        .await
    };
    if approval {
        approve_dispatch(&mut owner, &project, &task, &lead_role["role"]["id"]).await;
    }
    let resumed = launches
        .recv_timeout(BOUND)
        .expect("the queued task starts");
    assert_eq!(resumed.session, worker.launch.session);
    assert_ne!(resumed.pid, worker.launch.pid);
    let (_, welcome) = core.capability(&resumed).await;
    assert_eq!(welcome["principal"]["generation"], 2);
    settled(&mut owner, &task, op_id, "admitted").await;
    if matches!(after, AfterInput::LateInput { warn: false, .. }) {
        assert!(
            core.service()
                .notifications
                .test_shown()
                .iter()
                .all(|notice| notice != &expected_notice)
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewed_claude_tab_does_not_hold_the_workers_stop() {
    returned_worker(AccountClient::ClaudeCode, MOUSE, AfterInput::Stops).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewed_codex_tab_does_not_hold_the_workers_stop() {
    returned_worker(AccountClient::Codex, MOUSE, AfterInput::Stops).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_viewed_qwen_tab_does_not_hold_the_workers_stop() {
    returned_worker(AccountClient::QwenCode, MOUSE, AfterInput::Stops).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_without_input_does_not_hold_the_workers_stop() {
    for client in [
        AccountClient::ClaudeCode,
        AccountClient::Codex,
        AccountClient::QwenCode,
    ] {
        returned_worker(client, &[], AfterInput::Stops).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn focus_and_terminal_replies_do_not_hold_the_workers_stop() {
    // The page filters focus and suppresses its device replies. These bytes exercise
    // the core's receiving boundary using the focus and reply shapes in the terminal.
    let reports: &[&[u8]] = &[b"\x1b[I", b"\x1b[O", b"\x1b[1;1R", b"\x1b[?1;2c"];
    returned_worker(AccountClient::ClaudeCode, reports, AfterInput::Stops).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partial_mouse_report_holds_the_workers_stop() {
    // The page sends a control write whole. A different sender's partial report is ambiguous.
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"\x1b[<64;", b"2;2M"],
        AfterInput::Waits,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_standalone_escape_does_not_hold_the_workers_stop() {
    returned_worker(AccountClient::ClaudeCode, &[b"\x1b"], AfterInput::Stops).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn escape_dismisses_a_question_and_the_workers_stop_goes() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"\x1b"],
        AfterInput::DismissQuestion,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn alt_left_bracket_holds_the_workers_stop() {
    returned_worker(AccountClient::ClaudeCode, &[b"\x1b["], AfterInput::Waits).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_click_after_the_last_claude_idle_report_warns_once() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[],
        AfterInput::LateInput {
            chunks: &[b"\x1b[<0;2;2M", b"\x1b[<0;2;2m"],
            warn: true,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn escape_after_the_last_claude_idle_report_warns_once() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[],
        AfterInput::LateInput {
            chunks: &[b"\x1b"],
            warn: true,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn focus_and_wheel_after_the_last_claude_idle_report_allow_the_stop() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[],
        AfterInput::LateInput {
            chunks: &[b"\x1b[I", WHEEL, b"\x1b[O"],
            warn: false,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_click_just_before_claude_reports_idle_warns_once() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[],
        AfterInput::InputBeforeIdle(&[CLICK_DOWN, CLICK_UP]),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn escape_just_before_claude_reports_idle_warns_once() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[],
        AfterInput::InputBeforeIdle(&[b"\x1b"]),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_draft_holding_the_stop_warns_once() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"draft"],
        AfterInput::DraftWarning,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_personal_stop_suppresses_the_queued_return_stop_warning() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"draft"],
        AfterInput::LaterPersonStop,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_qwen_draft_holding_the_stop_warns_once() {
    returned_worker(
        AccountClient::QwenCode,
        &[b"draft"],
        AfterInput::DraftWarning,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupt_after_claude_hands_in_warns_once() {
    returned_worker(AccountClient::ClaudeCode, &[], AfterInput::InterruptWarning).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_in_the_tab_holds_the_workers_stop() {
    returned_worker(AccountClient::ClaudeCode, &[b"x"], AfterInput::Waits).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pasted_input_holds_the_workers_stop() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"\x1b[200~draft text\x1b[201~"],
        AfterInput::Waits,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_arrow_in_a_draft_holds_the_workers_stop() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"draft", b"\x1b[D"],
        AfterInput::Waits,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_sent_without_a_client_report_holds_the_workers_stop() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"next turn\r"],
        AfterInput::Waits,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_and_key_in_one_chunk_hold_the_workers_stop() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"\x1b[<64;2;2Mx"],
        AfterInput::Waits,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_terminal_reply_does_not_undo_claudes_idle_report() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = core.account(&mut owner).await;
    let (role, launch) = core
        .launch(&mut owner, &project, &account, "worker", "worker")
        .await;
    let terminal = &role["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    hook(
        &mut peer,
        terminal,
        "Stop",
        json!({"hook_event_name":"Stop","session_id":launch.session}),
    )
    .await;
    idle(&core, &mut peer, terminal, &launch).await;
    let rest = json!({"watch":[{"terminal_id":terminal["id"],"generation":terminal["generation"]}],
        "until":["at_rest"],"wait_ms":0});
    let before = owner.req("terminal.wait", rest.clone()).await;
    assert_eq!(ok(&before)["tabs"][0]["at_rest"], true, "{before}");
    visit_tab(&core, terminal, &[b"\x1b[1;1R"]).await;
    let after = owner.req("terminal.wait", rest).await;
    assert_eq!(
        ok(&after)["tabs"][0]["at_rest"],
        true,
        "a terminal reply must leave the idle report in force: {after}",
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_between_a_submission_and_its_hook_keeps_the_prompt_proof() {
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"Follow up\r", WHEEL],
        AfterInput::ReportPrompt("Follow up"),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_modified_function_key_that_looks_like_a_cursor_reply_holds_the_stop() {
    // The pinned xterm emits this sequence for Shift+F3 as well as for a cursor at row 1, column 2.
    returned_worker(
        AccountClient::ClaudeCode,
        &[b"\x1b[1;2R"],
        AfterInput::Waits,
    )
    .await;
}
