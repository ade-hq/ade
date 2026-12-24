//! Each launch names the step in force (strictness.md 5, adapters.md 4.6).

use super::*;
use crate::wire::{
    strictness::{Strictness, StrictnessStep},
    tasks::TaskActor,
};

const ENDS: &str = "\nThe brief of a task names that task's own step, which goes before this one.";
const USUAL: &str = "\nStrictness usual, for this project since 2026-01-02.\nWrite tests for what you change and run those. ";
const ON_TRY: &str = "\nStrictness draft, set by the person on 2026-01-02 for the branch try: this place may break and lose its data.\nWrite and run no tests. ";

fn set(core: &Core, project: &str, branch: Option<&str>, step: Option<StrictnessStep>) {
    let chosen = step.map(|step| Strictness {
        step,
        own: None,
        by: TaskActor::Owner,
        at: "2026-01-02T03:04:05.000Z".into(),
    });
    let change = Change::SetStrictness {
        project,
        branch,
        strictness: chosen.as_ref(),
    };
    let store = core.service().store_handle().unwrap();
    store.lock().unwrap().apply(&[change]).unwrap();
}

fn assert_told(launch: &Launch, says: &[&str], silent: &[&str]) {
    let told = told(launch);
    assert!(told.starts_with("Do all that was asked, "), "{told}");
    for words in says {
        assert!(told.contains(words), "{words}: {told}");
    }
    for words in silent {
        assert!(!told.contains(words), "{words}: {told}");
    }
}

/// Event: a new project starts at `usual`, and nobody has read its merge policy yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_launch_of_a_pm_names_the_step_of_its_project() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set(&core, &pair.project, None, Some(StrictnessStep::Usual));
    let started = start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let first = last_launch(&core);
    let usual =
        format!("{USUAL}One other agent reviews it. The merge waits for CI on its commit. Compare");
    let main = "Without a task it goes by the step of main.\n";
    assert_told(&first, &[&usual, main], &[]);
    assert!(told(&first).ends_with(ENDS), "{}", told(&first));

    // The person sets another one, and then takes it away.
    set(&core, &pair.project, None, Some(StrictnessStep::Draft));
    let started = relaunch(&mut owner, &started, "new").await;
    let draft = "\nStrictness draft, set by the person on 2026-01-02 for this project: this place";
    assert_told(&last_launch(&core), &[draft], &["Strictness usual"]);
    set(&core, &pair.project, None, None);
    relaunch(&mut owner, &started, "new").await;
    assert_told(&last_launch(&core), &[], &["Strictness", ENDS]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_is_told_the_step_of_the_task_it_works_on() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set(&core, &pair.project, None, Some(StrictnessStep::Usual));
    let branch = Some("try");
    set(&core, &pair.project, branch, Some(StrictnessStep::Draft));
    let (project, account) = (&pair.project, &pair.first.id);
    let (_, lead) = core
        .launch(&mut owner, project, account, "lead", "lead")
        .await;
    assert_told(&lead, &[USUAL], &["Strictness draft"]);

    // Without a task it goes by the folder, and a reviewer has no author yet.
    let (_, idle) = core
        .launch(&mut owner, project, account, "tester", "worker")
        .await;
    assert_told(&idle, &[USUAL, ENDS], &["Strictness draft"]);
    let (_, reviewer) = core
        .launch(&mut owner, project, account, "reader", "reviewer")
        .await;
    assert_told(&reviewer, &[], &["Strictness", "The author worked"]);

    let mut lead = core.capability(&lead).await.0;
    let args = json!({"project_id":project, "kind":"research", "title":"Report"});
    let created = lead.mutation("task.create", args, Uuid::now_v7()).await;
    let task = ok(&created)["task"]["id"].clone();
    let target = json!({"branch":"try", "remote":null}).to_string();
    core.db()
        .execute("UPDATE tasks SET target = ?1", [target])
        .unwrap();
    let args = json!({"project_id":project, "role":{"key":"builder","title":"Builder"},
        "client":"claude_code", "account_id":account, "cwd":{"kind":"project"},
        "control":{"set":"worker"}, "task":{"task_id":task,"purpose":"work"}});
    let started = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&started).clone();
    let first = last_launch(&core);
    assert_told(&first, &[ON_TRY, ENDS], &["Strictness usual"]);
    let brief = first.args.last().unwrap();
    assert!(brief.contains(ON_TRY), "{brief}");

    let _peer = verified_claude(&core, &started["terminal"], &first, false).await;
    relaunch(&mut owner, &started, "resume").await;
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &first);
    assert_told(&resumed, &[ON_TRY, ENDS], &["Strictness usual"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_one_agent_is_told_its_step_and_of_no_review() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    waiting_agent(&core, &pair.project);
    set(&core, &pair.project, None, Some(StrictnessStep::Usual));
    start_agent(&mut owner, &pair.project).await;
    let launch = last_launch(&core);
    let told = told(&launch);
    assert!(told.starts_with(&introduced()), "{told}");
    let usual = format!("{USUAL}Compare the checksum only of someone else's program");
    assert!(told.contains(&usual), "{told}");
    for words in ["reviews it", "waits for CI", ENDS] {
        assert!(!told.contains(words), "{words}: {told}");
    }
}
