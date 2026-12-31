//! Each launch names the step in force (strictness.md 5, adapters.md 4.6).

use super::*;
use crate::{
    agents::HOOK_FEATURES,
    wire::{
        agents::PROMPT_CONTEXT_OP,
        strictness::{Strictness, StrictnessStep},
        tasks::TaskActor,
    },
};

const ENDS: &str = "\nThe brief of a task names that task's own step, which goes before this one.";
const USUAL: &str = "\nStrictness usual, for this project since 2026-01-02.\nWrite tests for what you change and run those. ";
const ON_TRY: &str = "\nStrictness draft, set by the person on 2026-01-02 for the branch try: this place may break and lose its data.\nWrite and run no tests. ";
const FAST_ON_TRY: &str = "\nStrictness fast, set by the person on 2026-01-02 for the branch try: this place may break and lose its data.\nWrite and run no tests. Go through the main path of the result once, then hand it in. ";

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
    let owner_language =
        "Speak with the owner in English, unless they write to you in another language.";
    let team_language = "For internal work read by agents, including plans, briefs, agent mail, hand-ins, reviews and handovers, follow any explicit internal document language in the registered project's root AGENTS.md. Use English if that file gives no clear language for this work. Follow this instruction for this launch in place of earlier ADE defaults for internal writing. Use the owner's language for board titles, board summaries and reports for the owner. Follow project rules for code and commit messages. Quote the owner's words and interface text as written.";
    let rules = super::team_rules::standing_rules("pm");
    let ending = format!("{ENDS}\n\n{rules}\n\n{owner_language}\n{team_language}");
    assert!(told(&first).ends_with(&ending), "{}", told(&first));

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
async fn a_pm_in_the_russian_interface_keeps_english_strictness_and_team_instructions() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    fs::write(
        core.service()
            .platform
            .paths
            .dirs()
            .state
            .join("ui-settings.json"),
        r#"{"language":"ru"}"#,
    )
    .unwrap();
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set(&core, &pair.project, None, Some(StrictnessStep::Usual));
    start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let launch = last_launch(&core);
    assert_told(&launch, &[USUAL, ENDS], &[]);
    let rules = super::team_rules::standing_rules("pm");
    let ending = format!(
        "{ENDS}\n\n{rules}\n\nSpeak with the owner in Russian, unless they write to you in another language.\nFor internal work read by agents, including plans, briefs, agent mail, hand-ins, reviews and handovers, follow any explicit internal document language in the registered project's root AGENTS.md. Use English if that file gives no clear language for this work. Follow this instruction for this launch in place of earlier ADE defaults for internal writing. Use the owner's language for board titles, board summaries and reports for the owner. Follow project rules for code and commit messages. Quote the owner's words and interface text as written."
    );
    let actual = told(&launch);
    assert!(actual.ends_with(&ending), "{actual}");
    let cyrillic = regex::Regex::new(r"\p{Cyrillic}").unwrap();
    assert!(!cyrillic.is_match(actual), "{actual}");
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

    // The person sets another step for the branch, and the next launch tells it.
    let _peer = verified_claude(&core, &started["terminal"], &first, false).await;
    set(&core, &pair.project, branch, Some(StrictnessStep::Fast));
    relaunch(&mut owner, &started, "resume").await;
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &first);
    let old = ["Strictness draft", "Strictness usual"];
    assert_told(&resumed, &[FAST_ON_TRY, ENDS], &old);
}

/// Events: the person presses Draft and writes "go on" in the tab, first with a forwarder from
/// before this; then they press Fast, and the agent is started again before it read of that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_prompt_brings_a_changed_step_once_and_a_new_launch_closes_the_notice() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set(&core, &pair.project, None, Some(StrictnessStep::Usual));
    let project = json!({"project_id": pair.project});
    ok(&owner.req("task.policy.get", project).await);
    let started = start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let first = last_launch(&core);
    let terminal = &started["terminal"];
    let _peer = verified_claude(&core, terminal, &first, false).await;
    let args = json!({"terminal_id": terminal["id"], "generation": terminal["generation"],
        "session_id": first.session});
    let (mut older, _) = core.hello(first.pid, None, &["agents"]).await;
    let (mut hook, _) = core.hello(first.pid, None, HOOK_FEATURES).await;
    let unread = || -> i64 {
        let unread = "SELECT count(*) FROM messages WHERE state IN ('queued', 'delivered')
            AND json_extract(notice, '$.event') = 'strictness_changed'";
        core.db().query_row(unread, [], |row| row.get(0)).unwrap()
    };
    let nothing = json!({"phone": false});
    let answer = hook.req(PROMPT_CONTEXT_OP, args.clone()).await;
    assert_eq!(ok(&answer), &nothing);

    set(&core, &pair.project, None, Some(StrictnessStep::Draft));
    let answer = older.req(PROMPT_CONTEXT_OP, args.clone()).await;
    assert_eq!(ok(&answer), &nothing);
    assert_eq!(unread(), 1);
    let answer = hook.req(PROMPT_CONTEXT_OP, args.clone()).await;
    let step = ok(&answer)["step"].as_str().unwrap();
    let begins =
        "The person changed how strict to work for this project: draft, was usual. It counts";
    assert!(step.starts_with(begins), "{step}");
    assert!(step.contains("\nWrite and run no tests. "), "{step}");
    let answer = hook.req(PROMPT_CONTEXT_OP, args).await;
    assert_eq!(ok(&answer), &nothing);
    wait("the notice is read", || (unread() == 0).then_some(())).await;

    set(&core, &pair.project, None, Some(StrictnessStep::Fast));
    assert_eq!(unread(), 1);
    relaunch(&mut owner, &started, "new").await;
    assert_told(
        &last_launch(&core),
        &["\nStrictness fast, "],
        &["Strictness draft"],
    );
    assert_eq!(unread(), 0);
}

/// Git answers as in the fixture, but not where the project's origin is.
fn git_without_the_origin(core: &Core) {
    let team = core.root.path().canonicalize().unwrap().join("team");
    core.machine.register_program(
        core.root.path().join("bin/git"),
        Arc::new(move |ctx: ProcCtx, args| {
            let answer = match args.last().map(String::as_str) {
                Some("--version") => "git version 2.49.0\n".into(),
                Some("--show-toplevel") => format!("{}\n", team.display()),
                Some("--git-common-dir") => format!("{}\n", team.join(".git").display()),
                _ => {
                    ctx.exit(1);
                    return;
                }
            };
            ctx.write_out(answer.as_bytes()).unwrap();
            ctx.exit(0);
        }),
    );
}

/// Event: Git is slow and does not say in time where the origin of a new project is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_that_cannot_read_the_step_goes_without_it_and_the_trace_says_so() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let unreadable = || {
        let trace = core.trace.0.lock().unwrap();
        let stage = Stage::Core("introduction.step_unreadable");
        trace.iter().filter(|event| event.stage == stage).count()
    };
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    git_without_the_origin(&core);
    let started = start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    assert_told(&last_launch(&core), &[], &["Strictness", ENDS]);
    assert_eq!(unreadable(), 0, "nobody chose a step");

    set(&core, &pair.project, None, Some(StrictnessStep::Usual));
    let started = relaunch(&mut owner, &started, "new").await;
    assert_told(&last_launch(&core), &[], &["Strictness", ENDS]);
    assert_eq!(unreadable(), 1);

    pack_git(&core, true);
    relaunch(&mut owner, &started, "new").await;
    assert_told(&last_launch(&core), &[USUAL, ENDS], &[]);
    assert_eq!(unreadable(), 1);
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
