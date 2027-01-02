//! The person sees who asked for the start, what the account refused, and when its limit resets.
use super::*;
use crate::pty::tests_hook;

/// What a page of this build names in its hello.
const FEATURE: &str = "refused_starts";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    /// The previous generation has exited.
    Start,
    Relaunch,
    Promotion,
}

const ASKED: [Asked; 3] = [Asked::Start, Asked::Relaunch, Asked::Promotion];

struct Scene {
    case: Case,
    pm: Client,
    worker: Working,
    page: Client,
}

async fn page_of(core: &Core) -> Client {
    let features: Vec<&str> = FEATURES.iter().copied().chain([FEATURE]).collect();
    core.hello(core.owner_pid, None, &features).await.0
}

async fn tabs(client: &mut Client, project: &str) -> Vec<Value> {
    let list = json!({"project_id": project});
    let listed = client.req("terminal.list", list).await;
    ok(&listed)["terminals"].as_array().unwrap().clone()
}

fn lines_of(tab: &Value) -> Vec<Value> {
    tab["refused_starts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

impl Scene {
    /// A PM, and a worker that is idle or has been stopped.
    async fn new(asked: Asked) -> Self {
        let (mut case, pm, worker) = Case::with_an_agent(AccountClient::ClaudeCode).await;
        leave_the_plan(&mut case, Road::InNoPlanResumed).await;
        if asked == Asked::Start {
            let id = worker.terminal()["id"].as_str().unwrap();
            tests_hook::tree(&case.core.service().pty, id)
                .signal(ade_platform::Signal::Terminate)
                .unwrap();
            wait("the worker's process has exited", || {
                let state: String = case
                    .core
                    .db()
                    .query_row("SELECT state FROM terminals WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })
                    .unwrap();
                (state == "exited").then_some(())
            })
            .await;
        }
        let page = page_of(&case.core).await;
        Self {
            case,
            pm,
            worker,
            page,
        }
    }

    /// What the account says from now on.
    fn stands_at(&self, limit: Limit, reset: i64) {
        if limit == Limit::Unknown {
            *self.case.answer.lock().unwrap() = Some(NO_LIMITS);
            let handle = store(&self.case.core);
            let _held = handle.lock().unwrap();
            let forget = "DELETE FROM account_readings WHERE account_id = ?1";
            let db = self.case.core.db();
            db.execute(forget, [&self.case.own.id]).unwrap();
        } else {
            self.case.own.reading(&self.case.core, 100, reset);
        }
    }

    async fn limit_witness(&mut self) -> (Value, Launch, Client) {
        // Another session on the same account reaches the limit. Keep the target worker idle
        // for relaunch and keep the witness out of the project whose tabs the assertions read.
        let core = &self.case.core;
        let account = &self.case.own.id;
        let project = core.project("limit-witness");
        let (witness, launch) = core
            .launch(&mut self.case.owner, &project, account, "witness", "worker")
            .await;
        let terminal = &witness["terminal"];
        let peer = verified_claude(core, terminal, &launch, false).await;
        let terms = json!({"account_id":account, "overage":"possible"});
        ok(&self.case.owner.req("account.update", terms).await);

        (terminal.clone(), launch, peer)
    }

    async fn record_undated_stop(&self, (tab, launch, mut peer): (Value, Launch, Client)) {
        let core = &self.case.core;
        let account = &self.case.own.id;
        let terminal = &tab;
        let submitted = json!({"hook_event_name":"UserPromptSubmit", "session_id":launch.session,
            "prompt":"Work"});
        hook(&mut peer, terminal, "UserPromptSubmit", submitted).await;
        let failure = json!({"hook_event_name":"StopFailure", "session_id":launch.session,
            "error":"rate_limit"});
        hook(&mut peer, terminal, "StopFailure", failure).await;
        wait("an undated vendor stop on the named account", || {
            let handle = store(core);
            let store = handle.lock().unwrap();
            let stop = store.newest_limit_stop(account, None, now()).unwrap()?;
            (stop.resets_at.is_none() && stop.is_of(terminal["id"].as_str().unwrap())).then_some(())
        })
        .await;
    }

    async fn asks(&mut self, asked: Asked) -> Value {
        match asked {
            Asked::Start => {
                let own = &self.case.own;
                self.case.names(&mut self.pm, "worker", own).await
            }
            Asked::Relaunch => {
                let named = json!({"session": "resume", "client": "claude_code",
                    "account_id": self.case.own.id});
                self.worker.relaunch(&mut self.pm, 1, named).await
            }
            Asked::Promotion => unreachable!("a person approves it before the limit is known"),
        }
    }

    /// The limit refuses what the PM asks for.
    async fn refused(&mut self, asked: Asked, limit: Limit, reset: i64) {
        let witness = if limit == Limit::Unknown {
            Some(self.limit_witness().await)
        } else {
            None
        };
        // Approval covers the current terms. Only the limit changes after it.
        let promotion = if asked == Asked::Promotion {
            Some(asked_for(&mut self.case, &mut self.pm, &self.worker, Asks::Promotion).await)
        } else {
            None
        };
        self.stands_at(limit, reset);
        if let Some(witness) = witness {
            self.record_undated_stop(witness).await;
        }
        let answer = if let Some((_, op_id, mut request)) = promotion {
            self.pm.id += 1;
            request["t"] = json!("req");
            request["id"] = json!(self.pm.id);
            request["op_id"] = json!(op_id);
            self.pm.send(&request).await;
            self.pm.read().await
        } else {
            self.asks(asked).await
        };
        println!("ADE1138 {asked:?}, {limit:?}: {answer}");
        let details = &answer["error"]["details"];
        assert_eq!(answer["ok"], false, "{asked:?}: {answer}");
        assert_eq!(details["reason"], reason_of(limit), "{asked:?}: {answer}");
        assert_eq!(details["account_id"], self.case.own.id, "{answer}");
        if limit != Limit::Unknown {
            assert_eq!(details["resets_at"], timestamp(reset), "{answer}");
        }
        self.case.nobody_launched();
        let running = terminal_generation(&self.case.core, self.worker.terminal(), 1).is_some();
        assert_eq!(running, asked != Asked::Start, "{asked:?}: {answer}");
    }

    async fn tab(&mut self) -> Value {
        let tabs = tabs(&mut self.page, &self.case.project).await;
        let id = &self.worker.terminal()["id"];
        tabs.into_iter().find(|tab| tab["id"] == *id).unwrap()
    }

    /// The tab of the PM, which is the only other agent.
    async fn askers_tab(&mut self) -> Value {
        let tabs = tabs(&mut self.page, &self.case.project).await;
        let id = &self.worker.terminal()["id"];
        tabs.into_iter().find(|tab| tab["id"] != *id).unwrap()
    }

    async fn one_line(&mut self) -> Value {
        let tab = self.tab().await;
        let lines = lines_of(&tab);
        assert_eq!(lines.len(), 1, "the person sees no refusal: {tab}");
        lines[0].clone()
    }

    async fn has_no_line(&mut self, why: &str) {
        let tab = self.tab().await;
        assert_eq!(lines_of(&tab), Vec::<Value>::new(), "{why}: {tab}");
    }

    async fn got_it(&mut self, line: &Value) {
        let seen = json!({"refusal_id": line["refusal_id"]});
        ok(&self.page.req("agent.refused_start.dismiss", seen).await);
    }
}

fn reason_of(limit: Limit) -> &'static str {
    match limit {
        Limit::Unknown => "vendor_limit_unknown",
        _ => "vendor_limit_reached",
    }
}

/// Event: at night a PM sends a worker on or makes it the lead, and the account has no limit left.
/// The person finds one line at that worker, which still runs if it did before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_request_of_an_agent_has_a_line_at_the_role() {
    assert_refusal_line(Asked::Start, Limit::UsedUp).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_relaunch_has_a_line_at_the_role_that_kept_running() {
    assert_refusal_line(Asked::Relaunch, Limit::UsedUp).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_promotion_has_a_lead_line_at_the_role() {
    assert_refusal_line(Asked::Promotion, Limit::UsedUp).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_at_an_unknown_limit_has_a_line_without_a_reset() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // This account's limits cannot be asked on Windows, so there is no such refusal there.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for asked in ASKED {
        assert_refusal_line(asked, Limit::Unknown).await;
    }
}

async fn assert_refusal_line(asked: Asked, limit: Limit) {
    let mut scene = Scene::new(asked).await;
    let reset = now() + HOUR;
    scene.refused(asked, limit, reset).await;
    let line = scene.one_line().await;
    let action = match asked {
        Asked::Start => "start",
        Asked::Relaunch => "relaunch",
        Asked::Promotion => "lead",
    };
    assert_eq!(line["action"], action, "{line}");
    assert_eq!(line["reason"], reason_of(limit), "{line}");
    assert_eq!(line["account_id"], scene.case.own.id, "{line}");
    assert_eq!(line["asker"]["title"], "pm", "{line}");
    assert_eq!(line["generation"], 1, "{line}");
    let id = line["refusal_id"].as_str();
    assert!(id.is_some_and(|id| !id.is_empty()), "{line}");
    if limit == Limit::Unknown {
        assert!(line["resets_at"].is_null(), "{line}");
    } else {
        assert_eq!(line["resets_at"], timestamp(reset), "{line}");
    }
    assert_eq!(line["can_start"], false, "{line}");
    let tab = scene.askers_tab().await;
    assert_eq!(lines_of(&tab), Vec::<Value>::new(), "{tab}");
}

/// The last request counts, whoever asked for it. No request adds a line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_of_two_agents_have_one_line() {
    let mut scene = Scene::new(Asked::Start).await;
    let (_, process) = (scene.case.core)
        .launch(
            &mut scene.case.owner,
            &scene.case.project,
            &scene.case.other.id,
            "planner",
            "pm",
        )
        .await;
    let mut planner = scene.case.core.capability(&process).await.0;
    let reset = now() + HOUR;
    scene.refused(Asked::Start, Limit::UsedUp, reset).await;
    let own = &scene.case.own;
    let answer = scene.case.names(&mut planner, "worker", own).await;
    let reason = &answer["error"]["details"]["reason"];
    assert_eq!(*reason, "vendor_limit_reached", "{answer}");
    let line = scene.one_line().await;
    assert_eq!(line["asker"]["title"], "planner", "{line}");
    scene.refused(Asked::Start, Limit::UsedUp, reset).await;
    let line = scene.one_line().await;
    assert_eq!(line["asker"]["title"], "pm", "{line}");
}

/// Event: adehq is updated before the person has seen it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_line_outlives_a_restart_of_adehq() {
    let mut scene = Scene::new(Asked::Start).await;
    let reset = now() + HOUR;
    scene.refused(Asked::Start, Limit::UsedUp, reset).await;
    let line = scene.one_line().await;
    scene.case.core.restart();
    scene.case.owner = scene.case.core.owner().await;
    scene.page = page_of(&scene.case.core).await;
    assert_eq!(scene.one_line().await, line);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ends {
    /// The time of the reset has passed.
    Reset,
    /// The account has answered and shows room.
    Room,
}

/// A stopped agent keeps the line after either kind of relief. A running agent loses it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_the_limit_a_stopped_agent_can_be_started_and_a_running_one_loses_its_line() {
    for asked in [Asked::Start, Asked::Relaunch] {
        for ends in [Ends::Reset, Ends::Room] {
            let mut scene = Scene::new(asked).await;
            let reset = match ends {
                Ends::Reset => now() + 5_000,
                Ends::Room => now() + HOUR,
            };
            scene.refused(asked, Limit::UsedUp, reset).await;
            let refused = scene.one_line().await;
            match ends {
                Ends::Reset => {
                    let remaining = u64::try_from((reset - now()).max(0)).unwrap();
                    tokio::time::sleep(Duration::from_millis(remaining + 1)).await;
                }
                Ends::Room => {
                    let own = &scene.case.own;
                    own.reading(&scene.case.core, 20, now() + 2 * HOUR);
                }
            }
            println!("ADE1138 {asked:?}, the limit ends by {ends:?}");
            if asked == Asked::Relaunch {
                scene.has_no_line("the refusal outlives the limit").await;
                scene.worker.assert_untouched(&scene.case.core, 1);
                continue;
            }
            let line = scene.one_line().await;
            assert_eq!(line["refusal_id"], refused["refusal_id"], "{line}");
            assert_eq!(
                line["can_start"], true,
                "the stopped role still looks blocked: {line}"
            );
            scene.case.nobody_launched();
            if ends == Ends::Room {
                let started = scene.asks(Asked::Start).await;
                assert_account(ok(&started), &scene.case.own);
                assert_eq!(ok(&started)["terminal"]["generation"], 2, "{started}");
                scene.case.launched();
                scene.has_no_line("the refusal outlives the start").await;
            } else {
                scene.got_it(&line).await;
                scene
                    .has_no_line("the refusal outlives dismissal after the reset")
                    .await;
            }
        }
    }
}

/// The role does not exist yet, so it has no tab. The line stands at the agent that asked, and names
/// the new role. What the person starts from there is the new role, with the ordinary question.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_new_role_has_its_line_and_its_start_at_the_agent_that_asked() {
    start_the_refused_new_role(TaskAtPress::Held).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_new_role_keeps_its_prompt_when_its_task_was_closed() {
    start_the_refused_new_role(TaskAtPress::Closed).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_new_role_keeps_its_prompt_when_its_task_was_reassigned() {
    start_the_refused_new_role(TaskAtPress::Reassigned).await;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskAtPress {
    Held,
    Closed,
    Reassigned,
}

const FIRST_PROMPT: &str = "Write the result in the first paragraph.";
const TASK_NOTE: &str = "Use the original field notes for the summary.";

async fn new_role_start(page: &mut Client, line: &Value) -> Value {
    let id = json!({"refusal_id": line["refusal_id"]});
    let kept = page.req("agent.refused_start.get", id).await;
    let result = ok(&kept);
    let start = &result["start"];
    assert_eq!(
        start["prompt"], FIRST_PROMPT,
        "the first prompt was lost: {kept}"
    );
    for field in [
        "approval",
        "consent",
        "expect_account_id",
        "confirm_full_limit",
        "confirm_unknown_limit",
    ] {
        assert!(
            result.get(field).is_none() && start.get(field).is_none(),
            "the refusal carried launch authorization ({field}): {kept}"
        );
    }
    start.clone()
}

async fn start_the_refused_new_role(task_at_press: TaskAtPress) {
    let mut scene = Scene::new(Asked::Relaunch).await;
    let created = scene
        .pm
        .mutation(
            "task.create",
            json!({"project_id": scene.case.project, "kind": "research", "title": "Summarize the notes"}),
            Uuid::now_v7(),
        )
        .await;
    let created = &ok(&created)["task"];
    let task_id = &created["id"];
    let original_holder = &created["holder"]["holder"];
    assert_eq!(original_holder["kind"], "role", "{created}");
    let task = json!({"task_id": task_id, "purpose": "work", "note": TASK_NOTE});
    let role = json!({"key": "fresh", "title": "fresh"});
    scene.stands_at(Limit::UsedUp, now() + HOUR);
    let args = json!({"project_id": scene.case.project, "role": role,
        "client": "claude_code", "account_id": scene.case.own.id,
        "expect_account_id": scene.case.own.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}, "prompt": FIRST_PROMPT, "task": task});
    let answer = scene.pm.mutation("agent.start", args, Uuid::now_v7()).await;
    println!("ADE1138 new role, task {task_at_press:?}: {answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{answer}");
    assert_eq!(details["account_id"], scene.case.own.id, "{answer}");
    scene.case.nobody_launched();
    let tab = scene.askers_tab().await;
    let lines = lines_of(&tab);
    assert_eq!(
        lines.len(),
        1,
        "the person sees no refusal for the new role ({task_at_press:?}): {tab}"
    );
    let line = &lines[0];
    assert_eq!(line["new_role"], role, "{line}");
    assert_eq!(line["action"], "start", "{line}");
    scene.has_no_line("the line stands at another role").await;

    let start = new_role_start(&mut scene.page, line).await;
    assert_eq!(start["role"], role, "{start}");
    assert_eq!(start["task"], task, "the held task was lost: {start}");
    let question = scene
        .page
        .mutation("agent.start", start, Uuid::now_v7())
        .await;
    let offer = &question["error"]["details"]["confirm_full_limit"];
    assert!(offer.is_object(), "no ordinary question: {question}");
    scene.case.nobody_launched();

    let remaining_holder = match task_at_press {
        TaskAtPress::Held => original_holder.clone(),
        TaskAtPress::Closed => {
            let closed = scene.case.owner.mutation("task.close", json!({
                "task_id": task_id, "outcome": "abandoned", "note": "The notes are already summarized."
            }), Uuid::now_v7()).await;
            assert_eq!(ok(&closed)["task"]["state"], "closed", "{closed}");
            Value::Null
        }
        TaskAtPress::Reassigned => {
            let (next_pm, _) = scene
                .case
                .core
                .launch(
                    &mut scene.case.owner,
                    &scene.case.project,
                    &scene.case.other.id,
                    "next-pm",
                    "pm",
                )
                .await;
            let next = json!({"kind": "role", "role_id": next_pm["role"]["id"]});
            let reassigned = scene
                .case
                .owner
                .mutation(
                    "task.reassign",
                    json!({
                        "project_id": scene.case.project, "task_ids": [task_id],
                        "from": original_holder, "to": next,
                    }),
                    Uuid::now_v7(),
                )
                .await;
            assert_eq!(
                ok(&reassigned)["tasks"][0]["holder"]["holder"],
                next,
                "{reassigned}"
            );
            next
        }
    };
    let own = &scene.case.own;
    own.reading(&scene.case.core, 20, now() + HOUR);
    let start = new_role_start(&mut scene.page, line).await;
    assert_eq!(start["role"], role, "{start}");
    if task_at_press == TaskAtPress::Held {
        assert_eq!(start["task"], task, "the held task was lost: {start}");
    } else {
        assert!(
            start.get("task").is_none(),
            "a stale task was kept: {start}"
        );
    }
    let started = scene
        .page
        .mutation("agent.start", start, Uuid::now_v7())
        .await;
    let started = ok(&started);
    assert_eq!(started["role"]["title"], "fresh", "{started}");
    let launch = scene.case.launched();
    let brief = launch.args.last().unwrap();
    assert!(
        brief.contains(FIRST_PROMPT),
        "the first launch missed its prompt: {brief}"
    );
    let detail = scene
        .page
        .req("task.get", json!({"task": {"task_id": task_id}}))
        .await;
    let detail = &ok(&detail)["task"];
    if task_at_press == TaskAtPress::Held {
        assert!(
            brief.contains(TASK_NOTE),
            "the first launch missed its task: {brief}"
        );
        assert!(started["assignment_id"].is_string(), "{started}");
        assert_eq!(
            detail["holder"]["assignment_id"], started["assignment_id"],
            "{detail}"
        );
        assert_eq!(
            detail["holder"]["holder"]["role_id"], started["role"]["id"],
            "{detail}"
        );
    } else {
        assert!(
            !brief.contains(TASK_NOTE),
            "a stale task reached the first launch: {brief}"
        );
        assert!(started.get("assignment_id").is_none(), "{started}");
        assert_eq!(detail["holder"]["holder"], remaining_holder, "{detail}");
    }
    let tabs = tabs(&mut scene.page, &scene.case.project).await;
    assert!(
        tabs.iter().all(|tab| lines_of(tab).is_empty()),
        "the refusal outlives the start: {tabs:?}"
    );
    println!("ADE1138 new role, task {task_at_press:?}: verified first launch and task state");
}

/// "Got it" is an answer to this refusal: the same one stays hidden, and another reset is news.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_that_the_person_has_seen_comes_back_only_with_something_new() {
    let mut scene = Scene::new(Asked::Start).await;
    let reset = now() + HOUR;
    scene.refused(Asked::Start, Limit::UsedUp, reset).await;
    let line = scene.one_line().await;
    scene.got_it(&line).await;
    scene.has_no_line("the person has seen it").await;
    scene.refused(Asked::Start, Limit::UsedUp, reset).await;
    scene.has_no_line("the same refusal came back").await;
    // A one-second change falls within usage/forecast.rs's two-second reset tolerance.
    scene
        .refused(Asked::Start, Limit::UsedUp, reset + 1_000)
        .await;
    scene
        .has_no_line("the same refusal came back after a 1 s reset shift")
        .await;
    println!("ADE1138 dismissal: hidden after a 1 s reset shift");
    let later = reset + HOUR;
    scene.refused(Asked::Start, Limit::UsedUp, later).await;
    let line = scene.one_line().await;
    assert_eq!(line["resets_at"], timestamp(later), "{line}");
}

/// Room ends a dismissal, so a later undated refusal for the same role can be seen.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dismissed_undated_refusal_returns_at_the_next_limit_after_room() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let mut scene = Scene::new(Asked::Start).await;
    // Start the next witness before either stop so it needs no charge confirmation.
    let core = &scene.case.core;
    let project = core.project("next-limit-witness");
    let (witness, launch) = core
        .launch(
            &mut scene.case.owner,
            &project,
            &scene.case.own.id,
            "witness",
            "worker",
        )
        .await;
    let terminal = witness["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;

    scene.refused(Asked::Start, Limit::Unknown, 0).await;
    let first = scene.one_line().await;
    assert!(first["resets_at"].is_null(), "{first}");
    scene.got_it(&first).await;
    scene
        .has_no_line("the person has seen the undated refusal")
        .await;

    let core = &scene.case.core;
    let own = &scene.case.own;
    *scene.case.answer.lock().unwrap() = Some(methods(AccountClient::ClaudeCode).0);
    own.reading(core, 20, now() + HOUR);
    let first_id = first["refusal_id"].as_str().unwrap();
    wait("room to retire the dismissed undated refusal", || {
        let handle = store(core);
        let store = handle.lock().unwrap();
        store
            .refused_start(first_id)
            .unwrap()
            .is_none()
            .then_some(())
    })
    .await;
    scene
        .has_no_line("room exposed the dismissed refusal")
        .await;

    scene.stands_at(Limit::Unknown, 0);
    scene.record_undated_stop((terminal, launch, peer)).await;
    let refused = scene.asks(Asked::Start).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "vendor_limit_unknown",
        "{refused}"
    );
    assert_eq!(
        refused["error"]["details"]["account_id"], scene.case.own.id,
        "{refused}"
    );
    scene.case.nobody_launched();

    let next = scene.one_line().await;
    assert_eq!(next["reason"], "vendor_limit_unknown", "{next}");
    assert!(next["resets_at"].is_null(), "{next}");
    assert_ne!(next["refusal_id"], first["refusal_id"], "{next}");
    println!("ADE1138 dismissal: a new undated refusal is visible after account room");
}

/// Only where nothing goes on without the person is the refusal among what waits for them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_waits_for_the_person_only_at_a_stopped_agent_without_a_known_reset() {
    let no_numbers = ade_platform::host_os() != ade_platform::HostOs::Windows;
    for (asked, limit, waits) in [
        (Asked::Start, Limit::UsedUp, false),
        (Asked::Relaunch, Limit::Unknown, false),
        (Asked::Start, Limit::Unknown, true),
    ] {
        if limit == Limit::Unknown && !no_numbers {
            continue;
        }
        let mut scene = Scene::new(asked).await;
        scene.refused(asked, limit, now() + HOUR).await;
        let tab = scene.tab().await;
        let reason = &tab["waits"]["reason"];
        assert_eq!(
            *reason == "start_refused",
            waits,
            "nobody is told at night, {asked:?}, {limit:?}: {tab}"
        );
        if waits {
            let line = scene.one_line().await;
            assert_eq!(tab["waits"]["id"], line["refusal_id"], "{tab}");
            let older = tabs(&mut scene.case.owner, &scene.case.project).await;
            assert!(
                older
                    .iter()
                    .all(|tab| tab["waits"]["reason"] != "start_refused")
            );
        }
    }
}

/// A person's press, a rejected request without a vendor-limit reason, and an older page.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_own_press_a_bad_request_and_an_older_page_have_no_line() {
    let mut scene = Scene::new(Asked::Start).await;
    scene.stands_at(Limit::UsedUp, now() + HOUR);
    let (case, owner) = (&scene.case, &mut scene.page);
    let press = case.names(owner, "worker", &case.own).await;
    let offer = &press["error"]["details"]["confirm_full_limit"];
    assert!(offer.is_object(), "{press}");
    let why = "a person's own refused press left a line";
    scene.has_no_line(why).await;

    let bad = json!({"project_id": scene.case.project, "role": {"key": "worker", "title": "worker"},
        "client": "claude_code", "account_id": scene.case.own.id, "control": {"set": "worker"}});
    let pm = &mut scene.pm;
    let answer = pm.mutation("agent.start", bad, Uuid::now_v7()).await;
    assert_eq!(answer["error"]["code"], "invalid_argument", "{answer}");
    assert_eq!(
        answer["error"]["details"]["pointer"], "/args/cwd",
        "{answer}"
    );
    scene.has_no_line("a bad request left a line").await;

    let reset = now() + HOUR;
    scene.refused(Asked::Start, Limit::UsedUp, reset).await;
    let older = tabs(&mut scene.case.owner, &scene.case.project).await;
    let told = older.iter().any(|tab| tab.get("refused_starts").is_some());
    assert!(!told, "an older page got the field: {older:?}");
}

mod join_b1;
mod linked_key;
mod review;
