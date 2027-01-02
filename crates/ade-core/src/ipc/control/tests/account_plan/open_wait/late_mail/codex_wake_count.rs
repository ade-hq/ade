use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::io::Write as _;

const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";
const ENTER: &[u8] = b"\r";
const LEFT_CLICK: &[u8] = b"\x1b[<0;2;2M";
const MESSAGE: &str = "Check the build.";

struct Codex {
    core: Core,
    owner: Client,
    window: Client,
    project: String,
    account: Account,
    source: Value,
    launch: Launch,
    launches: mpsc::Receiver<Launch>,
    stream: Value,
    rollout: PathBuf,
}

impl Codex {
    async fn start(seat: &str) -> Self {
        Self::start_with_permission(seat, "default").await
    }

    async fn start_with_permission(seat: &str, permission: &str) -> Self {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex(&core);
        Self::start_with(core, launches, seat, permission).await
    }

    async fn start_with(
        core: Core,
        launches: mpsc::Receiver<Launch>,
        seat: &str,
        permission: &str,
    ) -> Self {
        core.service().pty.test_park_periodic_gate_checks();
        core.service().pty.test_queue_turn_gates();
        let mut owner = mailbox_window(&core).await;
        let project = core.project("team");
        let account = Account::create_codex(&mut owner, "codex").await;
        account.catalogue(&["gpt-6.2-sol"]);
        super::super::super::paid_sign_in::trust_hooks(&core, &account);
        plan(&core, &project, &[(&account, None)], &[], false);
        account.reading(&core, 20, now() + FIVE_HOURS);
        let started = owner
            .mutation(
                "agent.start",
                json!({"project_id":project,"role":{"key":seat,"title":seat},"client":"codex",
                    "account_id":account.id,"model":"gpt-6.2-sol","effort":"high",
                    "cwd":{"kind":"project"},"control":{"set":seat},
                    "profile":{"permission":permission}}),
                Uuid::now_v7(),
            )
            .await;
        let source = ok(&started).clone();
        let terminal = &source["terminal"];
        let launch = launches
            .recv_timeout(BOUND)
            .expect("the fixture Codex starts");
        write_codex_rollout(&account, &launch);
        prove_codex(&core, terminal, &launch, false).await;
        let idle = codex_wait(&mut owner, terminal, json!(["turn_ended"])).await;
        assert_eq!(idle["tabs"][0]["agent_state"], "waiting_input");
        let mut window = core.owner().await;
        let attached = terminal_call(
            &mut window,
            "terminal.attach",
            json!({"terminal_id":terminal["id"],"mode":"control"}),
        )
        .await;
        let rollout = account.home.join(format!(
            "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
            launch.session
        ));
        Self {
            core,
            owner,
            window,
            project,
            account,
            source,
            launch,
            launches,
            stream: attached["stream"].clone(),
            rollout,
        }
    }

    fn terminal(&self) -> &Value {
        &self.source["terminal"]
    }

    fn role(&self) -> &str {
        self.source["role"]["id"].as_str().unwrap()
    }

    async fn keys(&mut self, keys: &[&[u8]]) {
        let generation = self.terminal()["generation"].clone();
        for bytes in keys {
            let written = terminal_call(
                &mut self.window,
                "terminal.input",
                json!({"stream":self.stream,"expect_generation":generation,"data":STANDARD.encode(bytes)}),
            )
            .await;
            assert_eq!(written["written"], bytes.len());
        }
    }

    async fn model_menu(&mut self) {
        self.keys(&[b"/model", ENTER, DOWN, ENTER]).await;
    }

    async fn resume_silently(&mut self, window_restore: bool) -> i64 {
        self.message("seed-before-restart", MESSAGE).await;
        assert!(queued_ids(&self.core, self.role()).is_empty());
        let session = self.launch.session.clone();
        if window_restore {
            let reply = self
                .owner
                .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
                .await;
            assert_eq!(ok(&reply)["failures"], json!([]));
            assert_eq!(
                ok(&reply)["stopped"][0]["role_id"],
                self.source["role"]["id"]
            );
            self.core.restart_with(|service| {
                service.pty.test_park_periodic_gate_checks();
                service.pty.test_queue_turn_gates();
            });
            self.owner = mailbox_window(&self.core).await;
        } else {
            ok(&self
                .owner
                .mutation("agent.stop", stop(&self.source), Uuid::now_v7())
                .await);
            source_end(&self.core, self.terminal());
            let mut args = stop(&self.source);
            args["session"] = json!("resume");
            ok(&self
                .owner
                .mutation("agent.relaunch", args, Uuid::now_v7())
                .await);
        }
        self.launch = self
            .launches
            .recv_timeout(BOUND)
            .expect("the silent successor starts");
        assert_eq!(self.launch.session, session);
        assert!(
            self.launch
                .args
                .windows(2)
                .any(|pair| { pair[0] == "resume" && pair[1] == session })
        );
        assert_eq!(first_message(&self.launch), None);
        let terminal = wait("the silent successor is installed", || {
            terminal_generation(&self.core, self.terminal(), 2)
        })
        .await;
        self.source["terminal"] = terminal;
        let pending = adapter(&self.core, self.terminal()).unwrap();
        assert_eq!(pending["binding"]["session"]["verification"], "pending");
        assert_eq!(pending["binding"]["session"]["id"], session);
        if window_restore {
            assert_eq!(pending["brought_back"], true);
        }
        assert!(pending["turn"]["end"].is_null());
        assert!(pending["last_prompt_submit"].is_null());
        crate::wire::accounts::parse_limit_timestamp(
            pending["binding"]["state_since"].as_str().unwrap(),
        )
        .unwrap()
    }

    async fn attach_to_silent_resume(&mut self) {
        self.window = self.core.owner().await;
        let terminal_id = self.terminal()["id"].clone();
        let attached = terminal_call(
            &mut self.window,
            "terminal.attach",
            json!({"terminal_id":terminal_id,"mode":"control"}),
        )
        .await;
        self.stream = attached["stream"].clone();
    }

    fn look_at(&self, at: i64) {
        let service = self.core.service();
        service
            .pty
            .test_look_for_wait(&service, self.terminal()["id"].as_str().unwrap(), at);
    }

    async fn reads_after_silent_wake(&self, scene: &str, letters: &[String]) {
        let (tab, resumed) = self.await_wake(scene, letters.len() as u64, 3).await;
        source_end(&self.core, self.terminal());
        let prompt = crate::agents::open_wait::read_mail(letters.len() as u64);
        assert_eq!(first_message(&resumed).unwrap().matches(&prompt).count(), 1);
        prove_codex(&self.core, &tab, &resumed, true).await;
        let (mut recipient, _) = self.core.capability(&resumed).await;
        for (index, id) in letters.iter().enumerate() {
            let read = recipient.req("mail.inbox", json!({"limit":1})).await;
            assert_eq!(ok(&read)["messages"][0]["id"], id.as_str(), "{read}");
            wait("delivery preserves the remaining queue order", || {
                (queued_ids(&self.core, self.role()) == letters[index + 1..]).then_some(())
            })
            .await;
        }
        ok(&recipient
            .req("mail.ack", json!({"message_ids":letters}))
            .await);
        expect_no_launch(&self.launches);
        assert_live_source(&self.core, &tab, &resumed.session);
    }

    async fn record(&self, turn: &str, event: &str) -> i64 {
        let after = now();
        let at = wait(
            "the rollout record follows the last input or record",
            || {
                let at = now();
                (at > after).then_some(at)
            },
        )
        .await;
        let row = json!({"type":"event_msg","timestamp":timestamp(at),
            "payload":{"type":event,"turn_id":turn}});
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&self.rollout)
            .unwrap();
        writeln!(file, "{row}").unwrap();
        at
    }

    async fn begin(&self, turn: &str) {
        self.record(turn, "task_started").await;
        wait("the running Codex turn", || {
            (adapter(&self.core, self.terminal())?["binding"]["state"] == "running").then_some(())
        })
        .await;
    }

    async fn notify_completion(&mut self, turn: &str, message: &str) -> i64 {
        let at = self.record(turn, "task_complete").await;
        let terminal = self.terminal().clone();
        let payload = json!({"type":"agent-turn-complete","thread-id":self.launch.session,
            "turn-id":turn,"input-messages":[message]});
        self.owner
            .send(&json!({"t":"ntf","op":"adapter.report","args":{
                "terminal_id":terminal["id"],"generation":terminal["generation"],
                "source":"codex_notify","event":null,"payload":payload,
                "truncated":false,"payload_bytes":payload.to_string().len(),
            }}))
            .await;
        at
    }

    async fn finish(&mut self, turn: &str, message: &str) {
        let ended_at = self.notify_completion(turn, message).await;
        wait("the rollout has put Codex back in waiting_input", || {
            let state = adapter(&self.core, self.terminal())?;
            (state["binding"]["state"] == "waiting_input" && state["turn"]["end"]["at"] == ended_at)
                .then_some(())
        })
        .await;
        self.assert_finished(ended_at).await;
    }

    async fn assert_finished(&mut self, ended_at: i64) {
        let terminal = self.terminal().clone();
        // The same connection handles the notification before answering terminal.wait.
        let idle = codex_wait(&mut self.owner, &terminal, json!(["turn_ended"])).await;
        assert_eq!(idle["tabs"][0]["agent_state"], "waiting_input");
        assert_eq!(idle["met"][0]["condition"], "turn_ended");
        wait(
            "the normal Codex end is recorded with no child work",
            || {
                let state = adapter(&self.core, &terminal)?;
                let end = &state["turn"]["end"];
                (end["at"] == ended_at && end["outcome"] == "done" && end["processes"] == "nothing")
                    .then_some(())
            },
        )
        .await;
    }

    async fn message(&mut self, turn: &str, text: &str) {
        self.keys(&[text.as_bytes(), ENTER]).await;
        self.begin(turn).await;
        self.finish(turn, text).await;
    }

    fn deliver(&self, count: usize) -> Vec<String> {
        let letters = queue_ci_notices(&self.core, &self.project, self.role(), count);
        establish_quiet(&self.core, self.terminal());
        regular_look(&self.core, self.terminal(), 2);
        letters
    }

    async fn wakes_once(&mut self, scene: &str) {
        self.deliver(2);
        self.await_wake(scene, 2, 2).await;
        expect_no_launch(&self.launches);
    }

    async fn await_wake(&self, scene: &str, count: u64, generation: u64) -> (Value, Launch) {
        let resumed = self.launches.recv_timeout(BOUND).unwrap_or_else(|error| {
            panic!(
                "{scene}: {count} late mail notice(s) must resume idle standing Codex once: {error}"
            )
        });
        assert_eq!(resumed.session, self.launch.session);
        assert!(
            resumed
                .args
                .windows(2)
                .any(|pair| { pair[0] == "resume" && pair[1] == self.launch.session }),
            "the wake must resume the original Codex conversation"
        );
        assert_eq!(
            resumed.env.get(OsStr::new("CODEX_HOME")),
            Some(self.account.home.as_os_str())
        );
        assert!(
            resumed
                .args
                .iter()
                .any(|arg| arg.contains(&crate::agents::open_wait::read_mail(count))),
            "the resume prompt must include the unread letter count ({count})"
        );
        let tab = wait("the original tab has the resumed generation", || {
            terminal_generation(&self.core, self.terminal(), generation)
        })
        .await;
        (tab, resumed)
    }

    async fn keeps_mail_unread(&mut self, scene: &str) {
        let queued = self.deliver(1);
        assert!(
            matches!(
                self.launches.recv_timeout(BOUND),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "{scene}: late mail must leave the source running"
        );
        assert_live_source(&self.core, self.terminal(), &self.launch.session);
        assert_eq!(queued_ids(&self.core, self.role()), queued, "{scene}");
        let terminal = self.source.clone();
        let row = listed_mailbox_pm(&mut self.owner, &terminal).await;
        assert_eq!(row["unread_mail_count"], 1, "{scene}: {row}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_letters_wake_a_persons_silent_pending_codex_resume_once() {
    let mut codex = Codex::start("pm").await;
    let since = codex.resume_silently(false).await;
    let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 2);
    codex.look_at(since + 59_000);
    expect_no_launch(&codex.launches);
    assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), letters);

    codex.look_at(since + 61_000);
    codex
        .reads_after_silent_wake("silent restart by the person", &letters)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_letters_wake_a_silently_restored_pending_codex_role() {
    let mut codex = Codex::start("lead").await;
    let since = codex.resume_silently(true).await;
    let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 2);
    codex.look_at(since + 61_000);
    codex
        .reads_after_silent_wake("silent window restore", &letters)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passive_terminal_reports_do_not_hold_a_silent_codex_wake() {
    let mut codex = Codex::start("pm").await;
    let since = codex.resume_silently(false).await;
    codex.attach_to_silent_resume().await;
    let generation = codex.terminal()["generation"].clone();
    terminal_call(
        &mut codex.window,
        "terminal.resize",
        json!({"stream":codex.stream,"expect_generation":generation,"cols":112,"rows":36}),
    )
    .await;
    codex.keys(&[b"\x1b[I", b"\x1b[?4;5R", b"\x1b[O"]).await;

    let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
    codex.look_at(since + 61_000);
    codex
        .reads_after_silent_wake("attach, resize and terminal reports", &letters)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_polled_left_click_does_not_hold_a_silent_codex_wake() {
    let mut codex = Codex::start("pm").await;
    let since = codex.resume_silently(false).await;
    codex.attach_to_silent_resume().await;
    codex.keys(&[LEFT_CLICK]).await;
    wait("the adapter poll to persist mouse activity", || {
        adapter(&codex.core, codex.terminal())?["last_input"].as_i64()
    })
    .await;

    let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
    codex.look_at(since + 61_000);
    codex
        .reads_after_silent_wake(
            "a left click already recorded by the adapter poll",
            &letters,
        )
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_left_click_after_silent_codex_wake_proof_preserves_the_session() {
    let mut codex = Codex::start("pm").await;
    let since = codex.resume_silently(false).await;
    codex.attach_to_silent_resume().await;
    let proof = ReleaseOnDrop::at(PROVED, codex.terminal());
    let finished = ReleaseOnDrop::at(FINISHED, codex.terminal());
    let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
    codex.look_at(since + 61_000);
    proof.reached(PROVED).await;
    codex.keys(&[LEFT_CLICK]).await;
    drop(proof);
    finished.reached(FINISHED).await;
    drop(finished);

    let ended = adapter(&codex.core, codex.terminal()).unwrap();
    assert_eq!(
        ended["binding"]["session"]["verification"], "verified",
        "the silent mail stop must preserve the verified session after a click during admission"
    );
    assert_eq!(ended["binding"]["session"]["id"], codex.launch.session);
    assert!(ended["last_input"].is_i64());
    codex
        .reads_after_silent_wake("a left click during silent wake admission", &letters)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_left_click_then_a_key_holds_silent_codex_mail_unread() {
    let mut codex = Codex::start("pm").await;
    let since = codex.resume_silently(false).await;
    codex.attach_to_silent_resume().await;
    codex.keys(&[LEFT_CLICK, b"x"]).await;
    let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
    codex.look_at(since + 61_000);
    expect_no_launch(&codex.launches);
    assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), letters);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_stop_after_a_left_click_unverifies_a_silent_codex_resume() {
    let mut codex = Codex::start("pm").await;
    codex.resume_silently(false).await;
    codex.attach_to_silent_resume().await;
    codex.keys(&[LEFT_CLICK]).await;

    ok(&codex
        .owner
        .mutation("agent.stop", stop(&codex.source), Uuid::now_v7())
        .await);
    source_end(&codex.core, codex.terminal());
    let ended = adapter(&codex.core, codex.terminal()).unwrap();
    assert!(ended["last_input"].is_i64());
    assert_eq!(ended["binding"]["session"]["verification"], "unverified");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn typing_or_recalling_text_holds_a_silent_codex_resume() {
    for input in [b"x".as_slice(), UP] {
        let mut codex = Codex::start("lead").await;
        let since = codex.resume_silently(false).await;
        codex.attach_to_silent_resume().await;
        codex.keys(&[input]).await;
        let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
        codex.look_at(since + 61_000);
        expect_no_launch(&codex.launches);
        assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
        assert_eq!(queued_ids(&codex.core, codex.role()), letters);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_input_after_codex_wake_proof_keeps_the_source_running() {
    let mut codex = Codex::start("pm").await;
    let proof = ReleaseOnDrop::at(PROVED, codex.terminal());
    let finished = ReleaseOnDrop::at(FINISHED, codex.terminal());
    let letters = codex.deliver(1);
    proof.reached(PROVED).await;
    codex.keys(&[b"Unsent text"]).await;
    drop(proof);
    finished.reached(FINISHED).await;
    expect_no_launch(&codex.launches);
    assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), letters);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unproved_payer_on_a_silent_codex_resume_is_asked_once_in_five_minutes() {
    let core = Core::start(FakeContainment::Cgroup);
    let questions = Arc::new(AtomicUsize::new(0));
    let counted = questions.clone();
    let launches = fake_codex_with_requests(&core, move |ctx, method| {
        if method == "account/read"
            && ctx
                .environment()
                .get(OsStr::new("CODEX_HOME"))
                .is_some_and(|home| Path::new(home).join(TELLS_NO_PAYER).exists())
        {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    let mut codex = Codex::start_with(core, launches, "pm", "default").await;
    let first_look = codex.resume_silently(false).await + 61_000;
    fs::write(codex.account.home.join(TELLS_NO_PAYER), []).unwrap();
    let finished = ReleaseOnDrop::at(FINISHED, codex.terminal());
    let letters = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
    codex.look_at(first_look);
    finished.reached(FINISHED).await;
    assert_eq!(questions.load(Ordering::SeqCst), 1);
    drop(finished);

    for elapsed in [1, 30_000, 299_999] {
        codex.look_at(first_look + elapsed);
    }
    expect_no_launch(&codex.launches);
    assert_eq!(questions.load(Ordering::SeqCst), 1);
    assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), letters);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bare_slash_word_during_approval_keeps_codex_mail_unread() {
    let mut codex = Codex::start("lead").await;
    codex.begin("launch-asks").await;
    codex_native_event(
        &codex.core,
        codex.terminal(),
        &codex.launch,
        "PermissionRequest",
        json!({"session_id":codex.launch.session}),
    );
    let state = adapter(&codex.core, codex.terminal()).unwrap();
    assert_eq!(state["binding"]["state"], "waiting_approval");
    codex.keys(&[b"/review", ENTER]).await;
    codex
        .finish("launch-asks", "Read the project instructions.")
        .await;
    codex.message("after-approval", MESSAGE).await;
    codex
        .keeps_mail_unread("a bare slash word entered during approval")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn model_menu_then_a_matching_message_wakes_standing_codex() {
    let mut codex = Codex::start("pm").await;
    codex.keys(&[ENTER]).await;
    codex.model_menu().await;
    codex.message("after-menu", MESSAGE).await;
    codex.wakes_once("/model and Down+Enter").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn known_question_answer_then_a_matching_message_wakes_standing_codex() {
    let mut codex = Codex::start("lead").await;
    let earlier = "Run the check.";
    codex.keys(&[earlier.as_bytes(), ENTER]).await;
    codex.begin("asks").await;
    codex_native_event(
        &codex.core,
        codex.terminal(),
        &codex.launch,
        "PermissionRequest",
        json!({"session_id":codex.launch.session}),
    );
    let state = adapter(&codex.core, codex.terminal()).unwrap();
    assert_eq!(state["binding"]["state"], "waiting_approval");
    codex.keys(&[DOWN, ENTER]).await;
    let ended_at = codex.notify_completion("asks", earlier).await;
    let state = wait(
        "Codex has read the end of the turn that asked permission",
        || {
            let state = adapter(&codex.core, codex.terminal())?;
            (state["turn"]["done_at"] == ended_at).then_some(state)
        },
    )
    .await;
    assert_eq!(
        state["binding"]["state"], "waiting_input",
        "after answering the known question and reading the turn end, Codex still shows {}",
        state["binding"]["state"]
    );
    codex.assert_finished(ended_at).await;
    codex.message("after-question", MESSAGE).await;
    codex
        .wakes_once("known permission question and Down+Enter")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_sent_during_the_launch_turn_can_settle_for_codex_mail() {
    let mut codex = Codex::start("pm").await;
    codex.begin("launch").await;
    codex.keys(&[MESSAGE.as_bytes(), ENTER]).await;
    codex
        .finish("launch", "Read the project instructions.")
        .await;
    codex.begin("queued-owner-message").await;
    codex.finish("queued-owner-message", MESSAGE).await;
    codex
        .wakes_once("one message sent during the launch turn")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_approval_during_a_turn_without_owner_input_keeps_codex_wake_available() {
    let mut codex = Codex::start("lead").await;
    codex.begin("launch-asks").await;
    codex_native_event(
        &codex.core,
        codex.terminal(),
        &codex.launch,
        "PermissionRequest",
        json!({"session_id":codex.launch.session}),
    );
    let state = adapter(&codex.core, codex.terminal()).unwrap();
    assert_eq!(state["binding"]["state"], "waiting_approval");
    codex.keys(&[ENTER]).await;
    codex
        .finish("launch-asks", "Read the project instructions.")
        .await;
    codex.message("after-approval", MESSAGE).await;
    codex
        .wakes_once("Enter answers the launch turn's approval")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_mail_wakes_an_untouched_standing_codex_role() {
    let codex = Codex::start("pm").await;
    codex.deliver(1);
    codex.await_wake("untouched PM", 1, 2).await;
    expect_no_launch(&codex.launches);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn strict_matching_message_allows_standing_codex_to_wake_for_mail() {
    let mut codex = Codex::start("lead").await;
    codex.message("strict", MESSAGE).await;
    codex.deliver(1);
    codex.await_wake("one strictly settled message", 1, 2).await;
    expect_no_launch(&codex.launches);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_codex_letter_waits_for_the_wake_interval_then_resumes_once() {
    let mut codex = Codex::start("pm").await;
    let first = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
    let service = codex.core.service();
    service
        .pty
        .test_look_for_wait(&service, codex.terminal()["id"].as_str().unwrap(), now());
    let (tab, resumed) = codex
        .await_wake("first letter before the interval", 1, 2)
        .await;
    prove_codex(&codex.core, &tab, &resumed, true).await;
    let prompt = first_message(&resumed).unwrap().to_owned();
    let (mut recipient, _) = codex.core.capability(&resumed).await;
    codex.source["terminal"] = tab;
    codex.launch = resumed;
    codex.begin("reads-first-letter").await;
    let read = recipient.req("mail.inbox", json!({"limit":1})).await;
    assert_eq!(ok(&read)["messages"][0]["id"], first[0]);
    ok(&recipient
        .req("mail.ack", json!({"message_ids":first}))
        .await);
    codex.finish("reads-first-letter", &prompt).await;

    let second = codex.deliver(1);
    expect_no_launch(&codex.launches);
    assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), second);

    let service = codex.core.service();
    let id = codex.terminal()["id"].as_str().unwrap();
    // Only the normal mailbox look runs at expiry. No new letter or user input triggers it.
    service
        .pty
        .test_look_for_wait(&service, id, now() + 301_000);
    codex
        .await_wake("second letter at interval expiry", 1, 3)
        .await;
    expect_no_launch(&codex.launches);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_mail_wake_keeps_the_original_launch_settings() {
    let codex = Codex::start_with_permission("lead", "full").await;
    let sandbox = |generation| {
        codex
            .core
            .service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .generation_sandbox(codex.terminal()["id"].as_str().unwrap(), generation)
            .unwrap()
    };
    let original_sandbox = sandbox(1);
    codex.deliver(1);
    let (_, resumed) = codex.await_wake("unchanged launch settings", 1, 2).await;
    for pair in [
        ["--model", "gpt-6.2-sol"],
        ["-c", "model_reasoning_effort=\"high\""],
        ["-c", "approval_policy=\"never\""],
        ["-c", "sandbox_mode=\"danger-full-access\""],
    ] {
        for launch in [&codex.launch, &resumed] {
            assert!(launch.args.windows(2).any(|args| args == pair), "{pair:?}");
        }
    }
    assert_eq!(sandbox(2), original_sandbox);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_mail_refusal_after_stop_keeps_the_conversation_and_unread_letter() {
    let mut codex = Codex::start("pm").await;
    let stopped = ReleaseOnDrop::at(STOPPED, codex.terminal());
    let finished = ReleaseOnDrop::at(FINISHED, codex.terminal());
    let letters = codex.deliver(1);
    stopped.reached(STOPPED).await;
    let ended_at = source_end(&codex.core, codex.terminal());
    change_account(
        &codex.core,
        &mut codex.owner,
        &codex.account,
        AccountChange::Key,
    )
    .await;
    drop(stopped);
    finished.reached(FINISHED).await;
    expect_no_launch(&codex.launches);
    let binding = adapter(&codex.core, codex.terminal()).unwrap();
    assert_eq!(binding["binding"]["session"]["id"], codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), letters);
    assert_stopped_mail_work(&mut codex.owner, &codex.source, ended_at, 1, "payer").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unproved_codex_payer_is_asked_once_before_the_same_letter_can_wake() {
    let core = Core::start(FakeContainment::Cgroup);
    let questions = Arc::new(AtomicUsize::new(0));
    let counted = questions.clone();
    let launches = fake_codex_with_requests(&core, move |ctx, method| {
        if method == "account/read"
            && ctx
                .environment()
                .get(OsStr::new("CODEX_HOME"))
                .is_some_and(|home| Path::new(home).join(TELLS_NO_PAYER).exists())
        {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    let codex = Codex::start_with(core, launches, "pm", "default").await;
    let silent = codex.account.home.join(TELLS_NO_PAYER);
    fs::write(&silent, []).unwrap();
    let finished = ReleaseOnDrop::at(FINISHED, codex.terminal());
    let queued = queue_ci_notices(&codex.core, &codex.project, codex.role(), 1);
    let service = codex.core.service();
    let id = codex.terminal()["id"].as_str().unwrap();
    let first_look = now();
    service.pty.test_look_for_wait(&service, id, first_look);
    finished.reached(FINISHED).await;
    assert_eq!(questions.load(Ordering::SeqCst), 1);
    drop(finished);

    for elapsed in [1, 30_000, 299_999] {
        service
            .pty
            .test_look_for_wait(&service, id, first_look + elapsed);
    }
    expect_no_launch(&codex.launches);
    assert_eq!(questions.load(Ordering::SeqCst), 1);
    assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), queued);

    fs::remove_file(silent).unwrap();
    service
        .pty
        .test_look_for_wait(&service, id, now() + 300_000);
    codex
        .await_wake("the same letter after the payer is proved", 1, 2)
        .await;
    assert_eq!(queued_ids(&codex.core, codex.role()), queued);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slash_with_arguments_keeps_the_standing_codex_draft() {
    let mut codex = Codex::start("pm").await;
    codex.message("before-plan", MESSAGE).await;
    codex.keys(&[b"/plan keep my draft", ENTER]).await;
    // The stand-in emits no new turn: Codex can restore this line to the composer.
    codex.keeps_mail_unread("/plan with arguments").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsettled_queued_message_keeps_standing_codex_mail_unread() {
    let mut codex = Codex::start("pm").await;
    let earlier = "Run the check.";
    codex.keys(&[earlier.as_bytes(), ENTER]).await;
    codex.begin("active").await;
    codex.keys(&[MESSAGE.as_bytes(), ENTER]).await;
    codex.finish("active", earlier).await;
    // Codex can still hold the first copy. A later identical completion cannot settle both.
    codex.message("one-copy", MESSAGE).await;
    codex.keeps_mail_unread("unsettled queued copy").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queued_codex_turn_cannot_settle_the_later_burst_enter() {
    let mut codex = Codex::start("pm").await;
    let earlier = "Run the check.";
    codex.keys(&[earlier.as_bytes(), ENTER]).await;
    codex.begin("active").await;
    codex
        .keys(&[MESSAGE.as_bytes(), b"\t", b"keep this draft\r"])
        .await;
    codex.finish("active", earlier).await;
    // The TUI can put the burst's Enter into the composer as a newline and still drain B.
    codex.begin("queued").await;
    codex.finish("queued", MESSAGE).await;
    codex
        .keeps_mail_unread("Tab-queued turn after an unmatched burst Enter")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unmatched_turn_after_a_bare_slash_word_closes_standing_codex_wake() {
    let mut codex = Codex::start("lead").await;
    codex.keys(&[b"/review", ENTER]).await;
    codex.begin("slash-turn").await;
    codex.finish("slash-turn", "Review the changes.").await;
    codex.message("after-slash", MESSAGE).await;
    codex
        .keeps_mail_unread("an unmatched turn after an excluded slash Enter")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unmatched_recalled_message_closes_the_standing_codex_generation() {
    let mut codex = Codex::start("lead").await;
    codex.message("original", MESSAGE).await;
    codex.keys(&[UP, ENTER]).await;
    codex.begin("recalled").await;
    codex.finish("recalled", MESSAGE).await;
    codex.message("after-recall", "Check the next build.").await;
    codex
        .keeps_mail_unread("the recalled turn had no counted line")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recalled_turn_cannot_settle_a_later_submission_of_the_same_text() {
    let mut codex = Codex::start("lead").await;
    codex.message("original", MESSAGE).await;
    // A catalogue refresh can leave /model without its expected picker.
    codex.keys(&[b"/model", ENTER, UP, ENTER]).await;
    codex.keys(&[MESSAGE.as_bytes(), ENTER]).await;
    // The earlier recalled copy can start after the later Enter and match its text.
    codex.begin("recalled-copy").await;
    codex.finish("recalled-copy", MESSAGE).await;
    codex
        .keeps_mail_unread("an equal counted line behind a possible recall")
        .await;

    let queued = queued_ids(&codex.core, codex.role());
    codex.begin("typed-copy").await;
    codex.finish("typed-copy", MESSAGE).await;
    establish_quiet(&codex.core, codex.terminal());
    regular_look(&codex.core, codex.terminal(), 2);
    expect_no_launch(&codex.launches);
    assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
    assert_eq!(queued_ids(&codex.core, codex.role()), queued);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn arrow_enter_during_a_turn_keeps_standing_codex_mail_unread() {
    let mut codex = Codex::start("lead").await;
    codex.keys(&[MESSAGE.as_bytes(), ENTER]).await;
    codex.begin("active").await;
    codex.keys(&[DOWN, ENTER]).await;
    codex.finish("active", MESSAGE).await;
    codex.message("after-active", "Check the next build.").await;
    codex
        .keeps_mail_unread("Down+Enter during a running turn")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ambiguous_enters_cannot_disappear_from_standing_codex_wake_proof() {
    let scenes: &[(&str, &[&[u8]])] = &[
        (
            "edited slash word",
            &[b"/modell", b"\x7f", ENTER, DOWN, ENTER],
        ),
        (
            "pasted slash word",
            &[b"\x1b[200~/model\x1b[201~", ENTER, DOWN, ENTER],
        ),
        ("Left+Enter", &[b"\x1b[D", ENTER]),
        ("Ctrl+P and Enter", &[b"\x10", ENTER]),
        ("digit outside a known question", &[b"1", ENTER]),
    ];
    for &(scene, keys) in scenes {
        let mut codex = Codex::start("pm").await;
        codex.keys(keys).await;
        codex.message("later-matching", MESSAGE).await;
        codex.keeps_mail_unread(scene).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_stop_keeps_the_strict_enter_count_after_a_codex_menu() {
    // The hand-in proof is available even on a base with no automatic Codex mail path.
    for used_menu in [false, true] {
        let mut codex = Codex::start("worker").await;
        if used_menu {
            codex.model_menu().await;
        }
        codex.message("matching", MESSAGE).await;

        let id = codex.terminal()["id"].as_str().unwrap();
        codex.core.db().execute(
            "INSERT INTO task_return_stops (terminal_id, generation, owner_input, observation) VALUES (?1, 1, 0, 0)",
            [id],
        ).unwrap();
        let service = codex.core.service();
        let caller = Caller::Role {
            role_id: codex.role().into(),
            terminal_id: id.into(),
            generation: 1,
            seat: crate::wire::control::ControlSet::Worker,
        };
        service.pty.arm_return_stop(&service, &caller);
        assert_eq!(
            service.pty.test_retry_return_stop(&service, id),
            !used_menu,
            "the same matching turn proves a worker stop only with the strict count in step"
        );
        if used_menu {
            assert_live_source(&codex.core, codex.terminal(), &codex.launch.session);
        }
    }
}
