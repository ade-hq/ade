//! Roads onto a linked key that the other key cases leave out (ADE-924).
use super::{
    super::return_dispatch::{dispatch, mutate, settled},
    key_without_limit::mark_key_without_limit,
    *,
};

const NEXT_BRIEF: &str = "Use the full count in the second report";

/// No launch of this core was marked as running on a linked key or given one.
pub(super) fn assert_no_key_handed_out(core: &Core) {
    let handed: i64 = core
        .db()
        .query_row(
            "SELECT count(*) FROM generations
             WHERE json_extract(launch, '$.adapter.uses_owned_key') = 1
                OR json_extract(launch, '$.adapter.owned_key_slot') IS NOT NULL
                OR json_extract(launch, '$.adapter.owned_key_handed_at') IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(handed, 0, "a launch was given the linked key");
}

struct Team {
    project: String,
    pm: Client,
    lead: Client,
    lead_role: Value,
}

/// A worker that handed in once and has the lead's next order waiting for it.
struct Waiting {
    role: Value,
    launch: Launch,
    task: Value,
    queued: Uuid,
    _hook: Client,
}

impl Team {
    async fn start(core: &Core, owner: &mut Client, project: &str, account: &Account) -> Self {
        let (_, pm) = core.launch(owner, project, &account.id, "pm", "pm").await;
        let (lead_role, lead) = core
            .launch(owner, project, &account.id, "lead", "lead")
            .await;
        Self {
            project: project.into(),
            pm: core.capability(&pm).await.0,
            lead: core.capability(&lead).await.0,
            lead_role,
        }
    }

    async fn waiting_worker(
        &mut self,
        core: &Core,
        owner: &mut Client,
        account: &Account,
        key: &str,
    ) -> Waiting {
        let (role, launch) = core
            .launch(owner, &self.project, &account.id, key, "worker")
            .await;
        assert_home(&launch, account);
        let hook = verified_claude(core, &role["terminal"], &launch, false).await;
        let (mut worker, _) = core.capability(&launch).await;
        let created = mutate(
            &mut self.pm,
            "task.create",
            json!({"project_id":self.project,"kind":"research","title":key}),
        )
        .await;
        let task = created["task"]["id"].clone();
        mutate(
            &mut self.pm,
            "task.dispatch",
            dispatch(&task, &self.lead_role, "lead", "Coordinate the report"),
        )
        .await;
        mutate(
            &mut self.lead,
            "task.dispatch",
            dispatch(&task, &role, "work", "Write the report"),
        )
        .await;
        mutate(
            &mut worker,
            "task.return",
            json!({"task_id":task,"result":"ready","summary":"Ready","report":"Initial report"}),
        )
        .await;
        let queued = Uuid::now_v7();
        let reply = self
            .lead
            .mutation(
                "task.dispatch",
                dispatch(&task, &role, "work", NEXT_BRIEF),
                queued,
            )
            .await;
        assert_eq!(
            ok(&reply)["queued_dispatch"]["reason"],
            "author_running",
            "{reply}"
        );
        Waiting {
            role,
            launch,
            task,
            queued,
            _hook: hook,
        }
    }
}

// Road 3: the project's Start goes through every held role by itself, so one role on a linked
// key must be named and must not keep the others from their work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_start_names_the_role_held_on_a_linked_key_and_starts_the_others() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut team = Team::start(&core, &mut owner, &pair.project, &pair.second).await;
    let keyed = team
        .waiting_worker(&core, &mut owner, &pair.first, "keyed")
        .await;
    let other = team
        .waiting_worker(&core, &mut owner, &pair.second, "other")
        .await;

    let stopped = mutate(
        &mut owner,
        "project.agents.stop_all",
        json!({"project_id":pair.project}),
    )
    .await;
    let rows = stopped["held_projects"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{stopped}");
    let held = rows[0]["role_ids"].as_array().unwrap();
    assert_eq!(held.len(), 2, "{stopped}");
    assert!(held.contains(&keyed.role["role"]["id"]), "{stopped}");
    assert!(held.contains(&other.role["role"]["id"]), "{stopped}");
    assert_no_launch(&core);

    mark_key_without_limit(&core, &pair.first);
    let started = mutate(
        &mut owner,
        "project.agents.start_all",
        json!({"project_id":pair.project}),
    )
    .await;

    let failures = started["failures"].as_array().unwrap();
    assert_eq!(
        failures.len(),
        1,
        "only the keyed role is refused: {started}"
    );
    assert_eq!(
        failures[0]["role_id"], keyed.role["role"]["id"],
        "{started}"
    );
    assert_eq!(
        failures[0]["error"]["details"]["reason"], "key_spending_off",
        "{started}"
    );
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.second, &other.launch);
    settled(&mut owner, &other.task, other.queued, "admitted").await;
    assert!(
        matches!(
            core.launches.recv_timeout(BOUND),
            Err(mpsc::RecvTimeoutError::Timeout)
        ),
        "the role on the linked key must stay stopped"
    );
    let state: String = core
        .db()
        .query_row(
            "SELECT state FROM task_dispatch_queue WHERE op_id = ?1",
            [keyed.queued.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(state, "admitted", "the keyed role's order was handed over");
    assert_no_key_handed_out(&core);
}
