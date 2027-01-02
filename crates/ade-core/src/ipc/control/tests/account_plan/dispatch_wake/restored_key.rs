use super::*;
use crate::ipc::control::tests::account_plan::{
    key_without_limit::mark_key_without_limit,
    spending::{spending, start_line, turn_spending_on},
};

// No road starts an agent or queues a dispatch for it on a linked key at this head, with spending
// on too. So the scene is made in this order: the worker starts on a subscription, its dispatch is
// queued and held before the queue's first look, and only then does the account get its key through
// the store and its spending through the real operation. The backup holds them together. The real
// road, a worker started on a key that could start, is owed by the card that wires starts to the
// gateway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restoring_a_backup_switches_spending_off_before_queued_dispatch_can_start() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut team = Team::start(&core).await;
    let account = Account::register(
        &core,
        &mut team.owner,
        "worker-subscription",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let (first, launch) = core
        .launch(
            &mut team.owner,
            &team.project,
            &account.id,
            "worker",
            "worker",
        )
        .await;
    let mut peer = verified_claude(&core, &first["terminal"], &launch, false).await;
    idle(&core, &mut peer, &first["terminal"], &launch).await;
    let (worker, resumed) = team.resume(&first, &core.launches).await;
    let _resumed_peer = verified_claude(&core, &worker["terminal"], &resumed, true).await;
    let terminal = &worker["terminal"];
    let args = team.assignment(&worker, "Spending before restore").await;
    let task = args["task_id"].clone();

    let operations = core.service().pty.project_role_operations(&team.project);
    let look = (core.service().pty).park_before_dispatch_pass(task.as_str().unwrap());
    let first_look = look.clone();
    let (ready, held) = tokio::sync::oneshot::channel();
    let (release, released) = tokio::sync::oneshot::channel();
    let fence = tokio::task::spawn_blocking(move || {
        let _guard = operations.lock().unwrap();
        ready.send(()).unwrap();
        let _ = released.blocking_recv();
        first_look.open();
    });
    held.await.unwrap();
    let answer = dispatch(&mut team.owner, args).await;
    let queued = ok(&answer)["queued_dispatch"]["op_id"].clone();
    assert!(
        queued.is_string(),
        "the dispatch must enter the queue: {answer}"
    );
    let detail = task_detail(&mut team.owner, &task).await;
    assert_eq!(detail["queued_dispatches"][0]["state"], "queued");
    assert!(
        look.parks_within(BOUND),
        "the queue did not come to its first look"
    );
    mark_key_without_limit(&core, &account);
    turn_spending_on(&mut team.owner, &account, 300, 0).await;
    let detail = task_detail(&mut team.owner, &task).await;
    assert_eq!(detail["queued_dispatches"][0]["state"], "queued");

    let backup = {
        let db = core.db();
        let version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let backup = core
            .root
            .path()
            .join(format!("ade-v{version}-20261228T000000.000000000Z.sqlite3"));
        db.execute("VACUUM INTO ?1", [backup.to_str().unwrap()])
            .unwrap();
        backup
    };
    core.service().pty.begin_stop();
    release.send(()).unwrap();
    fence.await.unwrap();

    let platform = core.machine.another_instance();
    crate::store::restore(
        platform.paths.as_ref(),
        core.lifetime.as_ref(),
        &backup,
        BOUND,
    )
    .expect("the queued dispatch was in a valid offline backup");
    core.thread.take().unwrap().join().unwrap().unwrap();
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let (service, thread) = Core::serve(platform, &bin, core.program_files.as_deref(), false, None);
    core.service = service;
    core.thread = Some(thread);

    let mut owner = core.owner().await;
    let policy = spending(&mut owner, &account).await;
    assert_eq!(policy["on"], false, "{policy}");
    assert_eq!(policy["restored"], true, "{policy}");
    assert_eq!(policy["limit"]["amount_minor"], 300);

    let detail = tokio::time::timeout(BOUND, async {
        loop {
            let detail = task_detail(&mut owner, &task).await;
            let entry = &detail["queued_dispatches"][0];
            assert_eq!(entry["op_id"], queued);
            if entry["state"] != "queued" {
                return detail;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the restored dispatch must not wait silently");
    let refusal = &detail["queued_dispatches"][0];
    assert_eq!(refusal["state"], "refused", "{refusal}");
    assert_eq!(
        refusal["error"]["details"]["reason"], "key_spending_restored",
        "{refusal}"
    );
    assert_no_letter(&core, &worker);
    assert!(terminal_generation(&core, terminal, 3).is_none());
    assert!(core.machine.identity_of(resumed.pid).is_none());

    let pressed = start_line(&mut owner, &team.project, &account, "after-restore").await;
    assert_eq!(
        pressed["error"]["details"]["reason"], "key_spending_restored",
        "{pressed}"
    );
    assert_no_launch(&core);
}
