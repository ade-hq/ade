use super::*;

mod release_bound;

const TASK_TITLE: &str = "Review the fixture transcript";
const TASK_PROMPT: &str = "Use the fixture transcript as evidence";
const CURRENT_HASH: &str = "sha256:fixture-current";

async fn task_assignments(owner: &mut Client, task: &Value) -> Value {
    let response = owner
        .req("task.get", json!({"task":{"task_id":task}}))
        .await;
    ok(&response)["task"]["assignments"].clone()
}

fn save_hook_approval(account: &Account, hash: &str, enabled: bool) {
    let config = account.home.join("config.toml");
    let mut saved = fs::read_to_string(&config).unwrap();
    let source = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        r"C:\<session-flags>\config.toml"
    } else {
        "/<session-flags>/config.toml"
    };
    for event in ["session_start", "permission_request", "user_prompt_submit"] {
        let key = json!(format!("{source}:{event}:0:0"));
        saved.push_str(&format!(
            "\n[hooks.state.{key}]\ntrusted_hash = {hash:?}\nenabled = {enabled}\n"
        ));
    }
    fs::write(config, saved).unwrap();
}

async fn start_request(owner: &mut Client, project: &str, account: &Account) -> (Value, Value) {
    let created = owner
        .mutation(
            "task.create",
            json!({"project_id":project,"kind":"routine","title":TASK_TITLE}),
            Uuid::now_v7(),
        )
        .await;
    let task = ok(&created)["task"]["id"].clone();
    let args = json!({"project_id":project,"role":{"key":"worker","title":"Worker"},
        "client":"codex","account_id":account.id,"model":"gpt-6.2-sol",
        "cwd":{"kind":"project"},"control":{"set":"worker"},
        "task":{"task_id":task,"purpose":"work"},"prompt":TASK_PROMPT});
    (task, args)
}

fn fake_codex_with_current_hook(core: &Core) -> mpsc::Receiver<Launch> {
    hook_program(core, 0).0
}

fn hook_program(core: &Core, unanswered: usize) -> (mpsc::Receiver<Launch>, Arc<AtomicUsize>) {
    // The carrier opts in to the ordinary proof timings on this stand-in.
    if std::env::var_os(crate::log::LEVEL_ENV).is_some() {
        crate::log::init();
    }
    let questions = Arc::new(AtomicUsize::new(0));
    let count = questions.clone();
    let paths = core.service().platform.paths.clone();
    let data = paths
        .canonicalize(&paths.dirs().data)
        .unwrap()
        .as_path()
        .to_owned();
    let runtime = paths.canonicalize(&paths.dirs().runtime).unwrap();
    let launches = fake_codex_at_version(
        core,
        "0.178.0",
        move |process, method| {
            if method != "hooks/list" {
                return;
            }
            let home = Path::new(process.environment().get(OsStr::new("CODEX_HOME")).unwrap());
            assert!(
                home.starts_with(runtime.as_path()),
                "the probe home {home:?} must be inside canonical runtime {runtime:?}"
            );
            if count.fetch_add(1, Ordering::SeqCst) < unanswered {
                process.exit(0);
                return;
            }
            let records = crate::homes::codex_hooks::expected(home, &data);
            let hooks: Vec<_> = records
                .into_iter()
                .map(|record| {
                    json!({"key":record.key,"eventName":record.event_name,"matcher":record.matcher,
                        "handlerType":record.handler_type,"command":record.command,"async":record.is_async,
                        "timeoutSec":record.timeout_sec,"statusMessage":record.status_message,
                        "additionalContextLimit":record.additional_context_limit,"sourcePath":record.source_path,
                        "source":record.source,"pluginId":record.plugin_id,"isManaged":record.is_managed,
                        "enabled":record.enabled,"currentHash":CURRENT_HASH,"trustStatus":"untrusted"})
                })
                .collect();
            let response = json!({"id":1,"result":{"data":[{"cwd":home,"hooks":hooks}]}});
            process
                .write_out(format!("{response}\n").as_bytes())
                .unwrap();
        },
        |_, _| {},
    );
    (launches, questions)
}

async fn account_with_room(core: &Core, owner: &mut Client) -> Account {
    let account = Account::create_codex(owner, "codex-fixture").await;
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(core, 20, now() + 3_600_000);
    account
}

async fn holds_task_until_current_hooks_are_trusted(saved_hash: Option<(&str, bool)>) {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    if let Some((hash, enabled)) = saved_hash {
        save_hook_approval(&account, hash, enabled);
    }
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let before = task_assignments(&mut owner, &task).await;
    assert!(
        before.is_array(),
        "task.get must return the task assignments"
    );
    let answer = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_eq!(
        task_assignments(&mut owner, &task).await,
        before,
        "an ordered task must stay with its dispatcher until the current Codex hooks are trusted"
    );
    assert_hold(&answer);
    for launch in launches.try_iter() {
        assert!(
            launch
                .args
                .iter()
                .all(|arg| !arg.contains(TASK_TITLE) && !arg.contains(TASK_PROMPT)),
            "the Codex setup must receive neither the task nor its prompt"
        );
    }
}

fn assert_hold(answer: &Value) {
    assert_eq!(answer["error"]["code"], "not_ready", "{answer}");
    assert_eq!(
        answer["error"]["details"]["reason"], "codex_hooks_pending",
        "{answer}"
    );
}

fn task_launch(launch: &Launch) -> bool {
    launch.args.iter().any(|arg| arg.contains(TASK_PROMPT))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_codex_task_is_held_before_any_hook_approval() {
    holds_task_until_current_hooks_are_trusted(None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_task_is_held_when_only_an_old_hook_hash_is_recorded() {
    holds_task_until_current_hooks_are_trusted(Some(("sha256:fixture-old", true))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_task_is_held_when_the_hook_is_disabled() {
    holds_task_until_current_hooks_are_trusted(Some((CURRENT_HASH, false))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn current_codex_hook_approval_admits_the_task_directly() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    save_hook_approval(&account, CURRENT_HASH, true);
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let answer = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert!(ok(&answer)["assignment_id"].is_string(), "{answer}");
    assert!(task_launch(&launches.recv_timeout(BOUND).unwrap()));
    let assignments = task_assignments(&mut owner, &task).await;
    assert_eq!(
        assignments
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["purpose"] == "work")
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn trusting_codex_hooks_admits_the_same_held_task_once() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let op_id = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args.clone(), op_id).await);
    save_hook_approval(&account, CURRENT_HASH, true);
    assert_held_order_starts_once(&core, &mut owner, &launches, &task, args, op_id).await;
}

async fn assert_held_order_starts_once(
    core: &Core,
    owner: &mut Client,
    launches: &mpsc::Receiver<Launch>,
    task: &Value,
    args: Value,
    op_id: Uuid,
) {
    use crate::store::{Completion, OperationLookup};

    wait("the held Codex launch", || {
        launches.try_iter().find(task_launch)
    })
    .await;
    let store = core.service().store_handle().unwrap();
    let completion = wait("the held start's receipt to finish", || {
        let store = store.lock().expect("store poisoned");
        match store.operation(op_id, now()).unwrap() {
            OperationLookup::Found(row) => row.finished.map(|(_, result)| result),
            _ => None,
        }
    })
    .await;
    assert!(
        matches!(completion, Completion::Succeeded(_)),
        "{completion:?}"
    );
    let replay = owner.mutation("agent.start", args, op_id).await;
    let assignment = &ok(&replay)["assignment_id"];
    let assignments = task_assignments(owner, task).await;
    let work: Vec<_> = assignments
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["purpose"] == "work")
        .collect();
    assert_eq!(
        work.len(),
        1,
        "replaying the held order must not assign it twice"
    );
    assert_eq!(&work[0]["id"], assignment);
    assert!(!launches.try_iter().any(|launch| task_launch(&launch)));
}

async fn hook_start_action(owner: &mut Client, start: Uuid, action: &str) -> Value {
    owner
        .req(
            "agent.codex_task_start_action",
            json!({"start_id":start,"action":action}),
        )
        .await
}

async fn held_starts(owner: &mut Client) -> Value {
    ok(&owner.req("agent.codex_task_starts", json!({})).await)["starts"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_declined_codex_start_never_transfers_the_task() {
    for registered in [false, true] {
        cancel_then_start_again(registered).await;
    }
}

async fn cancel_then_start_again(registered: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let registered_role = if registered {
        let mut initial = args.clone();
        initial.as_object_mut().unwrap().remove("task");
        initial.as_object_mut().unwrap().remove("prompt");
        let first = owner.mutation("agent.start", initial, Uuid::now_v7()).await;
        let first = ok(&first);
        ok(&owner
            .mutation("agent.stop", stop(first), Uuid::now_v7())
            .await);
        Some(first["role"]["id"].clone())
    } else {
        None
    };
    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    let held = owner.mutation("agent.start", args.clone(), op).await;
    assert_hold(&held);
    if let Some(role_id) = &registered_role {
        assert_eq!(&held["error"]["details"]["role_id"], role_id);
    }
    {
        let store = core.service().store_handle().unwrap();
        let db = store.lock().expect("store poisoned");
        let start = db.codex_task_start(&op.to_string()).unwrap().unwrap();
        assert_eq!(start.staged_role, !registered);
    }
    ok(&hook_start_action(&mut owner, op, "decline").await);
    assert_eq!(held_starts(&mut owner).await[0]["state"], "declined");
    ok(&hook_start_action(&mut owner, op, "cancel").await);
    save_hook_approval(&account, CURRENT_HASH, true);
    let replay = owner.mutation("agent.start", args.clone(), op).await;
    assert_eq!(
        replay["error"]["details"]["reason"], "codex_hook_start_cancelled",
        "{replay}"
    );
    assert_eq!(held_starts(&mut owner).await, json!([]));
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());

    let fresh_op = Uuid::now_v7();
    assert_ne!(fresh_op, op);
    let fresh = owner.mutation("agent.start", args, fresh_op).await;
    let started = ok(&fresh);
    assert!(started["assignment_id"].is_string(), "{fresh}");
    if let Some(role_id) = &registered_role {
        assert_eq!(&started["role"]["id"], role_id);
    }
    wait("the newly ordered Codex task launch", || {
        launches.try_iter().find(task_launch)
    })
    .await;
    let assignments = task_assignments(&mut owner, &task).await;
    let work: Vec<_> = assignments
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["purpose"] == "work")
        .collect();
    assert_eq!(work.len(), 1);
    assert_eq!(work[0]["id"], started["assignment_id"]);
}

fn assert_no_child_task(launches: impl IntoIterator<Item = Launch>) {
    for launch in launches {
        assert!(
            !task_launch(&launch),
            "the held task must stay out of the setup process"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retention_removes_an_expired_codex_setup_tab_without_removing_the_held_start() {
    let core = Core::start(FakeContainment::Cgroup);
    let _launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);

    let opened = owner
        .mutation(
            "agent.codex_task_setup",
            json!({"start_id":op}),
            Uuid::now_v7(),
        )
        .await;
    let terminal_id = ok(&opened)["terminal"]["id"].as_str().unwrap();
    let closed = owner
        .mutation(
            "terminal.close",
            json!({"terminal_id":terminal_id,"grace_ms":0}),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&closed)["terminal"]["state"], "closed");

    let store = core.service().store_handle().unwrap();
    let mut db = store.lock().expect("store poisoned");
    let start_id = op.to_string();
    let before = db.codex_task_start(&start_id).unwrap().unwrap();
    assert_eq!(before.task_id, task.as_str().unwrap());
    assert_eq!(before.setup_terminal_id.as_deref(), Some(terminal_id));
    let closed_at = db
        .terminal(terminal_id)
        .unwrap()
        .unwrap()
        .closed_at
        .unwrap();

    const DAY: i64 = 24 * 60 * 60 * 1000;
    db.retain(closed_at + 91 * DAY)
        .expect("retention must delete the expired Codex setup tab");

    assert!(db.terminal(terminal_id).unwrap().is_none());
    let retained = db.codex_task_start(&start_id).unwrap().unwrap();
    assert_eq!(retained.task_id, before.task_id);
    assert_eq!(retained.role_id, before.role_id);
    assert_eq!(retained.setup_terminal_id, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_can_continue_one_declined_codex_start() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);

    let opened = owner
        .mutation(
            "agent.codex_task_setup",
            json!({"start_id":op}),
            Uuid::now_v7(),
        )
        .await;
    let reopened = owner
        .mutation(
            "agent.codex_task_setup",
            json!({"start_id":op}),
            Uuid::now_v7(),
        )
        .await;
    assert!(ok(&opened)["terminal"]["id"].is_string(), "{opened}");
    assert_eq!(
        ok(&opened)["terminal"]["id"],
        ok(&reopened)["terminal"]["id"]
    );
    let setup = wait("the prompt-free Codex setup", || launches.try_iter().next()).await;
    assert_no_child_task([setup]);

    ok(&hook_start_action(&mut owner, op, "decline").await);
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    ok(&hook_start_action(&mut owner, op, "proceed").await);
    let launch = wait("the start the owner approved without hook trust", || {
        launches.try_iter().find(task_launch)
    })
    .await;
    assert!(
        launch
            .args
            .iter()
            .all(|arg| !arg.contains("bypass-hook-trust"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_new_roles_prompt_survives_core_restart_and_the_home_gets_one_notice() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    capture_hook_notices(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (_, args) = start_request(&mut owner, &project, &account).await;
    let op = Uuid::now_v7();
    let answer = owner.mutation("agent.start", args, op).await;
    assert_hold(&answer);
    let role = answer["error"]["details"]["role_id"].clone();
    let (_, mut second) = start_request(&mut owner, &project, &account).await;
    second["role"] = json!({"title":"Second worker","key":"second"});
    let second_op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", second, second_op).await);
    let first_notice = wait("the held starts' notice", || {
        let notices = core.service().notifications.test_desktop_notices();
        (!notices.is_empty()).then_some(notices)
    })
    .await;
    assert_eq!(first_notice.len(), 1);
    assert!(first_notice[0].title.contains("Codex"));
    drop(owner);
    core.restart();
    capture_hook_notices(&core);

    let mut owner = core.owner().await;
    let starts = held_starts(&mut owner).await;
    assert_eq!(starts.as_array().unwrap().len(), 2);
    assert!(
        starts
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["role_id"] == role)
    );
    assert_no_child_task(launches.try_iter());
    save_hook_approval(&account, CURRENT_HASH, true);
    let [first, second] = wait("both held orders admitted after restart", || {
        let service = core.service();
        let store = service.store_handle().unwrap();
        let db = store.lock().expect("store poisoned");
        let completed = |id| {
            db.operation_row(id)
                .unwrap()?
                .finished
                .map(|(_, result)| result)
        };
        Some([completed(op)?, completed(second_op)?])
    })
    .await;
    let crate::store::Completion::Succeeded(launched) = first else {
        panic!("the held start must finish successfully: {first:?}");
    };
    assert!(
        matches!(second, crate::store::Completion::Succeeded(_)),
        "{second:?}"
    );
    assert_eq!(launched["role"]["id"], role);
    let mut task_launches = Vec::new();
    wait("both held task launches", || {
        task_launches.extend(launches.try_iter().filter(task_launch));
        (task_launches.len() >= 2).then_some(())
    })
    .await;
    assert_eq!(task_launches.len(), 2);
    assert!(!launches.try_iter().any(|launch| task_launch(&launch)));
    assert!(
        core.service()
            .notifications
            .test_desktop_notices()
            .is_empty()
    );
}

fn capture_hook_notices(core: &Core) {
    let service = core.service();
    service.notifications.test_capture(&service);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_roles_explicit_prompt_requires_a_new_order_after_restart() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let first = owner
        .mutation(
            "agent.start",
            json!({"project_id":project,"role":{"key":"worker","title":"Worker"},
               "client":"codex","account_id":account.id,"model":"gpt-6.2-sol",
               "cwd":{"kind":"project"},"control":{"set":"worker"}}),
            Uuid::now_v7(),
        )
        .await;
    let first = ok(&first);
    ok(&owner
        .mutation("agent.stop", stop(first), Uuid::now_v7())
        .await);
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    let held = owner.mutation("agent.start", args, op).await;
    assert_hold(&held);
    assert_eq!(held["error"]["details"]["role_id"], first["role"]["id"]);
    drop(owner);
    core.restart();

    let mut owner = core.owner().await;
    save_hook_approval(&account, CURRENT_HASH, true);
    wait("the existing role's order to require a new prompt", || {
        let store = core.service().store_handle().unwrap();
        let db = store.lock().expect("store poisoned");
        let start = db.codex_task_start(&op.to_string()).unwrap()?;
        (start.state == crate::store::codex_task_starts::State::Reorder).then_some(())
    })
    .await;
    assert_eq!(held_starts(&mut owner).await[0]["state"], "reorder");
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
}

async fn wait_blocker(core: &Core, op: Uuid, expected: &str) -> Value {
    let store = core.service().store_handle().unwrap();
    let message = std::fmt::from_fn(|f| {
        let order = store
            .lock()
            .expect("store poisoned")
            .codex_task_start(&op.to_string())
            .unwrap();
        let state = order.as_ref().map(|start| start.state);
        let blocker = order.as_ref().and_then(|start| start.blocker.as_ref());
        let (passes, next) = core.service().pty.test_codex_task_attempt(op).unzip();
        write!(
            f,
            "the held Codex order reports its blocker {expected}: state={state:?}, blocker={blocker:?}, passes={passes:?}, next attempt={next:?}"
        )
    });
    wait(message, || {
        let db = store.lock().expect("store poisoned");
        let start = db.codex_task_start(&op.to_string()).unwrap()?;
        let blocker = start.blocker?;
        (blocker.details["reason"].as_str() == Some(expected)).then(|| json!(blocker))
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_approval_of_an_unstamped_codex_is_asked_once_across_ten_ticks() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, questions) = hook_program(&core, 0);
    let service = core.service();
    service.pty.test_force_unstamped_codex_hook_proof();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    save_hook_approval(&account, "sha256:fixture-stale", true);
    let (_, args) = start_request(&mut owner, &project, &account).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);
    wait("ten watcher passes over the stale approval", || {
        let (passes, _) = service.pty.test_codex_task_attempt(op)?;
        (passes >= 11).then_some(())
    })
    .await;
    assert_eq!(
        questions.load(Ordering::SeqCst),
        1,
        "an unchanged stale approval must start an unstamped Codex only once"
    );

    let config = account.home.join("config.toml");
    let revised = fs::read_to_string(&config)
        .unwrap()
        .replace("sha256:fixture-stale", "sha256:fixture-other-stale");
    fs::write(config, revised).unwrap();
    wait("a different saved approval is tested again", || {
        (questions.load(Ordering::SeqCst) == 2).then_some(())
    })
    .await;
    assert_no_child_task(launches.try_iter());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_different_approval_after_silence_sends_the_approval_notice() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, questions) = hook_program(&core, 3);
    capture_hook_notices(&core);
    let service = core.service();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    save_hook_approval(&account, "sha256:fixture-stale", true);
    let (_, args) = start_request(&mut owner, &project, &account).await;
    let op = Uuid::now_v7();
    let response = owner.mutation("agent.start", args, op).await;
    assert_eq!(
        response["error"]["details"]["reason"],
        "codex_hook_proof_pending"
    );
    wait_blocker(&core, op, "codex_hook_proof_unavailable").await;
    let first = wait("the notice about the silent proof", || {
        let notices = service.notifications.test_desktop_notices();
        (notices.len() == 1).then(|| notices[0].title.clone())
    })
    .await;
    service.pty.test_retry_codex_task_start(op);
    let notices = wait(
        "approval needs its own notice after an unanswered proof",
        || {
            let notices = service.notifications.test_desktop_notices();
            (notices.len() >= 2).then_some(notices)
        },
    )
    .await;
    assert_eq!(notices.len(), 2);
    assert_ne!(notices[1].title, first);
    let starts = held_starts(&mut owner).await;
    assert_eq!(starts[0]["state"], "waiting");
    assert!(starts[0]["blocker"].is_null());
    assert_eq!(questions.load(Ordering::SeqCst), 4);
    assert_no_child_task(launches.try_iter());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_hook_approval_that_gets_one_silent_proof_still_starts() {
    for saved_at_start in [false, true] {
        let core = Core::start(FakeContainment::Cgroup);
        let (launches, questions) = hook_program(&core, 1);
        capture_hook_notices(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_room(&core, &mut owner).await;
        let (_, args) = start_request(&mut owner, &project, &account).await;
        let op = Uuid::now_v7();
        if saved_at_start {
            save_hook_approval(&account, CURRENT_HASH, true);
        }
        let answer = owner.mutation("agent.start", args, op).await;
        if saved_at_start {
            assert_eq!(
                answer["error"]["details"]["reason"], "codex_hook_proof_pending",
                "{answer}"
            );
        } else {
            assert_hold(&answer);
            save_hook_approval(&account, CURRENT_HASH, true);
        }
        wait(
            "a silent proof must be retried for the same saved approval",
            || launches.try_iter().find(task_launch),
        )
        .await;
        assert_eq!(questions.load(Ordering::SeqCst), 2);
        if saved_at_start {
            assert!(
                core.service()
                    .notifications
                    .test_desktop_notices()
                    .is_empty(),
                "an unanswered proof followed by current trust must not ask for approval"
            );
        }
        assert_eq!(held_starts(&mut owner).await, json!([]));
        assert_no_child_task(launches.try_iter());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hook_proof_that_never_answers_keeps_the_order_and_offers_the_owner_a_choice() {
    for saved_at_start in [true, false] {
        let core = Core::start(FakeContainment::Cgroup);
        let (launches, questions) = hook_program(&core, usize::MAX);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_room(&core, &mut owner).await;
        let (_, args) = start_request(&mut owner, &project, &account).await;
        let op = Uuid::now_v7();
        if saved_at_start {
            save_hook_approval(&account, CURRENT_HASH, true);
        }
        let answer = owner.mutation("agent.start", args, op).await;
        if saved_at_start {
            assert_eq!(
                answer["error"]["details"]["reason"], "codex_hook_proof_pending",
                "{answer}"
            );
        } else {
            assert_hold(&answer);
            save_hook_approval(&account, CURRENT_HASH, true);
        }
        let blocker = wait_blocker(&core, op, "codex_hook_proof_unavailable").await;
        assert_eq!(blocker["retryable"], true);
        assert_eq!(
            questions.load(Ordering::SeqCst),
            if saved_at_start { 3 } else { 2 }
        );
        let starts = held_starts(&mut owner).await;
        assert_eq!(starts[0]["start_id"], op.to_string());
        assert_eq!(starts[0]["blocker"], blocker);
        assert_no_child_task(launches.try_iter());
        let action = if saved_at_start { "proceed" } else { "cancel" };
        ok(&hook_start_action(&mut owner, op, action).await);
        if saved_at_start {
            wait("the owner chose to launch without confirmation", || {
                launches.try_iter().find(task_launch)
            })
            .await;
        } else {
            assert_eq!(held_starts(&mut owner).await, json!([]));
        }
        assert_no_child_task(launches.try_iter());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_start_keeps_the_payment_terms_of_its_order() {
    for (given, changed) in [
        ("possible", "none"),
        ("none", "unknown"),
        ("unknown", "possible"),
    ] {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex_with_current_hook(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_room(&core, &mut owner).await;
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":given}),
            )
            .await);
        let (task, args) = start_request(&mut owner, &project, &account).await;
        let before = task_assignments(&mut owner, &task).await;
        let op = Uuid::now_v7();
        assert_hold(&owner.mutation("agent.start", args, op).await);
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":account.id,"overage":changed}),
            )
            .await);
        save_hook_approval(&account, CURRENT_HASH, true);
        let store = core.service().store_handle().unwrap();
        wait("a held start must refuse changed payment terms", || {
            assert!(
                !launches.try_iter().any(|launch| task_launch(&launch)),
                "a held start must refuse changed payment terms: {given} -> {changed}"
            );
            let db = store.lock().unwrap();
            let start = db.codex_task_start(&op.to_string()).unwrap()?;
            (start.state == crate::store::codex_task_starts::State::Reorder).then_some(())
        })
        .await;
        let blocker = wait_blocker(&core, op, "codex_hook_payment_changed").await;
        assert_eq!(blocker["retryable"], false, "{given} -> {changed}");
        let starts = held_starts(&mut owner).await;
        assert_eq!(starts[0]["state"], "reorder");
        assert_eq!(starts[0]["blocker"]["details"]["account_id"], account.id);
        assert_eq!(task_assignments(&mut owner, &task).await, before);
        assert_no_child_task(launches.try_iter());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_role_chosen_by_plan_starts_once_after_hook_approval() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    plan(&core, &project, &[(&account, None)], &[], false);
    let (task, mut args) = start_request(&mut owner, &project, &account).await;
    args["by_plan"] = json!(true);
    args.as_object_mut().unwrap().remove("account_id");
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args.clone(), op).await);
    save_hook_approval(&account, CURRENT_HASH, true);

    assert_held_order_starts_once(&core, &mut owner, &launches, &task, args, op).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_held_role_chosen_by_plan_prevents_its_launch() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let service = core.service();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    plan(&core, &project, &[(&account, None)], &[], false);
    let (task, mut args) = start_request(&mut owner, &project, &account).await;
    args["by_plan"] = json!(true);
    args.as_object_mut().unwrap().remove("account_id");
    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    let held = owner.mutation("agent.start", args, op).await;
    assert_hold(&held);
    let role = &held["error"]["details"]["role_id"];
    assert!(role.is_string(), "{held}");
    assert!(service.pty.test_codex_task_attempt(op).is_some());
    ok(&owner
        .mutation("role.remove", json!({"role_id":role}), Uuid::now_v7())
        .await);
    save_hook_approval(&account, CURRENT_HASH, true);

    wait("the watcher drops the removed role's order", || {
        service
            .pty
            .test_codex_task_attempt(op)
            .is_none()
            .then_some(())
    })
    .await;
    assert_eq!(held_starts(&mut owner).await, json!([]));
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_project_keeps_the_held_task_and_starts_it_after_the_pause() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, questions) = hook_program(&core, 0);
    let service = core.service();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    plan(&core, &project, &[(&account, None)], &[], false);
    let (task, mut args) = start_request(&mut owner, &project, &account).await;
    args["by_plan"] = json!(true);
    args.as_object_mut().unwrap().remove("account_id");
    let op = Uuid::now_v7();
    let before = task_assignments(&mut owner, &task).await;
    assert_hold(&owner.mutation("agent.start", args, op).await);
    core.pause_project(&project);
    let blocker = wait_blocker(&core, op, "project_paused").await;
    assert_eq!(blocker["retryable"], true);
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
    let (first_pass, next) = service.pty.test_codex_task_attempt(op).unwrap();
    assert!(
        next.unwrap()
            .saturating_duration_since(std::time::Instant::now())
            > Duration::from_secs(25)
    );
    save_hook_approval(&account, CURRENT_HASH, true);
    service.pty.test_retry_codex_task_start(op);
    wait(
        "the held order schedules another check without a proof",
        || {
            let (passes, next) = service.pty.test_codex_task_attempt(op)?;
            (passes > first_pass && next.is_some()).then_some(())
        },
    )
    .await;
    assert_eq!(questions.load(Ordering::SeqCst), 0);

    let release = crate::pick::ActivePolicy::release();
    core.write_pick_policy(&serde_json::to_string(&*release).unwrap());
    service.pty.test_retry_codex_task_start(op);
    wait("the held task starts once the project resumes", || {
        launches.try_iter().find(task_launch)
    })
    .await;
    assert_eq!(held_starts(&mut owner).await, json!([]));
    assert_no_child_task(launches.try_iter());
}

/// Event: an editor empties the policy file and fills it again in place while a Codex start is
/// held. The start waits with the reason shown, starts nothing while the file cannot be read, and
/// goes on by itself once it can (ADE-1230).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_policy_file_that_cannot_be_read_keeps_the_held_task_and_starts_it_once_it_can() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, questions) = hook_program(&core, 0);
    let service = core.service();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    plan(&core, &project, &[(&account, None)], &[], false);
    let (task, mut args) = start_request(&mut owner, &project, &account).await;
    args["by_plan"] = json!(true);
    args.as_object_mut().unwrap().remove("account_id");
    let op = Uuid::now_v7();
    let before = task_assignments(&mut owner, &task).await;
    assert_hold(&owner.mutation("agent.start", args, op).await);
    core.write_pick_policy("");
    let blocker = wait_blocker(&core, op, "invalid_pick_policy").await;
    assert_eq!(blocker["retryable"], true, "{blocker}");
    assert_ne!(held_starts(&mut owner).await[0]["state"], "reorder");
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
    let (first_pass, next) = service.pty.test_codex_task_attempt(op).unwrap();
    assert!(
        next.unwrap()
            .saturating_duration_since(std::time::Instant::now())
            > Duration::from_secs(25)
    );

    // The file stays broken for another look: the same reason, and still nothing starts.
    save_hook_approval(&account, CURRENT_HASH, true);
    service.pty.test_retry_codex_task_start(op);
    wait(
        "the held order looks at the broken file again and schedules the next look",
        || {
            let (passes, next) = service.pty.test_codex_task_attempt(op)?;
            (passes > first_pass && next.is_some()).then_some(())
        },
    )
    .await;
    let blocker = wait_blocker(&core, op, "invalid_pick_policy").await;
    assert_eq!(blocker["retryable"], true, "{blocker}");
    assert_ne!(held_starts(&mut owner).await[0]["state"], "reorder");
    assert_eq!(questions.load(Ordering::SeqCst), 0);
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());

    let release = crate::pick::ActivePolicy::release();
    core.write_pick_policy(&serde_json::to_string(&*release).unwrap());
    service.pty.test_retry_codex_task_start(op);
    wait("the held task starts once the file can be read", || {
        launches.try_iter().find(task_launch)
    })
    .await;
    assert_eq!(held_starts(&mut owner).await, json!([]));
    assert_no_child_task(launches.try_iter());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_on_hold_keeps_its_order_without_a_hook_question() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, questions) = hook_program(&core, 0);
    let service = core.service();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (_, args) = start_request(&mut owner, &project, &account).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);

    let until = now() + FIVE_HOURS;
    super::holds::write_hold(&super::holds::store(&core), &account.id, until);
    let blocker = wait_blocker(&core, op, "account_held").await;
    assert_eq!(blocker["retryable"], true);
    assert_eq!(blocker["details"]["until"], timestamp(until));
    let (first_pass, next) = service.pty.test_codex_task_attempt(op).unwrap();
    assert!(
        next.unwrap()
            .saturating_duration_since(std::time::Instant::now())
            > Duration::from_secs(25)
    );
    save_hook_approval(&account, CURRENT_HASH, true);
    service.pty.test_retry_codex_task_start(op);
    wait(
        "the held order schedules another check without a proof",
        || {
            let (passes, next) = service.pty.test_codex_task_attempt(op)?;
            (passes > first_pass && next.is_some()).then_some(())
        },
    )
    .await;
    assert_eq!(questions.load(Ordering::SeqCst), 0);
    assert_no_child_task(launches.try_iter());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_limit_leaves_the_owners_held_start_and_its_refusal_visible() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);
    say_limit(&account, Some(100));
    account.reading(&core, 100, now() + FIVE_HOURS);
    save_hook_approval(&account, CURRENT_HASH, true);

    let blocker = wait_blocker(&core, op, "vendor_limit_reached").await;
    assert!(blocker["details"]["resets_at"].is_string(), "{blocker}");
    let starts = held_starts(&mut owner).await;
    assert_eq!(starts[0]["state"], "reorder");
    assert_eq!(starts[0]["blocker"], blocker);
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
    ok(&hook_start_action(&mut owner, op, "cancel").await);
    assert_eq!(held_starts(&mut owner).await, json!([]));
}

fn say_limit(account: &Account, used: Option<u8>) {
    let mut limit = json!({"limitId":"codex"});
    if let Some(used) = used {
        limit["primary"] = json!({
            "usedPercent":used, "windowDurationMins":300, "resetsAt":(now() + FIVE_HOURS)/1000,
        });
    }
    fs::write(
        account.home.join(CODEX_LIMIT_ANSWER),
        json!({"rateLimits":limit}).to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_and_unknown_limit_yeses_expire_while_waiting_for_hooks() {
    for full in [true, false] {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex_with_current_hook(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_room(&core, &mut owner).await;
        if full {
            say_limit(&account, Some(100));
            account.reading(&core, 100, now() + FIVE_HOURS);
        } else {
            let at = now() - 60 * 60 * 1000;
            account.reading_at(&core, 20, at + FIVE_HOURS, at);
            fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
            plan(&core, &project, &[(&account, None)], &[], false);
        }
        let (task, mut args) = start_request(&mut owner, &project, &account).await;
        let offer = owner
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        let details = &offer["error"]["details"];
        if full {
            assert!(
                details["confirm_full_limit"]["read_at"].is_string(),
                "{offer}"
            );
            args["confirm_full_limit"] = json!({
                "read_at":details["confirm_full_limit"]["read_at"], "confirm_extra_charge":true,
            });
        } else {
            assert!(
                details["confirm_unknown_limit"]["offer_id"].is_string(),
                "{offer}"
            );
            args["expect_account_id"] = json!(account.id);
            args["confirm_unknown_limit"] = json!({
                "offer_id":details["confirm_unknown_limit"]["offer_id"],
                "confirm_extra_charge":details["confirm_unknown_limit"]["may_charge_extra"],
            });
        }
        let before = task_assignments(&mut owner, &task).await;
        let op = Uuid::now_v7();
        assert_hold(&owner.mutation("agent.start", args, op).await);
        under_lock(&core, || {
            assert_eq!(
                core.db()
                    .execute(
                        "UPDATE codex_task_starts SET created_at = ?1 WHERE op_id = ?2",
                        params![now() - 301_000, op.to_string()],
                    )
                    .unwrap(),
                1,
            );
        });
        save_hook_approval(&account, CURRENT_HASH, true);

        let blocker = wait_blocker(&core, op, "codex_hook_limit_confirmation_expired").await;
        assert_eq!(blocker["retryable"], false);
        assert_eq!(held_starts(&mut owner).await[0]["state"], "reorder");
        assert_eq!(task_assignments(&mut owner, &task).await, before);
        assert_no_child_task(launches.try_iter());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_limit_yes_still_serves_the_same_start_after_hook_approval() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    plan(&core, &project, &[(&account, None)], &[], false);
    let at = now() - 60 * 60 * 1000;
    account.reading_at(&core, 20, at + FIVE_HOURS, at);
    fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
    let (task, mut args) = start_request(&mut owner, &project, &account).await;
    let offer = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let confirmation = &offer["error"]["details"]["confirm_unknown_limit"];
    assert!(confirmation["offer_id"].is_string(), "{offer}");
    args["expect_account_id"] = json!(account.id);
    args["confirm_unknown_limit"] = json!({
        "offer_id":confirmation["offer_id"], "confirm_extra_charge":confirmation["may_charge_extra"],
    });

    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args.clone(), op).await);
    save_hook_approval(&account, CURRENT_HASH, true);
    assert_held_order_starts_once(&core, &mut owner, &launches, &task, args, op).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_unknown_limit_yes_refuses_a_changed_codex_model_provider() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let payer = "original@example.invalid";
    fs::write(
        account.home.join(CODEX_ACCOUNT_ANSWER),
        json!({
            "requiresOpenaiAuth":true,
            "account":{"type":"chatgpt","email":payer,"planType":"plus"},
        })
        .to_string(),
    )
    .unwrap();
    let checked = owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await;
    assert_eq!(ok(&checked)["account"]["sign_in"]["identity"], payer);
    plan(&core, &project, &[(&account, None)], &[], false);
    let at = now() - 60 * 60 * 1000;
    account.reading_at(&core, 20, at + FIVE_HOURS, at);
    fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
    let (task, mut args) = start_request(&mut owner, &project, &account).await;
    let offer = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    let confirmation = &offer["error"]["details"]["confirm_unknown_limit"];
    assert!(confirmation["offer_id"].is_string(), "{offer}");
    args["expect_account_id"] = json!(account.id);
    args["confirm_unknown_limit"] = json!({
        "offer_id":confirmation["offer_id"], "confirm_extra_charge":confirmation["may_charge_extra"],
    });

    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);
    assert_no_child_task(launches.try_iter());

    let config = account.home.join("config.toml");
    let current = fs::read_to_string(&config).unwrap();
    fs::write(
        config,
        format!("model_provider = 'local-ollama'\n{current}"),
    )
    .unwrap();
    save_hook_approval(&account, CURRENT_HASH, true);

    let store = core.service().store_handle().unwrap();
    let blocker = wait(
        "the held Codex order refuses its changed model provider",
        || {
            assert!(
                !launches.try_iter().any(|launch| task_launch(&launch)),
                "the old yes must not launch the held task with a different model provider"
            );
            let db = store.lock().unwrap();
            let start = db.codex_task_start(&op.to_string()).unwrap()?;
            let blocker = start.blocker?;
            (blocker.details["reason"] == "codex_hook_payment_changed").then_some(blocker)
        },
    )
    .await;
    assert!(!blocker.retryable);
    assert!(!blocker.admitted);
    assert_eq!(blocker.details["account_id"], account.id);
    assert_eq!(held_starts(&mut owner).await[0]["state"], "reorder");
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unread_vendor_limit_outside_a_plan_allows_the_held_start_after_trust() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let at = now() - 60 * 60 * 1000;
    account.reading_at(&core, 20, at + FIVE_HOURS, at);
    fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
    let (task, args) = start_request(&mut owner, &project, &account).await;

    // Outside a plan an unread vendor limit does not refuse an otherwise eligible owner press.
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args.clone(), op).await);
    save_hook_approval(&account, CURRENT_HASH, true);
    assert_held_order_starts_once(&core, &mut owner, &launches, &task, args, op).await;
}
const LEAD_LETTER: &str = "The lead asks for the complete count";

struct CarriedCodexStart {
    core: Core,
    owner: Client,
    lead: Client,
    launches: mpsc::Receiver<Launch>,
    account: Account,
    project: String,
    worker: Value,
    args: Value,
    op: Uuid,
    letter: Value,
}

impl CarriedCodexStart {
    async fn new() -> Self {
        use super::super::return_dispatch::mutate;

        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let launches = fake_codex_with_current_hook(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let claude = core.account(&mut owner).await;
        let (lead_role, lead_launch) = core
            .launch(&mut owner, &project, &claude, "lead", "lead")
            .await;
        let (mut lead, welcome) = core.capability(&lead_launch).await;
        assert_eq!(welcome["principal"]["kind"], "role");
        assert_eq!(welcome["principal"]["set"], "lead");
        assert_eq!(welcome["principal"]["role_id"], lead_role["role"]["id"]);

        let account = account_with_room(&core, &mut owner).await;
        let args = json!({"project_id":project,"role":{"key":"worker","title":"Worker"},
            "client":"codex","account_id":account.id,"model":"gpt-6.2-sol",
            "cwd":{"kind":"project"},"control":{"set":"worker"}});
        let worker = mutate(&mut owner, "agent.start", args.clone()).await;
        launches
            .recv_timeout(BOUND)
            .expect("the initial Codex worker");
        let mut stop_args = stop(&worker);
        stop_args["stop_now"] = json!(true);
        let stopped = mutate(&mut owner, "agent.stop", stop_args).await;
        assert_eq!(stopped["terminal"]["state"], "exited", "{stopped}");

        let letter = queue_lead_letter(
            &mut lead,
            &project,
            &worker,
            "Count the ledger rows",
            LEAD_LETTER,
        )
        .await;
        assert_eq!(
            letter["dispatcher"],
            json!({"kind":"role","role_id":lead_role["role"]["id"],
                "terminal_id":lead_role["terminal"]["id"],"generation":lead_role["terminal"]["generation"]})
        );

        // The owner presses Start with no task or prompt. The lead's queued letter supplies both.
        let op = Uuid::now_v7();
        assert_hold(&owner.mutation("agent.start", args.clone(), op).await);
        let starts = held_starts(&mut owner).await;
        assert_eq!(starts.as_array().unwrap().len(), 1);
        assert_eq!(starts[0]["start_id"], op.to_string());
        assert_eq!(starts[0]["task_id"], letter["task_id"]);
        assert_eq!(starts[0]["role_id"], worker["role"]["id"]);
        assert_eq!(starts[0]["state"], "waiting");
        assert!(
            launches.try_recv().is_err(),
            "the owner Start is still held"
        );

        Self {
            core,
            owner,
            lead,
            launches,
            account,
            project,
            worker,
            args,
            op,
            letter,
        }
    }

    async fn recall_letter(&mut self) {
        use super::super::return_dispatch::mutate;

        let recalled = mutate(
            &mut self.lead,
            "task.recall",
            json!({"queued_dispatch_id":self.letter["op_id"],"why":"Withdraw the original request"}),
        )
        .await;
        assert_eq!(
            recalled["queued_dispatch"]["state"], "withdrawn",
            "{recalled}"
        );
    }

    async fn release(&mut self, proceed: bool) -> Result<crate::store::Completion, Value> {
        use crate::store::{OperationLookup, codex_task_starts::State};

        if proceed {
            ok(&hook_start_action(&mut self.owner, self.op, "decline").await);
            ok(&hook_start_action(&mut self.owner, self.op, "proceed").await);
        } else {
            save_hook_approval(&self.account, CURRENT_HASH, true);
        }
        let store = self.core.service().store_handle().unwrap();
        let op = self.op.to_string();
        wait("the carried Codex Start to finish or reorder", || {
            let db = store.lock().expect("store poisoned");
            if let Some(start) = db.codex_task_start(&op).unwrap()
                && start.state == State::Reorder
            {
                return Some(Err(json!(start.blocker.unwrap())));
            }
            match db.operation(self.op, now()).unwrap() {
                OperationLookup::Found(row) => row.finished.map(|(_, completion)| Ok(completion)),
                _ => None,
            }
        })
        .await
    }

    async fn assert_reordered(&mut self) {
        let blocker = self
            .release(false)
            .await
            .expect_err("a held Codex Start must reorder when its queued letter changes");
        assert_eq!(
            blocker["details"]["reason"], "codex_hook_start_changed",
            "{blocker}"
        );
        assert_eq!(blocker["retryable"], false);
        let starts = held_starts(&mut self.owner).await;
        assert_eq!(starts.as_array().unwrap().len(), 1);
        assert_eq!(starts[0]["start_id"], self.op.to_string());
        assert_eq!(starts[0]["task_id"], self.letter["task_id"]);
        assert_eq!(starts[0]["state"], "reorder");
        assert_eq!(starts[0]["blocker"], blocker);
        assert!(
            self.launches.try_recv().is_err(),
            "a reordered Start launched Codex"
        );
    }
}

async fn queue_lead_letter(
    lead: &mut Client,
    project: &str,
    worker: &Value,
    title: &str,
    brief: &str,
) -> Value {
    use super::super::return_dispatch::{dispatch, mutate};

    let created = mutate(
        lead,
        "task.create",
        json!({"project_id":project,"kind":"routine","title":title}),
    )
    .await;
    let task = &created["task"]["id"];
    let sent = mutate(lead, "task.dispatch", dispatch(task, worker, "work", brief)).await;
    let letter = &sent["queued_dispatch"];
    assert_eq!(&letter["task_id"], task, "{sent}");
    assert_eq!(letter["target_role_id"], worker["role"]["id"], "{sent}");
    assert_eq!(letter["state"], "queued", "{sent}");
    assert_eq!(letter["reason"], "stopped_by_person", "{sent}");
    assert!(letter["assignment_id"].is_null(), "{sent}");
    letter.clone()
}

async fn carried_task(owner: &mut Client, letter: &Value) -> Value {
    let listed = owner
        .req("task.get", json!({"task":{"task_id":letter["task_id"]}}))
        .await;
    ok(&listed)["task"].clone()
}

fn carried_letter<'a>(task: &'a Value, letter: &Value) -> &'a Value {
    task["queued_dispatches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["op_id"] == letter["op_id"])
        .expect("the lead's original dispatch in the task detail")
}

fn carried_work(task: &Value) -> Vec<&Value> {
    task["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["purpose"] == "work")
        .collect()
}

async fn assert_carried_codex_start_releases_once(proceed: bool) {
    use crate::store::Completion;

    let mut scene = CarriedCodexStart::new().await;
    let completion = scene
        .release(proceed)
        .await
        .expect("the owner's held Start must release the lead's queued letter");
    let Completion::Succeeded(result) = completion else {
        panic!("the carried Start failed after admission: {completion:?}");
    };
    let result = Value::Object(result);
    let assignment_id = &result["assignment_id"];
    assert!(assignment_id.is_string(), "{result}");
    assert_eq!(result["role"]["id"], scene.worker["role"]["id"]);
    assert_eq!(
        result["terminal"]["generation"],
        scene.worker["terminal"]["generation"].as_u64().unwrap() + 1
    );
    let launch = scene
        .launches
        .recv_timeout(BOUND)
        .expect("one Codex launch");
    assert_eq!(
        launch
            .args
            .iter()
            .map(|arg| arg.matches(LEAD_LETTER).count())
            .sum::<usize>(),
        1,
        "the launch must carry the lead's brief once: {:?}",
        launch.args
    );
    let replay = scene
        .owner
        .mutation("agent.start", scene.args.clone(), scene.op)
        .await;
    assert_eq!(&ok(&replay)["assignment_id"], assignment_id);
    assert_eq!(held_starts(&mut scene.owner).await, json!([]));
    let task = carried_task(&mut scene.owner, &scene.letter).await;
    let queued = carried_letter(&task, &scene.letter);
    assert_eq!(queued["state"], "admitted");
    assert_eq!(&queued["assignment_id"], assignment_id);
    assert_eq!(queued["dispatcher"], scene.letter["dispatcher"]);
    let work = carried_work(&task);
    assert_eq!(
        work.len(),
        1,
        "one assignment for the lead's letter: {task}"
    );
    assert_eq!(&work[0]["id"], assignment_id);
    assert_eq!(work[0]["by"], scene.letter["dispatcher"]);
    assert_eq!(work[0]["holder"]["role_id"], scene.worker["role"]["id"]);
    assert!(
        scene.launches.try_recv().is_err(),
        "the lead's letter launched Codex twice"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hook_approval_releases_the_leads_carried_codex_letter_once() {
    assert_carried_codex_start_releases_once(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proceed_releases_the_leads_carried_codex_letter_once() {
    assert_carried_codex_start_releases_once(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_the_carried_codex_start_leaves_the_leads_letter_queued() {
    let mut scene = CarriedCodexStart::new().await;
    ok(&hook_start_action(&mut scene.owner, scene.op, "cancel").await);
    let replay = scene
        .owner
        .mutation("agent.start", scene.args.clone(), scene.op)
        .await;
    assert_eq!(
        replay["error"]["details"]["reason"], "codex_hook_start_cancelled",
        "{replay}"
    );
    assert_eq!(held_starts(&mut scene.owner).await, json!([]));
    let task = carried_task(&mut scene.owner, &scene.letter).await;
    assert_eq!(carried_letter(&task, &scene.letter), &scene.letter);
    assert!(carried_work(&task).is_empty());
    assert!(scene.launches.try_recv().is_err(), "Cancel launched Codex");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawing_the_carried_codex_letter_leaves_the_start_to_reorder() {
    let mut scene = CarriedCodexStart::new().await;
    scene.recall_letter().await;
    scene.assert_reordered().await;
    let task = carried_task(&mut scene.owner, &scene.letter).await;
    assert_eq!(carried_letter(&task, &scene.letter)["state"], "withdrawn");
    assert!(carried_work(&task).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_task_cannot_replace_the_letter_of_a_held_carried_codex_start() {
    let mut scene = CarriedCodexStart::new().await;
    scene.recall_letter().await;
    let replacement = queue_lead_letter(
        &mut scene.lead,
        &scene.project,
        &scene.worker,
        "Count the invoice rows",
        "The lead asks for the invoice count",
    )
    .await;
    assert_ne!(replacement["task_id"], scene.letter["task_id"]);
    assert_eq!(replacement["dispatcher"], scene.letter["dispatcher"]);
    scene.assert_reordered().await;
    let original = carried_task(&mut scene.owner, &scene.letter).await;
    assert_eq!(
        carried_letter(&original, &scene.letter)["state"],
        "withdrawn"
    );
    assert!(carried_work(&original).is_empty());
    let task = carried_task(&mut scene.owner, &replacement).await;
    assert_eq!(carried_letter(&task, &replacement), &replacement);
    assert!(carried_work(&task).is_empty());
}

struct WatcherPause(Arc<crate::pty::tests_hook::Gate>);

impl WatcherPause {
    fn at(step: &'static str, op: Uuid) -> Self {
        Self(crate::pty::tests_hook::park_at(step, &op.to_string()))
    }

    async fn reached(&self, step: &str) {
        tokio::time::timeout(BOUND, self.0.arrived())
            .await
            .unwrap_or_else(|_| panic!("Codex watcher did not reach {step}"));
    }
}

impl Drop for WatcherPause {
    fn drop(&mut self) {
        self.0.open();
    }
}

async fn proceed_over_old_pass(silent_proof: bool) {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, questions) = hook_program(&core, usize::MAX);
    let service = core.service();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (_, args) = start_request(&mut owner, &project, &account).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);

    let step = if silent_proof {
        "Codex proof unanswered"
    } else {
        "Codex release refused"
    };
    let previous = WatcherPause::at(step, op);
    let until = now() + FIVE_HOURS;
    let hold = || super::holds::write_hold(&super::holds::store(&core), &account.id, until);
    if silent_proof {
        save_hook_approval(&account, CURRENT_HASH, true);
    } else {
        hold();
    }
    previous.reached(step).await;
    assert_eq!(questions.load(Ordering::SeqCst), usize::from(silent_proof));
    if silent_proof {
        hold();
    }
    let next = WatcherPause::at("Codex pass after Proceed", op);
    ok(&hook_start_action(&mut owner, op, "decline").await);
    ok(&hook_start_action(&mut owner, op, "proceed").await);
    assert_eq!(held_starts(&mut owner).await[0]["state"], "starting");
    drop(previous);
    next.reached("Codex pass after Proceed").await;

    let starts = held_starts(&mut owner).await;
    assert_eq!(starts[0]["state"], "starting");
    assert!(starts[0]["blocker"].is_null(), "{starts}");
    let (_, retry) = service.pty.test_codex_task_attempt(op).unwrap();
    let failures = service.pty.test_codex_task_failures(op);
    let delay = retry.map(|at| at.saturating_duration_since(std::time::Instant::now()));
    assert!(
        retry.is_none(),
        "{step} delayed Proceed by {delay:?}, failures {failures:?}, no blocker"
    );
    assert_eq!(failures, (0, 0));
    drop(next);

    let blocker = wait_blocker(&core, op, "account_held").await;
    assert_eq!(blocker["retryable"], true);
    assert_eq!(blocker["details"]["until"], timestamp(until));
    assert_eq!(service.pty.test_codex_task_failures(op), (0, 1));
    assert_no_child_task(launches.try_iter());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_codex_release_refusal_cannot_delay_proceed() {
    proceed_over_old_pass(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_silent_codex_proof_cannot_delay_proceed() {
    proceed_over_old_pass(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_person_stop_blocks_both_codex_hook_release_paths() {
    for proceed in [false, true] {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex_with_current_hook(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_room(&core, &mut owner).await;
        let (task, args) = start_request(&mut owner, &project, &account).await;
        let mut initial = args.clone();
        initial.as_object_mut().unwrap().remove("task");
        initial.as_object_mut().unwrap().remove("prompt");
        let first = owner.mutation("agent.start", initial, Uuid::now_v7()).await;
        let first = ok(&first);
        let stop_args = stop(first);
        ok(&owner
            .mutation("agent.stop", stop_args.clone(), Uuid::now_v7())
            .await);
        let before = task_assignments(&mut owner, &task).await;
        let op = Uuid::now_v7();
        assert_hold(&owner.mutation("agent.start", args, op).await);

        let store = core.service().store_handle().unwrap();
        let hold = if proceed {
            let hold = super::holds::hold(&core, &project, &account).await;
            ok(&hook_start_action(&mut owner, op, "decline").await);
            ok(&hook_start_action(&mut owner, op, "proceed").await);
            assert_eq!(held_starts(&mut owner).await[0]["state"], "starting");
            wait_blocker(&core, op, "account_held").await;
            Some(hold)
        } else {
            None
        };
        let later = Uuid::now_v7();
        ok(&owner.mutation("agent.stop", stop_args, later).await);
        if let Some(hold) = hold {
            super::holds::lift(&core, &project, &hold).await;
            core.service().pty.test_retry_codex_task_start(op);
        } else {
            save_hook_approval(&account, CURRENT_HASH, true);
        }

        let blocker = wait("a later person stop must win over the held Codex start", || {
            assert!(
                !launches.try_iter().any(|launch| task_launch(&launch)),
                "ADE-1123: a later person stop must prevent a Codex task launch (proceed={proceed})"
            );
            let db = store.lock().unwrap();
            let held = db.codex_task_start(&op.to_string()).unwrap()?;
            let blocker = held.blocker?;
            (blocker.details["reason"] == "stopped_by_person").then_some(blocker)
        })
        .await;
        assert!(!blocker.retryable);
        assert_eq!(held_starts(&mut owner).await[0]["state"], "reorder");
        assert_eq!(task_assignments(&mut owner, &task).await, before);
        let role = first["role"]["id"].as_str().unwrap();
        let marker = store.lock().unwrap().person_stop(role).unwrap().unwrap();
        assert_eq!(marker.0, later.to_string());
        assert_no_child_task(launches.try_iter());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_unknown_limit_yes_cannot_start_on_a_changed_live_codex_payer() {
    for (proceed, changed) in [(false, true), (true, true), (false, false)] {
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex_with_current_hook(&core);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let account = account_with_room(&core, &mut owner).await;
        let old_payer = "original@example.invalid";
        let reply = |email| {
            json!({"requiresOpenaiAuth":true,
                "account":{"type":"chatgpt","email":email,"planType":"plus"}})
        };
        let path = account.home.join(CODEX_ACCOUNT_ANSWER);
        fs::write(&path, reply(old_payer).to_string()).unwrap();
        let store = core.service().store_handle().unwrap();
        {
            use crate::wire::accounts::{AccountSignIn, SignInSource, SignInState};

            let mut db = store.lock().unwrap();
            let mut row = db.account(&account.id).unwrap().unwrap();
            db.save_live_codex_payer(
                &mut row,
                AccountSignIn {
                    state: SignInState::SignedIn,
                    source: SignInSource::VendorStatus,
                    method: Some("chatgpt".into()),
                    identity: Some(old_payer.into()),
                    plan: Some("plus".into()),
                    ..AccountSignIn::default()
                },
                now(),
            )
            .unwrap();
        }
        plan(&core, &project, &[(&account, None)], &[], false);
        let at = now() - 60 * 60 * 1000;
        account.reading_at(&core, 20, at + FIVE_HOURS, at);
        fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
        let (task, mut args) = start_request(&mut owner, &project, &account).await;
        let offer = owner
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        let confirmation = &offer["error"]["details"]["confirm_unknown_limit"];
        assert!(confirmation["offer_id"].is_string(), "{offer}");
        args["expect_account_id"] = json!(account.id);
        args["confirm_unknown_limit"] = json!({
            "offer_id": confirmation["offer_id"],
            "confirm_extra_charge": confirmation["may_charge_extra"],
        });
        let before = task_assignments(&mut owner, &task).await;
        let op = Uuid::now_v7();
        assert_hold(&owner.mutation("agent.start", args.clone(), op).await);
        assert_eq!(
            store
                .lock()
                .unwrap()
                .account(&account.id)
                .unwrap()
                .unwrap()
                .account
                .sign_in
                .identity
                .as_deref(),
            Some(old_payer),
            "the person confirmed on the original payer before the change"
        );
        if proceed {
            ok(&hook_start_action(&mut owner, op, "decline").await);
            assert_eq!(held_starts(&mut owner).await[0]["state"], "declined");
        }

        if changed {
            fs::write(&path, reply("different@example.invalid").to_string()).unwrap();
        }
        if proceed {
            ok(&hook_start_action(&mut owner, op, "proceed").await);
        } else {
            save_hook_approval(&account, CURRENT_HASH, true);
        }

        if changed {
            let blocker = wait("the old Yes must refuse the changed Codex payer", || {
                assert!(
                    !launches.try_iter().any(|launch| task_launch(&launch)),
                    "ADE-1123: the old Yes must not launch on a different payer (proceed={proceed})"
                );
                let db = store.lock().unwrap();
                let start = db.codex_task_start(&op.to_string()).unwrap()?;
                let blocker = start.blocker?;
                (blocker.details["reason"] == "codex_hook_payment_changed").then_some(blocker)
            })
            .await;
            assert!(!blocker.retryable);
            assert!(!blocker.admitted);
            assert_eq!(blocker.details["account_id"], account.id);
            assert_eq!(held_starts(&mut owner).await[0]["state"], "reorder");
            assert_eq!(task_assignments(&mut owner, &task).await, before);
            assert_no_child_task(launches.try_iter());
        } else {
            assert_held_order_starts_once(&core, &mut owner, &launches, &task, args, op).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reordered_codex_start_does_not_silence_the_next_order_on_the_same_home() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    capture_hook_notices(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let first = owner
        .mutation(
            "agent.start",
            json!({"project_id":project,"role":{"key":"worker","title":"Worker"},
               "client":"codex","account_id":account.id,"model":"gpt-6.2-sol",
               "cwd":{"kind":"project"},"control":{"set":"worker"}}),
            Uuid::now_v7(),
        )
        .await;
    let first = ok(&first);
    ok(&owner
        .mutation("agent.stop", stop(first), Uuid::now_v7())
        .await);
    let (_, args) = start_request(&mut owner, &project, &account).await;
    let old = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, old).await);
    wait("the original order's approval notice", || {
        let notices = core.service().notifications.test_desktop_notices();
        notices
            .iter()
            .any(|n| n.address == Some(crate::remote::waiting_address(&old.to_string())))
            .then_some(())
    })
    .await;
    drop(owner);
    core.restart();
    capture_hook_notices(&core);
    let mut owner = core.owner().await;
    let previous = wait("the original prompt was lost at restart", || {
        let store = core.service().store_handle().unwrap();
        let db = store.lock().unwrap();
        db.codex_task_start(&old.to_string())
            .unwrap()
            .filter(|row| row.state == crate::store::codex_task_starts::State::Reorder)
    })
    .await;
    assert!(previous.notified);
    let (_, mut second) = start_request(&mut owner, &project, &account).await;
    second["role"] = json!({"title":"Second worker","key":"second"});
    let new = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", second, new).await);
    let current = core
        .service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .codex_task_start(&new.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(current.home, previous.home);
    assert_eq!(current.hook_revision, previous.hook_revision);
    let address = crate::remote::waiting_address(&new.to_string());
    let notices = wait(
        "a reordered Codex start must not silence the next approval notice",
        || {
            let notices = core.service().notifications.test_desktop_notices();
            notices
                .iter()
                .any(|n| n.address.as_ref() == Some(&address))
                .then_some(notices)
        },
    )
    .await;
    assert_eq!(notices.len(), 1);
    assert_no_child_task(launches.try_iter());
}

// Road 6 of the linked key (ADE-924): a key linked to the account while its Codex start waits
// changes who pays, so the order ends at its next pass under the changed payer and never reaches
// the key. Spending switched off during the wait belongs to ADE-1111.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_codex_start_whose_account_became_a_linked_key_stops_with_the_changed_payer() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    capture_hook_notices(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);
    wait("the held start's notice", || {
        let notices = core.service().notifications.test_desktop_notices();
        (!notices.is_empty()).then_some(())
    })
    .await;

    key_without_limit::mark_key_without_limit(&core, &account);
    save_hook_approval(&account, CURRENT_HASH, true);

    let blocker = wait_blocker(&core, op, "codex_hook_payment_changed").await;
    assert_eq!(blocker["retryable"], false, "{blocker}");
    assert_eq!(blocker["details"]["account_id"], account.id, "{blocker}");
    let starts = held_starts(&mut owner).await;
    assert_eq!(starts.as_array().unwrap().len(), 1, "{starts}");
    assert_eq!(starts[0]["start_id"], op.to_string(), "{starts}");
    assert_eq!(starts[0]["state"], "reorder", "{starts}");
    assert_eq!(starts[0]["blocker"], blocker, "{starts}");

    // The order is over: a look that is due at once does not try it again.
    let service = core.service();
    let passes = service
        .pty
        .test_codex_task_attempt(op)
        .map(|(passes, _)| passes);
    assert!(passes.is_some(), "the held order was looked at");
    service.pty.test_retry_codex_task_start(op);
    assert_eq!(held_starts(&mut owner).await, starts);
    assert_eq!(
        service
            .pty
            .test_codex_task_attempt(op)
            .map(|(passes, _)| passes),
        passes,
        "a refused order must not be tried again"
    );
    assert_eq!(
        service.notifications.test_desktop_notices().len(),
        1,
        "the person is told of the held start once"
    );
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
    linked_key_roads::assert_no_key_handed_out(&core);
}

/// Links a key to the account of a held order and stamps the order with the key's payment terms,
/// in one hold of the store, so that no look at the order sees the one without the other. The
/// watcher is parked before it reads the orders, so none that it read earlier is looked at after.
fn link_key_under_the_held_start(core: &Core, account: &Account, op: Uuid) {
    use crate::wire::{
        account_keys::{AccountKey, AccountKeyState},
        accounts::AccountKind,
    };
    use ade_platform::{Interaction, SecretKey, SecretValue};

    struct OpenOnDrop(std::sync::Arc<crate::pty::tests_hook::Gate>);
    impl Drop for OpenOnDrop {
        fn drop(&mut self) {
            self.0.open();
        }
    }

    let service = core.service();
    let before_read = OpenOnDrop(crate::pty::tests_hook::park_at(
        "before the held Codex starts are read",
        &service.status_data().core.instance_id.to_string(),
    ));
    assert!(
        before_read.0.parks_within(BOUND),
        "the watcher did not come to its next read of the held orders"
    );
    let slot = Uuid::now_v7();
    let name = SecretKey {
        account: format!("account-key:{}:{slot}", account.id),
    };
    let stand_in = SecretValue::new(format!("stand-in-{}", Uuid::now_v7()).into_bytes()).unwrap();
    (service.platform.secrets)
        .set(&name, "Stand-in", &stand_in, Interaction::NotAllowed)
        .unwrap();
    let handle = service.store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let mut row = store.account(&account.id).unwrap().unwrap();
    row.account.kind = AccountKind::ApiKey;
    row.account.key = Some(AccountKey {
        state: AccountKeyState::Stored,
        added_at: row.account.created_at.clone(),
        checked_at: row.account.created_at.clone(),
        previous_key_use: None,
        cleanup_pending: false,
        cleanup_op_id: None,
        slot: Some(slot),
        replaced_at: None,
        check_requested_at: None,
        check_accepted_at: None,
    });
    store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
    (service.pty).test_stamp_codex_task_payment(&service, &mut store, op);
}

// The held Codex start of ADE-1111: the order waits on a linked key whose spending is on, and the
// person switches the spending off before the hooks are trusted. At its release the order gets one
// try, stops for good with `key_spending_off`, starts nothing and is never given the key.
//
// No road can hold a start on a linked key at this head: every such start is refused before it is
// held. So the scene is made through the store: the start is held on the account before its key,
// the key is linked under it and the order stamped with the key's payment terms, and only then do
// the real operations switch spending on and off. The refusal itself does not yet tell spending on
// from off. The real road, a start held on a key that could start, is owed by the card that wires
// starts to the gateway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_codex_start_on_a_linked_key_stops_when_its_spending_is_switched_off() {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_with_current_hook(&core);
    capture_hook_notices(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = account_with_room(&core, &mut owner).await;
    let (task, args) = start_request(&mut owner, &project, &account).await;
    let before = task_assignments(&mut owner, &task).await;
    let op = Uuid::now_v7();
    assert_hold(&owner.mutation("agent.start", args, op).await);
    wait("the held start's notice", || {
        let notices = core.service().notifications.test_desktop_notices();
        (!notices.is_empty()).then_some(())
    })
    .await;

    link_key_under_the_held_start(&core, &account, op);
    spending::turn_spending_on(&mut owner, &account, 2000, 0).await;
    // A look at the order while its spending is on leaves it waiting for the hooks.
    let service = core.service();
    let looked = |op| (service.pty.test_codex_task_attempt(op)).map(|(passes, _)| passes);
    let seen = looked(op);
    assert!(seen.is_some(), "the held order was looked at");
    service.pty.test_retry_codex_task_start(op);
    wait("a look at the order on the key", || {
        (looked(op) > seen).then_some(())
    })
    .await;
    let waiting = held_starts(&mut owner).await;
    assert_eq!(waiting.as_array().unwrap().len(), 1, "{waiting}");
    assert_ne!(waiting[0]["state"], "reorder", "{waiting}");

    let off = owner
        .mutation(
            "account.spending_set",
            json!({
                "account_id": account.id, "expected_revision": 1, "on": false,
                "limit": {"amount_minor":2000, "currency":"USD", "period":"month"},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(ok(&off)["account"]["spending"]["on"], false, "{off}");
    save_hook_approval(&account, CURRENT_HASH, true);

    let blocker = wait_blocker(&core, op, "key_spending_off").await;
    assert_eq!(blocker["code"], "account_unusable", "{blocker}");
    assert_eq!(blocker["retryable"], false, "{blocker}");
    assert_eq!(blocker["details"]["account_id"], account.id, "{blocker}");
    let starts = held_starts(&mut owner).await;
    assert_eq!(starts.as_array().unwrap().len(), 1, "{starts}");
    assert_eq!(starts[0]["start_id"], op.to_string(), "{starts}");
    assert_eq!(starts[0]["state"], "reorder", "{starts}");
    assert_eq!(starts[0]["blocker"], blocker, "{starts}");

    // The order is over: a look that is due at once does not try it again.
    let passes = looked(op);
    service.pty.test_retry_codex_task_start(op);
    assert_eq!(held_starts(&mut owner).await, starts);
    assert_eq!(
        looked(op),
        passes,
        "a refused order must not be tried again"
    );
    assert_eq!(
        service.notifications.test_desktop_notices().len(),
        1,
        "the person is told of the held start once"
    );
    assert_eq!(task_assignments(&mut owner, &task).await, before);
    assert_no_child_task(launches.try_iter());
    linked_key_roads::assert_no_key_handed_out(&core);
}
